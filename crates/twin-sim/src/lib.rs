//! Lock-step simulation around `twin-core`. Time is a tick counter, never the wall clock, so a run is
//! reproducible and can go faster or slower than real time without changing a single bit of the result.
use serde::{Deserialize, Serialize};
use twin_core::{Mode, ParamError, Twin};

pub mod scenario;
pub use scenario::Scenario;

/// Anything that can change the vehicle from the outside: a driver, a tester, a fault injector, an attacker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    SetMode { mode: Mode },
    Drive { thr: f64, brk: f64, steer: f64 },
    Fault { key: String, on: bool },
    /// Range-checked, exactly like an XCP DOWNLOAD or a slider.
    Param { name: String, value: f64 },
    ResetParam { name: String },
    ClearDtcs { ecu: String },
    SetSoc { soc: f64 },
    /// Charger-side offer in kW (`None` = unlimited). Driven by an external EVSE.
    ChargerOffer { kw: Option<f64> },
    /// Power the charger measures it is delivering (`None` = assume the BMS gets what it accepts).
    ChargerDelivered { kw: Option<f64> },
    /// Current limits from an external BMS ECU. `release` hands control back to the built-in BMS.
    BmsLimits { dis_a: f64, chg_a: f64 },
    BmsRelease,
    AttackSpoofTorque,
    /// A rear torque request that arrived from the network and was accepted (real packet, not a simulated attack).
    InjectedTorque { nm: f64 },
    AttackReplaySoc,
    AttackDiscoveryFlood,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommandError {
    UnknownFault(String),
    Param(ParamError),
}

pub fn apply(tw: &mut Twin, c: &Command) -> Result<(), CommandError> {
    match c {
        Command::SetMode { mode } => tw.set_mode(*mode),
        Command::Drive { thr, brk, steer } => {
            tw.user.thr = *thr;
            tw.user.brk = *brk;
            tw.user.steer = *steer;
        }
        Command::Fault { key, on } => {
            if !tw.f.set_by_key(key, *on) {
                return Err(CommandError::UnknownFault(key.clone()));
            }
        }
        Command::Param { name, value } => tw.p.set_checked(name, *value).map_err(CommandError::Param)?,
        Command::ResetParam { name } => tw.p.reset(name).map_err(CommandError::Param)?,
        Command::ClearDtcs { ecu } => tw.clear_inactive_dtcs(ecu),
        Command::SetSoc { soc } => {
            tw.s.soc = *soc;
            tw.s.soc_shown = *soc;
        }
        Command::ChargerOffer { kw } => tw.s.offer_kw = *kw,
        Command::ChargerDelivered { kw } => tw.s.delivered_kw = *kw,
        Command::BmsLimits { dis_a, chg_a } => tw.s.bms_ext = Some(twin_core::BmsExternal { i_dis_max_a: *dis_a, i_chg_max_a: *chg_a }),
        Command::BmsRelease => tw.s.bms_ext = None,
        Command::AttackSpoofTorque => tw.inject_spoofed_torque(),
        Command::InjectedTorque { nm } => tw.inject_torque_request(*nm),
        Command::AttackReplaySoc => tw.inject_replayed_soc(),
        Command::AttackDiscoveryFlood => tw.inject_discovery_flood(),
    }
    Ok(())
}

/// Everything needed to reproduce a run exactly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    pub seed: u64,
    pub dt: f64,
    pub ticks: u64,
    /// (tick, command), applied before that tick's step. Sorted by tick.
    pub commands: Vec<(u64, Command)>,
    /// `Twin::state_hash` after the last tick.
    pub final_hash: u64,
}

pub struct Sim {
    pub twin: Twin,
    pub dt: f64,
    pub tick: u64,
    seed: u64,
    log: Vec<(u64, Command)>,
}

impl Sim {
    pub fn new(seed: u64, dt: f64) -> Self {
        Self { twin: Twin::new(seed), dt, tick: 0, seed, log: Vec::new() }
    }

    /// Virtual time in seconds.
    pub fn time(&self) -> f64 {
        self.tick as f64 * self.dt
    }

    /// Apply a command now (before the next step) and remember it for the recording.
    pub fn command(&mut self, c: Command) -> Result<(), CommandError> {
        apply(&mut self.twin, &c)?;
        self.log.push((self.tick, c));
        Ok(())
    }

    pub fn step(&mut self) {
        self.twin.step(self.dt);
        self.tick += 1;
    }

    pub fn run_ticks(&mut self, n: u64) {
        for _ in 0..n {
            self.step();
        }
    }

    pub fn recording(&self) -> Recording {
        Recording { seed: self.seed, dt: self.dt, ticks: self.tick, commands: self.log.clone(), final_hash: self.twin.state_hash() }
    }
}

/// Re-run a recording and return the final state hash. Equal to `rec.final_hash` when the run is reproducible.
pub fn replay(rec: &Recording) -> Result<u64, CommandError> {
    let mut sim = Sim::new(rec.seed, rec.dt);
    let mut next = 0;
    for tick in 0..rec.ticks {
        while next < rec.commands.len() && rec.commands[next].0 == tick {
            apply(&mut sim.twin, &rec.commands[next].1)?;
            next += 1;
        }
        sim.step();
    }
    Ok(sim.twin.state_hash())
}
