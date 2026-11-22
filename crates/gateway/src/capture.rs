//! Recording. PCAP-NG for bus traffic (Wireshark dissects CAN-FD, SOME/IP, DoIP and XCP from it) and ASAM MDF 4.1 for
//! signals (asammdf, CANape and similar read it). Timestamps are vehicle time, so a recording of a replayed run is
//! identical to the original.
//!
//! IP traffic is written as raw IPv4 (linktype 228) with synthesized UDP or TCP headers between the components' spec
//! addresses; CAN-FD as SocketCAN frames (linktype 227); gPTP as Ethernet frames (linktype 1) with EtherType 0x88F7.

// ---------------------------------------------------------------- PCAP-NG

pub const LINKTYPE_ETHERNET: u16 = 1;
pub const LINKTYPE_CAN_SOCKETCAN: u16 = 227;
pub const LINKTYPE_IPV4: u16 = 228;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Iface {
    Ethernet = 0,
    Can = 1,
    Ip = 2,
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn block(kind: u32, body: &[u8]) -> Vec<u8> {
    let len = (12 + body.len()) as u32;
    let mut b = Vec::with_capacity(len as usize);
    b.extend_from_slice(&kind.to_le_bytes());
    b.extend_from_slice(&len.to_le_bytes());
    b.extend_from_slice(body);
    b.extend_from_slice(&len.to_le_bytes());
    b
}

fn option(code: u16, value: &[u8]) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend_from_slice(&code.to_le_bytes());
    o.extend_from_slice(&(value.len() as u16).to_le_bytes());
    o.extend_from_slice(value);
    pad4(&mut o);
    o
}

/// An in-memory PCAP-NG capture with three interfaces (Ethernet, CAN, raw IPv4), microsecond timestamps.
pub struct Pcap {
    buf: Vec<u8>,
    tcp_seq: std::collections::HashMap<(u32, u16, u32, u16), u32>,
    pub packets: u64,
}

impl Default for Pcap {
    fn default() -> Self {
        Self::new()
    }
}

impl Pcap {
    pub fn new() -> Self {
        let mut shb = Vec::new();
        shb.extend_from_slice(&0x1A2B3C4Du32.to_le_bytes());
        shb.extend_from_slice(&1u16.to_le_bytes());
        shb.extend_from_slice(&0u16.to_le_bytes());
        shb.extend_from_slice(&(-1i64).to_le_bytes());
        shb.extend(option(4, b"sdv-platform-lab gateway")); // shb_userappl
        shb.extend(option(0, &[]));
        let mut buf = block(0x0A0D0D0A, &shb);
        for (lt, name) in [(LINKTYPE_ETHERNET, "eth (gPTP)"), (LINKTYPE_CAN_SOCKETCAN, "can (zonal CAN-FD)"), (LINKTYPE_IPV4, "ip (SOME/IP, DoIP, XCP)")] {
            let mut idb = Vec::new();
            idb.extend_from_slice(&lt.to_le_bytes());
            idb.extend_from_slice(&0u16.to_le_bytes());
            idb.extend_from_slice(&0u32.to_le_bytes()); // snaplen: no limit
            idb.extend(option(2, name.as_bytes())); // if_name
            idb.extend(option(9, &[6])); // if_tsresol: microseconds
            idb.extend(option(0, &[]));
            buf.extend(block(1, &idb));
        }
        Self { buf, tcp_seq: Default::default(), packets: 0 }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }

    /// One Enhanced Packet Block. `t_s` is vehicle time in seconds.
    pub fn packet(&mut self, iface: Iface, t_s: f64, data: &[u8]) {
        let ts = (t_s.max(0.0) * 1e6) as u64;
        let mut epb = Vec::with_capacity(20 + data.len() + 4);
        epb.extend_from_slice(&(iface as u32).to_le_bytes());
        epb.extend_from_slice(&((ts >> 32) as u32).to_le_bytes());
        epb.extend_from_slice(&(ts as u32).to_le_bytes());
        epb.extend_from_slice(&(data.len() as u32).to_le_bytes());
        epb.extend_from_slice(&(data.len() as u32).to_le_bytes());
        epb.extend_from_slice(data);
        pad4(&mut epb);
        self.buf.extend(block(6, &epb));
        self.packets += 1;
    }

