use spec_model::Spec;
use twin_core::spec as core;

fn spec() -> Spec {
    Spec::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../spec/platform.yaml")).unwrap()
}

#[test]
fn spec_validates() {
    spec().validate().unwrap();
}

#[test]
fn a2l_lists_every_parameter_at_the_address_twin_core_uses() {
    let a2l = xtask::a2l(&spec());
    assert_eq!(a2l.matches("/begin CHARACTERISTIC").count(), core::PARAM_COUNT);
    for p in core::PARAMS.iter() {
        assert!(a2l.contains(&format!("CHARACTERISTIC {} ", p.name)), "{} missing", p.name);
        assert!(a2l.contains(&format!("VALUE 0x{:08X} RL_FLOAT32 0 CM_IDENT {} {}", p.addr, p.min, p.max)),
            "{} address/range mismatch", p.name);
    }
}

#[test]
fn every_vss_signal_resolves_to_a_twin_accessor() {
    let tw = twin_core::Twin::new(1);
    for s in core::SIGNALS.iter() {
        assert!(tw.signal(s.source).is_some(), "{} uses unknown source {}", s.path, s.source);
    }
}

#[test]
fn every_can_and_did_source_resolves() {
    let tw = twin_core::Twin::new(1);
    let s = spec();
    const SINKS: [&str; 4] = ["bms_dis_limit_a", "bms_chg_limit_a", "bms_derate", "bms_alive"];
    for m in &s.can_messages {
        for g in &m.signals {
            if m.direction == "rx" {
                assert!(SINKS.contains(&g.sink.as_deref().unwrap_or("")), "{}.{} has unknown sink {:?}", m.name, g.name, g.sink);
            } else {
                assert!(tw.numeric(&g.source).is_some(), "{}.{} uses unknown source {}", m.name, g.name, g.source);
            }
        }
    }
    for d in &s.dids {
        assert!(tw.numeric(&d.source).is_some(), "DID {:#x} uses unknown source {}", d.did, d.source);
    }
}

#[test]
fn vss_tree_has_all_leaves_with_types() {
    let v = xtask::vss_json(&spec());
    fn leaves(v: &serde_json::Value, n: &mut usize) {
        if let Some(c) = v.get("children") {
            for (_, x) in c.as_object().unwrap() {
                leaves(x, n);
            }
        } else {
            assert!(v.get("datatype").is_some() && v.get("type").is_some());
            *n += 1;
        }
    }
    let mut n = 0;
    leaves(&v["Vehicle"], &mut n);
    assert_eq!(n, core::SIGNALS.len());
}

#[test]
fn dbc_declares_each_message_once_with_valid_fd_length() {
    let dbc = xtask::dbc(&spec());
    for m in &spec().can_messages {
        assert_eq!(dbc.matches(&format!("BO_ {} {}:", m.id, m.name)).count(), 1);
    }
    assert!(dbc.contains("BO_ 200 BrakeStatus: 12 ESC"), "12-byte payload needs the FD length 12");
}
