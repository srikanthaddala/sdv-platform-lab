use gateway::{can, hub::Hub, net};
use std::{env, path::PathBuf, process::ExitCode};
use tokio::net::{TcpListener, UdpSocket};

fn arg(args: &[String], name: &str, env_name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned()).or_else(|| env::var(env_name).ok())
}

const USAGE: &str = "sdv-gateway: the platform twin on real vehicle protocols

  --bind ADDR        listen address (default 0.0.0.0)             [SDV_BIND]
  --seed N           simulation seed (default 1)                   [SDV_SEED]
  --factor X         simulated seconds per wall second (default 1) [SDV_FACTOR]
  --scenario NAME    start a built-in scenario (see twin-sim list) [SDV_SCENARIO]
  --doip-port P      DoIP TCP+UDP (default 13400)                  [SDV_DOIP_PORT]
  --xcp-port P       XCP on UDP (default 5555)                     [SDV_XCP_PORT]
  --http-port P      REST + WebSocket (default 8080)               [SDV_HTTP_PORT]
  --web DIR          also serve static files (the web client)      [SDV_WEB]
  --dev              development endpoints (for headless screenshots)
  --mqtt HOST:PORT   publish telemetry and answer diagnostics      [SDV_MQTT]
  --can IFACE        send SecOC-protected CAN-FD frames, e.g. vcan0 [SDV_CAN]
  --kuksa URL        publish VSS signals to a KUKSA databroker, e.g. http://127.0.0.1:55555 [SDV_KUKSA]
  --everest HOST:PORT  bridge to an EVerest charger (MQTT); --phases N, --iso15118, --token RFID [SDV_EVEREST]
  --someip           SOME/IP services on UDP 30509 and SOME/IP-SD on 30490 (offers to 224.244.224.245;
                     --someip-sd-target ADDR:PORT and --someip-advertise IP override)

