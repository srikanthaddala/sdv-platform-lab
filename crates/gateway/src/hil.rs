//! Hardware-in-the-loop: the twin is the plant, an ECU (real, or virtual in Renode) is the controller.
//! The gateway sends what the BMS would measure and its calibration, receives the limits the ECU commands, and
//! hands them to the twin. If the ECU goes quiet the twin falls back to a safe state (zero current).
use crate::can;
use crate::secoc::{self, Rx, SecocError};
use spec_model::{CanMessage, Spec};
use twin_sim::Command;

pub const WATCHDOG_MS: f64 = 200.0;
pub const MAX_PLAUSIBLE_A: f64 = 2000.0;

#[derive(Debug, Clone, PartialEq)]
pub enum HilError {
    /// Not the BmsLimits message.
    WrongId,
    Secoc(SecocError),
    /// Payload shorter than the message layout.
    Short,
    /// A commanded limit outside anything a pack could carry.
    Implausible,
}

pub struct HilRx {
    msg: CanMessage,
    rx: Rx,
    last_ok_ms: Option<f64>,
    pub failsafe: bool,
    pub accepted: u64,
    pub rejected: u64,
    pub last: Option<(f64, f64)>,
}

impl HilRx {
    pub fn new(spec: &Spec) -> Self {
        let msg = spec.can_messages.iter().find(|m| m.direction == "rx" && m.name == "BmsLimits").expect("BmsLimits in spec").clone();
        let rx = Rx::new(msg.id as u16, secoc::DEMO_KEY);
        Self { msg, rx, last_ok_ms: None, failsafe: false, accepted: 0, rejected: 0, last: None }
    }

    pub fn id(&self) -> u32 {
        self.msg.id
    }

    /// Handle one received frame. `protected` says whether the link has SecOC on (as the lab's link toggle does).
    pub fn on_frame(&mut self, id: u32, data: &[u8], now_ms: f64, protected: bool) -> Result<Command, HilError> {
        let r = self.decode(id, data, protected);
        match r {
            Ok(c) => {
                self.accepted += 1;
                self.last_ok_ms = Some(now_ms);
                self.failsafe = false;
                Ok(c)
            }
            Err(e) => {
                self.rejected += 1;
                Err(e)
            }
        }
    }

    fn decode(&mut self, id: u32, data: &[u8], protected: bool) -> Result<Command, HilError> {
        if id != self.msg.id {
            return Err(HilError::WrongId);
        }
        let len = can::payload_len(&self.msg);
        let payload: Vec<u8> = if protected {
            let end = len + secoc::OVERHEAD;
            if data.len() < end {
                return Err(HilError::Short);
            }
            self.rx.verify(&data[..end]).map_err(HilError::Secoc)?
        } else {
            if data.len() < len {
                return Err(HilError::Short);
            }
            data[..len].to_vec()
        };
        let mut dis = None;
        let mut chg = None;
        for (name, v) in can::decode(&self.msg, &payload) {
            match (name.as_str(), v) {
                ("DischargeLimit", Some(x)) => dis = Some(x),
                ("ChargeLimit", Some(x)) => chg = Some(x),
                _ => {}
            }
        }
        let (dis, chg) = (dis.ok_or(HilError::Short)?, chg.ok_or(HilError::Short)?);
        if !(0.0..=MAX_PLAUSIBLE_A).contains(&dis) || !(0.0..=MAX_PLAUSIBLE_A).contains(&chg) {
            return Err(HilError::Implausible);
        }
        self.last = Some((dis, chg));
        Ok(Command::BmsLimits { dis_a: dis, chg_a: chg })
    }

    /// Call regularly. Returns the fail-safe command the first time the ECU has been silent for too long.
    pub fn watchdog(&mut self, now_ms: f64) -> Option<Command> {
        let last = self.last_ok_ms?;
        if !self.failsafe && now_ms - last > WATCHDOG_MS {
            self.failsafe = true;
            return Some(Command::BmsLimits { dis_a: 0.0, chg_a: 0.0 });
        }
        None
    }

    pub fn active(&self) -> bool {
        self.last_ok_ms.is_some()
    }
}
