//! Software HIL: the exact control logic that runs in the ECU firmware (bms-logic + secoc-core), connected to the
//! twin through the gateway's CAN codec, must reproduce the behaviour of the built-in BMS.
use bms_logic::{wire, Cal, Inputs};
use gateway::can;
use gateway::hil::{HilError, HilRx, WATCHDOG_MS};
use gateway::secoc::{self, SecocError};
use twin_core::{Key, Mode, Twin};
use twin_sim::{apply, Command};

fn msg(name: &str) -> spec_model::CanMessage {
    gateway::spec().can_messages.iter().find(|m| m.name == name).unwrap().clone()
}

/// A virtual ECU in plain Rust: reads BmsPlant/BmsCal frames, answers with a protected BmsLimits frame.
struct Ecu {
    cal: Cal,
    tx: secoc_core::Tx,
    alive: u8,
    plant: spec_model::CanMessage,
    cal_msg: spec_model::CanMessage,
    out: spec_model::CanMessage,
}

impl Ecu {
    fn new() -> Self {
        let out = msg("BmsLimits");
        Self { cal: Cal::DEFAULT, tx: secoc_core::Tx::new(out.id as u16, secoc::DEMO_KEY), alive: 0, plant: msg("BmsPlant"), cal_msg: msg("BmsCal"), out }
    }

    fn on_cal(&mut self, payload: &[u8]) {
        let d = can::decode(&self.cal_msg, payload);
        let v = |n: &str| d.iter().find(|(k, _)| k == n).unwrap().1.unwrap() as f32;
        self.cal = Cal { i_dis_max_a: v("IDisMax"), i_chg_max_a: v("IChgMax"), t_derate_c: v("TDerate"), soc_min_pct: v("SocMin") };
    }

    /// Process the plant frame and produce the on-wire BmsLimits frame.
    fn respond(&mut self, plant_payload: &[u8]) -> Vec<u8> {
        let d = can::decode(&self.plant, plant_payload);
        let v = |n: &str| d.iter().find(|(k, _)| k == n).unwrap().1.unwrap() as f32;
        let l = bms_logic::limits(&self.cal, &Inputs { cell_max_c: v("CellMaxTemp"), soc_pct: v("Soc") });
        self.alive = self.alive.wrapping_add(1);
        let mut p = vec![0u8; can::payload_len(&self.out)];
        p[0..2].copy_from_slice(&wire::to_raw_u16(l.dis_a, wire::CURRENT_LSB_A, 0.0).to_be_bytes());
        p[2..4].copy_from_slice(&wire::to_raw_u16(l.chg_a, wire::CURRENT_LSB_A, 0.0).to_be_bytes());
        p[4] = (l.derate / wire::DERATE_LSB + 0.5) as u8;
        p[5] = self.alive;
        let mut buf = vec![0u8; p.len() + secoc::OVERHEAD];
        let n = self.tx.protect_into(&p, &mut buf).unwrap();
        buf.truncate(n);
        can::pad(buf)
    }
}

/// Run `secs` of the scenario with the ECU in the loop at a 10 ms control period; `setup` configures the twin.
fn run_hil(secs: f64, setup: impl Fn(&mut Twin)) -> (Twin, HilRx, Ecu) {
    let spec = gateway::spec();
    let mut tw = Twin::new(1);
    setup(&mut tw);
    let (plant, cal) = (msg("BmsPlant"), msg("BmsCal"));
    let mut ecu = Ecu::new();
    let mut hil = HilRx::new(&spec);
    for tick in 0..(secs / 0.02) as u64 {
        // the plant sends its measurements and (slowly) the calibration every control period
        if tick % 5 == 0 {
            ecu.on_cal(&can::encode(&cal, &tw));
        }
        let wire_frame = ecu.respond(&can::encode(&plant, &tw));
        let now_ms = tick as f64 * 20.0;
        let cmd = hil.on_frame(hil.id(), &wire_frame, now_ms, true).expect("authentic frame accepted");
        apply(&mut tw, &cmd).unwrap();
        tw.step(0.02);
    }
    (tw, hil, ecu)
}

fn launch(tw: &mut Twin) {
    tw.set_mode(Mode::Launch);
}

#[test]
fn the_firmware_logic_in_the_loop_reproduces_the_builtin_bms_in_a_launch() {
    let builtin = {
        let mut t = Twin::new(1);
        launch(&mut t);
        for _ in 0..(40.0 / 0.02) as usize {
            t.step(0.02);
        }
        t
    };
    let (hil, _, _) = run_hil(40.0, launch);
    let (a, b) = (builtin.s.odo, hil.s.odo);
    assert!((a - b).abs() / a < 0.005, "distance after 40 s: built-in {a:.1} m, HIL {b:.1} m");
    assert!((builtin.s.soc - hil.s.soc).abs() < 5e-4, "SOC {} vs {}", builtin.s.soc, hil.s.soc);
    assert!((builtin.s.t_cell - hil.s.t_cell).abs() < 0.1, "cell temperature {} vs {}", builtin.s.t_cell, hil.s.t_cell);
}