    /// A CAN-FD frame in the Linux SocketCAN layout (Wireshark: "SocketCAN", then the CAN-FD dissector).
    pub fn can_fd(&mut self, t_s: f64, id: u32, data: &[u8]) {
        let mut f = Vec::with_capacity(8 + data.len());
        f.extend_from_slice(&id.to_be_bytes()); // linktype 227 stores the id big-endian
        f.push(data.len() as u8);
        f.push(0x05); // CANFD_FDF | CANFD_BRS
        f.extend_from_slice(&[0, 0]);
        f.extend_from_slice(data);
        self.packet(Iface::Can, t_s, &f);
    }

    /// A UDP datagram between two IPv4 endpoints.
    pub fn udp(&mut self, t_s: f64, src: ([u8; 4], u16), dst: ([u8; 4], u16), payload: &[u8]) {
        let mut u = Vec::with_capacity(8 + payload.len());
        u.extend_from_slice(&src.1.to_be_bytes());
        u.extend_from_slice(&dst.1.to_be_bytes());
        u.extend_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
        u.extend_from_slice(&[0, 0]); // checksum optional over IPv4
        u.extend_from_slice(payload);
        let ip = ipv4(src.0, dst.0, 17, &u);
        self.packet(Iface::Ip, t_s, &ip);
    }

    /// A TCP segment carrying `payload` (PSH+ACK); sequence numbers continue per direction so streams reassemble.
    pub fn tcp(&mut self, t_s: f64, src: ([u8; 4], u16), dst: ([u8; 4], u16), payload: &[u8]) {
        let key = (u32::from_be_bytes(src.0), src.1, u32::from_be_bytes(dst.0), dst.1);
        let back = (key.2, key.3, key.0, key.1);
        let seq = *self.tcp_seq.entry(key).or_insert(1);
        let ack = *self.tcp_seq.get(&back).unwrap_or(&1);
        self.tcp_seq.insert(key, seq.wrapping_add(payload.len() as u32));
        let mut t = Vec::with_capacity(20 + payload.len());
        t.extend_from_slice(&src.1.to_be_bytes());
        t.extend_from_slice(&dst.1.to_be_bytes());
        t.extend_from_slice(&seq.to_be_bytes());
        t.extend_from_slice(&ack.to_be_bytes());
        t.extend_from_slice(&[0x50, 0x18]); // header 20 bytes; PSH, ACK
        t.extend_from_slice(&0xFFFFu16.to_be_bytes());
        t.extend_from_slice(&[0, 0, 0, 0]);
        t.extend_from_slice(payload);
        let ck = l4_checksum(src.0, dst.0, 6, &t);
        t[16..18].copy_from_slice(&ck.to_be_bytes());
        let ip = ipv4(src.0, dst.0, 6, &t);
        self.packet(Iface::Ip, t_s, &ip);
    }

    /// An IEEE 802.1AS (gPTP) message on Ethernet. `msg_type` 0x0 Sync, 0x8 Follow_Up.
    pub fn gptp(&mut self, t_s: f64, msg_type: u8, seq: u16, clock_id: [u8; 8], origin_s: f64) {
        let mut e = Vec::with_capacity(14 + 44);
        e.extend_from_slice(&[0x01, 0x80, 0xC2, 0x00, 0x00, 0x0E]); // 802.1AS multicast
        e.extend_from_slice(&[clock_id[0], clock_id[1], clock_id[2], clock_id[5], clock_id[6], clock_id[7]]);
        e.extend_from_slice(&0x88F7u16.to_be_bytes());
        let len: u16 = if msg_type == 0x8 { 76 } else { 44 };
        let mut p = vec![0u8; len as usize];
        p[0] = 0x10 | (msg_type & 0x0F); // transportSpecific 1 (802.1AS), messageType
        p[1] = 0x02; // PTP version 2
        p[2..4].copy_from_slice(&len.to_be_bytes());
        p[6] = if msg_type == 0x0 { 0x02 } else { 0x00 }; // flags: twoStep on Sync
        p[7] = 0x08; // ptpTimescale
        p[20..28].copy_from_slice(&clock_id);
        p[28..30].copy_from_slice(&1u16.to_be_bytes()); // port 1
        p[30..32].copy_from_slice(&seq.to_be_bytes());
        p[32] = if msg_type == 0x0 { 0x00 } else { 0x02 }; // controlField
        p[33] = 0xFD; // logMessageInterval: 125 ms
        if msg_type == 0x8 {
            let secs = origin_s.max(0.0).floor();
            let ns = ((origin_s - secs) * 1e9) as u32;
            p[34..40].copy_from_slice(&(secs as u64).to_be_bytes()[2..]);
            p[40..44].copy_from_slice(&ns.to_be_bytes());
            // 802.1AS Follow_Up information TLV
            p[44..46].copy_from_slice(&0x0003u16.to_be_bytes());
            p[46..48].copy_from_slice(&28u16.to_be_bytes());
            p[48..51].copy_from_slice(&[0x00, 0x80, 0xC2]);
            p[51..54].copy_from_slice(&[0x00, 0x00, 0x01]);
        }
        e.extend(p);
        self.packet(Iface::Ethernet, t_s, &e);
    }
}

