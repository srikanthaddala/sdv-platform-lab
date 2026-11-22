//! A harness for scoring detectors against the labelled fleet, and three small example detectors. The examples are
//! deliberately simple physics and consistency rules, there to show the loop (generate, detect, score), not to be
//! state of the art. Swap in your own `Detector`, including one that wraps an ML model.
use crate::{Episode, Label, Sample};
use std::collections::BTreeMap;

/// Sees one episode's samples in order and says, per sample, whether it flags an anomaly. Detectors may keep state.
pub trait Detector {
    fn name(&self) -> &'static str;
    fn reset(&mut self);
    fn observe(&mut self, s: &Sample) -> bool;
}

/// Displayed SOC must track the coulomb-counted SOC. A replayed BMS frame breaks that at once.
#[derive(Default)]
pub struct SocConsistency;
impl Detector for SocConsistency {
    fn name(&self) -> &'static str { "soc_consistency" }
    fn reset(&mut self) {}
    fn observe(&mut self, s: &Sample) -> bool {
        (s.soc_shown_pct - s.soc_pct).abs() > 3.0
    }
}

/// Rear torque with no pedal and no braking is not something the driver asked for.
#[derive(Default)]
pub struct TorqueWithoutPedal;
impl Detector for TorqueWithoutPedal {
    fn name(&self) -> &'static str { "torque_without_pedal" }
    fn reset(&mut self) {}
    fn observe(&mut self, s: &Sample) -> bool {
        s.pedal_pct < 5.0 && s.torque_r_nm > 150.0
    }
}

/// Heat balance: the pack should not warm faster than I^2 R explains. Learns nothing, uses the cell temperature
/// rise per second against the current's resistive heating bound.
#[derive(Default)]
pub struct ThermalResidual {
    prev: Option<(f64, f64, f64)>,
    streak: u32,
}
impl Detector for ThermalResidual {
    fn name(&self) -> &'static str { "thermal_residual" }
    fn reset(&mut self) { *self = Self::default(); }
    fn observe(&mut self, s: &Sample) -> bool {
        let out = if let Some((t0, c0, a0)) = self.prev {
            let dt = (s.t - t0).max(1e-6);
            let rate = (s.cell_c - c0) / dt; // K/s
            // At most I^2 R / thermal mass, with generous margin: 0.09 ohm, 250 kJ/K, plus cooling losses ignored.
            let a = s.pack_a.abs().max(a0.abs());
            // resistive heating, plus heat flowing in from warmer coolant (conductance bounded by the pump at full duty)
            let bound = a * a * 0.09 / 250_000.0 + (s.coolant_c - s.cell_c).max(0.0) * 2000.0 / 250_000.0 + 0.02;
            if rate > bound { self.streak += 1 } else { self.streak = 0 }
            self.streak >= 3
        } else {
            false
        };
        self.prev = Some((s.t, s.cell_c, s.pack_a));
        out
    }
}

/// A fault the car reports itself: any active DTC.
#[derive(Default)]
pub struct DtcWatcher;
impl Detector for DtcWatcher {
    fn name(&self) -> &'static str { "dtc_watcher" }
    fn reset(&mut self) {}
    fn observe(&mut self, s: &Sample) -> bool {
        s.dtc_active > 0
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Score {
    pub tp: u64,
    pub fp: u64,
    pub tn: u64,
    pub fn_: u64,
}
impl Score {
    pub fn precision(&self) -> f64 { if self.tp + self.fp == 0 { f64::NAN } else { self.tp as f64 / (self.tp + self.fp) as f64 } }
    pub fn recall(&self) -> f64 { if self.tp + self.fn_ == 0 { f64::NAN } else { self.tp as f64 / (self.tp + self.fn_) as f64 } }
    pub fn false_positive_rate(&self) -> f64 { if self.fp + self.tn == 0 { f64::NAN } else { self.fp as f64 / (self.fp + self.tn) as f64 } }
}

#[derive(Debug, Default)]
pub struct Report {
    /// Sample-level score over everything.
    pub overall: Score,
    /// Episode-level detection: did the detector fire at any point after onset, per label?
    pub detected_episodes: BTreeMap<Label, (u64, u64)>,
    /// Episodes of each label in which the detector fired when it should not (before onset or on normal episodes).
    pub false_alarm_episodes: BTreeMap<Label, (u64, u64)>,
}

pub fn evaluate(det: &mut dyn Detector, eps: &[Episode]) -> Report {
    let mut r = Report::default();
    for e in eps {
        det.reset();
        let (mut hit_after, mut alarm_before) = (false, false);
        for s in &e.samples {
            let flagged = det.observe(s);
            match (flagged, s.anomaly) {
                (true, true) => r.overall.tp += 1,
                (true, false) => r.overall.fp += 1,
                (false, false) => r.overall.tn += 1,
                (false, true) => r.overall.fn_ += 1,
            }
            if flagged && s.anomaly { hit_after = true }
            if flagged && !s.anomaly { alarm_before = true }
        }
        if e.label != Label::Normal {
            let d = r.detected_episodes.entry(e.label).or_default();
            d.1 += 1;
            d.0 += hit_after as u64;
        }
        let f = r.false_alarm_episodes.entry(e.label).or_default();
        f.1 += 1;
        f.0 += alarm_before as u64;
    }
    r
}
