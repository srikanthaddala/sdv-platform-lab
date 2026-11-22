//! BMS limit computation. Pure functions on plain numbers so the identical code runs in the virtual ECU and in
//! host-side tests. Mirrors the built-in BMS behaviour of the twin (temperature derating, SOC cutoff).
#![no_std]

/// Calibration, downloaded from the vehicle (XCP) as the real ECU's calibration would be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cal {
    pub i_dis_max_a: f32,
    pub i_chg_max_a: f32,
    pub t_derate_c: f32,
    pub soc_min_pct: f32,
}

impl Cal {
    pub const DEFAULT: Cal = Cal { i_dis_max_a: 600.0, i_chg_max_a: 250.0, t_derate_c: 45.0, soc_min_pct: 5.0 };
}

/// What the BMS measures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inputs {
    pub cell_max_c: f32,
    pub soc_pct: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub dis_a: f32,
    pub chg_a: f32,
    /// Thermal derating factor, 0 (shut down) to 1.
    pub derate: f32,
}

fn clamp01(x: f32) -> f32 {
    if x < 0.0 { 0.0 } else if x > 1.0 { 1.0 } else { x }
}

pub fn limits(cal: &Cal, i: &Inputs) -> Limits {
    // Power derates linearly over 10 K above the derate temperature.
    let derate = clamp01(1.0 - (i.cell_max_c - cal.t_derate_c) / 10.0);
    let dis = if i.soc_pct > cal.soc_min_pct { cal.i_dis_max_a * derate } else { 0.0 };
    Limits { dis_a: dis, chg_a: cal.i_chg_max_a * derate, derate }
}

/// Wire scaling shared with spec/platform.yaml (BmsLimits and BmsCal).
pub mod wire {
    pub const CURRENT_LSB_A: f32 = 0.1;
    pub const TEMP_LSB_C: f32 = 0.1;
    pub const TEMP_OFFSET_C: f32 = -40.0;
    pub const PCT_LSB: f32 = 0.01;
    pub const DERATE_LSB: f32 = 0.004;

    pub fn to_raw_u16(v: f32, lsb: f32, offset: f32) -> u16 {
        let r = (v - offset) / lsb + 0.5;
        if r <= 0.0 { 0 } else if r >= 65535.0 { 65535 } else { r as u16 }
    }
    pub fn from_raw_u16(raw: u16, lsb: f32, offset: f32) -> f32 {
        raw as f32 * lsb + offset
    }
    pub fn to_raw_i16(v: f32, lsb: f32) -> i16 {
        let r = v / lsb;
        let r = if r >= 0.0 { r + 0.5 } else { r - 0.5 };
        if r <= -32768.0 { i16::MIN } else if r >= 32767.0 { i16::MAX } else { r as i16 }
    }
}
