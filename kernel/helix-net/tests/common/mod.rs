//! The test bench: stacks on one in-memory Ethernet segment with a fake clock, and a fake of
//! QEMU's user network (slirp) at 10.0.2.2 that answers DHCP, ARP and ping as QEMU does. The
//! frame helpers here are written apart from the stack's own, so a test does not check the stack
//! against itself.
#![allow(dead_code)]

use helix_net::{Config, Ip, Stack};

pub const GATEWAY: Ip = [10, 0, 2, 2];
pub const DNS: Ip = [10, 0, 2, 3];
pub const NETMASK: Ip = [255, 255, 255, 0];
/// slirp's MAC addresses are 52:55 followed by the IP address they stand for.
pub const SERVER_MAC: [u8; 6] = [0x52, 0x55, 10, 0, 2, 2];
pub const BROADCAST: [u8; 6] = [0xff; 6];

pub fn mac(n: usize) -> [u8; 6] {
    [0x52, 0x54, 0x00, 0x12, 0x34, 0x56 + n as u8]
}

/// The address the fake server gives the stack number `n`, as slirp does: from 10.0.2.15 on.
pub fn address(n: usize) -> Ip {
    [10, 0, 2, 15 + n as u8]
}

pub fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

pub fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub fn ones_sum(data: &[u8]) -> u32 {
    let mut s = 0u32;
    for pair in data.chunks(2) {
        let word = if pair.len() == 2 { u16::from_be_bytes([pair[0], pair[1]]) } else { (pair[0] as u16) << 8 };
        s += word as u32;
    }
    s
}

pub fn complement(mut s: u32) -> u16 {
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    !(s as u16)
}

pub fn internet_checksum(data: &[u8]) -> u16 {
    complement(ones_sum(data))
}

fn pseudo_sum(src: Ip, dst: Ip, proto: u8, len: usize) -> u32 {
    ones_sum(&src) + ones_sum(&dst) + proto as u32 + len as u32
}

/// An Ethernet frame with an IPv4 packet (no options, DF clear, as slirp sends).
pub fn ip_frame(dst_mac: [u8; 6], src_mac: [u8; 6], src: Ip, dst: Ip, proto: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&dst_mac);
    f.extend_from_slice(&src_mac);
    f.extend_from_slice(&[0x08, 0x00]);
    let total = 20 + payload.len();
    let mut ip = vec![0x45, 0, (total >> 8) as u8, total as u8, 0, 0, 0, 0, 64, proto, 0, 0];
    ip.extend_from_slice(&src);
    ip.extend_from_slice(&dst);
    let c = internet_checksum(&ip);
    ip[10..12].copy_from_slice(&c.to_be_bytes());
    f.extend_from_slice(&ip);
    f.extend_from_slice(payload);
    while f.len() < 60 {
        f.push(0);
    }
    f
}

pub fn udp_frame(
    dst_mac: [u8; 6],
    src_mac: [u8; 6],
    src: (Ip, u16),
    dst: (Ip, u16),
    data: &[u8],
    with_checksum: bool,
) -> Vec<u8> {
    let len = 8 + data.len();
    let mut u = Vec::with_capacity(len);
    u.extend_from_slice(&src.1.to_be_bytes());
    u.extend_from_slice(&dst.1.to_be_bytes());
    u.extend_from_slice(&(len as u16).to_be_bytes());
    u.extend_from_slice(&[0, 0]);
    u.extend_from_slice(data);
    if with_checksum {
        let c = match complement(pseudo_sum(src.0, dst.0, 17, len) + ones_sum(&u)) {
            0 => 0xffff,
            c => c,
        };
        u[6..8].copy_from_slice(&c.to_be_bytes());
    }
    ip_frame(dst_mac, src_mac, src.0, dst.0, 17, &u)
}

pub fn icmp_frame(dst_mac: [u8; 6], src_mac: [u8; 6], src: Ip, dst: Ip, mut icmp: Vec<u8>) -> Vec<u8> {
    icmp[2] = 0;
    icmp[3] = 0;
    let c = internet_checksum(&icmp);
    icmp[2..4].copy_from_slice(&c.to_be_bytes());
    ip_frame(dst_mac, src_mac, src, dst, 1, &icmp)
}

pub fn echo(kind: u8, id: u16, seq: u16, body: &[u8]) -> Vec<u8> {
    let mut m = vec![kind, 0, 0, 0];
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&seq.to_be_bytes());
    m.extend_from_slice(body);
    let c = internet_checksum(&m);
    m[2..4].copy_from_slice(&c.to_be_bytes());
    m
}

