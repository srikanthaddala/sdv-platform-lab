use gateway::doip::{self, ptype, DiagResult, DiagTarget, Entity, Parsed, Session};
use gateway::uds::UdsServer;
use gateway::xcp::{self, Slave};
use twin_core::spec::{param_def, XCP_MEAS_BASE};
use twin_sim::{Command, Sim};

// ---------- DoIP ----------

struct Echo;
impl DiagTarget for Echo {
    fn diag(&mut self, _: u16, ta: u16, uds: &[u8]) -> DiagResult {
        match ta {
            0x1301 => DiagResult::Response([&[uds[0] + 0x40][..], &uds[1..]].concat()),
            0x1801 => DiagResult::NoResponse,
            _ => DiagResult::UnknownTarget,
        }
    }
}

fn frames(out: Vec<Vec<u8>>) -> Vec<(u16, Vec<u8>)> {
    out.iter()
        .map(|f| match doip::parse(f) {
            Parsed::Frame { ptype, payload, consumed } => {
                assert_eq!(consumed, f.len());
                (ptype, payload.to_vec())
            }
            x => panic!("bad frame {x:?}"),
        })
        .collect()
}

#[test]
fn doip_header_roundtrip_and_validation() {
    let f = doip::encode(0x8001, &[1, 2, 3]);
    assert_eq!(f, [0x02, 0xFD, 0x80, 0x01, 0, 0, 0, 3, 1, 2, 3]);
    assert_eq!(doip::parse(&f), Parsed::Frame { ptype: 0x8001, payload: &[1, 2, 3], consumed: 11 });
    assert_eq!(doip::parse(&f[..9]), Parsed::Incomplete);
    assert_eq!(doip::parse(&f[..3]), Parsed::Incomplete);
    assert_eq!(doip::parse(&[0x03, 0xFC, 0, 0, 0, 0, 0, 0]), Parsed::Invalid(0x00));
    assert_eq!(doip::parse(&[0x02, 0xFD, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]), Parsed::Invalid(0x02));
    // two frames back to back
    let two = [f.clone(), f.clone()].concat();
    let Parsed::Frame { consumed, .. } = doip::parse(&two) else { panic!() };
    assert_eq!(consumed, 11);
}

#[test]
fn vehicle_identification_announces_vin_and_gateway_address() {
    let e = Entity::default();
    let r = e.handle_udp(ptype::VEHICLE_ID_REQ, &[]).unwrap();
    let Parsed::Frame { ptype: t, payload, .. } = doip::parse(&r) else { panic!() };
    assert_eq!(t, ptype::VEHICLE_ANNOUNCE);
    assert_eq!(&payload[..17], b"XSDV0PLAT00000042");
    assert_eq!(u16::from_be_bytes([payload[17], payload[18]]), 0x1000);
    assert_eq!(payload.len(), 33);
    assert!(e.handle_udp(ptype::VEHICLE_ID_REQ_VIN, b"XSDV0PLAT00000042").is_some());
    let nack = e.handle_udp(ptype::VEHICLE_ID_REQ_VIN, b"WRONGVIN000000000").unwrap();
    assert_eq!(nack[2..4], [0, 0], "unknown VIN gets a generic NACK");
}

