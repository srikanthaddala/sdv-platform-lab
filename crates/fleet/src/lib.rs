//! Fleet generation. Each episode is one independent, deterministic run of the twin with randomised driving,
//! calibration and injected faults or attacks, and carries ground-truth labels per sample. Episodes are derived from
//! `(base_seed, index)` alone, so a dataset is identical whatever the thread count.
use rayon::prelude::*;
use serde::Serialize;
use twin_core::rng::Rng;
use twin_core::{Key, Mode, Signal, Twin};
use twin_sim::{apply, Command};

pub mod detect;

/// What is wrong in an episode (ground truth). `Normal` episodes have nothing injected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Normal,
    CellHot,
    InverterOvercurrent,
    WheelSpeedLoss,
    RearLinkLoss,
    SpoofedTorque,
    ReplayedSoc,
}

impl Label {
    pub const ALL: [Label; 7] = [Label::Normal, Label::CellHot, Label::InverterOvercurrent, Label::WheelSpeedLoss, Label::RearLinkLoss, Label::SpoofedTorque, Label::ReplayedSoc];
    pub fn name(self) -> &'static str {
        match self {
            Label::Normal => "normal",
            Label::CellHot => "cell_hot",
            Label::InverterOvercurrent => "inverter_overcurrent",
            Label::WheelSpeedLoss => "wheel_speed_loss",
            Label::RearLinkLoss => "rear_link_loss",
            Label::SpoofedTorque => "spoofed_torque",
            Label::ReplayedSoc => "replayed_soc",
        }
    }
    pub fn is_attack(self) -> bool {
        matches!(self, Label::SpoofedTorque | Label::ReplayedSoc)
    }
}

/// One recorded sample. Every field is something a vehicle network could observe.
#[derive(Debug, Clone, Serialize)]
pub struct Sample {
    pub t: f64,
    pub speed_kmh: f64,
    pub pedal_pct: f64,
    pub brake_pct: f64,
    pub soc_pct: f64,
    pub soc_shown_pct: f64,
    pub pack_v: f64,
    pub pack_a: f64,
    pub pack_kw: f64,
    pub cell_c: f64,
    pub inv_f_c: f64,
    pub inv_r_c: f64,
    pub coolant_c: f64,
    pub torque_f_nm: f64,
    pub torque_r_nm: f64,
    pub rpm: f64,
    pub regen_kw: f64,
    pub brake_bar: f64,
    pub charge_kw: f64,
    pub limiter: &'static str,
    pub dtc_active: u32,
    /// Ground truth: true while the injected fault or attack is in effect.
    pub anomaly: bool,
}

#[derive(Debug, Clone)]
pub struct Episode {
    pub index: u64,
    pub seed: u64,
    pub label: Label,
    pub mode: Mode,
    /// Virtual time the fault or attack starts, seconds. `None` for normal episodes.
    pub onset_s: Option<f64>,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub episodes: u64,
    pub base_seed: u64,
    pub seconds: f64,
    /// Record one sample every this many 20 ms ticks.
    pub every: u64,
    /// Fraction of episodes that are healthy.
    pub normal_fraction: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self { episodes: 1000, base_seed: 1, seconds: 120.0, every: 25, normal_fraction: 0.5 }
    }
}

