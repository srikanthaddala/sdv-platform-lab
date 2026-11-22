//! Async transports. Each `serve_*` takes an already-bound socket so callers (and tests) choose the address, and
//! returns only on an unrecoverable socket error.
use crate::can::{self, Bus};
use crate::doip::{self, Entity, Parsed, Session};
use crate::hub::{Hub, HubDiag};
use crate::secoc::{self, Tx};
use crate::security::Attack;
use crate::xcp;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use twin_core::spec::VIN;
use twin_sim::{Command, Scenario};

// ---------- DoIP ----------

pub async fn serve_doip_tcp(hub: Arc<Hub>, listener: TcpListener) -> io::Result<()> {
    loop {
        let (sock, _) = listener.accept().await?;
        tokio::spawn(doip_connection(hub.clone(), sock));
    }
}

/// DoIP over TLS (ISO 13400-2:2019, port 3496). With a client CA configured, testers must present a certificate.
pub async fn serve_doip_tls(hub: Arc<Hub>, listener: TcpListener, config: Arc<tokio_rustls::rustls::ServerConfig>) -> io::Result<()> {
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    loop {
        let (sock, _) = listener.accept().await?;
        let (hub, acceptor) = (hub.clone(), acceptor.clone());
        tokio::spawn(async move {
            // A failed handshake (wrong CA, no client certificate) just drops the connection.
            if let Ok(tls) = acceptor.accept(sock).await {
                doip_connection(hub, tls).await;
            }
        });
    }
}

/// One DoIP connection, over any byte stream.
async fn doip_connection<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(hub: Arc<Hub>, mut sock: S) {
    use crate::capture::addr_of;
    let rec = hub.clone();
    let (tester, gw) = ((addr_of("tester"), 50000u16), (addr_of("gw"), 13400u16));
    let entity = Entity::default();
    let mut session = Session::default();
    let mut target = HubDiag(hub);
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match sock.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
        loop {
            let (out, consumed) = match doip::parse(&buf) {
                Parsed::Incomplete => break,
                Parsed::Invalid(code) => (vec![doip::encode(doip::ptype::HEADER_NACK, &[code])], usize::MAX),
                Parsed::Frame { ptype, payload, consumed } => {
                    let raw = buf[..consumed].to_vec();
                    rec.capture_with(|p, t| p.tcp(t, tester, gw, &raw));
                    (session.handle(&entity, ptype, payload, &mut target), consumed)
                }
            };
            for f in &out {
                rec.capture_with(|p, t| p.tcp(t, gw, tester, f));
            }
            for f in out {
                if sock.write_all(&f).await.is_err() {
                    return;
                }
            }
            let _ = sock.flush().await;
            if consumed == usize::MAX {
                let _ = sock.shutdown().await;
                return; // invalid header: NACK sent, close the connection as ISO 13400 requires
            }
            buf.drain(..consumed);
        }
    }
}

pub async fn serve_doip_udp(sock: UdpSocket) -> io::Result<()> {
    let entity = Entity::default();
    let mut buf = [0u8; 1024];
    // Announce at start-up so passive listeners learn the entity (a real entity sends three).
    loop {
        let (n, peer) = sock.recv_from(&mut buf).await?;
        if let Parsed::Frame { ptype, payload, .. } = doip::parse(&buf[..n]) {
            if let Some(r) = entity.handle_udp(ptype, payload) {
                let _ = sock.send_to(&r, peer).await;
            }
        }
    }
}

// ---------- XCP on UDP ----------

pub async fn serve_xcp_udp(hub: Arc<Hub>, sock: UdpSocket) -> io::Result<()> {
    let mut buf = [0u8; 2048];
    let mut ctr: u16 = 0;
    loop {
        let (n, peer) = sock.recv_from(&mut buf).await?;
        let me = crate::capture::v4(sock.local_addr()?);
        let req = buf[..n].to_vec();
        hub.capture_with(|p, t| p.udp(t, crate::capture::v4(peer), me, &req));
        if let Some((_, pkt)) = xcp::parse_udp(&buf[..n]) {
            if let Some(resp) = hub.xcp(pkt) {
                ctr = ctr.wrapping_add(1);
                let out = xcp::frame_udp(ctr, &resp);
                hub.capture_with(|p, t| p.udp(t, me, crate::capture::v4(peer), &out));
                let _ = sock.send_to(&out, peer).await;
            }
        }
    }
}