#[test]
fn a_hot_pack_derates_through_the_ecu_just_as_it_does_internally() {
    let setup = |t: &mut Twin| {
        launch(t);
        t.s.t_cell = 50.0; // 5 K over the derate point: half power
    };
    let builtin = {
        let mut t = Twin::new(1);
        setup(&mut t);
        let mut peak = 0.0f64;
        for _ in 0..(10.0 / 0.02) as usize {
            t.step(0.02);
            peak = peak.max(t.s.p);
        }
        peak
    };
    let mut peak = 0.0f64;
    let spec = gateway::spec();
    let (plant, cal) = (msg("BmsPlant"), msg("BmsCal"));
    let (mut tw, mut ecu, mut hil) = (Twin::new(1), Ecu::new(), HilRx::new(&spec));
    setup(&mut tw);
    for tick in 0..(10.0 / 0.02) as u64 {
        if tick % 5 == 0 {
            ecu.on_cal(&can::encode(&cal, &tw));
        }
        let f = ecu.respond(&can::encode(&plant, &tw));
        apply(&mut tw, &hil.on_frame(hil.id(), &f, tick as f64 * 20.0, true).unwrap()).unwrap();
        tw.step(0.02);
        peak = peak.max(tw.s.p);
    }
    assert!((builtin - peak).abs() / builtin < 0.03, "peak power built-in {builtin:.1} kW vs HIL {peak:.1} kW");
    assert!(peak < 150.0 && peak > 100.0, "derated to roughly 60 % of the undisturbed ~230 kW: {peak} kW");
}

#[test]
fn a_calibration_write_reaches_the_ecu_and_changes_the_vehicle() {
    // XCP changes BMS_I_DIS_MAX on the twin; the next BmsCal frame carries it to the firmware, which limits to it.
    let spec = gateway::spec();
    let (plant, cal) = (msg("BmsPlant"), msg("BmsCal"));
    let (mut tw, mut ecu, mut hil) = (Twin::new(1), Ecu::new(), HilRx::new(&spec));
    launch(&mut tw);
    let mut peak_before = 0.0f64;
    let mut peak_after = 0.0f64;
    for tick in 0..(40.0 / 0.02) as u64 {
        if tick == 1000 {
            apply(&mut tw, &Command::Param { name: "BMS_I_DIS_MAX".into(), value: 200.0 }).unwrap();
        }
        if tick % 5 == 0 {
            ecu.on_cal(&can::encode(&cal, &tw));
        }
        let f = ecu.respond(&can::encode(&plant, &tw));
        apply(&mut tw, &hil.on_frame(hil.id(), &f, tick as f64 * 20.0, true).unwrap()).unwrap();
        tw.step(0.02);
        if tick < 1000 { peak_before = peak_before.max(tw.s.p) } else if tick > 1100 { peak_after = peak_after.max(tw.s.p) }
    }
    assert!(peak_before > 150.0 && peak_after > 60.0 && peak_after < 85.0, "{peak_before:.0} kW before, {peak_after:.0} kW after the calibration write");
}

#[test]
fn a_silent_ecu_puts_the_vehicle_in_a_safe_state_and_recovery_is_automatic() {
    let spec = gateway::spec();
    let mut hil = HilRx::new(&spec);
    let mut ecu = Ecu::new();
    let mut tw = Twin::new(1);
    launch(&mut tw);
    let plant = msg("BmsPlant");
    assert_eq!(hil.watchdog(10_000.0), None, "no watchdog before the ECU has ever spoken");
    for tick in 0..100u64 {
        let f = ecu.respond(&can::encode(&plant, &tw));
        apply(&mut tw, &hil.on_frame(hil.id(), &f, tick as f64 * 20.0, true).unwrap()).unwrap();
        tw.step(0.02);
    }
    assert!(tw.s.p > 50.0);
    // the ECU dies; the watchdog fires once, 200 ms later
    let last = 99.0 * 20.0;
    assert_eq!(hil.watchdog(last + WATCHDOG_MS - 1.0), None);
    let c = hil.watchdog(last + WATCHDOG_MS + 1.0).expect("fail-safe after 200 ms of silence");
    assert_eq!(c, Command::BmsLimits { dis_a: 0.0, chg_a: 0.0 });
    assert_eq!(hil.watchdog(last + 1000.0), None, "fires once");
    apply(&mut tw, &c).unwrap();
    for _ in 0..50 {
        tw.step(0.02);
    }
    assert_eq!(tw.s.t_f + tw.s.t_r, 0.0, "no torque without BMS permission");
    // the ECU comes back and control resumes
    let f = ecu.respond(&can::encode(&plant, &tw));
    let c = hil.on_frame(hil.id(), &f, last + 3000.0, true).unwrap();
    assert!(matches!(c, Command::BmsLimits { dis_a, .. } if dis_a > 100.0));
    assert!(!hil.failsafe);
}

