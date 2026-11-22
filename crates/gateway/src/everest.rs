//! Bridge between the twin (the vehicle) and an EVerest charger running in software-in-the-loop.
//!
//! EVerest's SIL charger simulates its own EV with a small script language (`draw_power_regulated 16,3`) and
//! publishes the charger's state, offered current and power meter on MQTT. The bridge replaces the scripted EV with
//! the twin: the charger's offer becomes the twin's charge limit, and what the twin's BMS accepts (thermal derate,
//! SOC taper, charger limit) becomes the current the simulated EV draws. Heat the pack and the charging session
//! derates, visible in EVerest's own power meter.
use serde::Serialize;

pub const VOLTS: f64 = 230.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 1 for the single-phase EVerest demo image, 3 for a three-phase one.
    pub phases: u8,
    /// Smallest current change worth sending to the charger, in amperes.
    pub hysteresis_a: f64,
    /// IEC 61851 minimum charging current. Below it the car pauses instead of drawing less: in the EVerest car
    /// simulator a regulated draw of 0 A means "no limit", which is the opposite of what a hot pack wants.
    pub min_current_a: f64,
    /// Drive the car through an ISO 15118-2 AC session (SLAC, V2G messages) instead of plain IEC 61851 signalling.
    pub iso15118: bool,
    /// RFID token to present when the charger waits for authorisation (needed when an OCPP backend is attached).
    pub auth_token: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { phases: 1, hysteresis_a: 0.5, min_current_a: 6.0, iso15118: false, auth_token: None }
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
        "chargingpausedev" | "chargingpausedevse" | "pausedev" | "pausedevse" | "suspended" | "carpaused" | "paused" => Phase::Paused,
        "finished" | "finishedevse" | "finishedev" | "stoppingcharging" => Phase::Finished,
        "unplugged" | "available" | "disabled" | "idle" => Phase::Unplugged,
        "error" | "faulted" | "unavailable" => Phase::Faulted,
        "preparing" | "preparecharging" | "authrequired" | "waitforauth" | "waitingforenergy" | "reserved" | "plugged" => Phase::Preparing,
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

/// The same for an ISO 15118-2 AC session: SLAC pairing, a V2G session, then regulated current over the HLC link.
pub fn start_script_iso(current_a: f64, phases: u8) -> String {
    format!("sleep 1;iso_wait_slac_matched;iso_start_v2g_session ac,-1,-1;iso_wait_pwr_ready;iso_draw_power_regulated {current_a:.1},{phases};sleep 36000#iso_stop_charging;iso_wait_v2g_session_stopped;unplug")
}

/// Replace the running ISO 15118 draw command.
pub fn modify_script_iso(current_a: f64, phases: u8) -> String {
    format!("iso_draw_power_regulated {current_a:.1},{phases};sleep 36000")
}

/// Message that presents an RFID token to the charger's dummy token provider (what the demo UI's "swipe" does).
pub fn token_message(token: &str, connector: u32) -> String {
    serde_json::json!({
        "id_token": {"value": token, "type": "ISO14443"},
        "authorization_type": "RFID",
        "prevalidated": false,
        "connectors": [connector],
    }).to_string()
}

pub const TOKEN_TOPIC: &str = "everest_api/dummy_token_provider/cmd/provide";

/// Script that replaces the running draw command.
pub fn modify_script(current_a: f64, phases: u8) -> String {
    format!("draw_power_regulated {current_a:.1},{phases};sleep 36000")
}

/// What the simulated EV should do next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EvAction {
    Draw(f64),
    Pause,
}

/// Decides when to tell the charger something new, so MQTT is not flooded with sub-ampere changes and the car
/// never "draws less than the minimum": it pauses, and resumes once the minimum is allowed again.
#[derive(Debug, Default)]
pub struct CurrentGovernor {
    last_sent: Option<f64>,
    paused: bool,
}

impl CurrentGovernor {
    pub fn update(&mut self, wanted_a: f64, cfg: &Config) -> Option<EvAction> {
        if wanted_a < cfg.min_current_a {
            if self.paused {
                return None;
            }
            self.paused = true;
            self.last_sent = None;
            return Some(EvAction::Pause);
        }
        let send = self.paused || self.last_sent.map_or(true, |prev| (wanted_a - prev).abs() >= cfg.hysteresis_a);
        if send {
            self.paused = false;
            self.last_sent = Some(wanted_a);
            Some(EvAction::Draw(wanted_a))
        } else {
            None
        }
    }
    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Script that makes the simulated EV pause the session (state "Car Paused").
pub fn pause_script() -> String {
    "pause;sleep 36000".to_string()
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
    let mut seen_any = false;
    let mut token_due = true;
    loop {
        tokio::select! {
            ev = eventloop.poll() => match ev {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    connected = true;
                    let _ = client.subscribe(topics::subscribe_all(), QoS::AtLeastOnce).await;
                }
                Ok(Event::Incoming(Packet::Publish(p))) => { seen_any |= apply_message(&mut view, &p.topic, &p.payload).is_some(); }
                Ok(_) => {}
                Err(_) => { connected = false; tokio::time::sleep(Duration::from_secs(1)).await; }
            },
            _ = tick.tick() => {
                let ph = phase(&view.state);
                if autostart && !started && connected && matches!(ph, Phase::Unplugged | Phase::Preparing) && seen_any {
                    let _ = hub.command(Command::SetMode { mode: twin_core::Mode::Charge });
                    let _ = client.publish(topics::execute(&connector), QoS::AtLeastOnce, false, if cfg.iso15118 { start_script_iso(cfg_start_current(&view), cfg.phases) } else { start_script(cfg_start_current(&view), cfg.phases) }).await;
                    started = true;
                    gov.reset();
                }
                if ph == Phase::Unplugged && last_phase != Phase::Unplugged { started = false; }
                if let Some(tok) = cfg.auth_token.as_deref() {
                    if view.state.to_ascii_lowercase().contains("auth") && token_due {
                        let _ = client.publish(TOKEN_TOPIC, QoS::AtLeastOnce, false, token_message(tok, 1)).await;
                        token_due = false;
                    } else if !view.state.to_ascii_lowercase().contains("auth") {
                        token_due = true;
                    }
                }
                last_phase = ph;
                // charger offer into the twin
                let offer = offer_kw(&view, &cfg);
                let _ = hub.command(Command::ChargerOffer { kw: offer });
                // what the charger really delivers goes into the twin; what the BMS would accept decides the EV current
                let in_session = matches!(ph, Phase::Charging | Phase::Paused);
                let _ = hub.command(Command::ChargerDelivered { kw: if in_session { view.power_kw } else { None } });
                let (p_chg, limiter, soc) = { let g = hub.lock(); (g.sim.twin.s.p_chg_max, g.sim.twin.s.limiter, g.sim.twin.s.soc) };
                let want = ev_current_a(p_chg, &view, &cfg);
                if started && matches!(ph, Phase::Charging | Phase::Paused) {
                    match gov.update(want, &cfg) {
                        Some(EvAction::Draw(a)) => {
                            sent_a = a;
                            let _ = client.publish(topics::modify(&connector), QoS::AtLeastOnce, false, if cfg.iso15118 { modify_script_iso(a, cfg.phases) } else { modify_script(a, cfg.phases) }).await;
                        }
                        Some(EvAction::Pause) => {
                            sent_a = 0.0;
                            let _ = client.publish(topics::modify(&connector), QoS::AtLeastOnce, false, pause_script()).await;
                        }
                        None => {}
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