// ---------- HTTP: REST + WebSocket + static files ----------

pub fn router(hub: Arc<Hub>, static_dir: Option<std::path::PathBuf>, dev: bool) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route("/signals", get(|State(h): State<Arc<Hub>>| async move { Json(h.signals_json()) }))
        .route("/snapshot", get(|State(h): State<Arc<Hub>>| async move { Json(h.snapshot()) }))
        .route("/params", get(|State(h): State<Arc<Hub>>| async move { Json(h.params_json()) }))
        .route("/params/{name}", put(put_param))
        .route("/impact", get(|State(h): State<Arc<Hub>>| async move { Json(h.impact_json()) }))
        .route("/dtcs", get(|State(h): State<Arc<Hub>>| async move { Json(json!(h.lock().sim.twin.dtcs)) }))
        .route("/command", post(post_command))
        .route("/uds", post(post_uds))
        .route("/attack/{kind}", post(post_attack))
        .route("/links/{id}", put(put_link))
        .route("/scenarios", get(|| async { Json(json!(Scenario::builtin_names().iter().map(|n| {
            let s = Scenario::builtin(n).unwrap();
            json!({"name": s.name, "seconds": s.seconds, "description": s.description})
        }).collect::<Vec<_>>())) }))
        .route("/scenarios/{name}/run", post(run_scenario))
        .route("/reset", post(|State(h): State<Arc<Hub>>| async move { h.reset(); Json(json!({"ok": true})) }))
        .route("/recording", get(|State(h): State<Arc<Hub>>| async move { Json(h.recording()) }))
        .route("/record", get(record_status))
        .route("/record/start", post(|State(h): State<Arc<Hub>>| async move { h.start_capture(); Json(json!({"recording": true})) }))
        .route("/record/stop", post(|State(h): State<Arc<Hub>>| async move {
            match h.stop_capture() {
                Some((packets, records)) => Json(json!({"recording": false, "packets": packets, "mdf_records": records})),
                None => Json(json!({"recording": false, "error": "no recording in progress"})),
            }
        }))
        .route("/record/pcapng", get(|State(h): State<Arc<Hub>>| async move { download(h.last_capture().map(|c| c.0), "application/vnd.tcpdump.pcap", "sdv-lab.pcapng") }))
        .route("/record/mdf4", get(|State(h): State<Arc<Hub>>| async move { download(h.last_capture().map(|c| c.1), "application/octet-stream", "sdv-lab.mf4") }));
    let api = if dev {
        // Development aid: an endpoint that answers after N ms, so a headless browser screenshot can wait for page start-up.
        api.route("/dev/delay/{ms}", get(|Path(ms): Path<u64>| async move {
            tokio::time::sleep(Duration::from_millis(ms.min(15_000))).await;
            "ok"
        }))
    } else {
        api
    };
    let mut app = Router::new().nest("/api/v1", api).route("/ws", get(ws_handler)).with_state(hub);
    if let Some(dir) = static_dir {
        app = app.fallback_service(tower_http::services::ServeDir::new(dir));
    }
    app.layer(tower_http::cors::CorsLayer::permissive())
}

pub async fn serve_http(hub: Arc<Hub>, listener: TcpListener, static_dir: Option<std::path::PathBuf>, dev: bool) -> io::Result<()> {
    axum::serve(listener, router(hub, static_dir, dev)).await
}

type Res = (StatusCode, Json<Value>);
fn bad(msg: impl ToString) -> Res {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg.to_string()})))
}
fn ok(v: Value) -> Res {
    (StatusCode::OK, Json(v))
}

async fn status(State(h): State<Arc<Hub>>) -> Json<Value> {
    let g = h.lock();
    Json(json!({
        "vin": VIN, "t": g.sim.time(), "tick": g.sim.tick, "factor": g.factor, "paused": g.paused,
        "mode": g.sim.twin.mode, "scenario": g.scenario, "hash": format!("{:016x}", g.sim.twin.state_hash()),
    }))
}

