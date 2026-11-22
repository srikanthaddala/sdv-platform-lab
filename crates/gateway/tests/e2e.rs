//! End to end over real sockets: the gateway paced against the wall clock, driven by ordinary protocol clients.
use futures_util::{SinkExt, StreamExt};
use gateway::can::{self, Bus};
use gateway::doip::{self, ptype, Parsed};
use gateway::hub::Hub;
use gateway::net;
use gateway::secoc::{self, Rx};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_tungstenite::tungstenite::Message;

struct Lab {
    hub: Arc<Hub>,
    doip_tcp: SocketAddr,
    doip_udp: SocketAddr,
    xcp: SocketAddr,
    http: SocketAddr,
}

async fn lab(factor: f64) -> Lab {
    let hub = Hub::new(1, factor);
    let doip_tcp_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let doip_udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let xcp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let http_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l = Lab {
        hub: hub.clone(),
        doip_tcp: doip_tcp_l.local_addr().unwrap(),
        doip_udp: doip_udp.local_addr().unwrap(),
        xcp: xcp.local_addr().unwrap(),
        http: http_l.local_addr().unwrap(),
    };
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(net::serve_doip_tcp(hub.clone(), doip_tcp_l));
    tokio::spawn(net::serve_doip_udp(doip_udp));
    tokio::spawn(net::serve_xcp_udp(hub.clone(), xcp));
    tokio::spawn(net::serve_http(hub, http_l, None, false));
    l
}

fn url(l: &Lab, p: &str) -> String {
    format!("http://{}/api/v1{p}", l.http)
}

async fn get(l: &Lab, p: &str) -> Value {
    reqwest::get(url(l, p)).await.unwrap().json().await.unwrap()
}
async fn post(l: &Lab, p: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new().post(url(l, p)).json(&body).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}
async fn put(l: &Lab, p: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new().put(url(l, p)).json(&body).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}

// ---- DoIP client over TCP ----

struct Tester(TcpStream, Vec<u8>);
impl Tester {
    async fn connect(addr: SocketAddr) -> Tester {
        let mut t = Tester(TcpStream::connect(addr).await.unwrap(), vec![]);
        t.0.write_all(&doip::encode(ptype::ROUTING_REQ, &[0x0E, 0x80, 0, 0, 0, 0, 0])).await.unwrap();
        let (pt, p) = t.recv().await;
        assert_eq!((pt, p[4]), (ptype::ROUTING_RES, 0x10), "routing activation");
        t
    }
    async fn recv(&mut self) -> (u16, Vec<u8>) {
        loop {
            if let Parsed::Frame { ptype, payload, consumed } = doip::parse(&self.1) {
                let r = (ptype, payload.to_vec());
                self.1.drain(..consumed);
                return r;
            }
            let mut b = [0u8; 1024];
            let n = tokio::time::timeout(Duration::from_secs(3), self.0.read(&mut b)).await.expect("DoIP response").unwrap();
            assert!(n > 0, "connection closed");
            self.1.extend_from_slice(&b[..n]);
        }
    }
    /// UDS request to a logical address. None when the ECU stays silent (ACK only).
    async fn uds(&mut self, ta: u16, q: &[u8]) -> Option<Vec<u8>> {
        let p = [&0x0E80u16.to_be_bytes()[..], &ta.to_be_bytes(), q].concat();
        self.0.write_all(&doip::encode(ptype::DIAG, &p)).await.unwrap();
        let (pt, ack) = self.recv().await;
        match pt {
            ptype::DIAG_ACK => assert_eq!(ack[4], 0),
            ptype::DIAG_NACK => panic!("NACK {:02X?}", ack),
            x => panic!("unexpected {x:04X}"),
        }
        // A response follows immediately if there is one; otherwise nothing arrives.
        match tokio::time::timeout(Duration::from_millis(150), self.recv()).await {
            Ok((pt, d)) => {
                assert_eq!(pt, ptype::DIAG);
                assert_eq!(&d[..4], &[(ta >> 8) as u8, ta as u8, 0x0E, 0x80]);
                Some(d[4..].to_vec())
            }
            Err(_) => None,
        }
    }
}