fn checksum(data: &[u8], init: u32) -> u16 {
    let mut s = init;
    for c in data.chunks(2) {
        s += u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32;
    }
    while s > 0xFFFF {
        s = (s & 0xFFFF) + (s >> 16);
    }
    !(s as u16)
}

fn l4_checksum(src: [u8; 4], dst: [u8; 4], proto: u8, seg: &[u8]) -> u16 {
    let mut pseudo = Vec::with_capacity(12);
    pseudo.extend_from_slice(&src);
    pseudo.extend_from_slice(&dst);
    pseudo.extend_from_slice(&[0, proto]);
    pseudo.extend_from_slice(&(seg.len() as u16).to_be_bytes());
    let mut s = 0u32;
    for c in pseudo.chunks(2) {
        s += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    checksum(seg, s)
}

fn ipv4(src: [u8; 4], dst: [u8; 4], proto: u8, payload: &[u8]) -> Vec<u8> {
    let mut h = vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, proto, 0, 0];
    h[2..4].copy_from_slice(&((20 + payload.len()) as u16).to_be_bytes());
    h.extend_from_slice(&src);
    h.extend_from_slice(&dst);
    let ck = checksum(&h, 0);
    h[10..12].copy_from_slice(&ck.to_be_bytes());
    h.extend_from_slice(payload);
    h
}

/// The spec address of a component (its IP), or a stand-in for components on CAN only and for outside parties.
pub fn addr_of(id: &str) -> [u8; 4] {
    let ip = twin_core::spec::component(id).and_then(|c| c.ip);
    match ip.and_then(|s| s.parse::<std::net::Ipv4Addr>().ok()) {
        Some(a) => a.octets(),
        None => match id {
            "tester" => [10, 0, 9, 1],
            "cloud" => [10, 0, 9, 2],
            _ => [10, 0, 9, 99],
        },
    }
}

// ---------------------------------------------------------------- MDF 4.1

/// One channel: name, unit, and the samples (one per record).
pub struct MdfChannel {
    pub name: String,
    pub unit: String,
}

/// ASAM MDF 4.1 with one data group: a float64 time master channel plus float64 value channels, sorted records.
pub struct Mdf {
    channels: Vec<MdfChannel>,
    records: Vec<u8>,
    pub count: u64,
    start_ns: u64,
}

fn mdf_block(id: &[u8; 4], links: &[u64], data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(id);
    b.extend_from_slice(&[0, 0, 0, 0]);
    let len = 24 + 8 * links.len() + data.len();
    b.extend_from_slice(&(len as u64).to_le_bytes());
    b.extend_from_slice(&(links.len() as u64).to_le_bytes());
    for l in links {
        b.extend_from_slice(&l.to_le_bytes());
    }
    b.extend_from_slice(data);
    b
}

fn align8(v: &mut Vec<u8>) {
    while v.len() % 8 != 0 {
        v.push(0);
    }
}

impl Mdf {
    /// `start_ns`: absolute start time (ns since 1970) written in the header.
    pub fn new(channels: Vec<MdfChannel>, start_ns: u64) -> Self {
        Self { channels, records: Vec::new(), count: 0, start_ns }
    }

