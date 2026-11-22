//! Vehicle model. A port of the Phase 1 `step()` kept operation-for-operation so the two can be compared
//! numerically (see tests/differential.rs, which runs the original JavaScript).
use crate::params::Params;
use crate::rng::Rng;
use crate::spec::*;
use serde::{Deserialize, Serialize};

#[inline]
fn clamp(x: f64, a: f64, b: f64) -> f64 {
    // Same shape as JS Math.max(a, Math.min(b, x)).
    a.max(b.min(x))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Cycle,
    Launch,
    Manual,
    Charge,
}

/// The active power or torque limiter, as the VCU/BMS would report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Limiter {
    #[serde(rename = "—")]
    Idle,
    #[serde(rename = "none")]
    NoLimit,
    #[serde(rename = "BMS_SOC_MIN")]
    BmsSocMin,
    #[serde(rename = "BMS_T_DERATE")]
    BmsTDerate,
    #[serde(rename = "BMS_I_DIS_MAX")]
    BmsIDisMax,
    #[serde(rename = "VCU_V_MAX")]
    VcuVMax,
    #[serde(rename = "Tyre traction")]
    TyreTraction,
    #[serde(rename = "MCU_T_LIMIT (inverter temp)")]
    McuTLimit,
    #[serde(rename = "MCU torque split")]
    McuTorqueSplit,
    #[serde(rename = "Rear axle in limp mode")]
    RearLimp,
    #[serde(rename = "Regen off (ESC fault)")]
    RegenOffEsc,
    #[serde(rename = "ESC_BLEND_V_MIN")]
    EscBlendVMin,
    #[serde(rename = "Regen braking")]
    RegenBraking,
    #[serde(rename = "OBC_P_MAX")]
    ObcPMax,
    #[serde(rename = "BMS_I_CHG_MAX")]
    BmsIChgMax,
    #[serde(rename = "EVSE_OFFER")]
    EvseOffer,
}

impl Limiter {
    pub fn as_str(self) -> &'static str {
        match self {
            Limiter::Idle => "—",
            Limiter::NoLimit => "none",
            Limiter::BmsSocMin => "BMS_SOC_MIN",
            Limiter::BmsTDerate => "BMS_T_DERATE",
            Limiter::BmsIDisMax => "BMS_I_DIS_MAX",
            Limiter::VcuVMax => "VCU_V_MAX",
            Limiter::TyreTraction => "Tyre traction",
            Limiter::McuTLimit => "MCU_T_LIMIT (inverter temp)",
            Limiter::McuTorqueSplit => "MCU torque split",
            Limiter::RearLimp => "Rear axle in limp mode",
            Limiter::RegenOffEsc => "Regen off (ESC fault)",
            Limiter::EscBlendVMin => "ESC_BLEND_V_MIN",
            Limiter::RegenBraking => "Regen braking",
            Limiter::ObcPMax => "OBC_P_MAX",
            Limiter::BmsIChgMax => "BMS_I_CHG_MAX",
            Limiter::EvseOffer => "EVSE_OFFER",
        }
    }
}

/// Injected physical faults. Every one changes the physics and sets a DTC (the fidelity contract).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Faults {
    pub cell_hot: bool,
    pub inv_oc: bool,
    pub wss: bool,
    pub link_r: bool,
}

impl Faults {
    pub fn set_by_key(&mut self, key: &str, on: bool) -> bool {
        match key {
            "cell_hot" => self.cell_hot = on,
            "inv_oc" => self.inv_oc = on,
            "wss" => self.wss = on,
            "link_r" => self.link_r = on,
            _ => return false,
        }
        true
    }
}

/// Driver inputs used in manual mode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UserInput {
    pub thr: f64,
    pub brk: f64,
    pub steer: f64,
}
impl Default for UserInput {
    fn default() -> Self {
        Self { thr: 0.3, brk: 0.0, steer: 0.0 }
    }
}

