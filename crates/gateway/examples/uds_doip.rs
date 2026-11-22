//! UDS over DoIP: activate routing, read the VIN, open an extended session, read the fault memory.
//!   cargo run -p gateway --example uds_doip -- 127.0.0.1:13400
use gateway::doip::{self, ptype, Parsed};
use std::io::{Read, Write};
use std::net::TcpStream;

fn recv(s: &mut TcpStream, buf: &mut Vec<u8>) -> (u16, Vec<u8>) {
    loop {
        if let Parsed::Frame { ptype, payload, consumed } = doip::parse(buf) {
            let r = (ptype, payload.to_vec());
            buf.drain(..consumed);
            return r;
        }
        let mut b = [0u8; 512];
        let n = s.read(&mut b).expect("read");
        assert!(n > 0, "connection closed");
        buf.extend_from_slice(&b[..n]);
    }
}

fn uds(s: &mut TcpStream, buf: &mut Vec<u8>, ta: u16, req: &[u8]) -> Vec<u8> {
    let p = [&0x0E80u16.to_be_bytes()[..], &ta.to_be_bytes(), req].concat();
    s.write_all(&doip::encode(ptype::DIAG, &p)).unwrap();
    let (t, _ack) = recv(s, buf);
    assert_eq!(t, ptype::DIAG_ACK, "diagnostic message acknowledged");
    let (t, d) = recv(s, buf);
    assert_eq!(t, ptype::DIAG);
    d[4..].to_vec()
}

fn main() {
    let addr = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:13400".into());
    let mut s = TcpStream::connect(&addr).expect("connect");
    let mut buf = Vec::new();
    s.write_all(&doip::encode(ptype::ROUTING_REQ, &[0x0E, 0x80, 0, 0, 0, 0, 0])).unwrap();
    let (t, p) = recv(&mut s, &mut buf);
    println!("routing activation: type {t:04X}, code {:#04x}", p[4]);
    let vin = uds(&mut s, &mut buf, 0x1301, &[0x22, 0xF1, 0x90]);
    println!("VIN: {}", String::from_utf8_lossy(&vin[3..]));
    println!("extended session: {:02X?}", uds(&mut s, &mut buf, 0x1301, &[0x10, 0x03]));
    println!("BMS fault memory: {:02X?}", uds(&mut s, &mut buf, 0x1301, &[0x19, 0x02, 0xFF]));
}
