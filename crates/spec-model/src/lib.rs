//! Typed view of `spec/platform.yaml`.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub vehicle: Vehicle,
    pub addresses: Addresses,
    pub components: Vec<Component>,
    pub links: Vec<Link>,
    pub parameters: Vec<Param>,
    pub signals: Vec<Signal>,
    pub dtcs: Vec<Dtc>,
    pub faults: Vec<Fault>,
    pub drive_cycle: Vec<(f64, f64)>,
    pub can_messages: Vec<CanMessage>,
    pub dids: Vec<Did>,
    pub someip: SomeIp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomeIp {
    pub port: u16,
    pub sd_port: u16,
    pub sd_multicast: String,
    pub link: String,
    pub services: Vec<SomeIpService>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomeIpService {
    pub id: u16,
    pub name: String,
    pub eventgroup: u16,
    #[serde(default)]
    pub events: Vec<SomeIpEvent>,
    #[serde(default)]
    pub methods: Vec<SomeIpMethod>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomeIpEvent {
    pub id: u16,
    pub name: String,
    pub cycle_ms: u32,
    pub fields: Vec<CanSignal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomeIpMethod {
    pub id: u16,
    pub name: String,
    #[serde(default)]
    pub secoc: bool,
    pub fields: Vec<CanSignal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vehicle {
    pub vin: String,
    pub mass_kg: f64,
    pub gravity: f64,
    pub wheel_radius_m: f64,
    pub gear_ratio: f64,
    pub pack_capacity_ah: f64,
    pub pack_series_cells: f64,
    pub drag_cda: f64,
    pub rolling_coeff: f64,
    pub inverter_eff: f64,
    pub traction_mu: f64,
    pub cell_ocv_base_v: f64,
    pub cell_ocv_span_v: f64,
    pub pack_resistance_ohm: f64,
    pub step_s: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Addresses {
    pub doip_tester: u32,
    pub doip_tcu: u32,
    pub doip_gateway: u32,
    pub xcp_base: u32,
    pub xcp_stride: u32,
    pub xcp_meas_base: u32,
    pub uds_demo_key_xor: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Component {
    pub id: String,
    pub sn: String,
    pub name: String,
    pub la: u32,
    pub ip: Option<String>,
    pub pos: [f64; 3],
    pub xy: [f64; 2],
    pub role: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    pub a: String,
    pub b: String,
    pub phy: String,
    pub sec: String,
}
fn tx() -> String {
    "tx".into()
}

impl Link {
    pub fn id(&self) -> String {
        format!("{}-{}", self.a, self.b)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Param {
    pub key: String,
    pub ecu: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub step: f64,
    pub unit: String,
    pub desc: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Signal {
    pub path: String,
    pub unit: String,
    pub ecu: String,
    pub source: String,
    pub dtype: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dtc {
    pub code: String,
    pub ecu: String,
    pub desc: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fault {
    pub key: String,
    pub name: String,
    pub effect: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanMessage {
    pub id: u32,
    pub name: String,
    pub sender: String,
    pub link: String,
    pub cycle_ms: u32,
    /// "tx": the gateway sends it onto the bus. "rx": an ECU sends it and the gateway consumes it.
    #[serde(default = "tx")]
    pub direction: String,
    pub signals: Vec<CanSignal>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanSignal {
    pub name: String,
    pub start_byte: usize,
    pub bytes: usize,
    pub signed: bool,
    pub factor: f64,
    pub offset: f64,
    pub unit: String,
    /// Twin quantity to send (tx messages).
    #[serde(default)]
    pub source: String,
    /// Twin quantity a received signal drives (rx messages).
    #[serde(default)]
    pub sink: Option<String>,
    #[serde(default)]
    pub invalid_when: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Did {
    pub ecu: String,
    pub did: u32,
    pub name: String,
    pub source: String,
    pub scale: f64,
    pub offset: f64,
    pub unit: String,
}

impl Spec {
    pub fn parse(yaml: &str) -> Result<Spec, serde_yaml::Error> {
        serde_yaml::from_str(yaml)
    }
    pub fn load(path: impl AsRef<Path>) -> Result<Spec, String> {
        let p = path.as_ref();
        let raw = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
        Self::parse(&raw).map_err(|e| format!("{}: {e}", p.display()))
    }
    /// The A2L/XCP address of the i-th parameter.
    pub fn param_addr(&self, index: usize) -> u32 {
        self.addresses.xcp_base + index as u32 * self.addresses.xcp_stride
    }
    /// Check cross references so a typo in the YAML fails the build, not a test drive.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut e = Vec::new();
        let ids: Vec<&str> = self.components.iter().map(|c| c.id.as_str()).collect();
        let known = |x: &str| ids.contains(&x) || x == "cloud" || x == "tester";
        for l in &self.links {
            if !known(&l.a) || !known(&l.b) {
                e.push(format!("link {}: unknown endpoint", l.id()));
            }
        }
        for p in &self.parameters {
            if !ids.contains(&p.ecu.as_str()) {
                e.push(format!("parameter {}: unknown ecu {}", p.key, p.ecu));
            }
            if !(p.min <= p.default && p.default <= p.max) {
                e.push(format!("parameter {}: default {} outside {}..{}", p.key, p.default, p.min, p.max));
            }
            if p.step <= 0.0 {
                e.push(format!("parameter {}: non-positive step", p.key));
            }
        }
        for s in &self.signals {
            if !ids.contains(&s.ecu.as_str()) {
                e.push(format!("signal {}: unknown ecu {}", s.path, s.ecu));
            }
        }
        for d in &self.dtcs {
            if !ids.contains(&d.ecu.as_str()) {
                e.push(format!("dtc {}: unknown ecu {}", d.code, d.ecu));
            }
        }
        let link_ids: Vec<String> = self.links.iter().map(Link::id).collect();
        for m in &self.can_messages {
            if !link_ids.contains(&m.link) {
                e.push(format!("can message {}: unknown link {}", m.name, m.link));
            }
            if m.sender != "plant" && !ids.contains(&m.sender.as_str()) {
                e.push(format!("can message {}: unknown sender {}", m.name, m.sender));
            }
            if m.direction != "tx" && m.direction != "rx" {
                e.push(format!("can message {}: direction must be tx or rx", m.name));
            }
            for s in &m.signals {
                if m.direction == "rx" && s.sink.is_none() {
                    e.push(format!("can signal {}.{}: rx signals need a sink", m.name, s.name));
                }
                if m.direction == "tx" && s.source.is_empty() {
                    e.push(format!("can signal {}.{}: tx signals need a source", m.name, s.name));
                }
            }
            for s in &m.signals {
                if s.start_byte + s.bytes > 64 {
                    e.push(format!("can signal {}.{}: beyond 64 bytes", m.name, s.name));
                }
            }
        }
        for d in &self.dids {
            if !ids.contains(&d.ecu.as_str()) {
                e.push(format!("did {:#x}: unknown ecu {}", d.did, d.ecu));
            }
        }
        let mut las: Vec<u32> = self.components.iter().map(|c| c.la).collect();
        las.sort();
        las.dedup();
        if las.len() != self.components.len() {
            e.push("duplicate DoIP logical address".into());
        }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
}