/// Current limits an external BMS ECU commands, in amperes at the pack terminals.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BmsExternal {
    pub i_dis_max_a: f64,
    pub i_chg_max_a: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub t: f64,
    pub v: f64,
    pub soc: f64,
    pub soc_shown: f64,
    pub t_cell: f64,
    pub t_inv_f: f64,
    pub t_inv_r: f64,
    pub t_cool: f64,
    pub i: f64,
    pub v_pack: f64,
    pub p: f64,
    pub t_f: f64,
    pub t_r: f64,
    pub thr: f64,
    pub brk: f64,
    pub steer: f64,
    pub regen: f64,
    pub bar: f64,
    pub odo: f64,
    pub wrot: f64,
    pub rpm: f64,
    pub limiter: Limiter,
    pub charging: bool,
    pub p_chg: f64,
    /// Power the charger (EVSE) currently offers, kW. `None` means unlimited, as in Phase 1.
    pub offer_kw: Option<f64>,
    /// Power an external charger actually delivers, kW, when one is measured. The BMS never takes more than it accepts.
    pub delivered_kw: Option<f64>,
    /// Charge power the BMS would accept right now (limits applied), kW. Equals `p_chg` unless delivery is measured.
    pub p_chg_max: f64,
    /// Limits set by an external BMS ECU (hardware-in-the-loop). When present they replace the built-in BMS logic,
    /// derating included: the firmware is responsible for it.
    pub bms_ext: Option<BmsExternal>,
    /// Seconds of spoofed torque request still being accepted (attack effect).
    pub spoof: f64,
    /// Rear torque a spoofed request asks for, Nm (Phase 1 always used 300).
    pub spoof_nm: f64,
    /// Seconds of replayed BMS status still being accepted (attack effect).
    pub replay: f64,
    /// Seconds of SOME/IP-SD flood still saturating the HPC (attack effect).
    pub flood: f64,
    pub hpc_load: f64,
    pub lp: i32,
    pub hold: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            t: 0.0, v: 0.0, soc: 0.82, soc_shown: 0.82, t_cell: 27.0, t_inv_f: 35.0, t_inv_r: 35.0, t_cool: 25.0,
            i: 0.0, v_pack: 0.0, p: 0.0, t_f: 0.0, t_r: 0.0, thr: 0.0, brk: 0.0, steer: 0.0, regen: 0.0, bar: 0.0,
            odo: 0.0, wrot: 0.0, rpm: 0.0, limiter: Limiter::Idle, charging: false, p_chg: 0.0, offer_kw: None, delivered_kw: None, p_chg_max: 0.0, bms_ext: None, spoof: 0.0, spoof_nm: 300.0,
            replay: 0.0, flood: 0.0, hpc_load: 0.18, lp: 0, hold: 0.0,
        }
    }
}

