//! Generates `spec_gen.rs` from `spec/platform.yaml` so the spec stays the single source of truth.
use spec_model::Spec;
use std::{env, fmt::Write as _, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../../spec/platform.yaml");
    let s = Spec::load("../../spec/platform.yaml").expect("spec/platform.yaml");
    if let Err(errs) = s.validate() {
        panic!("spec/platform.yaml is inconsistent:\n{}", errs.join("\n"));
    }
    let mut o = String::new();
    let v = &s.vehicle;
    let a = &s.addresses;
    writeln!(o, "pub const VIN: &str = {:?};", v.vin).unwrap();
    for (n, x) in [
        ("MASS_KG", v.mass_kg), ("GRAVITY", v.gravity), ("WHEEL_RADIUS_M", v.wheel_radius_m),
        ("GEAR_RATIO", v.gear_ratio), ("PACK_CAPACITY_AH", v.pack_capacity_ah),
        ("PACK_SERIES_CELLS", v.pack_series_cells), ("DRAG_CDA", v.drag_cda),
        ("ROLLING_COEFF", v.rolling_coeff), ("INVERTER_EFF", v.inverter_eff),
        ("TRACTION_MU", v.traction_mu), ("CELL_OCV_BASE_V", v.cell_ocv_base_v),
        ("CELL_OCV_SPAN_V", v.cell_ocv_span_v), ("PACK_RESISTANCE_OHM", v.pack_resistance_ohm),
        ("STEP_S", v.step_s),
    ] {
        writeln!(o, "pub const {n}: f64 = {x:?};").unwrap();
    }
    for (n, x) in [
        ("DOIP_TESTER", a.doip_tester), ("DOIP_TCU", a.doip_tcu), ("DOIP_GATEWAY", a.doip_gateway),
        ("XCP_BASE", a.xcp_base), ("XCP_STRIDE", a.xcp_stride), ("XCP_MEAS_BASE", a.xcp_meas_base), ("UDS_DEMO_KEY_XOR", a.uds_demo_key_xor),
    ] {
        writeln!(o, "pub const {n}: u32 = {x:#x};").unwrap();
    }
    writeln!(o, "pub static COMPONENTS: [ComponentDef; {}] = [", s.components.len()).unwrap();
    for c in &s.components {
        let ip = match &c.ip { Some(i) => format!("Some({i:?})"), None => "None".into() };
        writeln!(o, "  ComponentDef {{ id: {:?}, sn: {:?}, name: {:?}, la: {:#x}, ip: {ip}, role: {:?} }},", c.id, c.sn, c.name, c.la, c.role).unwrap();
    }
    writeln!(o, "];").unwrap();
    writeln!(o, "pub static LINKS: [LinkDef; {}] = [", s.links.len()).unwrap();
    for l in &s.links {
        writeln!(o, "  LinkDef {{ a: {:?}, b: {:?}, phy: {:?}, sec: {:?} }},", l.a, l.b, l.phy, l.sec).unwrap();
    }
    writeln!(o, "];").unwrap();
    writeln!(o, "pub const PARAM_COUNT: usize = {};", s.parameters.len()).unwrap();
    writeln!(o, "#[allow(non_camel_case_types)]\n#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n#[repr(usize)]\npub enum Key {{").unwrap();
    for (i, p) in s.parameters.iter().enumerate() {
        writeln!(o, "  {} = {i},", p.key).unwrap();
    }
    writeln!(o, "}}").unwrap();
    writeln!(o, "pub static PARAMS: [ParamDef; {}] = [", s.parameters.len()).unwrap();
    for (i, p) in s.parameters.iter().enumerate() {
        writeln!(o, "  ParamDef {{ key: Key::{k}, name: {k:?}, ecu: {:?}, min: {:?}, max: {:?}, default: {:?}, step: {:?}, unit: {:?}, desc: {:?}, addr: {:#x} }},",
            p.ecu, p.min, p.max, p.default, p.step, p.unit, p.desc, a.xcp_base + i as u32 * a.xcp_stride, k = p.key).unwrap();
    }
    writeln!(o, "];").unwrap();
    writeln!(o, "pub static SIGNALS: [SignalDef; {}] = [", s.signals.len()).unwrap();
    for g in &s.signals {
        writeln!(o, "  SignalDef {{ path: {:?}, unit: {:?}, ecu: {:?}, source: {:?}, dtype: {:?} }},", g.path, g.unit, g.ecu, g.source, g.dtype).unwrap();
    }
    writeln!(o, "];").unwrap();
    writeln!(o, "pub static DTC_DEFS: [DtcDef; {}] = [", s.dtcs.len()).unwrap();
    for d in &s.dtcs {
        writeln!(o, "  DtcDef {{ code: {:?}, ecu: {:?}, desc: {:?} }},", d.code, d.ecu, d.desc).unwrap();
    }
    writeln!(o, "];").unwrap();
    writeln!(o, "pub static FAULT_DEFS: [FaultDef; {}] = [", s.faults.len()).unwrap();
    for f in &s.faults {
        writeln!(o, "  FaultDef {{ key: {:?}, name: {:?}, effect: {:?} }},", f.key, f.name, f.effect).unwrap();
    }
    writeln!(o, "];").unwrap();
    writeln!(o, "pub static DRIVE_CYCLE: [(f64, f64); {}] = [", s.drive_cycle.len()).unwrap();
    for (t, x) in &s.drive_cycle {
        writeln!(o, "  ({t:?}, {x:?}),").unwrap();
    }
    writeln!(o, "];").unwrap();
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("spec_gen.rs"), o).unwrap();
}
