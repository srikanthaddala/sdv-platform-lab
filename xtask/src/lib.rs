//! Generators for artefacts that must never drift from `spec/platform.yaml`.
use serde_json::{json, Map, Value};
use spec_model::{CanMessage, Spec};
use std::fmt::Write as _;

/// ASAM MCD-2 MC (A2L) with one CHARACTERISTIC per calibration parameter, XCP on UDP.
pub fn a2l(s: &Spec) -> String {
    let mut o = String::new();
    o.push_str("ASAP2_VERSION 1 71\n/begin PROJECT SDV_PLATFORM \"Virtual EV skateboard platform\"\n /begin MODULE SDV \"\"\n");
    o.push_str("  /begin MOD_PAR \"\" ECU \"SDV zonal platform\" /end MOD_PAR\n  /begin IF_DATA XCP\n");
    o.push_str("   /begin XCP_ON_UDP_IP 0x0105 5555 ADDRESS \"10.0.0.1\" /end XCP_ON_UDP_IP\n  /end IF_DATA\n");
    o.push_str("  /begin COMPU_METHOD CM_IDENT \"\" IDENTICAL \"%8.3\" \"\" /end COMPU_METHOD\n");
    o.push_str("  /begin RECORD_LAYOUT RL_FLOAT32 FNC_VALUES 1 FLOAT32_IEEE COLUMN_DIR DIRECT /end RECORD_LAYOUT\n");
    for (i, p) in s.parameters.iter().enumerate() {
        let ecu = s.components.iter().find(|c| c.id == p.ecu).map(|c| c.name.as_str()).unwrap_or(&p.ecu);
        writeln!(o, "\n  /* {ecu}, default {} {} */", p.default, p.unit).unwrap();
        writeln!(o, "  /begin CHARACTERISTIC {} \"{}\"", p.key, p.desc).unwrap();
        writeln!(o, "   VALUE 0x{:08X} RL_FLOAT32 0 CM_IDENT {} {}", s.param_addr(i), p.min, p.max).unwrap();
        writeln!(o, "   PHYS_UNIT \"{}\"\n  /end CHARACTERISTIC", p.unit).unwrap();
    }
    for (i, g) in s.signals.iter().enumerate().filter(|(_, g)| g.dtype != "string") {
        let name = g.path.replace('.', "_");
        writeln!(o, "\n  /begin MEASUREMENT {name} \"{}\"\n   FLOAT32_IEEE CM_IDENT 1 0 -1e9 1e9\n   ECU_ADDRESS 0x{:08X}\n   PHYS_UNIT \"{}\"\n  /end MEASUREMENT", g.path, s.addresses.xcp_meas_base + i as u32 * 4, g.unit).unwrap();
    }
    o.push_str(" /end MODULE\n/end PROJECT\n");
    o
}

fn fd_dlc_bytes(n: usize) -> usize {
    [8, 12, 16, 20, 24, 32, 48, 64].into_iter().find(|&x| x >= n).unwrap_or(64)
}

pub fn payload_len(m: &CanMessage) -> usize {
    m.signals.iter().map(|s| s.start_byte + s.bytes).max().unwrap_or(0)
}