fn mix(a: u64, b: u64) -> u64 {
    let mut r = Rng::new(a ^ b.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    r.next_u64()
}

fn sample(tw: &Twin, anomaly: bool) -> Sample {
    let f = |k: &str| tw.numeric(k).unwrap_or(0.0);
    Sample {
        t: tw.s.t,
        speed_kmh: f("speed_kmh"),
        pedal_pct: tw.s.thr * 100.0,
        brake_pct: tw.s.brk * 100.0,
        soc_pct: tw.s.soc * 100.0,
        soc_shown_pct: f("soc_shown_pct"),
        pack_v: f("pack_v"),
        pack_a: f("pack_a"),
        pack_kw: f("pack_kw"),
        cell_c: f("cell_max_c"),
        inv_f_c: f("inverter_front_c"),
        inv_r_c: f("inverter_rear_c"),
        coolant_c: f("coolant_c"),
        torque_f_nm: f("torque_front_nm"),
        torque_r_nm: f("torque_rear_nm"),
        rpm: f("motor_rpm"),
        regen_kw: f("regen_kw"),
        brake_bar: f("brake_bar"),
        charge_kw: f("charge_kw"),
        limiter: match tw.signal("limiter") {
            Some(Signal::Text(_)) => tw.s.limiter.as_str(),
            _ => "",
        },
        dtc_active: tw.dtcs.iter().filter(|d| d.active).count() as u32,
        anomaly,
    }
}

/// Build and run episode `index`. Pure function of `(cfg.base_seed, index)`.
pub fn episode(cfg: &Config, index: u64) -> Episode {
    let seed = mix(cfg.base_seed, index);
    let mut r = Rng::new(seed);
    let mut tw = Twin::new(seed);
    // Randomised calibration and starting state, within the A2L limits.
    for (key, spread) in [(Key::BMS_I_DIS_MAX, 0.3), (Key::MCUF_TQ_MAX, 0.2), (Key::MCUR_TQ_MAX, 0.2), (Key::TMS_PUMP_DUTY, 0.6)] {
        let d = twin_core::spec::PARAMS.iter().find(|p| p.key == key).unwrap();
        let v = d.default * (1.0 + spread * (r.next_f64() * 2.0 - 1.0));
        tw.p.set(key, v.clamp(d.min, d.max));
    }
    tw.s.soc = 0.25 + 0.65 * r.next_f64();
    tw.s.soc_shown = tw.s.soc;
    tw.s.t_cell = 20.0 + 15.0 * r.next_f64();
    let mode = match (r.next_f64() * 10.0) as u32 {
        0..=5 => Mode::Cycle,
        6..=7 => Mode::Launch,
        8 => Mode::Manual,
        _ => Mode::Charge,
    };
    tw.set_mode(mode);
    if mode == Mode::Manual {
        tw.user.thr = 0.1 + 0.5 * r.next_f64();
        tw.user.steer = r.next_f64() - 0.5;
    }
    // Choose the label. Attacks and faults that need motion are only drawn for driving modes.
    let label = if r.next_f64() < cfg.normal_fraction {
        Label::Normal
    } else {
        let driving = mode != Mode::Charge;
        let pool: &[Label] = if driving {
            &[Label::CellHot, Label::InverterOvercurrent, Label::WheelSpeedLoss, Label::RearLinkLoss, Label::SpoofedTorque, Label::ReplayedSoc]
        } else {
            &[Label::CellHot, Label::ReplayedSoc]
        };
        pool[(r.next_f64() * pool.len() as f64) as usize % pool.len()]
    };
    let onset = if label == Label::Normal { None } else { Some(cfg.seconds * (0.2 + 0.4 * r.next_f64())) };
    let (dt, total) = (0.02, (cfg.seconds / 0.02) as u64);
    let onset_tick = onset.map(|t| (t / dt) as u64);
    let mut samples = Vec::with_capacity((total / cfg.every + 1) as usize);
    let mut anomaly_until: Option<u64> = None;
    for tick in 0..total {
        if Some(tick) == onset_tick {
            let cmd = match label {
                Label::CellHot => Some(Command::Fault { key: "cell_hot".into(), on: true }),
                Label::InverterOvercurrent => Some(Command::Fault { key: "inv_oc".into(), on: true }),
                Label::WheelSpeedLoss => Some(Command::Fault { key: "wss".into(), on: true }),
                Label::RearLinkLoss => Some(Command::Fault { key: "link_r".into(), on: true }),
                Label::SpoofedTorque => Some(Command::AttackSpoofTorque),
                Label::ReplayedSoc => Some(Command::AttackReplaySoc),
                Label::Normal => None,
            };
            if let Some(c) = cmd {
                apply(&mut tw, &c).expect("valid command");
            }
            // Attacks act for a short window; faults stay on.
            anomaly_until = Some(if label.is_attack() { tick + (if label == Label::SpoofedTorque { 80 } else { 200 }) } else { u64::MAX });
        }
        // Attacks repeat while "active" so a detector sees a sustained signature, as a real attacker would send.
        if let (true, Some(end)) = (label.is_attack(), anomaly_until) {
            if tick >= onset_tick.unwrap() && tick < end && tick % 50 == 0 {
                let _ = apply(&mut tw, &if label == Label::SpoofedTorque { Command::AttackSpoofTorque } else { Command::AttackReplaySoc });
            }
        }
        tw.step(dt);
        if tick % cfg.every == 0 {
            // Ground truth follows the physics: a fault is anomalous from onset on; an attack for as long as its effect lasts.
            let on = match onset_tick {
                Some(s) if tick >= s => if label.is_attack() { tw.s.spoof > 0.0 || tw.s.replay > 0.0 } else { true },
                _ => false,
            };
            samples.push(sample(&tw, on));
        }
    }
    Episode { index, seed, label, mode, onset_s: onset, samples }
}

/// Generate the whole fleet in parallel. Order and content do not depend on the number of threads.
pub fn generate(cfg: &Config) -> Vec<Episode> {
    (0..cfg.episodes).into_par_iter().map(|i| episode(cfg, i)).collect()
}

pub const CSV_HEADER: &str = "episode,label,mode,t,speed_kmh,pedal_pct,brake_pct,soc_pct,soc_shown_pct,pack_v,pack_a,pack_kw,cell_c,inv_f_c,inv_r_c,coolant_c,torque_f_nm,torque_r_nm,rpm,regen_kw,brake_bar,charge_kw,limiter,dtc_active,anomaly";

pub fn csv_rows(e: &Episode) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    for s in &e.samples {
        writeln!(o, "{},{},{:?},{:.2},{:.3},{:.1},{:.1},{:.3},{:.3},{:.2},{:.2},{:.3},{:.3},{:.3},{:.3},{:.3},{:.2},{:.2},{:.1},{:.3},{:.2},{:.3},{},{},{}",
            e.index, e.label.name(), e.mode, s.t, s.speed_kmh, s.pedal_pct, s.brake_pct, s.soc_pct, s.soc_shown_pct, s.pack_v, s.pack_a, s.pack_kw, s.cell_c,
            s.inv_f_c, s.inv_r_c, s.coolant_c, s.torque_f_nm, s.torque_r_nm, s.rpm, s.regen_kw, s.brake_bar, s.charge_kw, s.limiter.replace(',', ";"), s.dtc_active, s.anomaly as u8).unwrap();
    }
    o
}

/// FNV-1a over the CSV text: a cheap fingerprint to compare datasets.
pub fn fingerprint(eps: &[Episode]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for e in eps {
        for b in csv_rows(e).bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}
