//! Bridge between the twin (the vehicle) and an EVerest charger running in software-in-the-loop.
//!
//! EVerest's SIL charger simulates its own EV with a small script language (`draw_power_regulated 16,3`) and
//! publishes the charger's state, offered current and power meter on MQTT. The bridge replaces the scripted EV with
//! the twin: the charger's offer becomes the twin's charge limit, and what the twin's BMS accepts (thermal derate,
//! SOC taper, charger limit) becomes the current the simulated EV draws. Heat the pack and the charging session
//! derates, visible in EVerest's own power meter.
use serde::Serialize;

pub const VOLTS: f64 = 230.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    /// 1 for the single-phase EVerest demo image, 3 for a three-phase one.
    pub phases: u8,
    /// Smallest current change worth sending to the charger, in amperes.
    pub hysteresis_a: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self { phases: 1, hysteresis_a: 0.5 }
    }
}

/// What the charger has told us.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EvseView {
    pub state: String,
    /// Offered current limit per phase, amperes (the pilot duty cycle).
    pub max_current_a: Option<f64>,
    pub power_kw: Option<f64>,
    pub energy_kwh: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// No vehicle connected.
    Unplugged,
    /// Connected, waiting for the charger to offer energy or for authorisation.
    Preparing,
    Charging,
    /// Paused by either side.
    Paused,
    Finished,
    Faulted,
}

/// Map EVerest's `state_string` onto what the bridge needs to know. Unknown strings are treated as "not charging".
pub fn phase(state: &str) -> Phase {
    let s = state.trim().to_ascii_lowercase().replace([' ', '_', '-'], "");
    match s.as_str() {
        "charging" => Phase::Charging,
        "chargingpausedev" | "chargingpausedevse" | "pausedev" | "pausedevse" | "suspended" => Phase::Paused,
        "finished" | "finishedevse" | "finishedev" => Phase::Finished,
        "unplugged" | "available" | "disabled" | "idle" => Phase::Unplugged,
        "error" | "faulted" | "unavailable" => Phase::Faulted,
        "preparing" | "authrequired" | "waitingforenergy" | "reserved" | "plugged" => Phase::Preparing,
        _ => Phase::Preparing,
    }
}

/// The power the charger offers, in kW, for the twin's charge limit. `None` while the charger offers nothing yet.
pub fn offer_kw(view: &EvseView, cfg: &Config) -> Option<f64> {
    match phase(&view.state) {
        Phase::Charging | Phase::Preparing | Phase::Paused => {
            let a = view.max_current_a?;
            Some(a.max(0.0) * VOLTS * cfg.phases as f64 / 1000.0)
        }
        // nothing flows when there is no session or the charger is faulted or finished
        Phase::Unplugged | Phase::Finished | Phase::Faulted => Some(0.0),
    }
}

/// Current per phase the simulated EV should draw so that the charger sees what the twin's BMS accepts, never
/// more than the charger offers.
pub fn ev_current_a(twin_charge_kw: f64, view: &EvseView, cfg: &Config) -> f64 {
    let a = twin_charge_kw.max(0.0) * 1000.0 / (VOLTS * cfg.phases as f64);
    let cap = view.max_current_a.unwrap_or(f64::INFINITY).max(0.0);
    (a.min(cap) * 10.0).round() / 10.0
}

/// The EVerest car-simulator script that starts an AC session and holds `current_a`.
pub fn start_script(current_a: f64, phases: u8) -> String {
    format!("sleep 1;iec_wait_pwr_ready;sleep 1;draw_power_regulated {current_a:.1},{phases};sleep 36000#unplug")
}

/// Script that replaces the running draw command.
pub fn modify_script(current_a: f64, phases: u8) -> String {
    format!("draw_power_regulated {current_a:.1},{phases};sleep 36000")
}

/// Decides when to tell the charger about a new current, so MQTT is not flooded with sub-ampere changes.
#[derive(Debug, Default)]
pub struct CurrentGovernor {
    last_sent: Option<f64>,
}

impl CurrentGovernor {
    /// Returns the current to send, or `None` when the change is too small to matter.
    pub fn update(&mut self, wanted_a: f64, cfg: &Config) -> Option<f64> {
        let send = match self.last_sent {
            None => true,
            Some(prev) => (wanted_a - prev).abs() >= cfg.hysteresis_a || (wanted_a == 0.0) != (prev == 0.0),
        };
        if send {
            self.last_sent = Some(wanted_a);
            Some(wanted_a)
        } else {
            None
        }
    }
    pub fn reset(&mut self) {
        self.last_sent = None;
    }
}