TLS (PEM files; `cargo run -p xtask -- certs` makes a test PKI in generated/certs):
  --tls-cert F --tls-key F      enable DoIP over TLS (ISO 13400-2) on --doip-tls-port (default 3496)
  --tls-client-ca F             require tester client certificates signed by this CA (mutual TLS)
  --mqtt-ca F [--mqtt-cert F --mqtt-key F]   MQTT over TLS, with a client certificate for mutual TLS
  --kuksa-ca F                  KUKSA over TLS (use an https:// URL)";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let bind = arg(&args, "--bind", "SDV_BIND").unwrap_or_else(|| "0.0.0.0".into());
    let port = |n: &str, e: &str, d: u16| arg(&args, n, e).and_then(|s| s.parse().ok()).unwrap_or(d);
    let seed = arg(&args, "--seed", "SDV_SEED").and_then(|s| s.parse().ok()).unwrap_or(1);
    let factor = arg(&args, "--factor", "SDV_FACTOR").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let hub = Hub::new(seed, factor);
    if let Some(s) = arg(&args, "--scenario", "SDV_SCENARIO") {
        if !hub.play(&s) {
            eprintln!("unknown scenario {s}");
            return ExitCode::FAILURE;
        }
    }
    let (doip, xcp, http) = (port("--doip-port", "SDV_DOIP_PORT", 13400), port("--xcp-port", "SDV_XCP_PORT", 5555), port("--http-port", "SDV_HTTP_PORT", 8080));

    macro_rules! bind {
        ($what:expr, $e:expr) => {
            match $e.await {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("cannot bind {}: {e}", $what);
                    return ExitCode::FAILURE;
                }
            }
        };
    }
    let doip_tcp = bind!(format!("DoIP TCP {bind}:{doip}"), TcpListener::bind((bind.as_str(), doip)));
    let doip_udp = bind!(format!("DoIP UDP {bind}:{doip}"), UdpSocket::bind((bind.as_str(), doip)));
    let xcp_udp = bind!(format!("XCP UDP {bind}:{xcp}"), UdpSocket::bind((bind.as_str(), xcp)));
    let http_l = bind!(format!("HTTP {bind}:{http}"), TcpListener::bind((bind.as_str(), http)));
    let read = |f: Option<String>| -> Result<Option<String>, String> { f.map(|p| gateway::tls::read(&p)).transpose() };
    macro_rules! must {
        ($e:expr) => {
            match $e {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("TLS configuration: {e}");
                    return ExitCode::FAILURE;
                }
            }
        };
    }
    let doip_tls = match (must!(read(arg(&args, "--tls-cert", "SDV_TLS_CERT"))), must!(read(arg(&args, "--tls-key", "SDV_TLS_KEY")))) {
        (Some(c), Some(k)) => {
            let ca = must!(read(arg(&args, "--tls-client-ca", "SDV_TLS_CLIENT_CA")));
            let cfg = must!(gateway::tls::server_config(&c, &k, ca.as_deref()));
            let p = port("--doip-tls-port", "SDV_DOIP_TLS_PORT", 3496);
            let l = bind!(format!("DoIP TLS {bind}:{p}"), TcpListener::bind((bind.as_str(), p)));
            println!("sdv-gateway: DoIP over TLS on {p}{}", if ca.is_some() { ", client certificates required" } else { "" });
            Some((l, cfg))
        }
        (None, None) => None,
        _ => {
            eprintln!("--tls-cert and --tls-key go together");
            return ExitCode::FAILURE;
        }
    };
    let mqtt_tls = match must!(read(arg(&args, "--mqtt-ca", "SDV_MQTT_CA"))) {
        Some(ca) => {
            let cert = must!(read(arg(&args, "--mqtt-cert", "SDV_MQTT_CERT")));
            let key = must!(read(arg(&args, "--mqtt-key", "SDV_MQTT_KEY")));
            let client = cert.as_deref().zip(key.as_deref());
            Some(must!(gateway::tls::client_config(&ca, client)))
        }
        None => None,
    };
    let kuksa_ca = must!(read(arg(&args, "--kuksa-ca", "SDV_KUKSA_CA")));

    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn({ let h = hub.clone(); async move { h.run().await; Ok(()) } });
    tasks.spawn(net::serve_doip_tcp(hub.clone(), doip_tcp));
    if let Some((l, cfg)) = doip_tls {
        tasks.spawn(net::serve_doip_tls(hub.clone(), l, cfg));
    }
    tasks.spawn(net::serve_doip_udp(doip_udp));
    tasks.spawn(net::serve_xcp_udp(hub.clone(), xcp_udp));
    tasks.spawn(net::serve_http(hub.clone(), http_l, arg(&args, "--web", "SDV_WEB").map(PathBuf::from), args.iter().any(|a| a == "--dev")));
    println!("sdv-gateway: DoIP {doip} (TCP+UDP), XCP/UDP {xcp}, HTTP+WS {http}, seed {seed}, {factor}x real time");
    if let Some(m) = arg(&args, "--mqtt", "SDV_MQTT") {
        let (h, p) = m.rsplit_once(':').map(|(h, p)| (h.to_string(), p.parse().unwrap_or(1883))).unwrap_or((m.clone(), 1883));
        println!("sdv-gateway: MQTT {h}:{p}{}", if mqtt_tls.is_some() { " over TLS" } else { "" });
        tasks.spawn(net::run_mqtt_tls(hub.clone(), h, p, mqtt_tls));
    }
    if let Some(url) = arg(&args, "--kuksa", "SDV_KUKSA") {
        println!("sdv-gateway: KUKSA databroker {url}");
        tasks.spawn(gateway::kuksa::run_kuksa_tls(hub.clone(), url, 10.0, kuksa_ca));
    }
    if let Some(e) = arg(&args, "--everest", "SDV_EVEREST") {
        let (h, p) = e.rsplit_once(':').map(|(h, p)| (h.to_string(), p.parse().unwrap_or(1883))).unwrap_or((e.clone(), 1883));
        let phases = arg(&args, "--phases", "SDV_PHASES").and_then(|s| s.parse().ok()).unwrap_or(1);
        println!("sdv-gateway: EVerest charger bridge {h}:{p}, {phases} phase(s) (run at --factor 1 so charger energy and the twin stay in step)");
        let cfg = gateway::everest::Config {
            phases,
            iso15118: args.iter().any(|a| a == "--iso15118"),
            auth_token: arg(&args, "--token", "SDV_TOKEN"),
            ..Default::default()
        };
        tasks.spawn(gateway::everest::run_everest(hub.clone(), h, p, cfg, "1".into(), true));
    }
    if args.iter().any(|a| a == "--someip") || env::var("SDV_SOMEIP").is_ok() {
        let sp = hub.spec.someip.clone();
        let data = bind!(format!("SOME/IP UDP {bind}:{}", sp.port), UdpSocket::bind((bind.as_str(), sp.port)));
        let sd = bind!(format!("SOME/IP-SD UDP {bind}:{}", sp.sd_port), UdpSocket::bind((bind.as_str(), sp.sd_port)));
        let group: std::net::Ipv4Addr = sp.sd_multicast.parse().expect("multicast group in spec");
        let _ = sd.join_multicast_v4(group, std::net::Ipv4Addr::UNSPECIFIED);
        let target: std::net::SocketAddr = arg(&args, "--someip-sd-target", "SDV_SOMEIP_SD_TARGET").and_then(|s| s.parse().ok()).unwrap_or((group, sp.sd_port).into());
        let adv: std::net::IpAddr = arg(&args, "--someip-advertise", "SDV_SOMEIP_ADVERTISE").and_then(|s| s.parse().ok()).unwrap_or_else(|| if bind == "0.0.0.0" { std::net::Ipv4Addr::LOCALHOST.into() } else { bind.parse().unwrap_or(std::net::Ipv4Addr::LOCALHOST.into()) });
        println!("sdv-gateway: SOME/IP on {}, SOME/IP-SD on {} (offers to {target})", sp.port, sp.sd_port);
        tasks.spawn(net::serve_someip(hub.clone(), data, sd, target, (adv, sp.port).into()));
    }
    if let Some(iface) = arg(&args, "--can", "SDV_CAN") {
        match can::SocketCanBus::open(&iface) {
            Ok(bus) => {
                println!("sdv-gateway: CAN-FD on {iface}");
                tasks.spawn(net::run_can_tx(hub.clone(), Box::new(bus)));
                match can::SocketCanRx::open(&iface) {
                    Ok(rx) => {
                        println!("sdv-gateway: HIL receive on {iface} (BmsLimits 0x1B0, SecOC checked, 200 ms fail-safe)");
                        tasks.spawn(net::run_can_rx(hub.clone(), Box::new(rx)));
                    }
                    Err(e) => eprintln!("CAN receive disabled: {e}"),
                }
            }
            Err(e) => {
                eprintln!("cannot open CAN interface {iface}: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    match tasks.join_next().await {
        Some(Ok(Err(e))) => eprintln!("transport stopped: {e}"),
        Some(Err(e)) => eprintln!("task failed: {e}"),
        _ => {}
    }
    ExitCode::FAILURE
}