/// Energy ledger in joules, accumulated every step. Used by the conservation checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    /// Traction work at the wheels, integral of F_traction * v.
    pub e_trac: f64,
    /// Mechanical power absorbed by regenerative braking.
    pub e_regen_mech: f64,
    /// Regen power as reported on the bus (S.regen, kW), integrated.
    pub e_regen_bus: f64,
    /// Friction brake work.
    pub e_fric: f64,
    /// Aerodynamic drag plus rolling resistance work.
    pub e_resist: f64,
    /// Battery terminal energy, integral of Pe (positive = discharge).
    pub e_batt: f64,
    /// Electrical energy into the motors' shafts.
    pub e_mech_elec: f64,
    pub e_inv_loss: f64,
    pub e_aux: f64,
    /// Electrical energy recovered by regen (after the 0.9 recovery factor).
    pub e_regen_elec: f64,
    /// Energy delivered into the pack by the charger.
    pub e_chg: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub t: f64,
    pub sev: Severity,
    pub msg: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dtc {
    pub code: String,
    pub ecu: String,
    pub desc: String,
    pub active: bool,
    /// 0x09 testFailed+confirmed while active, 0x08 confirmed only once healed.
    pub status: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Twin {
    pub s: State,
    pub p: Params,
    pub f: Faults,
    pub mode: Mode,
    pub user: UserInput,
    pub mass: f64,
    pub dtcs: Vec<Dtc>,
    pub events: Vec<Event>,
    pub ledger: Ledger,
    rng: Rng,
}

const EVENT_CAP: usize = 40;

impl Twin {
    pub fn new(seed: u64) -> Self {
        Self {
            s: State::default(),
            p: Params::default(),
            f: Faults::default(),
            mode: Mode::Cycle,
            user: UserInput::default(),
            mass: MASS_KG,
            dtcs: Vec::new(),
            events: Vec::new(),
            ledger: Ledger::default(),
            rng: Rng::new(seed),
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.s.lp = 0;
    }

    pub fn event(&mut self, sev: Severity, msg: impl Into<String>) {
        self.events.push(Event { t: self.s.t, sev, msg: msg.into() });
        if self.events.len() > EVENT_CAP {
            self.events.remove(0);
        }
    }

    /// Attack effects with a physical consequence. Whether a link-level control stops them is decided by the
    /// caller (gateway/sim), as it is in the Phase 1 lab.
    pub fn inject_spoofed_torque(&mut self) {
        self.s.spoof = 1.5;
        self.s.spoof_nm = 300.0;
    }
    /// A spoofed rear torque request of `nm`, held for 1.5 s as in the Phase 1 lab.
    pub fn inject_torque_request(&mut self, nm: f64) {
        self.s.spoof = 1.5;
        self.s.spoof_nm = nm.clamp(0.0, 1000.0);
    }
    pub fn inject_replayed_soc(&mut self) {
        self.s.replay = 4.0;
    }
    pub fn inject_discovery_flood(&mut self) {
        self.s.flood = 5.0;
    }

    fn drive_cycle_speed(t: f64) -> f64 {
        for i in 1..DRIVE_CYCLE.len() {
            if t <= DRIVE_CYCLE[i].0 {
                let (a, va) = DRIVE_CYCLE[i - 1];
                let (b, vb) = DRIVE_CYCLE[i];
                return va + (vb - va) * (t - a) / (b - a);
            }
        }
        0.0
    }

    fn mon(&mut self, code: &'static str, cond: bool) {
        let def = DTC_DEFS.iter().find(|d| d.code == code).expect("DTC in spec");
        let idx = self.dtcs.iter().position(|d| d.code == code);
        if cond {
            let i = match idx {
                Some(i) => i,
                None => {
                    self.dtcs.push(Dtc { code: def.code.into(), ecu: def.ecu.into(), desc: def.desc.into(), active: false, status: 0 });
                    let sn = component(def.ecu).map(|c| c.sn).unwrap_or(def.ecu);
                    self.event(Severity::Info, format!("DTC {} set by {}: {}", def.code, sn, def.desc));
                    self.dtcs.len() - 1
                }
            };
            self.dtcs[i].active = true;
            self.dtcs[i].status = 0x09;
        } else if let Some(i) = idx {
            self.dtcs[i].active = false;
            self.dtcs[i].status = 0x08;
        }
    }

    pub fn clear_inactive_dtcs(&mut self, ecu: &str) {
        self.dtcs.retain(|d| d.ecu != ecu || d.active);
    }

    /// Advance the vehicle by `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        use crate::spec::Key::*;
        let g = GRAVITY;
        let m = self.mass;
        let rw = WHEEL_RADIUS_M;
        let gr = GEAR_RATIO;
        let eta = INVERTER_EFF;
        let p = &self.p;
        let f = self.f;
        let s = &mut self.s;

        s.t += dt;
        let (mut thr, mut brk, mut steer) = (0.0, 0.0, 0.0);
        match self.mode {
            Mode::Cycle => {
                let vt = Self::drive_cycle_speed(s.t % 172.0) / 3.6;
                let e = vt - s.v;
                thr = clamp(e * 0.45 + if vt > 0.0 { 0.08 } else { 0.0 }, 0.0, 1.0);
                brk = clamp(-e * 0.35, 0.0, 1.0);
                if vt == 0.0 && s.v < 0.5 {
                    brk = 0.25;
                }
                steer = (s.t * 0.13).sin() * 0.12 * if s.v > 2.0 { 1.0 } else { 0.0 };
            }
            Mode::Manual => {
                thr = self.user.thr;
                brk = self.user.brk;
                steer = self.user.steer;
            }
            Mode::Launch => {
                if s.lp == 0 {
                    thr = 1.0;
                    let vmax = p.get(VCU_V_MAX);
                    if s.v * 3.6 >= (vmax - 3.0).min(150.0) || s.v * 3.6 >= vmax - 3.0 {
                        s.lp = 1;
                    }
                } else if s.lp == 1 {
                    brk = 0.7;
                    if s.v < 0.2 {
                        s.lp = 2;
                        s.hold = 4.0;
                    }
                } else {
                    brk = 0.3;
                    s.hold -= dt;
                    if s.hold < 0.0 {
                        s.lp = 0;
                    }
                }
            }
            Mode::Charge => brk = 0.3,
        }
        s.thr = thr;
        s.brk = brk;
        s.steer = steer;
        let charging = self.mode == Mode::Charge;
        s.charging = charging;

        let ocv = PACK_SERIES_CELLS * (CELL_OCV_BASE_V + CELL_OCV_SPAN_V * s.soc);
        let r = PACK_RESISTANCE_OHM;
        let f_t_builtin = clamp(1.0 - (s.t_cell - p.get(BMS_T_DERATE)) / 10.0, 0.0, 1.0);
        let f_t = if s.bms_ext.is_some() { 1.0 } else { f_t_builtin };
        let soc_ok = s.soc * 100.0 > p.get(BMS_SOC_MIN);
        let p_bat = match s.bms_ext {
            Some(e) => ocv * e.i_dis_max_a.max(0.0) / 1000.0,
            None => ocv * p.get(BMS_I_DIS_MAX) / 1000.0 * f_t * if soc_ok { 1.0 } else { 0.0 },
        };
        let f_f = clamp(1.0 - (s.t_inv_f - p.get(MCUF_T_LIMIT)) / 10.0, 0.0, 1.0);
        let f_r = clamp(1.0 - (s.t_inv_r - p.get(MCUR_T_LIMIT)) / 10.0, 0.0, 1.0)
            * if f.inv_oc || f.link_r { 0.0 } else { 1.0 };
        let t_fm = p.get(MCUF_TQ_MAX) * f_f;
        let t_rm = p.get(MCUR_TQ_MAX) * f_r;
        let req = clamp(thr * p.get(VCU_PEDAL_GAIN), 0.0, 1.0) * (p.get(MCUF_TQ_MAX) + p.get(MCUR_TQ_MAX));
        let sp = p.get(VCU_TQ_SPLIT_F) / 100.0;
        let mut t_f = (req * sp).min(t_fm);
        let mut t_r = (req * (1.0 - sp)).min(t_rm);
        let mut left = req - t_f - t_r;
        if left > 0.0 {
            let a = left.min(t_fm - t_f);
            t_f += a;
            left -= a;
            t_r += left.min(t_rm - t_r);
        }
        let mut lim: Option<Limiter> = if req > 0.0 && t_f + t_r < req - 1.0 {
            Some(if f.inv_oc || f.link_r {
                Limiter::RearLimp
            } else if f_f < 1.0 || f_r < 1.0 {
                Limiter::McuTLimit
            } else {
                Limiter::McuTorqueSplit
            })
        } else {
            None
        };
        let w = s.v / rw * gr;
        let mut pm = (t_f + t_r) * w / 1000.0;
        if pm / eta > p_bat {
            let k = if pm > 0.0 { p_bat * eta / pm } else { 0.0 };
            t_f *= k;
            t_r *= k;
            lim = Some(if !soc_ok {
                Limiter::BmsSocMin
            } else if f_t < 1.0 {
                Limiter::BmsTDerate
            } else {
                Limiter::BmsIDisMax
            });
        }
        if s.v * 3.6 >= p.get(VCU_V_MAX) - 2.0 {
            let k = clamp((p.get(VCU_V_MAX) - s.v * 3.6) / 2.0, 0.0, 1.0);
            t_f *= k;
            t_r *= k;
            if thr > 0.0 {
                lim = Some(Limiter::VcuVMax);
            }
        }
        if s.spoof > 0.0 {
            s.spoof -= dt;
            t_r = t_r.max(s.spoof_nm);
        }
        let mut f_tr = (t_f + t_r) * gr / rw;
        if f_tr > TRACTION_MU * m * g {
            let k = TRACTION_MU * m * g / f_tr;
            f_tr *= k;
            t_f *= k;
            t_r *= k;
            if thr > 0.5 && lim.is_none() {
                lim = Some(Limiter::TyreTraction);
            }
        }
        pm = (t_f + t_r) * w / 1000.0;
        let chg_cap = match s.bms_ext {
            Some(e) => e.i_chg_max_a.max(0.0) * ocv / 1000.0,
            None => p.get(BMS_I_CHG_MAX) * ocv / 1000.0,
        };
        s.limiter = if charging {
            if p.get(OBC_P_MAX) < chg_cap { Limiter::ObcPMax } else { Limiter::BmsIChgMax }
        } else if thr > 0.02 {
            lim.unwrap_or(Limiter::NoLimit)
        } else if brk > 0.02 {
            if f.wss {
                Limiter::RegenOffEsc
            } else if s.v * 3.6 <= p.get(ESC_BLEND_V_MIN) {
                Limiter::EscBlendVMin
            } else {
                Limiter::RegenBraking
            }
        } else {
            Limiter::Idle
        };
        let f_b = brk * 0.9 * m * g;
        let mut f_regen = 0.0;
        if s.v * 3.6 > p.get(ESC_BLEND_V_MIN) && !f.wss && f_b > 0.0 {
            let pr = p.get(ESC_REGEN_MAX).min(chg_cap);
            f_regen = f_b.min(pr * 1000.0 / s.v.max(1.0));
        }
        let f_fric = f_b - f_regen;
        let f_d = DRAG_CDA * s.v * s.v + if s.v > 0.05 { ROLLING_COEFF * m * g } else { 0.0 };
        let v_old = s.v;
        s.v = 0.0_f64.max(s.v + (f_tr - f_regen - f_fric - f_d) / m * dt);
        if charging {
            s.v = 0.0;
        }
        s.odo += s.v * dt;
        s.regen = f_regen * s.v / 1000.0;
        s.bar = f_fric / (m * g) * 110.0;
        s.wrot += s.v / rw * dt;
        let duty = p.get(TMS_PUMP_DUTY) / 100.0;
        let aux = 0.4 + duty * 0.6;
        let mut pe = pm / eta - s.regen * 0.9 + aux;
        let mut p_chg_in = 0.0;
        if charging {
            let mut pc = p.get(OBC_P_MAX).min(chg_cap);
            if s.soc > 0.8 {
                pc *= clamp((1.0 - s.soc) / 0.2, 0.05, 1.0);
            }
            // Deviations from Phase 1 (both inactive at defaults, so the differential tests still hold bit for bit):
            // a hot pack accepts less charge, and an external charger may offer less than the vehicle could take.
            pc *= f_t;
            let mut offer_binds = false;
            if let Some(o) = s.offer_kw {
                let o = o.max(0.0);
                if o < pc {
                    pc = o;
                    offer_binds = true;
                }
            }
            s.limiter = if f_t < 1.0 {
                Limiter::BmsTDerate
            } else if offer_binds {
                Limiter::EvseOffer
            } else if p.get(OBC_P_MAX) < chg_cap {
                Limiter::ObcPMax
            } else {
                Limiter::BmsIChgMax
            };
            s.p_chg_max = pc;
            if let Some(d) = s.delivered_kw {
                pc = d.max(0.0).min(pc);
            }
            s.p_chg = pc;
            pe = aux - pc * 0.93;
            p_chg_in = pc * 0.93;
        } else {
            s.p_chg = 0.0;
            s.p_chg_max = 0.0;
        }
        s.p = pe;
        s.i = pe * 1000.0 / ocv;
        s.v_pack = ocv - s.i * r;
        s.soc = clamp(s.soc - s.i * dt / 3600.0 / PACK_CAPACITY_AH, 0.0, 1.0);
        let q_c = s.i * s.i * r + if f.cell_hot { 30000.0 } else { 0.0 };
        let q_f = (t_f / 400.0).powi(2) * 9000.0;
        let q_r = (t_r / 500.0).powi(2) * 11000.0;
        s.t_cell += (q_c - (s.t_cell - s.t_cool) * (200.0 + 1800.0 * duty)) / 250000.0 * dt;
        s.t_inv_f += (q_f - (s.t_inv_f - s.t_cool) * (30.0 + 120.0 * duty)) / 6000.0 * dt;
        s.t_inv_r += (q_r - (s.t_inv_r - s.t_cool) * (30.0 + 120.0 * duty)) / 6000.0 * dt;
        s.t_cool += ((p.get(TMS_COOLANT_SET) - s.t_cool) * (0.004 + 0.04 * duty) + (q_c + q_f + q_r) / 900000.0) * dt;
        s.t_f = t_f;
        s.t_r = t_r;
        s.rpm = w * 60.0 / (2.0 * std::f64::consts::PI);
        if s.replay > 0.0 {
            s.replay -= dt;
            s.soc_shown = 0.99;
        } else if !f.link_r {
            s.soc_shown = s.soc;
        }
        s.flood = (s.flood - dt).max(0.0);
        s.hpc_load = if s.flood > 0.0 { 1.0 } else { 0.16 + 0.1 * thr + self.rng.next_f64() * 0.03 };

        // Energy ledger.
        let l = &mut self.ledger;
        l.e_trac += f_tr * v_old * dt;
        l.e_regen_mech += f_regen * v_old * dt;
        l.e_regen_bus += s.regen * 1000.0 * dt;
        l.e_fric += f_fric * v_old * dt;
        l.e_resist += f_d * v_old * dt;
        l.e_batt += pe * 1000.0 * dt;
        l.e_mech_elec += pm * 1000.0 * dt;
        l.e_inv_loss += (pm / eta - pm) * 1000.0 * dt;
        l.e_aux += aux * 1000.0 * dt;
        l.e_regen_elec += s.regen * 0.9 * 1000.0 * dt;
        l.e_chg += p_chg_in * 1000.0 * dt;

        let (t_cell, t_inv_f, t_inv_r) = (s.t_cell, s.t_inv_f, s.t_inv_r);
        self.mon("P0A7E", t_cell > self.p.get(BMS_T_DERATE) + 8.0);
        self.mon("P0A3C", f.inv_oc);
        self.mon("P0A2F", t_inv_f > self.p.get(MCUF_T_LIMIT));
        self.mon("P0A30", t_inv_r > self.p.get(MCUR_T_LIMIT));
        self.mon("C0031", f.wss);
        self.mon("U0298", f.link_r);
    }

    /// Kinetic energy in joules.
    pub fn kinetic_energy(&self) -> f64 {
        0.5 * self.mass * self.s.v * self.s.v
    }
}