#[tokio::test]
async fn doip_tester_reads_vin_session_security_and_dtcs() {
    let l = lab(20.0).await;
    let mut t = Tester::connect(l.doip_tcp).await;
    let r = t.uds(0x1301, &[0x22, 0xF1, 0x90]).await.unwrap();
    assert_eq!(&r[..3], &[0x62, 0xF1, 0x90]);
    assert_eq!(&r[3..], b"XSDV0PLAT00000042");
    assert_eq!(t.uds(0x1301, &[0x10, 0x03]).await.unwrap()[..2], [0x50, 0x03]);
    let seed = t.uds(0x1301, &[0x27, 1]).await.unwrap();
    let key = (u32::from_be_bytes([seed[2], seed[3], seed[4], seed[5]]) ^ 0xA5C3F00F).to_be_bytes();
    assert_eq!(t.uds(0x1301, &[&[0x27u8, 2][..], &key].concat()).await.unwrap(), [0x67, 2]);
    // live DID follows the vehicle
    let a = t.uds(0x1301, &[0x22, 0x40, 0x01]).await.unwrap();
    assert_eq!(&a[..3], &[0x62, 0x40, 0x01]);
    // unknown logical address: NACK, connection survives
    let p = [&0x0E80u16.to_be_bytes()[..], &0x7777u16.to_be_bytes(), &[0x3E, 0]].concat();
    t.0.write_all(&doip::encode(ptype::DIAG, &p)).await.unwrap();
    let (pt, d) = t.recv().await;
    assert_eq!((pt, d[4]), (ptype::DIAG_NACK, 0x03));
    // inject a fault over REST, read the DTC over DoIP
    assert_eq!(post(&l, "/command", json!({"cmd": "fault", "key": "wss", "on": true})).await.0, 200);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let r = t.uds(0x1501, &[0x19, 0x02, 0xFF]).await.unwrap();
    assert_eq!(&r[..3], &[0x59, 2, 0xFF]);
    assert_eq!(&r[3..], &[0x40 | 0x00, 0x31, 0x00, 0x09], "C0031, testFailed + confirmed");
}

#[tokio::test]
async fn doip_rejects_diagnostics_before_activation_and_garbage() {
    let l = lab(1.0).await;
    let mut s = TcpStream::connect(l.doip_tcp).await.unwrap();
    s.write_all(&doip::encode(ptype::DIAG, &[0x0E, 0x80, 0x13, 0x01, 0x3E, 0x00])).await.unwrap();
    let mut b = [0u8; 64];
    let n = s.read(&mut b).await.unwrap();
    let Parsed::Frame { ptype: pt, payload, .. } = doip::parse(&b[..n]) else { panic!() };
    assert_eq!((pt, payload[4]), (ptype::DIAG_NACK, 0x02));
    // a bad header gets a generic NACK and the connection is closed
    let mut g = TcpStream::connect(l.doip_tcp).await.unwrap();
    g.write_all(&[0x09, 0x09, 0, 0, 0, 0, 0, 0]).await.unwrap();
    let n = g.read(&mut b).await.unwrap();
    assert_eq!(&b[2..4], &[0, 0]);
    assert_eq!(b[8], 0x00, "{n} bytes: incorrect pattern");
    assert_eq!(g.read(&mut b).await.unwrap(), 0, "closed after the NACK");
}

#[tokio::test]
async fn doip_vehicle_identification_over_udp() {
    let l = lab(1.0).await;
    let c = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    c.send_to(&doip::encode(ptype::VEHICLE_ID_REQ, &[]), l.doip_udp).await.unwrap();
    let mut b = [0u8; 128];
    let (n, _) = tokio::time::timeout(Duration::from_secs(2), c.recv_from(&mut b)).await.unwrap().unwrap();
    let Parsed::Frame { ptype: pt, payload, .. } = doip::parse(&b[..n]) else { panic!() };
    assert_eq!(pt, ptype::VEHICLE_ANNOUNCE);
    assert_eq!(&payload[..17], b"XSDV0PLAT00000042");
}

// ---- XCP client over UDP ----

