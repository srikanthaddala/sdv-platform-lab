//! SOME/IP over real UDP sockets: discovery, subscription, live events, and a network torque injection that the link
//! protection blocks and that reaches the motor when protection is off.
use gateway::hub::Hub;
use gateway::net;
use gateway::someip::{self, entry, mtype, Entry, Header};
use std::time::Duration;
use tokio::net::UdpSocket;

async fn recv(s: &UdpSocket) -> Option<Vec<u8>> {
    let mut b = [0u8; 2048];
    match tokio::time::timeout(Duration::from_secs(3), s.recv(&mut b)).await {
        Ok(Ok(n)) => Some(b[..n].to_vec()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discover_subscribe_receive_and_inject_over_udp() {
    let hub = Hub::new(1, 20.0);
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    let data = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let sd = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (data_addr, sd_addr) = (data.local_addr().unwrap(), sd.local_addr().unwrap());
    // The client listens where offers go (unicast here instead of the multicast group).
    let client_sd = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client_ev = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    tokio::spawn(net::serve_someip(hub.clone(), data, sd, client_sd.local_addr().unwrap(), data_addr));

    // 1. an offer arrives, naming the service endpoint
    let offer = recv(&client_sd).await.expect("offer");
    let (_, p) = someip::decode(&offer).unwrap();
    let ents = someip::parse_sd(p).unwrap();
    assert!(ents.iter().any(|e| e.service == 0x1701 && e.kind == entry::OFFER_SERVICE && e.endpoint == Some(data_addr)));

    // 2. subscribe to VehicleDynamics, events come to our event socket
    let sub = someip::sd_message(1, &[Entry { kind: entry::SUBSCRIBE, service: 0x1701, instance: 1, major: 1, ttl: 5, eventgroup_or_minor: 1, endpoint: Some(client_ev.local_addr().unwrap()) }]);
    client_sd.send_to(&sub, sd_addr).await.unwrap();
    let mut got_ack = false;
    for _ in 0..5 {
        let m = recv(&client_sd).await.expect("sd traffic");
        let (_, p) = someip::decode(&m).unwrap();
        if someip::parse_sd(p).unwrap().iter().any(|e| e.kind == entry::SUBSCRIBE_ACK && e.ttl > 0) {
            got_ack = true;
            break;
        }
    }
    assert!(got_ack, "subscription acknowledged");
    tokio::time::sleep(Duration::from_millis(600)).await; // 12 s of vehicle time: past the standstill at the start of the cycle
    let mut speeds = Vec::new();
    let until = tokio::time::Instant::now() + Duration::from_millis(800);
    while tokio::time::Instant::now() < until {
        let m = recv(&client_ev).await.expect("event");
        let (h, p) = someip::decode(&m).unwrap();
        assert_eq!((h.service, h.method, h.message_type), (0x1701, 0x8001, mtype::NOTIFICATION));
        speeds.push(u16::from_be_bytes([p[0], p[1]]) as f64 * 0.01);
    }
    assert!(speeds.iter().any(|v| *v > 0.0), "the vehicle is driving its cycle: {speeds:?}");

    // 3. inject a 450 Nm rear torque request with no SecOC tag: dropped while the link is protected
    hub.command(twin_sim::Command::SetMode { mode: twin_core::Mode::Manual }).unwrap();
    hub.command(twin_sim::Command::Drive { thr: 0.0, brk: 0.0, steer: 0.0 }).unwrap();
    let mut body = vec![0u8; 4];
    body[2..4].copy_from_slice(&4500i16.to_be_bytes());
    let req = someip::encode(&Header { service: 0x1201, method: 1, client: 0x0120, session: 1, protocol_version: 1, interface_version: 1, message_type: mtype::REQUEST_NO_RETURN, return_code: 0 }, &body);
    let attacker = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    attacker.send_to(&req, data_addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    {
        let g = hub.lock();
        assert!(g.sim.twin.s.t_r < 1.0, "no torque from a forged request");
        assert!(!g.sim.recording().commands.iter().any(|(_, c)| matches!(c, twin_sim::Command::InjectedTorque { .. })));
        assert!(g.links.get("gw-zcr").unwrap().rejected >= 1);
    }
    // 4. protection off: the same packet reaches the rear motor
    assert!(hub.set_link("gw-zcr", false));
    attacker.send_to(&req, data_addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let g = hub.lock();
    // The torque lasts 1.5 s of vehicle time (75 ms of wall time at 20x), so check what it left behind: the recorded
    // command, which replays it exactly, and the request value the motor followed.
    assert!(g.sim.recording().commands.iter().any(|(_, c)| *c == twin_sim::Command::InjectedTorque { nm: 450.0 }), "injection recorded");
    assert_eq!(g.sim.twin.s.spoof_nm, 450.0);
    assert!(g.sim.twin.events.iter().any(|e| e.msg.contains("over SOME/IP")));
}