    /// Append one record: time in seconds and one value per channel (missing values become NaN).
    pub fn record(&mut self, t_s: f64, values: &[f64]) {
        self.records.extend_from_slice(&t_s.to_le_bytes());
        for i in 0..self.channels.len() {
            self.records.extend_from_slice(&values.get(i).copied().unwrap_or(f64::NAN).to_le_bytes());
        }
        self.count += 1;
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        // Layout: ID (64 bytes) | HD | DG | CG | CN time | CN... | TX/MD blocks | DT. Links are absolute offsets.
        let mut out = Vec::new();
        let mut id = Vec::new();
        id.extend_from_slice(b"MDF     ");
        id.extend_from_slice(b"4.10    ");
        id.extend_from_slice(b"SDV-LAB ");
        id.extend_from_slice(&[0; 4]);
        id.extend_from_slice(&410u16.to_le_bytes());
        id.extend_from_slice(&[0; 30]);
        id.extend_from_slice(&[0; 4]); // unfinalized flags (none: finalized)
        assert_eq!(id.len(), 64);
        out.extend(id);

        // Sizes are fixed, so compute offsets first.
        let hd_at = 64u64;
        let hd_len = 24 + 6 * 8 + 32;
        let dg_at = hd_at + hd_len as u64;
        let dg_len = 24 + 4 * 8 + 8;
        let cg_at = dg_at + dg_len as u64;
        let cg_len = 24 + 6 * 8 + 32;
        let cn_len = 24 + 8 * 8 + 72;
        let n_ch = self.channels.len() + 1;
        let cn_at: Vec<u64> = (0..n_ch).map(|i| cg_at + cg_len as u64 + (i * cn_len) as u64).collect();
        let mut tail_at = cg_at + cg_len as u64 + (n_ch * cn_len) as u64;
        // text blocks: names and units
        let mut texts: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut add_text = |id: &[u8; 4], s: &str, at: &mut u64| -> u64 {
            let mut d = s.as_bytes().to_vec();
            d.push(0);
            align8(&mut d);
            let b = mdf_block(id, &[], &d);
            let here = *at;
            *at += b.len() as u64;
            texts.push((here, b));
            here
        };
        let mut names = vec![add_text(b"##TX", "time", &mut tail_at)];
        let mut units = vec![add_text(b"##TX", "s", &mut tail_at)];
        for c in &self.channels {
            names.push(add_text(b"##TX", &c.name, &mut tail_at));
            units.push(if c.unit.is_empty() { 0 } else { add_text(b"##TX", &c.unit, &mut tail_at) });
        }
        // File history: MDF 4.1 requires at least one FH block, and its comment must be an MD (XML) block.
        let fh_md = add_text(b"##MD", "<FHcomment>\n<TX>recorded by the SDV Platform Lab gateway</TX>\n<tool_id>sdv-gateway</tool_id>\n<tool_vendor>SDV Platform Lab</tool_vendor>\n<tool_version>0.1</tool_version>\n</FHcomment>", &mut tail_at);
        let fh_at = tail_at;
        let mut fh = Vec::new();
        fh.extend_from_slice(&self.start_ns.to_le_bytes());
        fh.extend_from_slice(&0i16.to_le_bytes());
        fh.extend_from_slice(&0i16.to_le_bytes());
        fh.extend_from_slice(&[0x02, 0, 0, 0]);
        let fh_block = mdf_block(b"##FH", &[0, fh_md], &fh);
        tail_at += fh_block.len() as u64;
        let dt_at = tail_at;
        let record_bytes = 8 * n_ch as u32;

        // HD
        let mut hd = Vec::new();
        hd.extend_from_slice(&self.start_ns.to_le_bytes());
        hd.extend_from_slice(&0i16.to_le_bytes());
        hd.extend_from_slice(&0i16.to_le_bytes());
        hd.extend_from_slice(&[0x02, 0, 0, 0]); // time flags: offsets valid; class; flags; reserved
        hd.extend_from_slice(&0f64.to_le_bytes());
        hd.extend_from_slice(&0f64.to_le_bytes());
        out.extend(mdf_block(b"##HD", &[dg_at, fh_at, 0, 0, 0, 0], &hd));
        // DG: no record id
        out.extend(mdf_block(b"##DG", &[0, cg_at, dt_at, 0], &[0u8; 8]));
        // CG
        let mut cg = Vec::new();
        cg.extend_from_slice(&0u64.to_le_bytes());
        cg.extend_from_slice(&self.count.to_le_bytes());
        cg.extend_from_slice(&0u16.to_le_bytes());
        cg.extend_from_slice(&0u16.to_le_bytes());
        cg.extend_from_slice(&0u32.to_le_bytes());
        cg.extend_from_slice(&record_bytes.to_le_bytes());
        cg.extend_from_slice(&0u32.to_le_bytes());
        out.extend(mdf_block(b"##CG", &[0, cn_at[0], 0, 0, 0, 0], &cg));
        // CNs
        for i in 0..n_ch {
            let next = if i + 1 < n_ch { cn_at[i + 1] } else { 0 };
            let mut d = Vec::new();
            d.push(if i == 0 { 2 } else { 0 }); // cn_type: 2 master, 0 fixed length
            d.push(if i == 0 { 1 } else { 0 }); // sync type: time for the master
            d.push(4); // data type: IEEE 754 float, little endian
            d.push(0); // bit offset
            d.extend_from_slice(&((8 * i) as u32).to_le_bytes()); // byte offset
            d.extend_from_slice(&64u32.to_le_bytes()); // bit count
            d.extend_from_slice(&0u32.to_le_bytes()); // flags
            d.extend_from_slice(&0u32.to_le_bytes()); // invalidation bit pos
            d.push(0); // precision
            d.push(0); // reserved
            d.extend_from_slice(&0u16.to_le_bytes()); // attachment count
            for _ in 0..6 {
                d.extend_from_slice(&0f64.to_le_bytes()); // value range, limits, extended limits
            }
            out.extend(mdf_block(b"##CN", &[next, 0, names[i], 0, 0, 0, units[i], 0], &d));
        }
        for (_, b) in texts {
            out.extend(b);
        }
        out.extend(fh_block);
        assert_eq!(out.len() as u64, dt_at, "MDF block layout");
        out.extend(mdf_block(b"##DT", &[], &self.records));
        out
    }
}

