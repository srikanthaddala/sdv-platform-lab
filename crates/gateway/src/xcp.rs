//! ASAM XCP 1.5 slave, "XCP on UDP" framing. Calibration parameters are float32 characteristics at the addresses in
//! the A2L; live signals are read-only float32 measurements. Intel byte order.
use spec_model::Spec;
use twin_core::spec::{param_by_addr, PARAMS, PARAM_COUNT, XCP_BASE, XCP_MEAS_BASE, XCP_STRIDE};
use twin_sim::{Command, CommandError, Sim};

pub const MAX_CTO: u8 = 0x40;
pub const MAX_DTO: u16 = 0x0100;
const ID_BASE: u32 = 0xFFFF_0000;
const ID_TEXT: &str = "SDV_PLATFORM";

pub mod err {
    pub const CMD_UNKNOWN: u8 = 0x20;
    pub const OUT_OF_RANGE: u8 = 0x22;
    pub const WRITE_PROTECTED: u8 = 0x23;
    pub const ACCESS_DENIED: u8 = 0x24;
    pub const CMD_SYNTAX: u8 = 0x21;
    pub const SEQUENCE: u8 = 0x29;
}

/// XCP on UDP: LEN (u16 LE), CTR (u16 LE), then the packet.
pub fn parse_udp(buf: &[u8]) -> Option<(u16, &[u8])> {
    if buf.len() < 4 {
        return None;
    }
    let len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
    let ctr = u16::from_le_bytes([buf[2], buf[3]]);
    (buf.len() >= 4 + len && len > 0).then(|| (ctr, &buf[4..4 + len]))
}

pub fn frame_udp(ctr: u16, pkt: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + pkt.len());
    v.extend_from_slice(&(pkt.len() as u16).to_le_bytes());
    v.extend_from_slice(&ctr.to_le_bytes());
    v.extend_from_slice(pkt);
    v
}

fn error(code: u8) -> Option<Vec<u8>> {
    Some(vec![0xFE, code])
}
fn ok(mut data: Vec<u8>) -> Option<Vec<u8>> {
    data.insert(0, 0xFF);
    Some(data)
}

#[derive(Debug, Default)]
pub struct Slave {
    connected: bool,
    mta: u32,
}

impl Slave {
    pub fn connected(&self) -> bool {
        self.connected
    }

    fn read(&self, sim: &Sim, spec: &Spec, addr: u32, n: usize) -> Result<Vec<u8>, u8> {
        let mut out = Vec::with_capacity(n);
        for k in 0..n as u32 {
            let a = addr + k;
            let byte = if (ID_BASE..ID_BASE + ID_TEXT.len() as u32).contains(&a) {
                ID_TEXT.as_bytes()[(a - ID_BASE) as usize]
            } else if let Some(i) = a.checked_sub(XCP_BASE).filter(|o| *o < (PARAM_COUNT as u32) * XCP_STRIDE) {
                let v = sim.twin.p.get(PARAMS[(i / XCP_STRIDE) as usize].key) as f32;
                v.to_le_bytes()[(i % XCP_STRIDE) as usize]
            } else if let Some(i) = a.checked_sub(XCP_MEAS_BASE).filter(|o| *o < spec.signals.len() as u32 * 4) {
                let sig = &spec.signals[(i / 4) as usize];
                let v = sim.twin.numeric(&sig.source).ok_or(err::ACCESS_DENIED)? as f32;
                v.to_le_bytes()[(i % 4) as usize]
            } else {
                return Err(err::ACCESS_DENIED);
            };
            out.push(byte);
        }
        Ok(out)
    }