#[test]
fn diagnostic_messages_need_routing_activation() {
    let e = Entity::default();
    let mut s = Session::default();
    let mut t = Echo;
    let diag = |sa: u16, ta: u16, uds: &[u8]| [&sa.to_be_bytes()[..], &ta.to_be_bytes(), uds].concat();
    // before activation: NACK invalid source address
    let r = frames(s.handle(&e, ptype::DIAG, &diag(0x0E80, 0x1301, &[0x22, 1, 2]), &mut t));
    assert_eq!(r[0].0, ptype::DIAG_NACK);
    assert_eq!(r[0].1[4], 0x02);
    // activation with an address outside the tester range is refused
    let bad = [&0x1234u16.to_be_bytes()[..], &[0], &[0; 4]].concat();
    let r = frames(s.handle(&e, ptype::ROUTING_REQ, &bad, &mut t));
    assert_eq!(r[0].1[4], 0x00);
    // good activation
    let good = [&0x0E80u16.to_be_bytes()[..], &[0], &[0; 4]].concat();
    let r = frames(s.handle(&e, ptype::ROUTING_REQ, &good, &mut t));
    assert_eq!((r[0].0, r[0].1[4]), (ptype::ROUTING_RES, 0x10));
    assert_eq!(&r[0].1[2..4], &0x1000u16.to_be_bytes());
    // a second tester address on the same socket is refused
    let other = [&0x0E81u16.to_be_bytes()[..], &[0], &[0; 4]].concat();
    assert_eq!(frames(s.handle(&e, ptype::ROUTING_REQ, &other, &mut t))[0].1[4], 0x02);
    // diagnostic request: ACK then response
    let r = frames(s.handle(&e, ptype::DIAG, &diag(0x0E80, 0x1301, &[0x22, 0xF1, 0x90]), &mut t));
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].0, r[0].1[4]), (ptype::DIAG_ACK, 0x00));
    assert_eq!(r[1].0, ptype::DIAG);
    assert_eq!(&r[1].1[..4], &[0x13, 0x01, 0x0E, 0x80]);
    assert_eq!(&r[1].1[4..], &[0x62, 0xF1, 0x90]);
    // no response from the ECU: ACK only. Unknown target: NACK 0x03.
    assert_eq!(frames(s.handle(&e, ptype::DIAG, &diag(0x0E80, 0x1801, &[0x3E, 0]), &mut t)).len(), 1);
    assert_eq!(frames(s.handle(&e, ptype::DIAG, &diag(0x0E80, 0x7777, &[0x3E, 0]), &mut t))[0].1[4], 0x03);
    // wrong source address after activation
    assert_eq!(frames(s.handle(&e, ptype::DIAG, &diag(0x0E81, 0x1301, &[0x3E, 0]), &mut t))[0].1[4], 0x02);
    // alive check, power mode, entity status, unknown type
    assert_eq!(frames(s.handle(&e, ptype::ALIVE_REQ, &[], &mut t))[0], (ptype::ALIVE_RES, vec![0x0E, 0x80]));
    assert_eq!(frames(s.handle(&e, ptype::POWER_REQ, &[], &mut t))[0], (ptype::POWER_RES, vec![1]));
    assert_eq!(frames(s.handle(&e, ptype::STATUS_REQ, &[], &mut t))[0].0, ptype::STATUS_RES);
    assert_eq!(frames(s.handle(&e, 0x1234, &[], &mut t))[0], (ptype::HEADER_NACK, vec![0x01]));
    // too-short diagnostic message
    assert_eq!(frames(s.handle(&e, ptype::DIAG, &[0, 0, 0], &mut t))[0], (ptype::HEADER_NACK, vec![0x04]));
}

#[test]
fn uds_through_doip_reaches_the_twin() {
    struct Twinned(Sim, UdsServer);
    impl DiagTarget for Twinned {
        fn diag(&mut self, _: u16, ta: u16, uds: &[u8]) -> DiagResult {
            let Some(c) = twin_core::spec::component_by_la(ta as u32) else { return DiagResult::UnknownTarget };
            match self.1.request(&mut self.0, c.id, uds) {
                Some(r) => DiagResult::Response(r),
                None => DiagResult::NoResponse,
            }
        }
    }
    let mut sim = Sim::new(1, 0.02);
    sim.run_ticks(500);
    let mut t = Twinned(sim, UdsServer::new(gateway::spec(), 1));
    let e = Entity::default();
    let mut s = Session::default();
    s.handle(&e, ptype::ROUTING_REQ, &[&0x0E80u16.to_be_bytes()[..], &[0], &[0; 4]].concat(), &mut t);
    let req = [&0x0E80u16.to_be_bytes()[..], &0x1301u16.to_be_bytes(), &[0x22, 0xF1, 0x90]].concat();
    let r = frames(s.handle(&e, ptype::DIAG, &req, &mut t));
    assert_eq!(&r[1].1[4..], [&[0x62, 0xF1, 0x90][..], b"XSDV0PLAT00000042"].concat().as_slice());
}