struct Xcp(UdpSocket, u16);
impl Xcp {
    async fn new(addr: SocketAddr) -> Xcp {
        let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        s.connect(addr).await.unwrap();
        Xcp(s, 0)
    }
    async fn cmd(&mut self, pkt: &[u8]) -> Vec<u8> {
        self.1 += 1;
        self.0.send(&gateway::xcp::frame_udp(self.1, pkt)).await.unwrap();
        let mut b = [0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(2), self.0.recv(&mut b)).await.expect("XCP response").unwrap();
        gateway::xcp::parse_udp(&b[..n]).unwrap().1.to_vec()
    }
}

#[tokio::test]
async fn xcp_calibration_write_changes_the_live_vehicle() {
    let l = lab(1.0).await;
    let mut x = Xcp::new(l.xcp).await;
    assert_eq!(x.cmd(&[0xFF, 0]).await[0], 0xFF);
    let before = get(&l, "/impact").await;
    let t0 = before[0]["value"].as_f64().unwrap();
    // BMS_I_DIS_MAX is the first characteristic at 0x80010000: halve the discharge current limit
    let mut w = vec![0xED, 4, 0, 0];
    w.extend_from_slice(&0x8001_0000u32.to_le_bytes());
    w.extend_from_slice(&300.0f32.to_le_bytes());
    assert_eq!(x.cmd(&w).await, [0xFF]);
    let params = get(&l, "/params").await;
    assert_eq!(params[0]["name"], "BMS_I_DIS_MAX");
    assert_eq!(params[0]["value"], 300.0);
    let after = get(&l, "/impact").await;
    assert!(after[0]["value"].as_f64().unwrap() > t0 + 1.0, "0-100 time must get slower: {t0} -> {}", after[0]["value"]);
    // out of range is refused and changes nothing
    let mut bad = vec![0xED, 4, 0, 0];
    bad.extend_from_slice(&0x8001_0000u32.to_le_bytes());
    bad.extend_from_slice(&5000.0f32.to_le_bytes());
    assert_eq!(x.cmd(&bad).await, [0xFE, 0x22]);
    assert_eq!(get(&l, "/params").await[0]["value"], 300.0);
}

// ---- REST + WebSocket ----