#[derive(Deserialize)]
struct ParamBody {
    value: f64,
}

async fn put_param(State(h): State<Arc<Hub>>, Path(name): Path<String>, Json(b): Json<ParamBody>) -> Res {
    match h.command(Command::Param { name: name.clone(), value: b.value }) {
        Ok(()) => ok(json!({"name": name, "value": b.value})),
        Err(e) => bad(format!("{e:?}")),
    }
}

async fn post_command(State(h): State<Arc<Hub>>, Json(c): Json<Command>) -> Res {
    match h.command(c) {
        Ok(()) => ok(json!({"ok": true})),
        Err(e) => bad(format!("{e:?}")),
    }
}

#[derive(Deserialize)]
struct UdsBody {
    ecu: String,
    hex: String,
}

fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let c: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if c.len() % 2 != 0 || c.is_empty() {
        return None;
    }
    (0..c.len()).step_by(2).map(|i| u8::from_str_radix(&c[i..i + 2], 16).ok()).collect()
}
fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

async fn post_uds(State(h): State<Arc<Hub>>, Json(b): Json<UdsBody>) -> Res {
    let Some(q) = parse_hex(&b.hex) else { return bad("hex payload expected") };
    if twin_core::spec::component(&b.ecu).is_none() {
        return bad(format!("unknown ecu {}", b.ecu));
    }
    let (r, why) = h.uds_explained(&b.ecu, &q);
    ok(json!({"request": to_hex(&q), "response": r.as_deref().map(to_hex), "meaning": why}))
}

async fn post_attack(State(h): State<Arc<Hub>>, Path(kind): Path<String>) -> Res {
    let a = match kind.as_str() {
        "spoof_torque" => Attack::SpoofTorque,
        "replay_bms" => Attack::ReplayBms,
        "discovery_flood" => Attack::DiscoveryFlood,
        _ => return bad("kind must be spoof_torque, replay_bms or discovery_flood"),
    };
    ok(json!(h.attack(a)))
}

#[derive(Deserialize)]
struct LinkBody {
    on: bool,
}
async fn put_link(State(h): State<Arc<Hub>>, Path(id): Path<String>, Json(b): Json<LinkBody>) -> Res {
    if h.set_link(&id, b.on) { ok(json!({"id": id, "on": b.on})) } else { bad(format!("unknown link {id}")) }
}

async fn run_scenario(State(h): State<Arc<Hub>>, Path(name): Path<String>) -> Res {
    if h.play(&name) { ok(json!({"running": name})) } else { bad(format!("unknown scenario {name}")) }
}

async fn ws_handler(ws: WebSocketUpgrade, State(h): State<Arc<Hub>>) -> impl IntoResponse {
    ws.on_upgrade(move |s| ws_session(s, h))
}

/// Control messages on the WebSocket, besides plain `twin_sim::Command`s.
#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Ctl {
    Pause { on: bool },
    Factor { value: f64 },
    Reset,
    Scenario { name: String },
    Uds { ecu: String, hex: String },
    Attack { kind: String },
    Link { id: String, on: bool },
}