    fn write(&self, sim: &mut Sim, addr: u32, data: &[u8]) -> Result<(), u8> {
        if addr % 4 != 0 || data.len() % 4 != 0 {
            return Err(err::ACCESS_DENIED);
        }
        // Validate everything first so a rejected block changes nothing.
        let mut writes = Vec::new();
        for (k, w) in data.chunks(4).enumerate() {
            let a = addr + 4 * k as u32;
            let Some(p) = param_by_addr(a) else {
                return Err(if a >= XCP_MEAS_BASE && a < XCP_MEAS_BASE + 0x1_0000 { err::WRITE_PROTECTED } else { err::ACCESS_DENIED });
            };
            let v = f32::from_le_bytes([w[0], w[1], w[2], w[3]]) as f64;
            if !v.is_finite() || v < p.min || v > p.max {
                return Err(err::OUT_OF_RANGE);
            }
            writes.push((p.name, v));
        }
        for (name, value) in writes {
            sim.command(Command::Param { name: name.to_string(), value }).map_err(|e| match e {
                CommandError::Param(_) | CommandError::UnknownFault(_) => err::OUT_OF_RANGE,
            })?;
        }
        Ok(())
    }

    /// Handle one command packet. `None` means the slave stays silent.
    pub fn handle(&mut self, sim: &mut Sim, spec: &Spec, p: &[u8]) -> Option<Vec<u8>> {
        let cmd = *p.first()?;
        if cmd == 0xFF {
            self.connected = true;
            self.mta = 0;
            // resource: CAL/PAG; comm mode basic: Intel, byte granularity; version 1.x
            let mut r = vec![0x01, 0x00, MAX_CTO];
            r.extend_from_slice(&MAX_DTO.to_le_bytes());
            r.extend_from_slice(&[0x01, 0x01]);
            return ok(r);
        }
        if !self.connected {
            return None;
        }
        let addr_of = |b: &[u8]| u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        match cmd {
            0xFE => {
                self.connected = false;
                ok(vec![])
            }
            0xFD => ok(vec![0x00, 0x00, 0x00, 0x00, 0x00]),
            0xFC => error(0x00),
            0xFB => ok(vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10]),
            0xFA => {
                if p.len() < 2 || p[1] > 1 {
                    return error(err::CMD_SYNTAX);
                }
                self.mta = ID_BASE;
                let mut r = vec![0x01, 0x00, 0x00];
                r.extend_from_slice(&(ID_TEXT.len() as u32).to_le_bytes());
                ok(r)
            }
            0xF6 => {
                if p.len() < 8 {
                    return error(err::CMD_SYNTAX);
                }
                self.mta = addr_of(p);
                ok(vec![])
            }
            0xF5 => {
                let n = *p.get(1)? as usize;
                if n == 0 || n > MAX_CTO as usize - 1 {
                    return error(err::OUT_OF_RANGE);
                }
                match self.read(sim, spec, self.mta, n) {
                    Ok(d) => {
                        self.mta += n as u32;
                        ok(d)
                    }
                    Err(e) => error(e),
                }
            }
            0xF4 => {
                if p.len() < 8 {
                    return error(err::CMD_SYNTAX);
                }
                let n = p[1] as usize;
                if n == 0 || n > MAX_CTO as usize - 1 {
                    return error(err::OUT_OF_RANGE);
                }
                let a = addr_of(p);
                match self.read(sim, spec, a, n) {
                    Ok(d) => {
                        self.mta = a + n as u32;
                        ok(d)
                    }
                    Err(e) => error(e),
                }
            }
            0xF0 => {
                let n = *p.get(1)? as usize;
                if p.len() < 2 + n || n == 0 {
                    return error(err::CMD_SYNTAX);
                }
                match self.write(sim, self.mta, &p[2..2 + n]) {
                    Ok(()) => {
                        self.mta += n as u32;
                        ok(vec![])
                    }
                    Err(e) => error(e),
                }
            }
            0xED => {
                if p.len() < 8 {
                    return error(err::CMD_SYNTAX);
                }
                let n = p[1] as usize;
                if p.len() < 8 + n || n == 0 {
                    return error(err::CMD_SYNTAX);
                }
                let a = addr_of(p);
                match self.write(sim, a, &p[8..8 + n]) {
                    Ok(()) => {
                        self.mta = a + n as u32;
                        ok(vec![])
                    }
                    Err(e) => error(e),
                }
            }
            _ => error(err::CMD_UNKNOWN),
        }
    }
}