// ---------------------------------------------------------------- live recording

/// A recording in progress: bus traffic, signals at 10 Hz and a gPTP grandmaster at 8 Hz, all in vehicle time.
pub struct Capture {
    pub pcap: Pcap,
    pub mdf: Mdf,
    sources: Vec<String>,
    next_mdf_s: f64,
    next_sync_s: f64,
    sync_seq: u16,
}

pub const GPTP_CLOCK_ID: [u8; 8] = [0x02, 0x5D, 0x63, 0xFF, 0xFE, 0x00, 0x00, 0x01];

impl Capture {
    pub fn new(spec: &spec_model::Spec, start_s: f64) -> Self {
        let sigs: Vec<_> = spec.signals.iter().filter(|s| s.dtype != "string").collect();
        let start_ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        Self {
            pcap: Pcap::new(),
            mdf: Mdf::new(sigs.iter().map(|s| MdfChannel { name: s.path.clone(), unit: s.unit.clone() }).collect(), start_ns),
            sources: sigs.iter().map(|s| s.source.clone()).collect(),
            next_mdf_s: start_s,
            next_sync_s: start_s,
            sync_seq: 0,
        }
    }

    /// Call after every simulation step.
    pub fn on_step(&mut self, tw: &twin_core::Twin) {
        let t = tw.s.t;
        if t + 1e-9 >= self.next_mdf_s {
            self.next_mdf_s += 0.1;
            let v: Vec<f64> = self.sources.iter().map(|s| tw.numeric(s).unwrap_or(f64::NAN)).collect();
            self.mdf.record(t, &v);
        }
        if t + 1e-9 >= self.next_sync_s {
            self.next_sync_s += 0.125;
            self.pcap.gptp(t, 0x0, self.sync_seq, GPTP_CLOCK_ID, t);
            self.pcap.gptp(t, 0x8, self.sync_seq, GPTP_CLOCK_ID, t);
            self.sync_seq = self.sync_seq.wrapping_add(1);
        }
    }
}

/// IPv4 octets and port of a socket address (IPv6 is recorded as 0.0.0.0).
pub fn v4(a: std::net::SocketAddr) -> ([u8; 4], u16) {
    match a.ip() {
        std::net::IpAddr::V4(i) => (i.octets(), a.port()),
        std::net::IpAddr::V6(i) => (i.to_ipv4_mapped().map(|x| x.octets()).unwrap_or([0; 4]), a.port()),
    }
}