async fn ws_session(socket: WebSocket, hub: Arc<Hub>) {
    let (mut tx, mut rx) = socket.split();
    let mut snaps = hub.subscribe();
    let _ = tx.send(Message::Text(hub.snapshot().to_string().into())).await;
    loop {
        tokio::select! {
            s = snaps.recv() => match s {
                Ok(s) => { if tx.send(Message::Text(s.to_string().into())).await.is_err() { return; } }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            },
            m = rx.next() => {
                let Some(Ok(m)) = m else { return };
                let Message::Text(t) = m else { continue };
                let reply = if let Ok(c) = serde_json::from_str::<Command>(&t) {
                    match hub.command(c) { Ok(()) => json!({"type": "ack"}), Err(e) => json!({"type": "error", "error": format!("{e:?}")}) }
                } else if let Ok(c) = serde_json::from_str::<Ctl>(&t) {
                    match c {
                        Ctl::Pause { on } => { hub.set_paused(on); json!({"type": "ack"}) }
                        Ctl::Factor { value } => { hub.set_factor(value); json!({"type": "ack"}) }
                        Ctl::Reset => { hub.reset(); json!({"type": "ack"}) }
                        Ctl::Scenario { name } => if hub.play(&name) { json!({"type": "ack"}) } else { json!({"type": "error", "error": "unknown scenario"}) },
                        Ctl::Uds { ecu, hex } => match parse_hex(&hex) {
                            Some(q) if twin_core::spec::component(&ecu).is_some() => {
                                let (r, why) = hub.uds_explained(&ecu, &q);
                                json!({"type": "uds", "ecu": ecu, "request": to_hex(&q), "response": r.as_deref().map(to_hex), "meaning": why})
                            }
                            _ => json!({"type": "error", "error": "bad ecu or hex"}),
                        },
                        Ctl::Attack { kind } => match kind.as_str() {
                            "spoof_torque" => json!({"type": "attack", "outcome": hub.attack(Attack::SpoofTorque)}),
                            "replay_bms" => json!({"type": "attack", "outcome": hub.attack(Attack::ReplayBms)}),
                            "discovery_flood" => json!({"type": "attack", "outcome": hub.attack(Attack::DiscoveryFlood)}),
                            _ => json!({"type": "error", "error": "unknown attack"}),
                        },
                        Ctl::Link { id, on } => json!({"type": "ack", "ok": hub.set_link(&id, on)}),
                    }
                } else {
                    json!({"type": "error", "error": "unrecognised message"})
                };
                if tx.send(Message::Text(reply.to_string().into())).await.is_err() { return; }
            }
        }
    }
}

// ---------- MQTT ----------

/// Publishes telemetry to `vehicle/{VIN}/telemetry` and answers diagnostic requests posted to
/// `vehicle/{VIN}/diag/req` as `{"id": "...", "ecu": "bms", "uds": "22 F1 90"}` on `.../diag/resp`.
pub async fn run_mqtt(hub: Arc<Hub>, host: String, port: u16) -> io::Result<()> {
    run_mqtt_tls(hub, host, port, None).await
}

/// As `run_mqtt`, over TLS when `tls` is given (with a client certificate in it for mutual TLS).
pub async fn run_mqtt_tls(hub: Arc<Hub>, host: String, port: u16, tls: Option<Arc<tokio_rustls::rustls::ClientConfig>>) -> io::Result<()> {
    use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS, TlsConfiguration, Transport};
    let mut opts = MqttOptions::new("sdv-gateway", host, port);
    if let Some(cfg) = tls {
        opts.set_transport(Transport::tls_with_config(TlsConfiguration::Rustls(cfg)));
    }
    opts.set_keep_alive(Duration::from_secs(10));
    let (client, mut eventloop) = AsyncClient::new(opts, 64);
    let req_topic = format!("vehicle/{VIN}/diag/req");
    let resp_topic = format!("vehicle/{VIN}/diag/resp");
    let tele_topic = format!("vehicle/{VIN}/telemetry");
    let mut tele = hub.telemetry_stream();
    let c2 = client.clone();
    let tt = tele_topic.clone();
    tokio::spawn(async move {
        while let Some(v) = tele.recv().await {
            let _ = c2.publish(&tt, QoS::AtLeastOnce, false, v.to_string()).await;
        }
    });
    loop {
        match eventloop.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                let _ = client.subscribe(&req_topic, QoS::AtLeastOnce).await;
            }
            Ok(Event::Incoming(Packet::Publish(p))) if p.topic == req_topic => {
                let resp = match serde_json::from_slice::<Value>(&p.payload) {
                    Ok(v) => {
                        let id = v.get("id").cloned().unwrap_or(Value::Null);
                        let ecu = v.get("ecu").and_then(Value::as_str).unwrap_or("");
                        match (parse_hex(v.get("uds").and_then(Value::as_str).unwrap_or("")), twin_core::spec::component(ecu)) {
                            (Some(q), Some(_)) => {
                                let (r, why) = hub.uds_explained(ecu, &q);
                                json!({"id": id, "ecu": ecu, "uds": r.as_deref().map(to_hex), "meaning": why})
                            }
                            _ => json!({"id": id, "error": "need ecu and hex uds"}),
                        }
                    }
                    Err(_) => json!({"error": "request must be JSON"}),
                };
                let _ = client.publish(&resp_topic, QoS::AtLeastOnce, false, resp.to_string()).await;
            }
            Ok(_) => {}
            Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
        }
    }
}

