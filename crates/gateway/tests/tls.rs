//! DoIP over TLS (ISO 13400-2:2019) with mutual authentication, in process.
use gateway::doip::{self, ptype, Parsed};
use gateway::hub::Hub;
use gateway::{net, tls};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

async fn server(mutual: bool) -> (std::net::SocketAddr, pki::Pki) {
    let p = pki::generate(&["tester"]).unwrap();
    let cfg = tls::server_config(&p.server.cert, &p.server.key, mutual.then_some(p.ca.cert.as_str())).unwrap();
    let hub = Hub::new(1, 1.0);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(net::serve_doip_tls(hub, l, cfg));
    (addr, p)
}

async fn read_frame<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> Option<(u16, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut b = [0u8; 512];
    loop {
        if let Parsed::Frame { ptype, payload, .. } = doip::parse(&buf) {
            return Some((ptype, payload.to_vec()));
        }
        let n = tokio::time::timeout(Duration::from_secs(2), s.read(&mut b)).await.ok()?.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&b[..n]);
    }
}

/// Connect, activate routing and read the VIN. `Err` on any TLS or protocol failure.
async fn read_vin(addr: std::net::SocketAddr, ca: &str, client: Option<(&str, &str)>) -> Result<String, String> {
    let cfg = tls::client_config(ca, client)?;
    let tcp = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let mut s = TlsConnector::from(cfg).connect(ServerName::try_from("localhost").unwrap(), tcp).await.map_err(|e| e.to_string())?;
    s.write_all(&doip::encode(ptype::ROUTING_REQ, &[0x0E, 0x80, 0, 0, 0, 0, 0])).await.map_err(|e| e.to_string())?;
    let (t, p) = read_frame(&mut s).await.ok_or("no routing response (connection refused after handshake)")?;
    if t != ptype::ROUTING_RES || p[4] != 0x10 {
        return Err(format!("routing activation {t:04X} {p:02X?}"));
    }
    s.write_all(&doip::encode(ptype::DIAG, &[0x0E, 0x80, 0x13, 0x01, 0x22, 0xF1, 0x90])).await.map_err(|e| e.to_string())?;
    let _ack = read_frame(&mut s).await.ok_or("no ack")?;
    let (_, d) = read_frame(&mut s).await.ok_or("no response")?;
    Ok(String::from_utf8_lossy(&d[7..]).to_string())
}

#[tokio::test]
async fn a_tester_with_a_valid_certificate_gets_diagnostics_over_tls() {
    let (addr, p) = server(true).await;
    let t = p.client("tester");
    assert_eq!(read_vin(addr, &p.ca.cert, Some((&t.cert, &t.key))).await.unwrap(), "XSDV0PLAT00000042");
}

#[tokio::test]
async fn a_tester_without_a_certificate_is_refused_when_mutual_tls_is_on() {
    let (addr, p) = server(true).await;
    assert!(read_vin(addr, &p.ca.cert, None).await.is_err());
}

#[tokio::test]
async fn server_only_tls_accepts_any_tester() {
    let (addr, p) = server(false).await;
    assert_eq!(read_vin(addr, &p.ca.cert, None).await.unwrap(), "XSDV0PLAT00000042");
}

#[tokio::test]
async fn a_certificate_from_another_ca_is_refused_both_ways() {
    let (addr, p) = server(true).await;
    let other = pki::generate(&["tester"]).unwrap();
    let t = other.client("tester");
    // client trusts the wrong CA: it rejects the server
    assert!(read_vin(addr, &other.ca.cert, Some((&t.cert, &t.key))).await.is_err());
    // client presents a certificate from another CA: the server rejects it
    assert!(read_vin(addr, &p.ca.cert, Some((&t.cert, &t.key))).await.is_err());
}

#[tokio::test]
async fn plain_doip_on_the_tls_port_gets_nothing() {
    let (addr, _) = server(false).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(&doip::encode(ptype::ROUTING_REQ, &[0x0E, 0x80, 0, 0, 0, 0, 0])).await.unwrap();
    assert!(read_frame(&mut s).await.is_none(), "no DoIP answer without a TLS handshake");
    let _ = Arc::new(());
}
