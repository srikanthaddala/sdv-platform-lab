use gateway::can::{self, Bus};
use gateway::secoc::{self, Rx, SecocError, Tx};
use twin_core::{Mode, Twin};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

// ---------- SecOC ----------

#[test]
fn aes_cmac_matches_rfc_4493_vectors() {
    // The CMAC primitive behind SecOC, checked against the RFC 4493 test vectors.
    use aes::Aes128;
    use cmac::{Cmac, Mac};
    let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
    for (msg, tag) in [
        ("", "bb1d6929e95937287fa37d129b756746"),
        ("6bc1bee22e409f96e93d7e117393172a", "070a16b46b4d4144f79bdd9dd04a287c"),
        ("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411",
         "dfa66747de9ae63030ca32611497c827"),
    ] {
        let mut m = <Cmac<Aes128> as Mac>::new_from_slice(&key).unwrap();
        m.update(&hex(msg));
        assert_eq!(m.finalize().into_bytes().to_vec(), hex(tag));
    }
}

fn pair() -> (Tx, Rx) {
    (Tx::new(0x1A0, secoc::DEMO_KEY), Rx::new(0x1A0, secoc::DEMO_KEY))
}

#[test]
fn secoc_accepts_a_stream_of_fresh_frames_across_counter_wraparound() {
    let (mut tx, mut rx) = pair();
    for i in 0..1000u32 {
        let payload = i.to_be_bytes();
        let f = tx.protect(&payload);
        assert_eq!(f.len(), 4 + secoc::OVERHEAD);
        assert_eq!(rx.verify(&f).as_deref(), Ok(&payload[..]), "frame {i}");
    }
    assert_eq!((rx.verified, rx.rejected), (1000, 0));
}

#[test]
fn secoc_rejects_a_replayed_frame() {
    let (mut tx, mut rx) = pair();
    let first = tx.protect(&[1, 2, 3, 4]);
    rx.verify(&first).unwrap();
    assert_eq!(rx.verify(&first), Err(SecocError::Replay), "immediate replay");
    for _ in 0..5 {
        rx.verify(&tx.protect(&[9, 9, 9, 9])).unwrap();
    }
    assert_eq!(rx.verify(&first), Err(SecocError::Replay), "older replay");
    // A replay from a full counter epoch ago can no longer reconstruct its freshness, so it fails as a bad MAC.
    let old = tx.protect(&[5, 5, 5, 5]);
    rx.verify(&old).unwrap();
    for _ in 0..300 {
        rx.verify(&tx.protect(&[0, 0, 0, 0])).unwrap();
    }
    assert!(matches!(rx.verify(&old), Err(SecocError::Replay | SecocError::BadMac)));
    assert_eq!(rx.rejected, 3);
}

#[test]
fn secoc_rejects_forgeries_tampering_and_wrong_keys() {
    let (mut tx, mut rx) = pair();
    let mut f = tx.protect(&[10, 20, 30, 40]);
    f[1] ^= 0x01; // flip a payload bit
    assert_eq!(rx.verify(&f), Err(SecocError::BadMac));
    let mut g = tx.protect(&[10, 20, 30, 40]);
    let n = g.len();
    g[n - 1] ^= 0x80; // flip a MAC bit
    assert_eq!(rx.verify(&g), Err(SecocError::BadMac));
    assert_eq!(rx.verify(&[1, 2]), Err(SecocError::TooShort));
    // attacker without the key
    let mut evil = Tx::new(0x1A0, *b"attacker-key-000");
    assert_eq!(rx.verify(&evil.protect(&[10, 20, 30, 40])), Err(SecocError::BadMac));
    // same key, different data id: a frame for another message cannot be replayed onto this one
    let mut other = Tx::new(0x0C8, secoc::DEMO_KEY);
    assert_eq!(rx.verify(&other.protect(&[10, 20, 30, 40])), Err(SecocError::BadMac));
    // and the legitimate stream still works afterwards
    assert!(rx.verify(&tx.protect(&[1, 1, 1, 1])).is_ok());
}

// ---------- CAN-FD payloads ----------

fn msg(name: &str) -> spec_model::CanMessage {
    gateway::spec().can_messages.iter().find(|m| m.name == name).unwrap().clone()
}

fn states() -> Vec<Twin> {
    let mut out = Vec::new();
    for (mode, faults) in [(Mode::Cycle, false), (Mode::Cycle, true), (Mode::Charge, false)] {
        let mut tw = Twin::new(1);
        tw.set_mode(mode);
        tw.s.soc = 0.6;
        tw.f.wss = faults;
        for i in 0..8000 {
            tw.step(0.02);
            if i % 400 == 0 {
                out.push(tw.clone());
            }
        }
    }
    out
}

fn u16be(x: f64) -> [u8; 2] {
    (x.round().clamp(0.0, 65535.0) as u16).to_be_bytes()
}
fn s16be(x: f64) -> [u8; 2] {
    (x.round().clamp(-32768.0, 32767.0) as i16).to_be_bytes()
}
fn assert_within_one_lsb(got: &[u8], want: &[u8], what: &str) {
    assert_eq!(got.len(), want.len(), "{what} length");
    for (i, (g, w)) in got.chunks(2).zip(want.chunks(2)).enumerate() {
        let (g, w) = (u16::from_be_bytes([g[0], g[1]]) as i32, u16::from_be_bytes([w[0], w[1]]) as i32);
        assert!((g - w).abs() <= 1, "{what} signal {i}: {g} vs {w}");
    }
}

