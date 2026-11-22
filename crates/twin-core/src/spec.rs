//! Types for the tables generated from `spec/platform.yaml` by build.rs.

#[derive(Debug, Clone, Copy)]
pub struct ComponentDef {
    pub id: &'static str,
    pub sn: &'static str,
    pub name: &'static str,
    pub la: u32,
    pub ip: Option<&'static str>,
    pub role: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct LinkDef {
    pub a: &'static str,
    pub b: &'static str,
    pub phy: &'static str,
    pub sec: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct ParamDef {
    pub key: Key,
    pub name: &'static str,
    pub ecu: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub step: f64,
    pub unit: &'static str,
    pub desc: &'static str,
    pub addr: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct SignalDef {
    pub path: &'static str,
    pub unit: &'static str,
    pub ecu: &'static str,
    pub source: &'static str,
    pub dtype: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct DtcDef {
    pub code: &'static str,
    pub ecu: &'static str,
    pub desc: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct FaultDef {
    pub key: &'static str,
    pub name: &'static str,
    pub effect: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/spec_gen.rs"));

pub fn component(id: &str) -> Option<&'static ComponentDef> {
    COMPONENTS.iter().find(|c| c.id == id)
}
pub fn component_by_la(la: u32) -> Option<&'static ComponentDef> {
    COMPONENTS.iter().find(|c| c.la == la)
}
pub fn param_def(name: &str) -> Option<&'static ParamDef> {
    PARAMS.iter().find(|p| p.name == name)
}
pub fn param_by_addr(addr: u32) -> Option<&'static ParamDef> {
    PARAMS.iter().find(|p| p.addr == addr)
}
