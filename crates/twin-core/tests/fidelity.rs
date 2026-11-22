//! The fidelity contract (docs/PHASE2_PLAN.md section 4), as executable checks.
use twin_core::{Faults, Key, Mode, Twin};

const DT: f64 = 0.02;

fn run(tw: &mut Twin, secs: f64) {
    for _ in 0..(secs / DT).round() as usize {
        tw.step(DT);
    }
}

// 1. Determinism: same seed and inputs give bit-identical traces.
#[test]
fn same_seed_same_trace_bit_for_bit() {
    let trace = |seed| {
        let mut tw = Twin::new(seed);
        tw.f.cell_hot = true;
        let mut hashes = Vec::new();
        for i in 0..(600.0 / DT) as usize {
            tw.step(DT);
            if i % 25 == 0 {
                hashes.push(tw.state_hash());
            }
        }
        hashes
    };
    assert_eq!(trace(42), trace(42));
    assert_ne!(trace(42), trace(43), "the seed must actually matter (HPC load noise)");
}

#[test]
fn a_snapshot_resumes_to_the_identical_future() {
    let mut a = Twin::new(5);
    run(&mut a, 120.0);
    let json = serde_json::to_string(&a).unwrap();
    let mut b: Twin = serde_json::from_str(&json).unwrap();
    run(&mut a, 120.0);
    run(&mut b, 120.0);
    assert_eq!(a.state_hash(), b.state_hash());
}

// 2. Conservation within 1 % over any scenario.
fn assert_conserves(name: &str, tw: &Twin, ke0: f64) {
    let l = &tw.ledger;
    // Mechanical: work in = change in kinetic energy + work out.
    let lhs = l.e_trac - l.e_regen_mech - l.e_fric - l.e_resist;
    let dke = tw.kinetic_energy() - ke0;
    let scale = l.e_trac.max(l.e_regen_mech).max(1.0);
    let mech = (lhs - dke).abs() / scale;
    assert!(mech < 0.01, "{name}: mechanical balance off by {:.3} % ({lhs} vs dKE {dke})", mech * 100.0);
    // Electrical: battery energy = shaft energy + inverter loss + aux - recovered regen - charger input.
    let rhs = l.e_mech_elec + l.e_inv_loss + l.e_aux - l.e_regen_elec - l.e_chg;
    let escale = l.e_batt.abs().max(l.e_aux).max(1.0);
    let elec = (l.e_batt - rhs).abs() / escale;
    assert!(elec < 0.01, "{name}: electrical balance off by {:.3} % ({} vs {rhs})", elec * 100.0, l.e_batt);
    // The regen power reported on the bus matches the mechanical power taken at the wheels.
    if l.e_regen_mech > 1e3 {
        let bus = (l.e_regen_bus - l.e_regen_mech).abs() / l.e_regen_mech;
        assert!(bus < 0.01, "{name}: regen on bus differs from wheels by {:.3} %", bus * 100.0);
    }
}

#[test]
fn energy_is_conserved_over_two_drive_cycles() {
    let mut tw = Twin::new(1);
    run(&mut tw, 344.0);
    assert!(tw.ledger.e_trac > 1e6 && tw.ledger.e_regen_mech > 1e5, "cycle must drive and regenerate");
    assert_conserves("cycle", &tw, 0.0);
}

#[test]
fn energy_is_conserved_in_launch_and_braking() {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Launch);
    run(&mut tw, 120.0);
    assert_conserves("launch", &tw, 0.0);
}

#[test]
fn energy_is_conserved_while_charging() {
    let mut tw = Twin::new(1);
    tw.s.soc = 0.4;
    tw.set_mode(Mode::Charge);
    run(&mut tw, 1800.0);
    assert!(tw.ledger.e_chg > 1e6);
    assert_conserves("charge", &tw, 0.0);
}

#[test]
fn battery_energy_matches_coulomb_counted_soc() {
    // Pack energy out of the battery, from the SOC change at the open-circuit voltage, equals the ledger.
    let mut tw = Twin::new(1);
    let soc0 = tw.s.soc;
    run(&mut tw, 344.0);
    let ah = (soc0 - tw.s.soc) * twin_core::spec::PACK_CAPACITY_AH;
    let ocv_mid = twin_core::spec::PACK_SERIES_CELLS
        * (twin_core::spec::CELL_OCV_BASE_V + twin_core::spec::CELL_OCV_SPAN_V * (soc0 + tw.s.soc) / 2.0);
    let from_soc = ah * 3600.0 * ocv_mid;
    let rel = (from_soc - tw.ledger.e_batt).abs() / tw.ledger.e_batt.abs();
    assert!(rel < 0.01, "SOC-derived energy {from_soc} vs ledger {} ({:.3} %)", tw.ledger.e_batt, rel * 100.0);
}

// 5. Every injected fault has a physical effect, and the matching DTC.
fn manual_full_throttle() -> Twin {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Manual);
    tw.user.thr = 0.8;
    tw
}

#[test]
fn every_fault_changes_the_physics_and_sets_its_dtc() {
    type Check = fn(&Twin, &Twin) -> bool;
    let cases: [(&str, fn(&mut Twin), &str, Check); 4] = [
        ("cell_hot", |t| {
            t.f.cell_hot = true;
            t.p.set(Key::TMS_PUMP_DUTY, 10.0);
        }, "P0A7E", |h, f| f.s.t_cell > h.s.t_cell + 15.0),
        ("inv_oc", |t| t.f.inv_oc = true, "P0A3C", |h, f| f.s.t_r < 1.0 && h.s.t_r > 50.0),
        ("wss", |t| t.f.wss = true, "C0031", |h, f| f.ledger.e_regen_mech == 0.0 && h.ledger.e_regen_mech > 0.0),
        ("link_r", |t| t.f.link_r = true, "U0298", |h, f| f.s.t_r < 1.0 && h.s.t_r > 50.0),
    ];
    for (name, apply, dtc, effect) in cases {
        let (mut healthy, mut faulty) = (Twin::new(1), Twin::new(1));
        apply(&mut faulty);
        // Drive cycle with hard braking so regen exists on the healthy side.
        for tw in [&mut healthy, &mut faulty] {
            run(tw, 700.0);
        }
        // Rear torque only exists while accelerating, so compare mid-acceleration snapshots for torque faults.
        let (mut h2, mut f2) = (manual_full_throttle(), manual_full_throttle());
        apply(&mut f2);
        run(&mut h2, 5.0);
        run(&mut f2, 5.0);
        let physical = effect(&healthy, &faulty) || effect(&h2, &f2);
        assert!(physical, "{name}: fault has no measurable physical effect");
        assert!(faulty.dtcs.iter().any(|d| d.code == dtc && d.active), "{name}: DTC {dtc} not set; got {:?}",
            faulty.dtcs.iter().map(|d| &d.code).collect::<Vec<_>>());
        assert!(!healthy.dtcs.iter().any(|d| d.code == dtc), "{name}: healthy twin must not set {dtc}");
    }
}

#[test]
fn a_cleared_fault_leaves_a_stored_dtc_not_an_active_one() {
    let mut tw = Twin::new(1);
    tw.f = Faults { wss: true, ..Faults::default() };
    run(&mut tw, 5.0);
    assert_eq!(tw.dtcs[0].status, 0x09);
    tw.f.wss = false;
    run(&mut tw, 1.0);
    assert!(!tw.dtcs[0].active);
    assert_eq!(tw.dtcs[0].status, 0x08);
    tw.clear_inactive_dtcs("esc");
    assert!(tw.dtcs.is_empty());
}
