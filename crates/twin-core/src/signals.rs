//! Signal accessors: the `source` names used in spec/platform.yaml map to twin state here.
use crate::model::Twin;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Signal {
    Float(f64),
    Bool(bool),
    Text(String),
}

impl Twin {
    pub fn signal(&self, source: &str) -> Option<Signal> {
        let s = &self.s;
        Some(match source {
            "speed_kmh" => Signal::Float(s.v * 3.6),
            "odo_km" => Signal::Float(s.odo / 1000.0),
            "odo_m" => Signal::Float(s.odo),
            "throttle_pct" => Signal::Float(s.thr * 100.0),
            "limiter" => Signal::Text(s.limiter.as_str().to_string()),
            "soc_shown_pct" => Signal::Float(s.soc_shown * 100.0),
            "pack_v" => Signal::Float(s.v_pack),
            "pack_a" => Signal::Float(s.i),
            "pack_kw" => Signal::Float(s.p),
            "cell_max_c" => Signal::Float(s.t_cell),
            "torque_front_nm" => Signal::Float(s.t_f),
            "torque_rear_nm" => Signal::Float(s.t_r),
            "motor_rpm" => Signal::Float(s.rpm),
            "inverter_front_c" => Signal::Float(s.t_inv_f),
            "inverter_rear_c" => Signal::Float(s.t_inv_r),
            "brake_pct" => Signal::Float(s.brk * 100.0),
            "brake_bar" => Signal::Float(s.bar),
            "regen_kw" => Signal::Float(s.regen),
            "steer_deg" => Signal::Float(s.steer * 450.0),
            "is_charging" => Signal::Bool(s.charging),
            "charge_kw" => Signal::Float(s.p_chg),
            "coolant_c" => Signal::Float(s.t_cool),
            "hpc_load_pct" => Signal::Float(s.hpc_load * 100.0),
            _ => return None,
        })
    }

    /// All spec signals with their current values.
    pub fn signals(&self) -> Vec<(&'static crate::spec::SignalDef, Signal)> {
        crate::spec::SIGNALS.iter().filter_map(|d| self.signal(d.source).map(|v| (d, v))).collect()
    }

    /// FNV-1a over the bit patterns of the core state. Used by determinism and replay checks.
    pub fn state_hash(&self) -> u64 {
        let s = &self.s;
        let vals = [
            s.t, s.v, s.soc, s.soc_shown, s.t_cell, s.t_inv_f, s.t_inv_r, s.t_cool, s.i, s.v_pack, s.p, s.t_f, s.t_r,
            s.thr, s.brk, s.steer, s.regen, s.bar, s.odo, s.wrot, s.rpm, s.p_chg, s.spoof, s.replay, s.flood, s.hpc_load,
        ];
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for v in vals {
            for b in v.to_bits().to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
        h
    }
}

impl Twin {
    /// Numeric value of a spec `source`: a signal accessor, `param:NAME` or `const:X`. Booleans read as 0/1.
    pub fn numeric(&self, source: &str) -> Option<f64> {
        if let Some(name) = source.strip_prefix("param:") {
            return self.p.get_by_name(name);
        }
        if let Some(x) = source.strip_prefix("const:") {
            return x.parse().ok();
        }
        if source == "soc_pct" {
            return Some(self.s.soc * 100.0);
        }
        if source == "charge_a" {
            return Some(self.s.p_chg * 1000.0 / 690.0);
        }
        match self.signal(source)? {
            Signal::Float(x) => Some(x),
            Signal::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
            Signal::Text(_) => None,
        }
    }
}
