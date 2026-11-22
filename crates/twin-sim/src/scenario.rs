//! Named scenarios: a duration plus commands at given virtual times.
use crate::{Command, Recording, Sim};
use serde::{Deserialize, Serialize};
use twin_core::Mode;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub description: String,
    pub seconds: f64,
    /// (seconds, command). Need not be sorted.
    pub at: Vec<(f64, Command)>,
}

fn c(t: f64, cmd: Command) -> (f64, Command) {
    (t, cmd)
}
fn fault(t: f64, key: &str, on: bool) -> (f64, Command) {
    c(t, Command::Fault { key: key.into(), on })
}
fn mode(t: f64, m: Mode) -> (f64, Command) {
    c(t, Command::SetMode { mode: m })
}
fn param(t: f64, name: &str, value: f64) -> (f64, Command) {
    c(t, Command::Param { name: name.into(), value })
}

impl Scenario {
    pub fn builtin_names() -> &'static [&'static str] {
        &["cycle", "launch", "charge", "hot-pack", "limp", "brake-fault", "rear-link-loss", "attack-spoof", "attack-replay", "hot-launch"]
    }

    pub fn builtin(name: &str) -> Option<Scenario> {
        let (description, seconds, at): (&str, f64, Vec<(f64, Command)>) = match name {
            "cycle" => ("Drive cycle, two laps (urban, extra-urban, motorway).", 344.0, vec![]),
            "launch" => ("Full-throttle launches and stops, repeated.", 120.0, vec![mode(0.0, Mode::Launch)]),
            "charge" => ("AC charging from 40 % SOC through the 80 % taper.", 3600.0,
                vec![c(0.0, Command::SetSoc { soc: 0.4 }), mode(0.0, Mode::Charge)]),
            "hot-pack" => ("Cell overtemperature fault with weak cooling: derate, then P0A7E.", 900.0,
                vec![param(0.0, "TMS_PUMP_DUTY", 10.0), fault(30.0, "cell_hot", true)]),
            "limp" => ("Rear inverter overcurrent under hard acceleration: limp mode.", 60.0,
                vec![mode(0.0, Mode::Manual), c(0.0, Command::Drive { thr: 1.0, brk: 0.0, steer: 0.0 }), fault(10.0, "inv_oc", true)]),
            "brake-fault" => ("Wheel-speed sensor lost during the drive cycle: regen off.", 200.0, vec![fault(60.0, "wss", true)]),
            "rear-link-loss" => ("Rear zone Ethernet link drops: rear motor and BMS unreachable.", 200.0, vec![fault(80.0, "link_r", true)]),
            "attack-spoof" => ("Spoofed 300 Nm rear torque request accepted at 20 s (no link protection).", 60.0,
                vec![mode(0.0, Mode::Manual), c(0.0, Command::Drive { thr: 0.1, brk: 0.0, steer: 0.0 }), c(20.0, Command::AttackSpoofTorque)]),
            "attack-replay" => ("Replayed BMS frame makes the displayed SOC jump to 99 %.", 60.0, vec![c(20.0, Command::AttackReplaySoc)]),
            "hot-launch" => ("Launches on a hot pack: BMS_T_DERATE limits power.", 90.0,
                vec![mode(0.0, Mode::Launch), c(0.0, Command::Param { name: "BMS_T_DERATE".into(), value: 30.0 })]),
            _ => return None,
        };
        Some(Scenario { name: name.into(), description: description.into(), seconds, at })
    }

    /// Run to completion, calling `observe` after every `every` ticks.
    pub fn run(&self, seed: u64, dt: f64, every: u64, mut observe: impl FnMut(&Sim)) -> Result<Recording, crate::CommandError> {
        let mut sim = Sim::new(seed, dt);
        let mut cmds: Vec<(u64, Command)> = self.at.iter().map(|(t, c)| ((t / dt).round() as u64, c.clone())).collect();
        cmds.sort_by_key(|(k, _)| *k);
        let total = (self.seconds / dt).round() as u64;
        let mut next = 0;
        for tick in 0..total {
            while next < cmds.len() && cmds[next].0 <= tick {
                sim.command(cmds[next].1.clone())?;
                next += 1;
            }
            sim.step();
            if sim.tick % every == 0 {
                observe(&sim);
            }
        }
        Ok(sim.recording())
    }
}
