//! Recording: PCAP-NG structure and checksums, MDF4 layout, and an end-to-end recording through the REST API.
//! (Independently checked once with Wireshark's tshark and with asammdf; see docs/STATUS.md.)
use gateway::capture::{Mdf, MdfChannel, Pcap};
use gateway::doip::{self, ptype};
use gateway::hub::Hub;
use gateway::net;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

/// Walk the blocks; returns (block type, body) pairs and checks every length field.
fn blocks(b: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let kind = u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        assert_eq!(len % 4, 0, "block length is a multiple of 4");
        let tail = u32::from_le_bytes(b[i + len - 4..i + len].try_into().unwrap()) as usize;
        assert_eq!(len, tail, "trailing length matches");
        out.push((kind, b[i + 8..i + len - 4].to_vec()));
        i += len;
    }
    assert_eq!(i, b.len());
    out
}

fn ones_sum(d: &[u8]) -> u16 {
    let mut s = 0u32;
    for c in d.chunks(2) {
        s += u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32;
    }
    while s > 0xFFFF {
        s = (s & 0xFFFF) + (s >> 16);
    }
    s as u16
}

#[test]
fn pcapng_is_well_formed_with_valid_ip_and_tcp_checksums() {
    let mut p = Pcap::new();
    p.can_fd(0.5, 0x1A0, &[1; 12]);
    p.udp(1.0, ([10, 0, 0, 10], 30509), ([10, 0, 0, 30], 30509), &[9; 22]);
    p.tcp(2.0, ([10, 0, 9, 1], 50000), ([10, 0, 0, 1], 13400), &doip::encode(ptype::DIAG, &[0x0E, 0x80, 0x13, 0x01, 0x22, 0xF1, 0x90]));
    p.gptp(3.0, 0x8, 7, gateway::capture::GPTP_CLOCK_ID, 3.0);
    let bl = blocks(p.bytes());
    assert_eq!(bl[0].0, 0x0A0D0D0A);
    assert_eq!(bl.iter().filter(|(k, _)| *k == 1).count(), 3, "three interfaces");
    let epb: Vec<_> = bl.iter().filter(|(k, _)| *k == 6).collect();
    assert_eq!(epb.len(), 4);
    let ts = |b: &Vec<u8>| ((u32::from_le_bytes(b[4..8].try_into().unwrap()) as u64) << 32) | u32::from_le_bytes(b[8..12].try_into().unwrap()) as u64;
    assert_eq!(ts(&epb[0].1), 500_000, "microsecond vehicle-time stamps");
    // IPv4 header checksum and TCP checksum verify
    let tcp_pkt = &epb[2].1;
    let caplen = u32::from_le_bytes(tcp_pkt[12..16].try_into().unwrap()) as usize;
    let ip = &tcp_pkt[20..20 + caplen];
    assert_eq!(ones_sum(&ip[..20]), 0xFFFF, "IPv4 header checksum");
    let seg = &ip[20..];
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&ip[12..20]);
    pseudo.extend_from_slice(&[0, 6]);
    pseudo.extend_from_slice(&(seg.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(seg);
    assert_eq!(ones_sum(&pseudo), 0xFFFF, "TCP checksum");
    assert_eq!(p.packets, 4);
}

#[test]
fn mdf4_layout_links_resolve_and_records_are_complete() {
    let mut m = Mdf::new(vec![MdfChannel { name: "a".into(), unit: "V".into() }, MdfChannel { name: "b".into(), unit: "".into() }], 0);
    for i in 0..10 {
        m.record(i as f64 * 0.1, &[i as f64, -1.0]);
    }
    let b = m.to_bytes();
    assert_eq!(&b[..8], b"MDF     ");
    assert_eq!(u16::from_le_bytes([b[28], b[29]]), 410);
    // follow HD -> DG -> CG -> CN chain and the DT block
    let link = |at: usize, i: usize| u64::from_le_bytes(b[at + 24 + 8 * i..at + 32 + 8 * i].try_into().unwrap()) as usize;
    assert_eq!(&b[64..68], b"##HD");
    let dg = link(64, 0);
    assert_eq!(&b[dg..dg + 4], b"##DG");
    assert_eq!(&b[link(64, 1)..link(64, 1) + 4], b"##FH");
    let cg = link(dg, 1);
    assert_eq!(&b[cg..cg + 4], b"##CG");
    let mut cn = link(cg, 1);
    let mut n = 0;
    while cn != 0 {
        assert_eq!(&b[cn..cn + 4], b"##CN");
        n += 1;
        cn = link(cn, 0);
    }
    assert_eq!(n, 3, "time master plus two channels");
    let dt = link(dg, 2);
    assert_eq!(&b[dt..dt + 4], b"##DT");
    let dt_len = u64::from_le_bytes(b[dt + 8..dt + 16].try_into().unwrap()) as usize;
    assert_eq!(dt_len - 24, 10 * 3 * 8, "ten records of three float64");
    assert_eq!(dt + dt_len, b.len());
}

struct Capture(Arc<Mutex<Vec<(u32, Vec<u8>)>>>);
impl gateway::can::Bus for Capture {
    fn send(&mut self, id: u32, data: &[u8]) -> std::io::Result<()> {
        self.0.lock().unwrap().push((id, data.to_vec()));
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recording_through_the_api_contains_every_protocol_and_the_signals() {
    let hub = Hub::new(1, 10.0);
    let doip_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let xcp_s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let http_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (doip_a, xcp_a, http_a) = (doip_l.local_addr().unwrap(), xcp_s.local_addr().unwrap(), http_l.local_addr().unwrap());
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(net::serve_doip_tcp(hub.clone(), doip_l));
    tokio::spawn(net::serve_xcp_udp(hub.clone(), xcp_s));
    tokio::spawn(net::serve_http(hub.clone(), http_l, None, false));
    tokio::spawn(net::run_can_tx(hub.clone(), Box::new(Capture(Arc::default()))));
    let api = |p: &str| format!("http://{http_a}/api/v1{p}");
    let c = reqwest::Client::new();
    c.post(api("/record/start")).send().await.unwrap();
    // DoIP + UDS
    let mut s = TcpStream::connect(doip_a).await.unwrap();
    s.write_all(&doip::encode(ptype::ROUTING_REQ, &[0x0E, 0x80, 0, 0, 0, 0, 0])).await.unwrap();
    s.write_all(&doip::encode(ptype::DIAG, &[0x0E, 0x80, 0x13, 0x01, 0x22, 0xF1, 0x90])).await.unwrap();
    let mut buf = [0u8; 256];
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = s.read(&mut buf).await;
    // XCP
    let u = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    u.send_to(&gateway::xcp::frame_udp(1, &[0xFF, 0]), xcp_a).await.unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(1), u.recv(&mut buf)).await;
    tokio::time::sleep(Duration::from_millis(500)).await; // 5 s of vehicle time
    let stop: serde_json::Value = c.post(api("/record/stop")).send().await.unwrap().json().await.unwrap();
    assert!(stop["packets"].as_u64().unwrap() > 50 && stop["mdf_records"].as_u64().unwrap() >= 40, "{stop}");
    let pcap = c.get(api("/record/pcapng")).send().await.unwrap().bytes().await.unwrap();
    let mdf = c.get(api("/record/mdf4")).send().await.unwrap().bytes().await.unwrap();
    let bl = blocks(&pcap);
    let per_iface = |n: u32| bl.iter().filter(|(k, b)| *k == 6 && u32::from_le_bytes(b[0..4].try_into().unwrap()) == n).count();
    assert!(per_iface(0) >= 30, "gPTP Sync/Follow_Up at 8 Hz");
    assert!(per_iface(1) >= 100, "CAN-FD frames");
    assert!(per_iface(2) >= 4, "DoIP and XCP over IP");
    assert_eq!(&mdf[..8], b"MDF     ");
    // vehicle-time stamps never go backwards
    let mut last = 0u64;
    for (_, b) in bl.iter().filter(|(k, _)| *k == 6) {
        let t = ((u32::from_le_bytes(b[4..8].try_into().unwrap()) as u64) << 32) | u32::from_le_bytes(b[8..12].try_into().unwrap()) as u64;
        assert!(t + 200_000 >= last, "timestamps roughly ordered");
        last = last.max(t);
    }
    std::fs::write(std::env::temp_dir().join("sdv-e2e.pcapng"), &pcap).unwrap();
    std::fs::write(std::env::temp_dir().join("sdv-e2e.mf4"), &mdf).unwrap();
}