// ---------- XCP ----------

fn spec() -> std::sync::Arc<spec_model::Spec> {
    gateway::spec()
}

fn connect(x: &mut Slave, sim: &mut Sim) {
    let r = x.handle(sim, &spec(), &[0xFF, 0x00]).unwrap();
    assert_eq!(r[0], 0xFF);
    assert_eq!(r[2], 0x00, "Intel byte order, byte granularity");
    assert_eq!(r[3], xcp::MAX_CTO);
}

fn set_mta(x: &mut Slave, sim: &mut Sim, addr: u32) {
    let mut p = vec![0xF6, 0, 0, 0];
    p.extend_from_slice(&addr.to_le_bytes());
    assert_eq!(x.handle(sim, &spec(), &p).unwrap(), [0xFF]);
}

#[test]
fn xcp_udp_framing() {
    let f = xcp::frame_udp(7, &[0xFF, 0, 0]);
    assert_eq!(f, [3, 0, 7, 0, 0xFF, 0, 0]);
    assert_eq!(xcp::parse_udp(&f), Some((7, &[0xFF, 0, 0][..])));
    assert_eq!(xcp::parse_udp(&f[..5]), None);
    assert_eq!(xcp::parse_udp(&[0, 0, 1, 0]), None, "empty packets are not commands");
}

#[test]
fn xcp_is_silent_until_connected_then_handshakes() {
    let mut sim = Sim::new(1, 0.02);
    let mut x = Slave::default();
    assert_eq!(x.handle(&mut sim, &spec(), &[0xFD]), None);
    connect(&mut x, &mut sim);
    assert_eq!(x.handle(&mut sim, &spec(), &[0xFD]).unwrap()[0], 0xFF);
    assert_eq!(x.handle(&mut sim, &spec(), &[0x77]).unwrap(), [0xFE, 0x20]);
    assert_eq!(x.handle(&mut sim, &spec(), &[0xFE]).unwrap(), [0xFF]);
    assert_eq!(x.handle(&mut sim, &spec(), &[0xFD]), None);
}

#[test]
fn xcp_reads_and_writes_a_calibration_parameter_as_float32() {
    let mut sim = Sim::new(1, 0.02);
    let mut x = Slave::default();
    connect(&mut x, &mut sim);
    let p = param_def("BMS_I_DIS_MAX").unwrap();
    let r = x.handle(&mut sim, &spec(), &[&[0xF4, 4, 0, 0][..], &p.addr.to_le_bytes()].concat()).unwrap();
    assert_eq!(f32::from_le_bytes([r[1], r[2], r[3], r[4]]), 600.0);
    // DOWNLOAD at the MTA
    set_mta(&mut x, &mut sim, p.addr);
    let mut dl = vec![0xF0, 4];
    dl.extend_from_slice(&350.0f32.to_le_bytes());
    assert_eq!(x.handle(&mut sim, &spec(), &dl).unwrap(), [0xFF]);
    assert_eq!(sim.twin.p.get_by_name("BMS_I_DIS_MAX"), Some(350.0));
    // SHORT_DOWNLOAD
    let mut sd = vec![0xED, 4, 0, 0];
    sd.extend_from_slice(&p.addr.to_le_bytes());
    sd.extend_from_slice(&420.0f32.to_le_bytes());
    assert_eq!(x.handle(&mut sim, &spec(), &sd).unwrap(), [0xFF]);
    assert_eq!(sim.twin.p.get_by_name("BMS_I_DIS_MAX"), Some(420.0));
    assert!(sim.recording().commands.iter().any(|(_, c)| matches!(c, Command::Param { name, value } if name == "BMS_I_DIS_MAX" && *value == 420.0)),
        "an XCP write is a recorded command, so replays include it");
    // UPLOAD continues from the MTA
    set_mta(&mut x, &mut sim, p.addr);
    let r = x.handle(&mut sim, &spec(), &[0xF5, 4]).unwrap();
    assert_eq!(f32::from_le_bytes([r[1], r[2], r[3], r[4]]), 420.0);
}