// ---------- CAN-FD ----------

/// Sends every spec CAN message at its cycle time (virtual), SecOC protected, on the bus. Frames from the rear zone
/// stop while the rear link fault is active, as on the real harness.
pub async fn run_can_tx(hub: Arc<Hub>, mut bus: Box<dyn Bus>) -> io::Result<()> {
    let spec = hub.spec.clone();
    let mut tx: Vec<Tx> = spec.can_messages.iter().map(|m| Tx::new(m.id as u16, secoc::DEMO_KEY)).collect();
    let mut next_ms: Vec<f64> = spec.can_messages.iter().map(|_| 0.0).collect();
    let mut tick = tokio::time::interval(Duration::from_millis(5));
    loop {
        tick.tick().await;
        let frames: Vec<(u32, Vec<u8>)> = {
            let mut g = hub.lock();
            let now_ms = g.sim.time() * 1000.0;
            let mut out = Vec::new();
            for (i, m) in spec.can_messages.iter().enumerate() {
                if m.direction != "tx" {
                    continue;
                }
                if now_ms + 1e-9 < next_ms[i] {
                    continue;
                }
                next_ms[i] = next_ms[i].max(now_ms - m.cycle_ms as f64) + m.cycle_ms as f64;
                if g.sim.twin.f.link_r && m.link.starts_with("zcr-") {
                    continue;
                }
                let pdu = can::encode(m, &g.sim.twin);
                let protected = g.links.get(&m.link).map(|l| l.on).unwrap_or(true);
                let wire = if protected { tx[i].protect(&pdu) } else { pdu };
                if protected {
                    if let Some(l) = g.links.get_mut(&m.link) {
                        l.verified += 1;
                    }
                }
                out.push((m.id, can::pad(wire)));
            }
            out
        };
        hub.capture_with(|p, t| {
            for (id, data) in &frames {
                p.can_fd(t, *id, data);
            }
        });
        for (id, data) in frames {
            bus.send(id, &data)?;
        }
    }
}

/// Receive limit frames from a BMS ECU on the bus. Runs on a blocking thread because SocketCAN reads block.
pub async fn run_can_rx(hub: Arc<Hub>, mut bus: Box<dyn can::BusRx>) -> io::Result<()> {
    use crate::hil::HilRx;
    use serde_json::json;
    let mut hil = HilRx::new(&hub.spec);
    tokio::task::spawn_blocking(move || -> io::Result<()> {
        let mut since_publish = 0u32;
        loop {
            let frame = bus.recv()?;
            if let Some((id, data)) = &frame {
                hub.capture_with(|p, t| p.can_fd(t, *id, data));
            }
            let mut g = hub.lock();
            let now_ms = g.sim.time() * 1000.0;
            let protected = g.links.get("zcr-bms").map(|l| l.on).unwrap_or(true);
            if let Some((id, data)) = frame {
                if id == hil.id() {
                    match hil.on_frame(id, &data, now_ms, protected) {
                        Ok(c) => {
                            let _ = g.sim.command(c);
                            if let Some(l) = g.links.get_mut("zcr-bms") {
                                l.verified += 1;
                            }
                        }
                        Err(_) => {
                            if let Some(l) = g.links.get_mut("zcr-bms") {
                                l.rejected += 1;
                            }
                            g.sim.twin.event(twin_core::Severity::Warn, "BmsLimits frame rejected (SecOC or plausibility check)");
                        }
                    }
                }
            }
            if let Some(c) = hil.watchdog(now_ms) {
                let _ = g.sim.command(c);
                g.sim.twin.event(twin_core::Severity::High, "BMS ECU silent for 200 ms: zero current commanded (fail-safe)");
            }
            since_publish += 1;
            if since_publish >= 20 {
                since_publish = 0;
                drop(g);
                hub.set_external("hil", json!({
                    "active": hil.active(), "failsafe": hil.failsafe, "accepted": hil.accepted, "rejected": hil.rejected,
                    "last_limits_a": hil.last,
                }));
            }
        }
    })
    .await
    .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?
}