/// Vector DBC for the CAN-FD messages (big-endian signals).
pub fn dbc(s: &Spec) -> String {
    let mut o = String::from("VERSION \"\"\n\nNS_ :\n\nBS_:\n\n");
    let mut nodes: Vec<String> = s.can_messages.iter().map(|m| m.sender.to_uppercase()).collect();
    nodes.sort();
    nodes.dedup();
    writeln!(o, "BU_: {}\n", nodes.join(" ")).unwrap();
    for m in &s.can_messages {
        writeln!(o, "BO_ {} {}: {} {}", m.id, m.name, fd_dlc_bytes(payload_len(m)), m.sender.to_uppercase()).unwrap();
        for g in &m.signals {
            let bits = g.bytes * 8;
            let (lo, hi) = if g.signed {
                (-(2f64.powi(bits as i32 - 1)), 2f64.powi(bits as i32 - 1) - 1.0)
            } else {
                (0.0, 2f64.powi(bits as i32) - 1.0)
            };
            let r = |x: f64| (x * 1e6).round() / 1e6;
            let (min, max) = (r(lo * g.factor + g.offset), r(hi * g.factor + g.offset));
            writeln!(o, " SG_ {} : {}|{}@0{} ({},{}) [{}|{}] \"{}\" Vector__XXX", g.name, g.start_byte * 8 + 7, bits,
                if g.signed { '-' } else { '+' }, g.factor, g.offset, min, max, g.unit).unwrap();
        }
        o.push('\n');
    }
    o.push_str("BA_DEF_ BO_ \"VFrameFormat\" ENUM \"StandardCAN\",\"ExtendedCAN\",\"StandardCAN_FD\",\"ExtendedCAN_FD\";\n");
    o.push_str("BA_DEF_ BO_ \"GenMsgCycleTime\" INT 0 65535;\nBA_DEF_DEF_ \"VFrameFormat\" \"StandardCAN\";\nBA_DEF_DEF_ \"GenMsgCycleTime\" 0;\n");
    for m in &s.can_messages {
        writeln!(o, "BA_ \"VFrameFormat\" BO_ {} 2;\nBA_ \"GenMsgCycleTime\" BO_ {} {};", m.id, m.id, m.cycle_ms).unwrap();
    }
    o
}

fn uuid(path: &str) -> String {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in path.bytes() {
        h ^= b as u128;
        h = h.wrapping_mul(0x0000000001000000000000000000013B);
    }
    format!("{h:032x}")
}

fn vss_unit(u: &str) -> Option<&str> {
    match u {
        "" => None,
        "%" => Some("percent"),
        "degC" => Some("celsius"),
        "deg" => Some("degrees"),
        x => Some(x),
    }
}

/// Nested VSS JSON as produced by vss-tools, loadable by the KUKSA databroker (`--vss`).
pub fn vss_json(s: &Spec) -> Value {
    let mut root = Map::new();
    for sig in &s.signals {
        let parts: Vec<&str> = sig.path.split('.').collect();
        let mut cur = &mut root;
        for (i, part) in parts.iter().enumerate() {
            let path = parts[..=i].join(".");
            if i + 1 == parts.len() {
                let dt = match sig.dtype.as_str() { "bool" => "boolean", x => x };
                let mut leaf = json!({"datatype": dt, "type": "sensor", "uuid": uuid(&path),
                    "description": format!("{} (source ECU: {})", part, sig.ecu)});
                if let Some(u) = vss_unit(&sig.unit) {
                    leaf["unit"] = json!(u);
                }
                cur.insert(part.to_string(), leaf);
            } else {
                let node = cur.entry(part.to_string()).or_insert_with(|| {
                    json!({"type": "branch", "uuid": uuid(&path), "description": format!("{path} branch"), "children": {}})
                });
                cur = node.get_mut("children").unwrap().as_object_mut().unwrap();
            }
        }
    }
    Value::Object(root)
}

pub fn spec_json(s: &Spec) -> Value {
    let mut v = serde_json::to_value(s).unwrap();
    let params: Vec<Value> = s.parameters.iter().enumerate().map(|(i, p)| {
        let mut x = serde_json::to_value(p).unwrap();
        x["addr"] = json!(s.param_addr(i));
        x
    }).collect();
    v["parameters"] = Value::Array(params);
    v
}

/// All generated artefacts as (file name, contents).
pub fn generated_files(s: &Spec) -> Vec<(&'static str, String)> {
    vec![
        ("platform.a2l", a2l(s)),
        ("platform.dbc", dbc(s)),
        ("vss.json", serde_json::to_string_pretty(&vss_json(s)).unwrap()),
        ("platform.json", serde_json::to_string_pretty(&spec_json(s)).unwrap()),
    ]
}

/// The browser client reads the platform description from `web/platform.json` as well as from the wasm module.
pub fn copy_platform_json(s: &Spec, web_dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(web_dir).map_err(|e| e.to_string())?;
    std::fs::write(web_dir.join("platform.json"), serde_json::to_string(&spec_json(s)).unwrap()).map_err(|e| e.to_string())
}