#[test]
fn xcp_rejects_out_of_range_unmapped_and_read_only_writes_without_side_effects() {
    let mut sim = Sim::new(1, 0.02);
    let mut x = Slave::default();
    connect(&mut x, &mut sim);
    let p = param_def("VCU_V_MAX").unwrap();
    let short_dl = |addr: u32, v: f32| {
        let mut b = vec![0xED, 4, 0, 0];
        b.extend_from_slice(&addr.to_le_bytes());
        b.extend_from_slice(&v.to_le_bytes());
        b
    };
    assert_eq!(x.handle(&mut sim, &spec(), &short_dl(p.addr, 9999.0)).unwrap(), [0xFE, xcp::err::OUT_OF_RANGE]);
    assert_eq!(x.handle(&mut sim, &spec(), &short_dl(p.addr, f32::NAN)).unwrap(), [0xFE, xcp::err::OUT_OF_RANGE]);
    assert_eq!(x.handle(&mut sim, &spec(), &short_dl(0x1000_0000, 1.0)).unwrap(), [0xFE, xcp::err::ACCESS_DENIED]);
    assert_eq!(x.handle(&mut sim, &spec(), &short_dl(XCP_MEAS_BASE, 1.0)).unwrap(), [0xFE, xcp::err::WRITE_PROTECTED]);
    assert_eq!(x.handle(&mut sim, &spec(), &short_dl(p.addr + 2, 1.0)).unwrap(), [0xFE, xcp::err::ACCESS_DENIED]);
    assert_eq!(sim.twin.p.get_by_name("VCU_V_MAX"), Some(180.0));
    // A two-parameter block with one bad value changes neither.
    let q = param_def("VCU_PEDAL_GAIN").unwrap();
    assert_eq!(q.addr, p.addr + 4);
    let mut blk = vec![0xED, 8, 0, 0];
    blk.extend_from_slice(&p.addr.to_le_bytes());
    blk.extend_from_slice(&120.0f32.to_le_bytes());
    blk.extend_from_slice(&99.0f32.to_le_bytes());
    assert_eq!(x.handle(&mut sim, &spec(), &blk).unwrap(), [0xFE, xcp::err::OUT_OF_RANGE]);
    assert_eq!(sim.twin.p.get_by_name("VCU_V_MAX"), Some(180.0));
    assert_eq!(sim.recording().commands.len(), 0);
}

#[test]
fn xcp_measures_live_signals() {
    let mut sim = Sim::new(1, 0.02);
    sim.run_ticks(2000);
    let mut x = Slave::default();
    connect(&mut x, &mut sim);
    let spec = spec();
    let i = spec.signals.iter().position(|s| s.path == "Vehicle.Speed").unwrap() as u32;
    let r = x.handle(&mut sim, &spec, &[&[0xF4, 4, 0, 0][..], &(XCP_MEAS_BASE + 4 * i).to_le_bytes()].concat()).unwrap();
    let v = f32::from_le_bytes([r[1], r[2], r[3], r[4]]);
    assert!((v as f64 - sim.twin.s.v * 3.6).abs() < 1e-3 && v > 1.0, "speed over XCP {v} vs {}", sim.twin.s.v * 3.6);
}

#[test]
fn xcp_get_id_returns_the_project_name() {
    let mut sim = Sim::new(1, 0.02);
    let mut x = Slave::default();
    connect(&mut x, &mut sim);
    let r = x.handle(&mut sim, &spec(), &[0xFA, 0]).unwrap();
    let len = u32::from_le_bytes([r[4], r[5], r[6], r[7]]) as usize;
    let d = x.handle(&mut sim, &spec(), &[0xF5, len as u8]).unwrap();
    assert_eq!(&d[1..], b"SDV_PLATFORM");
}