pub fn arp_frame(op: u16, eth_dst: [u8; 6], sha: [u8; 6], spa: Ip, tha: [u8; 6], tpa: Ip) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&eth_dst);
    f.extend_from_slice(&sha);
    f.extend_from_slice(&[0x08, 0x06, 0, 1, 0x08, 0x00, 6, 4]);
    f.extend_from_slice(&op.to_be_bytes());
    f.extend_from_slice(&sha);
    f.extend_from_slice(&spa);
    f.extend_from_slice(&tha);
    f.extend_from_slice(&tpa);
    while f.len() < 60 {
        f.push(0);
    }
    f
}

/// What a frame is, as far as the tests care.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Arp {
        op: u16,
        spa: Ip,
        tpa: Ip,
    },
    Dhcp {
        message: u8,
    },
    Udp {
        dst: (Ip, u16),
    },
    Icmp {
        kind: u8,
    },
    Tcp {
        flags: u8,
    },
    /// N2: an IPv6 packet (ipv6.rs's own: duplicate detection, router solicitations).
    Ipv6,
    Other,
}

/// The IP packet of a frame, cut to its total length.
pub fn ip_packet(f: &[u8]) -> Option<&[u8]> {
    if f.len() < 34 || be16(f, 12) != 0x0800 {
        return None;
    }
    let p = &f[14..];
    let total = be16(p, 2) as usize;
    Some(&p[..total])
}

pub fn dhcp_option(bootp: &[u8], code: u8) -> Option<&[u8]> {
    let mut at = 240;
    while at < bootp.len() {
        match bootp[at] {
            0 => at += 1,
            255 => return None,
            c => {
                let len = bootp[at + 1] as usize;
                if c == code {
                    return Some(&bootp[at + 2..at + 2 + len]);
                }
                at += 2 + len;
            }
        }
    }
    None
}

pub fn classify(f: &[u8]) -> Kind {
    if f.len() >= 42 && be16(f, 12) == 0x0806 {
        let a = &f[14..];
        return Kind::Arp { op: be16(a, 6), spa: a[14..18].try_into().unwrap(), tpa: a[24..28].try_into().unwrap() };
    }
    if f.len() >= 54 && be16(f, 12) == 0x86dd {
        return Kind::Ipv6;
    }
    let Some(p) = ip_packet(f) else { return Kind::Other };
    let ihl = (p[0] & 15) as usize * 4;
    let body = &p[ihl..];
    match p[9] {
        1 => Kind::Icmp { kind: body[0] },
        6 => Kind::Tcp { flags: body[13] },
        17 if be16(body, 2) == 67 || be16(body, 2) == 68 => {
            Kind::Dhcp { message: dhcp_option(&body[8..], 53).map_or(0, |d| d[0]) }
        }
        17 => Kind::Udp { dst: (p[16..20].try_into().unwrap(), be16(body, 2)) },
        _ => Kind::Other,
    }
}

/// A fake of QEMU's user network at 10.0.2.2: DHCP (from libslirp's bootp.c: replies broadcast
/// from 10.0.2.2, options 53, 54, 1, 3, 6 and 51 in that order, a 24-hour lease, messages shorter
/// than 548 bytes ignored), ARP for 10.0.2.2 and 10.0.2.3, and ping to 10.0.2.2.
#[derive(Default)]
pub struct Slirp {
    leases: Vec<[u8; 6]>,
    pub received: Vec<Vec<u8>>,
    pub discovers: usize,
    pub requests: usize,
    pub too_short: usize,
    /// DISCOVERs to ignore, to see the client retry.
    pub ignore_discovers: usize,
}

impl Slirp {
    pub fn handle(&mut self, f: &[u8]) -> Vec<Vec<u8>> {
        self.received.push(f.to_vec());
        if f.len() >= 42 && be16(f, 12) == 0x0806 {
            let a = &f[14..];
            let tpa: Ip = a[24..28].try_into().unwrap();
            if be16(a, 6) == 1 && (tpa == GATEWAY || tpa == DNS) {
                let sha: [u8; 6] = a[8..14].try_into().unwrap();
                let spa: Ip = a[14..18].try_into().unwrap();
                let mine = [0x52, 0x55, tpa[0], tpa[1], tpa[2], tpa[3]];
                return vec![arp_frame(2, sha, mine, tpa, sha, spa)];
            }
            return vec![];
        }
        let Some(p) = ip_packet(f) else { return vec![] };
        let ihl = (p[0] & 15) as usize * 4;
        let dst: Ip = p[16..20].try_into().unwrap();
        let src: Ip = p[12..16].try_into().unwrap();
        let body = &p[ihl..];
        let src_mac: [u8; 6] = f[6..12].try_into().unwrap();
        match p[9] {
            17 if be16(body, 2) == 67 && (dst == GATEWAY || dst == [255; 4]) => self.dhcp(&body[8..]),
            1 if dst == GATEWAY && body[0] == 8 => {
                let mut reply = body.to_vec();
                reply[0] = 0;
                vec![icmp_frame(src_mac, SERVER_MAC, GATEWAY, src, reply)]
            }
            _ => vec![],
        }
    }