// ---------- SOME/IP + SOME/IP-SD ----------

/// Serve the spec's SOME/IP services. `data` is the service port, `sd` the discovery port; offers go to `sd_target`
/// (the SD multicast group normally) once a second; `me` is the endpoint advertised in offers.
pub async fn serve_someip(hub: Arc<Hub>, data: UdpSocket, sd: UdpSocket, sd_target: std::net::SocketAddr, me: std::net::SocketAddr) -> io::Result<()> {
    use crate::someip::{limits, Server};
    let mut srv = Server::new(hub.spec.someip.clone(), me);
    let link = hub.spec.someip.link.clone();
    let (mut b1, mut b2) = ([0u8; 2048], [0u8; 2048]);
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    let mut last_offer = std::time::Instant::now() - Duration::from_secs(2);
    let t0 = std::time::Instant::now();
    let wall_ms = move || t0.elapsed().as_secs_f64() * 1000.0;
    let apply = |hub: &Hub, o: crate::someip::Outcome| -> Vec<(std::net::SocketAddr, Vec<u8>)> {
        let mut g = hub.lock();
        for c in o.commands {
            let _ = g.sim.command(c);
        }
        for (sev, msg) in o.events {
            g.sim.twin.event(sev, msg);
        }
        if let Some(l) = g.links.get_mut(&link) {
            l.rejected += o.rejected;
            l.verified += o.accepted;
        }
        o.replies
    };
    loop {
        tokio::select! {
            r = data.recv_from(&mut b1) => {
                let (n, from) = r?;
                let (src, dst, raw) = (crate::capture::v4(from), crate::capture::v4(me), b1[..n].to_vec());
                hub.capture_with(|p, t| p.udp(t, src, dst, &raw));
                let (protected, now_ids) = { let g = hub.lock(); (g.links.get(&link).map(|l| l.on).unwrap_or(true), limits(&g.sim.twin).1) };
                let o = srv.on_request(from, &b1[..n], protected, now_ids);
                for (to, m) in apply(&hub, o) {
                    hub.capture_with(|p, t| p.udp(t, crate::capture::v4(me), crate::capture::v4(to), &m));
                    let _ = data.send_to(&m, to).await;
                }
            }
            r = sd.recv_from(&mut b2) => {
                let (n, from) = r?;
                let rate = { let g = hub.lock(); limits(&g.sim.twin).0 };
                let o = srv.on_sd(from, &b2[..n], wall_ms(), rate);
                for (to, m) in apply(&hub, o) { let _ = sd.send_to(&m, to).await; }
            }
            _ = tick.tick() => {
                if last_offer.elapsed() >= Duration::from_secs(1) {
                    last_offer = std::time::Instant::now();
                    let _ = sd.send_to(&srv.offer(), sd_target).await;
                    hub.set_external("someip", serde_json::json!({"subscribers": srv.subscriber_count(), "port": me.port()}));
                }
                let due = { let g = hub.lock(); srv.events_due(&g.sim.twin, g.sim.time() * 1000.0, wall_ms()) };
                for (to, m) in due {
                    hub.capture_with(|p, t| p.udp(t, crate::capture::v4(me), crate::capture::v4(to), &m));
                    let _ = data.send_to(&m, to).await;
                }
            }
        }
    }
}

async fn record_status(State(h): State<Arc<Hub>>) -> Json<Value> {
    let last = h.last_capture().map(|(p, m, n, r)| json!({"pcapng_bytes": p.len(), "mdf4_bytes": m.len(), "packets": n, "mdf_records": r}));
    Json(json!({"recording": h.capturing(), "last": last}))
}

fn download(body: Option<Vec<u8>>, mime: &'static str, name: &'static str) -> axum::response::Response {
    use axum::http::header;
    match body {
        Some(b) => ([(header::CONTENT_TYPE, mime), (header::CONTENT_DISPOSITION, if name.ends_with("pcapng") { "attachment; filename=\"sdv-lab.pcapng\"" } else { "attachment; filename=\"sdv-lab.mf4\"" })], b).into_response(),
        None => (StatusCode::NOT_FOUND, "no finished recording: POST /api/v1/record/start, then /record/stop").into_response(),
    }
}