#[tokio::test]
async fn rest_exposes_signals_params_scenarios_and_validates_input() {
    let l = lab(10.0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let s = get(&l, "/signals").await;
    assert!(s["Vehicle.Speed"].is_number() && s["Vehicle.Powertrain.TractionBattery.CurrentVoltage"].as_f64().unwrap() > 300.0);
    assert!(s["Vehicle.Private.VCU.ActiveLimiter"].is_string());
    assert_eq!(put(&l, "/params/VCU_V_MAX", json!({"value": 9999})).await.0, 400);
    assert_eq!(put(&l, "/params/NOPE", json!({"value": 1})).await.0, 400);
    assert_eq!(put(&l, "/params/VCU_V_MAX", json!({"value": 120})).await.0, 200);
    assert_eq!(get(&l, "/params").await.as_array().unwrap().iter().find(|p| p["name"] == "VCU_V_MAX").unwrap()["value"], 120.0);
    assert_eq!(post(&l, "/command", json!({"cmd": "fault", "key": "nope", "on": true})).await.0, 400);
    assert_eq!(post(&l, "/attack/nope", json!({})).await.0, 400);
    assert_eq!(post(&l, "/uds", json!({"ecu": "nope", "hex": "22F190"})).await.0, 400);
    assert_eq!(post(&l, "/uds", json!({"ecu": "bms", "hex": "zz"})).await.0, 400);
    let (c, r) = post(&l, "/uds", json!({"ecu": "bms", "hex": "22 F1 90"})).await;
    assert_eq!(c, 200);
    assert!(r["meaning"].as_str().unwrap().contains("XSDV0PLAT00000042"));
    assert_eq!(get(&l, "/scenarios").await.as_array().unwrap().len(), 10);
    assert_eq!(post(&l, "/scenarios/nope/run", json!({})).await.0, 400);
}

#[tokio::test]
async fn a_live_session_replays_bit_exactly_from_its_recording() {
    // Commands arrive over XCP, UDS-adjacent REST and the WebSocket while the clock runs; the recording must still replay.
    let l = lab(200.0).await;
    let mut x = Xcp::new(l.xcp).await;
    x.cmd(&[0xFF, 0]).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut w = vec![0xED, 4, 0, 0];
    w.extend_from_slice(&0x8001_0010u32.to_le_bytes()); // VCU_V_MAX region (index 4 = MCUF_TQ_MAX)
    w.extend_from_slice(&200.0f32.to_le_bytes());
    x.cmd(&w).await;
    post(&l, "/command", json!({"cmd": "fault", "key": "wss", "on": true})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    post(&l, "/command", json!({"cmd": "set_mode", "mode": "launch"})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", l.http)).await.unwrap();
    ws.send(Message::Text(json!({"cmd": "fault", "key": "cell_hot", "on": true}).to_string().into())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rec = l.hub.recording();
    assert!(rec.commands.len() >= 4, "{:?}", rec.commands);
    assert!(rec.ticks > 1000);
    assert_eq!(twin_sim::replay(&rec).unwrap(), rec.final_hash);
}

#[tokio::test]
async fn websocket_streams_state_and_accepts_commands_and_uds() {
    let l = lab(20.0).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", l.http)).await.unwrap();
    async fn next_state(ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>) -> Value {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.expect("ws message").unwrap().unwrap();
            if let Message::Text(t) = m {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "state" {
                    return v;
                }
            }
        }
    }
    let a = next_state(&mut ws).await;
    let b = {
        tokio::time::sleep(Duration::from_millis(300)).await;
        next_state(&mut ws).await
    };
    assert!(b["t"].as_f64().unwrap() > a["t"].as_f64().unwrap(), "virtual time advances");
    assert!(b["signals"]["Vehicle.Speed"].is_number());
    ws.send(Message::Text(json!({"cmd": "set_mode", "mode": "charge"}).to_string().into())).await.unwrap();
    ws.send(Message::Text(json!({"cmd": "uds", "ecu": "gw", "hex": "22 F1 90"}).to_string().into())).await.unwrap();
    let mut got_uds = false;
    let mut mode = Value::Null;
    for _ in 0..40 {
        let m = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.unwrap().unwrap().unwrap();
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["type"] == "uds" {
                got_uds = v["response"].as_str().unwrap().starts_with("62 F1 90");
            }
            if v["type"] == "state" {
                mode = v["mode"].clone();
            }
            if got_uds && mode == "charge" {
                break;
            }
        }
    }
    assert!(got_uds && mode == "charge", "uds={got_uds} mode={mode}");
}

// ---- attacks and link protection ----

#[tokio::test]
async fn attacks_are_stopped_by_protection_and_land_without_it() {
    let l = lab(1.0).await;
    let (_, o) = post(&l, "/attack/spoof_torque", json!({})).await;
    assert_eq!((o["landed"].clone(), o["blocked_by"].clone()), (json!(false), json!("gw-zcr")));
    let (_, o) = post(&l, "/attack/replay_bms", json!({})).await;
    assert_eq!((o["landed"].clone(), o["blocked_by"].clone()), (json!(false), json!("zcr-bms")));
    assert_eq!(put(&l, "/links/gw-zcr", json!({"on": false})).await.0, 200);
    assert_eq!(put(&l, "/links/zcr-mcur", json!({"on": false})).await.0, 200);
    assert_eq!(put(&l, "/links/zcr-bms", json!({"on": false})).await.0, 200);
    let (_, o) = post(&l, "/attack/spoof_torque", json!({})).await;
    assert_eq!((o["landed"].clone(), o["detected"].clone()), (json!(true), json!(true)));
    let (_, o) = post(&l, "/attack/replay_bms", json!({})).await;
    assert_eq!((o["landed"].clone(), o["detected"].clone()), (json!(true), json!(true)), "IDS sensitivity 3 flags the SOC jump");
    put(&l, "/params/HPC_IDS_SENS", json!({"value": 1})).await;
    let (_, o) = post(&l, "/attack/replay_bms", json!({})).await;
    assert_eq!((o["landed"].clone(), o["detected"].clone()), (json!(true), json!(false)), "low sensitivity misses it");
    // flood: default limit 2000 < 5000 is throttled, raising it above lets the flood saturate the HPC
    let (_, o) = post(&l, "/attack/discovery_flood", json!({})).await;
    assert_eq!(o["landed"], json!(false));
    put(&l, "/params/GW_RATE_LIMIT", json!({"value": 10000})).await;
    let (_, o) = post(&l, "/attack/discovery_flood", json!({})).await;
    assert_eq!(o["landed"], json!(true));
    let snap = get(&l, "/snapshot").await;
    assert!(snap["state"]["flood"].as_f64().unwrap() > 0.0 || snap["signals"]["Vehicle.Private.HPC.CpuLoad"].as_f64().unwrap() > 90.0);
    let links = snap["links"].as_array().unwrap();
    assert!(links.iter().find(|x| x["id"] == "gw-zcr").unwrap()["rejected"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn brute_forcing_security_access_over_doip_locks_the_ecu_and_alerts() {
    let l = lab(1.0).await;
    let mut t = Tester::connect(l.doip_tcp).await;
    t.uds(0x1000, &[0x10, 0x03]).await.unwrap();
    for _ in 0..3 {
        let seed = t.uds(0x1000, &[0x27, 1]).await.unwrap();
        assert_eq!(seed[0], 0x67);
        let r = t.uds(0x1000, &[0x27, 2, 0, 0, 0, 1]).await.unwrap();
        assert_eq!(r[0], 0x7F);
    }
    let r = t.uds(0x1000, &[0x27, 1]).await.unwrap();
    assert_eq!(r, [0x7F, 0x27, 0x37], "locked out");
    let snap = get(&l, "/snapshot").await;
    assert!(snap["events"].as_array().unwrap().iter().any(|e| e["msg"].as_str().unwrap().contains("Repeated invalid SecurityAccess")));
}

// ---- CAN-FD ----

struct Capture(Arc<Mutex<Vec<(u32, Vec<u8>)>>>);
impl Bus for Capture {
    fn send(&mut self, id: u32, data: &[u8]) -> std::io::Result<()> {
        self.0.lock().unwrap().push((id, data.to_vec()));
        Ok(())
    }
}

#[tokio::test]
async fn can_frames_are_cyclic_authenticated_and_stop_with_the_rear_link() {
    let l = lab(20.0).await;
    let frames = Arc::new(Mutex::new(vec![]));
    tokio::spawn(net::run_can_tx(l.hub.clone(), Box::new(Capture(frames.clone()))));
    tokio::time::sleep(Duration::from_millis(700)).await;
    let spec = gateway::spec();
    let (n_bms, mut rx) = {
        let f = frames.lock().unwrap();
        let m = spec.can_messages.iter().find(|m| m.name == "BMS_Status").unwrap();
        let mut rx = Rx::new(m.id as u16, secoc::DEMO_KEY);
        let mut n = 0;
        for (id, data) in f.iter().filter(|(id, _)| *id == m.id) {
            assert_eq!(*id, 0x1A0);
            assert!(can::FD_LENGTHS.contains(&data.len()));
            rx.verify(&data[..can::payload_len(m) + secoc::OVERHEAD]).expect("authentic and fresh");
            n += 1;
        }
        (n, rx)
    };
    // 700 ms wall at 20x = 14 s of vehicle time at 100 ms cycle: about 140 frames, allow for scheduling slack
    assert!((60..=160).contains(&n_bms), "{n_bms} BMS frames");
    assert_eq!(rx.rejected, 0);
    let ids: std::collections::BTreeSet<u32> = frames.lock().unwrap().iter().map(|(i, _)| *i).collect();
    assert_eq!(ids.len(), spec.can_messages.iter().filter(|m| m.direction == "tx").count(), "every transmitted message is sent");
    // rear link down: BMS and charger frames stop, front frames continue
    post(&l, "/command", json!({"cmd": "fault", "key": "link_r", "on": true})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = frames.lock().unwrap().len();
    frames.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = frames.lock().unwrap().clone();
    assert!(before > 0 && !after.is_empty());
    assert!(!after.iter().any(|(id, _)| *id == 0x1A0 || *id == 0x3B0), "rear-zone frames must stop");
    assert!(after.iter().any(|(id, _)| *id == 0x0C8), "front-zone frames continue");
    let _ = &mut rx;
}
