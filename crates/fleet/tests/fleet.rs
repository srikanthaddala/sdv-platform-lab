use fleet::detect::*;
use fleet::{fingerprint, generate, Config, Label};

fn cfg(n: u64) -> Config {
    Config { episodes: n, base_seed: 7, seconds: 120.0, every: 25, normal_fraction: 0.5 }
}

#[test]
fn a_dataset_is_identical_whatever_the_thread_count() {
    let c = cfg(300);
    let many = fingerprint(&generate(&c));
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap().install(|| fingerprint(&generate(&c)));
    assert_eq!(many, one);
    assert_eq!(many, fingerprint(&generate(&c)), "and from run to run");
    assert_ne!(many, fingerprint(&generate(&Config { base_seed: 8, ..c })), "the seed matters");
}

#[test]
fn every_label_appears_and_the_ground_truth_is_consistent() {
    let eps = generate(&cfg(2000));
    for l in Label::ALL {
        assert!(eps.iter().any(|e| e.label == l), "no episode labelled {l:?}");
    }
    for e in &eps {
        let first_anomaly = e.samples.iter().find(|s| s.anomaly).map(|s| s.t);
        match (e.label, e.onset_s) {
            (Label::Normal, None) => assert!(first_anomaly.is_none(), "episode {} is normal but has anomalous samples", e.index),
            (l, Some(onset)) => {
                assert!(first_anomaly.is_some_and(|t| t >= onset - 1e-9), "episode {} {l:?}: anomaly at {first_anomaly:?} before onset {onset}", e.index);
                // faults persist to the end of the episode
                if !l.is_attack() {
                    assert!(e.samples.last().unwrap().anomaly);
                }
            }
            (l, o) => panic!("episode {} has label {l:?} and onset {o:?}", e.index),
        }
    }
    let normal = eps.iter().filter(|e| e.label == Label::Normal).count() as f64 / eps.len() as f64;
    assert!((0.45..0.55).contains(&normal), "about half the episodes are healthy: {normal}");
}

#[test]
fn episodes_are_reproducible_individually() {
    let c = cfg(100);
    let all = generate(&c);
    for i in [0u64, 17, 99] {
        let alone = fleet::episode(&c, i);
        assert_eq!(fleet::csv_rows(&alone), fleet::csv_rows(&all[i as usize]), "episode {i}");
    }
}

fn detected(r: &Report, l: Label) -> f64 {
    let (hit, n) = r.detected_episodes[&l];
    hit as f64 / n as f64
}
fn false_alarms(r: &Report) -> f64 {
    let (fa, n) = r.false_alarm_episodes.values().fold((0u64, 0u64), |(a, b), (x, y)| (a + x, b + y));
    fa as f64 / n as f64
}

#[test]
fn the_example_detectors_find_what_they_are_meant_to_find_and_little_else() {
    let eps = generate(&cfg(3000));
    let r = evaluate(&mut SocConsistency, &eps);
    assert!(detected(&r, Label::ReplayedSoc) > 0.99 && false_alarms(&r) < 0.001, "soc: {r:?}");
    assert!(detected(&r, Label::CellHot) < 0.05, "and it is blind to heat");
    let r = evaluate(&mut ThermalResidual::default(), &eps);
    assert!(detected(&r, Label::CellHot) > 0.99 && false_alarms(&r) < 0.005, "thermal: {r:?}");
    let r = evaluate(&mut TorqueWithoutPedal, &eps);
    assert!(detected(&r, Label::SpoofedTorque) > 0.7 && false_alarms(&r) < 0.001, "torque: {r:?}");
    let r = evaluate(&mut DtcWatcher, &eps);
    for l in [Label::InverterOvercurrent, Label::WheelSpeedLoss, Label::RearLinkLoss] {
        assert!(detected(&r, l) > 0.99, "{l:?}");
    }
    assert!(false_alarms(&r) < 0.001);
    assert!(detected(&r, Label::SpoofedTorque) < 0.01 && detected(&r, Label::ReplayedSoc) < 0.01, "attacks leave no DTC: that is what a detector is for");
}