    fn dhcp(&mut self, bp: &[u8]) -> Vec<Vec<u8>> {
        if bp.len() < 548 {
            self.too_short += 1;
            return vec![];
        }
        if bp[0] != 1 {
            return vec![];
        }
        let chaddr: [u8; 6] = bp[28..34].try_into().unwrap();
        let kind = dhcp_option(bp, 53).map_or(0, |d| d[0]);
        let index = match self.leases.iter().position(|m| *m == chaddr) {
            Some(i) => i,
            None => {
                self.leases.push(chaddr);
                self.leases.len() - 1
            }
        };
        let given = address(index);
        let reply = match kind {
            1 => {
                self.discovers += 1;
                if self.ignore_discovers > 0 {
                    self.ignore_discovers -= 1;
                    return vec![];
                }
                2
            }
            3 => {
                self.requests += 1;
                let ciaddr: Ip = bp[12..16].try_into().unwrap();
                let wanted = dhcp_option(bp, 50).map(|d| <Ip>::try_from(d).unwrap()).unwrap_or(ciaddr);
                if wanted == given { 5 } else { 6 }
            }
            _ => return vec![],
        };
        let mut r = vec![0u8; 548];
        r[0] = 2;
        r[1] = 1;
        r[2] = 6;
        r[4..8].copy_from_slice(&bp[4..8]);
        r[16..20].copy_from_slice(&given);
        r[20..24].copy_from_slice(&GATEWAY);
        r[28..34].copy_from_slice(&chaddr);
        r[236..240].copy_from_slice(&[99, 130, 83, 99]);
        let mut options = vec![53, 1, reply, 54, 4];
        options.extend_from_slice(&GATEWAY);
        if reply != 6 {
            options.extend_from_slice(&[1, 4]);
            options.extend_from_slice(&NETMASK);
            options.extend_from_slice(&[3, 4]);
            options.extend_from_slice(&GATEWAY);
            options.extend_from_slice(&[6, 4]);
            options.extend_from_slice(&DNS);
            options.extend_from_slice(&[51, 4]);
            options.extend_from_slice(&86400u32.to_be_bytes());
        }
        options.push(255);
        r[240..240 + options.len()].copy_from_slice(&options);
        vec![udp_frame(BROADCAST, SERVER_MAC, (GATEWAY, 67), ([255; 4], 68), &r, true)]
    }
}

struct InFlight {
    at: u64,
    order: u64,
    from: usize,
    frame: Vec<u8>,
}

/// Stacks and the fake server on one cable. Node `stacks.len()` is the server.
pub struct Net {
    pub now: u64,
    pub stacks: Vec<Stack>,
    pub server: Slirp,
    pub latency_ms: u64,
    /// Frames lost and frames held back (so later ones overtake them), per thousand.
    pub loss_per_thousand: u64,
    pub reorder_per_thousand: u64,
    pub reorder_ms: u64,
    /// The cable is cut: nothing arrives anywhere.
    pub cut: bool,
    /// How far the clock may jump at once. Traffic to a stack's own address never reaches the
    /// cable, so the bench cannot see it and would jump straight to the next timer.
    pub max_jump_ms: Option<u64>,
    /// Every frame each stack sent, with when.
    pub sent: Vec<Vec<(u64, Vec<u8>)>>,
    pub lost: usize,
    /// Times `next_timeout` said 0 although `poll` had just said there was nothing to send.
    pub spins: usize,
    wire: Vec<InFlight>,
    order: u64,
    rng: u64,
    idle: bool,
}

impl Net {
    pub fn new(stacks: usize) -> Net {
        Net {
            now: 1_000,
            stacks: (0..stacks).map(|i| Stack::new(mac(i), 0x5eed_0000 + i as u64 * 7919)).collect(),
            server: Slirp::default(),
            latency_ms: 1,
            loss_per_thousand: 0,
            reorder_per_thousand: 0,
            reorder_ms: 3,
            cut: false,
            max_jump_ms: None,
            sent: vec![Vec::new(); stacks],
            lost: 0,
            spins: 0,
            wire: Vec::new(),
            order: 0,
            rng: 0x2545_f491_4f6c_dd1d,
            idle: false,
        }
    }

