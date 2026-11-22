//! XCP on UDP: read a calibration parameter, change it, read it back.
//!   cargo run -p gateway --example xcp_calibrate -- 127.0.0.1:5555 BMS_I_DIS_MAX 350
use gateway::xcp;
use std::net::UdpSocket;
use twin_core::spec::param_def;

fn cmd(s: &UdpSocket, ctr: &mut u16, pkt: &[u8]) -> Vec<u8> {
    *ctr += 1;
    s.send(&xcp::frame_udp(*ctr, pkt)).unwrap();
    let mut b = [0u8; 512];
    let n = s.recv(&mut b).expect("XCP response");
    xcp::parse_udp(&b[..n]).unwrap().1.to_vec()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let addr = a.get(1).cloned().unwrap_or_else(|| "127.0.0.1:5555".into());
    let name = a.get(2).cloned().unwrap_or_else(|| "BMS_I_DIS_MAX".into());
    let new: f32 = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(350.0);
    let p = param_def(&name).expect("a parameter from the A2L");
    let s = UdpSocket::bind("0.0.0.0:0").unwrap();
    s.connect(&addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    let mut ctr = 0;
    println!("CONNECT: {:02X?}", cmd(&s, &mut ctr, &[0xFF, 0]));
    let read = |s: &UdpSocket, ctr: &mut u16| {
        let r = cmd(s, ctr, &[&[0xF4u8, 4, 0, 0][..], &p.addr.to_le_bytes()].concat());
        f32::from_le_bytes([r[1], r[2], r[3], r[4]])
    };
    println!("{name} at {:#010x} = {}", p.addr, read(&s, &mut ctr));
    let r = cmd(&s, &mut ctr, &[&[0xEDu8, 4, 0, 0][..], &p.addr.to_le_bytes(), &new.to_le_bytes()].concat());
    println!("write {new}: {}", if r == [0xFF] { "accepted".to_string() } else { format!("refused {r:02X?} (0x22 = out of range)") });
    println!("{name} now {}", read(&s, &mut ctr));
    cmd(&s, &mut ctr, &[0xFE]);
}