/// Payloads must equal the ones the Phase 1 lab put on the wire (its BUILD table), within one LSB of rounding.
#[test]
fn payloads_match_the_phase_1_frame_layouts() {
    for tw in states() {
        let s = &tw.s;
        let bms = [u16be(s.soc_shown * 10000.0), u16be(s.v_pack * 10.0), s16be(s.i * 10.0), u16be((s.t_cell + 40.0) * 10.0)].concat();
        assert_within_one_lsb(&can::encode(&msg("BMS_Status"), &tw), &bms, "BMS_Status");
        let ws = s.v * 3.6 * 100.0;
        let fl = if tw.f.wss { [0xFF, 0xFF] } else { u16be(ws) };
        let brake = [u16be(s.bar * 10.0), u16be(s.regen * 10.0), fl, u16be(ws), u16be(ws), u16be(ws)].concat();
        assert_within_one_lsb(&can::encode(&msg("BrakeStatus"), &tw), &brake, "BrakeStatus");
        let eps = [s16be(s.steer * 4500.0), u16be(tw.p.get_by_name("EPS_ASSIST_GAIN").unwrap() * 1000.0)].concat();
        assert_within_one_lsb(&can::encode(&msg("SteeringStatus"), &tw), &eps, "SteeringStatus");
        let tms = can::encode(&msg("ThermalStatus"), &tw);
        assert_eq!(tms[0], tw.p.get_by_name("TMS_PUMP_DUTY").unwrap() as u8);
        assert_within_one_lsb(&tms[1..], &u16be((s.t_cool + 40.0) * 10.0), "ThermalStatus coolant");
        // Phase 1 sent a constant 16 A here while displaying the computed current; the spec encodes the computed one.
        let obc = can::encode(&msg("ChargerStatus"), &tw);
        assert_within_one_lsb(&obc[..4], &[u16be(s.p_chg * 100.0), u16be(2300.0)].concat(), "ChargerStatus");
    }
}

#[test]
fn encode_decode_roundtrips_to_the_signal_resolution() {
    for tw in states() {
        for m in gateway::spec().can_messages.iter().filter(|m| m.direction == "tx") {
            let payload = can::encode(m, &tw);
            assert_eq!(payload.len(), can::payload_len(m));
            for ((name, v), sig) in can::decode(m, &payload).into_iter().zip(&m.signals) {
                let want = if sig.invalid_when.is_some() && tw.f.wss { None } else { Some(tw.numeric(&sig.source).unwrap()) };
                match (v, want) {
                    (Some(g), Some(w)) => assert!((g - w).abs() <= sig.factor, "{}.{name}: {g} vs {w}", m.name),
                    (None, None) => {}
                    (g, w) => panic!("{}.{name}: decoded {g:?}, expected {w:?}", m.name),
                }
            }
        }
    }
}

#[test]
fn a_lost_wheel_speed_sensor_shows_as_the_invalid_marker_only_on_that_wheel() {
    let mut tw = Twin::new(1);
    tw.f.wss = true;
    for _ in 0..3000 {
        tw.step(0.02);
    }
    let m = msg("BrakeStatus");
    let d = can::decode(&m, &can::encode(&m, &tw));
    assert_eq!(d.iter().find(|(n, _)| n == "WheelSpeedFL").unwrap().1, None);
    assert!(d.iter().find(|(n, _)| n == "WheelSpeedFR").unwrap().1.is_some());
}

#[test]
fn protected_frames_have_valid_canfd_lengths() {
    let tw = Twin::new(1);
    for m in gateway::spec().can_messages.iter().filter(|m| m.direction == "tx") {
        let mut tx = Tx::new(m.id as u16, secoc::DEMO_KEY);
        let f = tx.protect(&can::encode(m, &tw));
        let padded = can::pad(f.clone());
        assert!(can::FD_LENGTHS.contains(&padded.len()), "{}: {} bytes", m.name, padded.len());
        assert!(padded.len() >= f.len());
    }
}

struct Mock(Vec<(u32, Vec<u8>)>);
impl Bus for Mock {
    fn send(&mut self, id: u32, data: &[u8]) -> std::io::Result<()> {
        self.0.push((id, data.to_vec()));
        Ok(())
    }
}

#[test]
fn a_bus_receives_authenticated_frames_a_receiver_accepts() {
    let tw = Twin::new(1);
    let m = msg("BMS_Status");
    let mut tx = Tx::new(m.id as u16, secoc::DEMO_KEY);
    let mut rx = Rx::new(m.id as u16, secoc::DEMO_KEY);
    let mut bus = Mock(vec![]);
    for _ in 0..10 {
        bus.send(m.id, &can::pad(tx.protect(&can::encode(&m, &tw)))).unwrap();
    }
    for (id, data) in &bus.0 {
        assert_eq!(*id, 0x1A0);
        let pdu = &data[..can::payload_len(&m) + secoc::OVERHEAD];
        assert!(rx.verify(pdu).is_ok());
    }
    assert_eq!(rx.verified, 10);
}