    fn random(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    /// Turns every stack on and waits for DHCP.
    pub fn bring_up(&mut self) {
        let now = self.now;
        for s in &mut self.stacks {
            s.up(now);
        }
        assert!(self.run_until(30_000, |n| n.stacks.iter().all(|s| s.config().is_some())), "DHCP did not finish");
        for (i, s) in self.stacks.iter().enumerate() {
            assert_eq!(s.config().unwrap().address, address(i));
        }
    }

    fn transmit(&mut self, from: usize, frame: Vec<u8>) {
        if self.cut {
            self.lost += 1;
            return;
        }
        if self.loss_per_thousand > 0 && self.random() % 1000 < self.loss_per_thousand {
            self.lost += 1;
            return;
        }
        let late = self.reorder_per_thousand > 0 && self.random() % 1000 < self.reorder_per_thousand;
        let at = self.now + self.latency_ms + if late { self.reorder_ms } else { 0 };
        self.order += 1;
        self.wire.push(InFlight { at, order: self.order, from, frame });
    }

    fn deliver(&mut self, d: InFlight) {
        let dst: [u8; 6] = d.frame[..6].try_into().unwrap();
        let server = self.stacks.len();
        for i in 0..=server {
            if i == d.from {
                continue;
            }
            let node_mac = if i == server { SERVER_MAC } else { mac(i) };
            // N2b: IPv6's multicast (33:33:...) reaches every stack, which keeps its own groups'.
            let multicast = i != server && dst[..2] == [0x33, 0x33];
            if dst != BROADCAST && dst != node_mac && !multicast && !(i == server && dst[..2] == [0x52, 0x55]) {
                continue;
            }
            if i == server {
                for reply in self.server.handle(&d.frame) {
                    self.transmit(server, reply);
                }
            } else {
                self.stacks[i].receive(&d.frame, self.now);
            }
        }
    }

    /// One step: everything the stacks have to send goes on the wire, everything due arrives,
    /// and if nothing happened the clock jumps to the next thing that will.
    pub fn step(&mut self) {
        let mut busy = false;
        for i in 0..self.stacks.len() {
            while let Some(f) = self.stacks[i].poll(self.now) {
                busy = true;
                self.sent[i].push((self.now, f.clone()));
                self.transmit(i, f);
            }
            if self.stacks[i].next_timeout(self.now) == Some(0) {
                self.spins += 1;
            }
        }
        let now = self.now;
        let mut due: Vec<InFlight> = Vec::new();
        let mut i = 0;
        while i < self.wire.len() {
            if self.wire[i].at <= now {
                due.push(self.wire.swap_remove(i));
            } else {
                i += 1;
            }
        }
        due.sort_by_key(|d| (d.at, d.order));
        for d in due {
            busy = true;
            self.deliver(d);
        }
        // The first idle step only lets the caller look (polling may have changed a state
        // without sending anything); the second one moves the clock.
        if busy || !std::mem::replace(&mut self.idle, !busy) {
            return;
        }
        self.idle = false;
        {
            let mut next = self.wire.iter().map(|w| w.at).min();
            for s in &self.stacks {
                if let Some(t) = s.next_timeout(self.now) {
                    next = Some(next.map_or(self.now + t, |n| n.min(self.now + t)));
                }
            }
            let to = next.unwrap_or(self.now + 100).max(self.now + 1);
            self.now = self.max_jump_ms.map_or(to, |most| to.min(self.now + most));
        }
    }

    /// Steps until `done` says so (it may also act, as a program would), or `limit_ms` of fake
    /// time pass. True if `done` was reached.
    pub fn run_until(&mut self, limit_ms: u64, mut done: impl FnMut(&mut Net) -> bool) -> bool {
        let end = self.now + limit_ms;
        loop {
            if done(self) {
                return true;
            }
            if self.now > end {
                return false;
            }
            self.step();
        }
    }

    /// Frames stack `i` sent from `since` on.
    pub fn sent_since(&self, i: usize, since: u64) -> Vec<Kind> {
        self.sent[i].iter().filter(|(t, _)| *t >= since).map(|(_, f)| classify(f)).collect()
    }
}

pub fn qemu_config(n: usize) -> Config {
    Config { address: address(n), netmask: NETMASK, gateway: GATEWAY, dns: DNS, lease_secs: 86400 }
}

/// Deterministic pseudo-random bytes.
pub fn pattern(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}