#[test]
fn forged_replayed_and_implausible_limit_frames_are_rejected() {
    let spec = gateway::spec();
    let mut hil = HilRx::new(&spec);
    let mut ecu = Ecu::new();
    let tw = Twin::new(1);
    let plant = msg("BmsPlant");
    let good = ecu.respond(&can::encode(&plant, &tw));
    assert!(hil.on_frame(hil.id(), &good, 0.0, true).is_ok());
    // replay
    assert_eq!(hil.on_frame(hil.id(), &good, 10.0, true), Err(HilError::Secoc(SecocError::Replay)));
    // forgery: an attacker commanding 2000 A without the key
    let mut evil = secoc_core::Tx::new(0x1B0, *b"attacker-key-000");
    let mut p = vec![0u8; can::payload_len(&msg("BmsLimits"))];
    p[0..2].copy_from_slice(&20000u16.to_be_bytes());
    p[2..4].copy_from_slice(&20000u16.to_be_bytes());
    let mut buf = vec![0u8; p.len() + secoc::OVERHEAD];
    let n = evil.protect_into(&p, &mut buf).unwrap();
    assert_eq!(hil.on_frame(hil.id(), &can::pad(buf[..n].to_vec()), 20.0, true), Err(HilError::Secoc(SecocError::BadMac)));
    // wrong id, truncated
    assert_eq!(hil.on_frame(0x123, &good, 30.0, true), Err(HilError::WrongId));
    assert_eq!(hil.on_frame(hil.id(), &good[..4], 40.0, true), Err(HilError::Short));
    // without SecOC an attacker can inject, but implausible values are still refused
    let mut raw = vec![0u8; can::payload_len(&msg("BmsLimits"))];
    raw[0..2].copy_from_slice(&u16::MAX.to_be_bytes());
    assert_eq!(hil.on_frame(hil.id(), &raw, 50.0, false), Err(HilError::Implausible));
    raw[0..2].copy_from_slice(&1000u16.to_be_bytes());
    raw[2..4].copy_from_slice(&500u16.to_be_bytes());
    assert_eq!(hil.on_frame(hil.id(), &raw, 60.0, false), Ok(Command::BmsLimits { dis_a: 100.0, chg_a: 50.0 }));
    assert_eq!((hil.accepted, hil.rejected), (2, 5));
    let _ = Key::BMS_I_DIS_MAX;
}

// ---- the same loop through the async bus receiver, with a live paced hub ----

struct ChannelBus(std::sync::mpsc::Receiver<(u32, Vec<u8>)>);
impl gateway::can::BusRx for ChannelBus {
    fn recv(&mut self) -> std::io::Result<Option<(u32, Vec<u8>)>> {
        use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
        match self.0.recv_timeout(std::time::Duration::from_millis(5)) {
            Ok(f) => Ok(Some(f)),
            Err(Timeout) => Ok(None),
            Err(Disconnected) => Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "bus closed")),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_bus_receiver_applies_limits_then_fails_safe_when_the_ecu_goes_quiet() {
    use std::time::Duration;
    let hub = gateway::hub::Hub::new(1, 1.0);
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    let (tx, rx) = std::sync::mpsc::channel();
    tokio::spawn(gateway::net::run_can_rx(hub.clone(), Box::new(ChannelBus(rx))));
    let mut ecu = Ecu::new();
    let plant = msg("BmsPlant");
    let frame = {
        let g = hub.lock();
        ecu.respond(&can::encode(&plant, &g.sim.twin))
    };
    tx.send((0x1B0, frame)).unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    {
        let g = hub.lock();
        let e = g.sim.twin.s.bms_ext.expect("limits applied from the bus");
        assert!((e.i_dis_max_a - 600.0).abs() < 0.2 && (e.i_chg_max_a - 250.0).abs() < 0.2, "{e:?}");
    }
    // A frame the SecOC check rejects is counted and does not change the limits.
    tx.send((0x1B0, vec![0xFF; 16])).unwrap();
    // The ECU now stays silent. Pacing is real time, so the 200 ms watchdog fires well inside the 700 ms wait.
    tokio::time::sleep(Duration::from_millis(700)).await;
    let g = hub.lock();
    let e = g.sim.twin.s.bms_ext.unwrap();
    assert_eq!((e.i_dis_max_a, e.i_chg_max_a), (0.0, 0.0), "fail-safe after silence");
    assert!(g.sim.twin.events.iter().any(|ev| ev.msg.contains("fail-safe")));
    assert!(g.links.get("zcr-bms").unwrap().rejected >= 1);
}
