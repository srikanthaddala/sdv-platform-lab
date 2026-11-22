//! Writes a sample PCAP-NG and MDF4 from a short drive, for checking the files with external tools.
//!   cargo run -p gateway --example capture_demo -- /tmp/out
use gateway::capture::{addr_of, Mdf, MdfChannel, Pcap};
use gateway::{can, doip, secoc, someip, xcp};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "/tmp".into());
    let spec = gateway::spec();
    let mut tw = twin_core::Twin::new(1);
    let mut pcap = Pcap::new();
    let sigs: Vec<_> = spec.signals.iter().filter(|s| s.dtype != "string").collect();
    let mut mdf = Mdf::new(sigs.iter().map(|s| MdfChannel { name: s.path.clone(), unit: s.unit.clone() }).collect(), 1_795_000_000_000_000_000);
    let bms = spec.can_messages.iter().find(|m| m.name == "BMS_Status").unwrap();
    let mut tx = secoc::Tx::new(bms.id as u16, secoc::DEMO_KEY);
    let clock = [0x02, 0x5D, 0x63, 0xFF, 0xFE, 0x00, 0x00, 0x01];
    for i in 0..1000u32 {
        tw.step(0.02);
        let t = tw.s.t;
        if i % 5 == 0 {
            pcap.can_fd(t, bms.id, &can::pad(tx.protect(&can::encode(bms, &tw))));
            let v: Vec<f64> = sigs.iter().map(|s| tw.numeric(&s.source).unwrap_or(f64::NAN)).collect();
            mdf.record(t, &v);
        }
        if i % 25 == 0 {
            let p = someip::encode(&someip::Header { service: 0x1701, method: 0x8001, client: 0, session: (i / 25) as u16 + 1, protocol_version: 1, interface_version: 1, message_type: someip::mtype::NOTIFICATION, return_code: 0 }, &[0, 100, 0, 0, 0, 10]);
            pcap.udp(t, (addr_of("hpc"), 30509), (addr_of("tcu"), 30509), &p);
            pcap.gptp(t, 0x0, (i / 25) as u16, clock, t);
            pcap.gptp(t, 0x8, (i / 25) as u16, clock, t);
        }
    }
    let req = doip::encode(doip::ptype::DIAG, &[0x0E, 0x80, 0x13, 0x01, 0x22, 0xF1, 0x90]);
    pcap.tcp(20.0, (addr_of("tester"), 50000), (addr_of("gw"), 13400), &req);
    let resp = doip::encode(doip::ptype::DIAG, &[0x13, 0x01, 0x0E, 0x80, 0x62, 0xF1, 0x90, b'X', b'S']);
    pcap.tcp(20.01, (addr_of("gw"), 13400), (addr_of("tester"), 50000), &resp);
    pcap.udp(20.02, (addr_of("tester"), 50001), (addr_of("gw"), 5555), &xcp::frame_udp(1, &[0xFF, 0x00]));
    std::fs::write(format!("{dir}/demo.pcapng"), pcap.bytes()).unwrap();
    std::fs::write(format!("{dir}/demo.mf4"), mdf.to_bytes()).unwrap();
    println!("{} packets, {} MDF records ({} channels)", pcap.packets, mdf.count, sigs.len());
}