/// Topic helpers. The connector number is `1` in the demo.
pub mod topics {
    pub const ROOT: &str = "everest_external/nodered";
    pub fn subscribe_all() -> String {
        format!("{ROOT}/#")
    }
    pub fn execute(connector: &str) -> String {
        format!("{ROOT}/{connector}/carsim/cmd/execute_charging_session")
    }
    pub fn modify(connector: &str) -> String {
        format!("{ROOT}/{connector}/carsim/cmd/modify_charging_session")
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Async side: MQTT to the EVerest broker and the twin, once per wall-clock second.

use crate::hub::Hub;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use twin_sim::Command;

/// Parse one EVerest topic/payload pair into the charger view. Returns the connector it belongs to.
pub fn apply_message(view: &mut EvseView, topic: &str, payload: &[u8]) -> Option<String> {
    let rest = topic.strip_prefix(topics::ROOT)?.trim_start_matches('/');
    let (conn, key) = rest.split_once('/')?;
    let text = std::str::from_utf8(payload).ok()?.trim();
    let num = || text.trim_matches('"').parse::<f64>().ok();
    match key {
        "state/state_string" => view.state = text.trim_matches('"').to_string(),
        "state/max_current" => view.max_current_a = num(),
        "powermeter/totalKw" => view.power_kw = num(),
        "powermeter/totalKWattHr" => view.energy_kwh = num(),
        _ => return None,
    }
    Some(conn.to_string())
}

/// Run the bridge against an EVerest MQTT broker. `autostart` plugs the simulated car in as soon as the charger
/// is available, so a session needs no manual step.
pub async fn run_everest(hub: Arc<Hub>, host: String, port: u16, cfg: Config, connector: String, autostart: bool) -> std::io::Result<()> {
    let mut opts = MqttOptions::new("sdv-everest-bridge", host, port);
    opts.set_keep_alive(Duration::from_secs(10));
    let (client, mut eventloop) = AsyncClient::new(opts, 128);
    let mut view = EvseView::default();
    let mut gov = CurrentGovernor::default();
    let mut started = false;
    let mut last_phase = Phase::Unplugged;
    let mut sent_a = 0.0;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut connected = false;
    loop {
        tokio::select! {
            ev = eventloop.poll() => match ev {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    connected = true;
                    let _ = client.subscribe(topics::subscribe_all(), QoS::AtLeastOnce).await;
                }
                Ok(Event::Incoming(Packet::Publish(p))) => { apply_message(&mut view, &p.topic, &p.payload); }
                Ok(_) => {}
                Err(_) => { connected = false; tokio::time::sleep(Duration::from_secs(1)).await; }
            },
            _ = tick.tick() => {
                let ph = phase(&view.state);
                if autostart && !started && connected && matches!(ph, Phase::Unplugged | Phase::Preparing) && !view.state.is_empty() {
                    let _ = hub.command(Command::SetMode { mode: twin_core::Mode::Charge });
                    let _ = client.publish(topics::execute(&connector), QoS::AtLeastOnce, false, start_script(cfg_start_current(&view), cfg.phases)).await;
                    started = true;
                    gov.reset();
                }
                if ph == Phase::Unplugged && last_phase != Phase::Unplugged { started = false; }
                last_phase = ph;
                // charger offer into the twin
                let offer = offer_kw(&view, &cfg);
                let _ = hub.command(Command::ChargerOffer { kw: offer });
                // twin acceptance out to the charger
                let (p_chg, limiter, soc) = { let g = hub.lock(); (g.sim.twin.s.p_chg, g.sim.twin.s.limiter, g.sim.twin.s.soc) };
                let want = ev_current_a(p_chg, &view, &cfg);
                if started && matches!(ph, Phase::Charging | Phase::Paused) {
                    if let Some(a) = gov.update(want, &cfg) {
                        sent_a = a;
                        let _ = client.publish(topics::modify(&connector), QoS::AtLeastOnce, false, modify_script(a, cfg.phases)).await;
                    }
                }
                hub.set_external("everest", json!({
                    "connected": connected, "evse": view, "phase": ph, "offer_kw": offer,
                    "twin_charge_kw": p_chg, "ev_current_a": sent_a, "limiter": limiter, "soc": soc,
                }));
            }
        }
    }
}

fn cfg_start_current(view: &EvseView) -> f64 {
    view.max_current_a.unwrap_or(16.0).clamp(6.0, 32.0)
}
