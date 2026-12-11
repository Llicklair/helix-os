//! The way out: Ethernet frames, ARP (RFC 826) and the choice of next hop. Everything the stack
//! sends goes through `route`, which fills in the destination MAC address or holds the frame until
//! ARP has it.

use crate::wire::*;
use crate::{Addr, Config, Error, Ip};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec;
use alloc::vec::Vec;

/// How long an answer is believed.
const ARP_ENTRY_MS: u64 = 60_000;
/// In the last stretch of an entry, a use asks again while it still sends with the old answer, so
/// a busy connection does not stall when the entry runs out.
const ARP_REFRESH_MS: u64 = 10_000;
const ARP_RETRY_MS: u64 = 1_000;
/// Requests sent for an address before giving up on it (RFC 1122 2.3.2.1 asks for a limit).
const ARP_ATTEMPTS: u32 = 3;
/// Packets held per address while ARP asks; more are dropped (TCP sends them again).
const ARP_QUEUE: usize = 8;
const ARP_ENTRIES: usize = 256;

struct Entry {
    mac: [u8; 6],
    expires: u64,
    asked: bool,
}

struct Pending {
    frames: VecDeque<Vec<u8>>,
    sent: u32,
    next: u64,
}

/// The fields of a TCP segment the stack sends (RFC 9293 3.1).
pub(crate) struct TcpHeader {
    /// N2b: IPv4's mapped, or IPv6's.
    pub local: (Addr, u16),
    pub remote: (Addr, u16),
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub mss: Option<u16>,
}

pub(crate) struct Link {
    pub mac: [u8; 6],
    pub config: Option<Config>,
    /// Frames ready for the wire, in order.
    pub out: VecDeque<Vec<u8>>,
    /// Frames to our own address: they come back in as received, never reach the wire.
    pub loopback: VecDeque<Vec<u8>>,
    entries: BTreeMap<Ip, Entry>,
    pending: BTreeMap<Ip, Pending>,
    ip_id: u16,
}

/// A TCP segment's length: its header (with MSS, 4 bytes more) and `len` bytes of payload.
pub(crate) fn tcp_length(h: &TcpHeader, len: usize) -> usize {
    20 + if h.mss.is_some() { 4 } else { 0 } + len
}

/// A TCP segment into `t` (its length, `tcp_length`'s), its checksum left 0: the header, and the
/// payload `fill` writes. IPv4's and (N2b) IPv6's alike.
pub(crate) fn write_tcp(t: &mut [u8], h: &TcpHeader, fill: impl FnOnce(&mut [u8])) {
    let options = if h.mss.is_some() { 4 } else { 0 };
    put16(t, 0, h.local.1);
    put16(t, 2, h.remote.1);
    put32(t, 4, h.seq);
    put32(t, 8, h.ack);
    t[12] = (((20 + options) / 4) << 4) as u8;
    t[13] = h.flags;
    put16(t, 14, h.window);
    put16(t, 16, 0);
    if let Some(mss) = h.mss {
        t[20] = 2;
        t[21] = 4;
        put16(t, 22, mss);
    }
    fill(&mut t[20 + options..]);
}

impl Link {
    pub(crate) fn new(mac: [u8; 6], ip_id: u16) -> Link {
        Link {
            mac,
            config: None,
            out: VecDeque::new(),
            loopback: VecDeque::new(),
            entries: BTreeMap::new(),
            pending: BTreeMap::new(),
            ip_id,
        }
    }

    pub(crate) fn address(&self) -> Ip {
        self.config.map_or(ZERO_IP, |c| c.address)
    }

    /// The limited broadcast, or the broadcast of our subnet.
    pub(crate) fn is_broadcast(&self, ip: Ip) -> bool {
        if ip == BROADCAST_IP {
            return true;
        }
        match self.config {
            Some(c) => (0..4).all(|i| ip[i] == c.address[i] | !c.netmask[i]) && c.netmask != BROADCAST_IP,
            None => false,
        }
    }

    /// Same subnet: the destination itself. Elsewhere: the gateway, if there is one.
    pub(crate) fn next_hop(&self, dst: Ip) -> Option<Ip> {
        let c = self.config?;
        if (0..4).all(|i| dst[i] & c.netmask[i] == c.address[i] & c.netmask[i]) {
            Some(dst)
        } else if c.gateway != ZERO_IP {
            Some(c.gateway)
        } else {
            None
        }
    }

    /// A frame for an IP packet with `len` bytes of payload, zeroed: the Ethernet header (but for
    /// its destination, which `route` writes) and the IP header, checksum included, are done.
    /// TTL 64 and DF, since the stack neither fragments nor reassembles.
    pub(crate) fn ip_frame(&mut self, src: Ip, dst: Ip, proto: u8, len: usize) -> Vec<u8> {
        let total = IP_HEADER + len;
        let mut f = vec![0u8; (ETH_HEADER + total).max(MIN_FRAME)];
        f[6..12].copy_from_slice(&self.mac);
        put16(&mut f, 12, ETHERTYPE_IPV4);
        let ip = &mut f[ETH_HEADER..TRANSPORT];
        ip[0] = 0x45;
        put16(ip, 2, total as u16);
        put16(ip, 4, self.ip_id);
        self.ip_id = self.ip_id.wrapping_add(1);
        put16(ip, 6, 0x4000);
        ip[8] = 64;
        ip[9] = proto;
        ip[12..16].copy_from_slice(&src);
        ip[16..20].copy_from_slice(&dst);
        let c = checksum(ip);
        put16(ip, 10, c);
        f
    }

    /// Builds a TCP segment whose `len` bytes of payload `fill` writes, and sends it.
    pub(crate) fn send_tcp(
        &mut self,
        h: &TcpHeader,
        len: usize,
        fill: impl FnOnce(&mut [u8]),
        now: u64,
    ) -> Result<(), Error> {
        let (Some(src), Some(dst)) = (h.local.0.ipv4(), h.remote.0.ipv4()) else { return Err(Error::InvalidInput) };
        let tlen = tcp_length(h, len);
        let mut f = self.ip_frame(src, dst, PROTO_TCP, tlen);
        let t = &mut f[TRANSPORT..TRANSPORT + tlen];
        write_tcp(t, h, fill);
        let c = fold(sum(t, pseudo(src, dst, PROTO_TCP, tlen)));
        put16(t, 16, c);
        self.route(f, dst, now)
    }

    pub(crate) fn send_udp(&mut self, src: (Ip, u16), dst: (Ip, u16), data: &[u8], now: u64) -> Result<(), Error> {
        let ulen = 8 + data.len();
        let mut f = self.ip_frame(src.0, dst.0, PROTO_UDP, ulen);
        let u = &mut f[TRANSPORT..TRANSPORT + ulen];
        put16(u, 0, src.1);
        put16(u, 2, dst.1);
        put16(u, 4, ulen as u16);
        u[8..].copy_from_slice(data);
        // RFC 768: a computed 0 is sent as all ones, since 0 means "no checksum".
        let c = match fold(sum(u, pseudo(src.0, dst.0, PROTO_UDP, ulen))) {
            0 => 0xffff,
            c => c,
        };
        put16(u, 6, c);
        self.route(f, dst.0, now)
    }

    /// Sends an ICMP message as it is: the caller wrote its checksum.
    pub(crate) fn send_icmp(&mut self, dst: Ip, icmp: &[u8], now: u64) -> Result<(), Error> {
        let src = self.address();
        let mut f = self.ip_frame(src, dst, PROTO_ICMP, icmp.len());
        f[TRANSPORT..TRANSPORT + icmp.len()].copy_from_slice(icmp);
        self.route(f, dst, now)
    }

    /// Puts the frame on its way: to everyone, back to ourselves, or to the MAC address of the
    /// next hop, asking ARP for it first if needed.
    pub(crate) fn route(&mut self, mut f: Vec<u8>, dst: Ip, now: u64) -> Result<(), Error> {
        if self.is_broadcast(dst) {
            f[..6].copy_from_slice(&BROADCAST_MAC);
            self.out.push_back(f);
            return Ok(());
        }
        let Some(c) = self.config else { return Err(Error::NoRoute) };
        if dst == c.address {
            self.loopback.push_back(f);
            return Ok(());
        }
        if dst[0] == 127 || dst[0] >= 224 || dst == ZERO_IP {
            return Err(Error::NoRoute);
        }
        let hop = self.next_hop(dst).ok_or(Error::NoRoute)?;
        if let Some(e) = self.entries.get_mut(&hop)
            && e.expires > now
        {
            f[..6].copy_from_slice(&e.mac);
            self.out.push_back(f);
            if e.expires - now < ARP_REFRESH_MS && !e.asked {
                e.asked = true;
                self.request(hop);
            }
            return Ok(());
        }
        let fresh = !self.pending.contains_key(&hop);
        let p =
            self.pending.entry(hop).or_insert(Pending { frames: VecDeque::new(), sent: 1, next: now + ARP_RETRY_MS });
        if p.frames.len() < ARP_QUEUE {
            p.frames.push_back(f);
        }
        if fresh {
            self.request(hop);
        }
        Ok(())
    }

    fn arp_frame(&self, op: u16, eth_dst: [u8; 6], tha: [u8; 6], tpa: Ip) -> Vec<u8> {
        let mut f = vec![0u8; MIN_FRAME];
        f[..6].copy_from_slice(&eth_dst);
        f[6..12].copy_from_slice(&self.mac);
        put16(&mut f, 12, ETHERTYPE_ARP);
        let a = &mut f[ETH_HEADER..ETH_HEADER + 28];
        put16(a, 0, 1);
        put16(a, 2, ETHERTYPE_IPV4);
        a[4] = 6;
        a[5] = 4;
        put16(a, 6, op);
        a[8..14].copy_from_slice(&self.mac);
        a[14..18].copy_from_slice(&self.address());
        a[18..24].copy_from_slice(&tha);
        a[24..28].copy_from_slice(&tpa);
        f
    }

    fn request(&mut self, ip: Ip) {
        let f = self.arp_frame(1, BROADCAST_MAC, [0; 6], ip);
        self.out.push_back(f);
    }

    /// An ARP packet (after the Ethernet header). RFC 826's merge: an address we already know is
    /// updated by anything it says; a new one is learnt only when the packet is for us.
    pub(crate) fn arp_input(&mut self, a: &[u8], now: u64) {
        if a.len() < 28 || get16(a, 0) != 1 || get16(a, 2) != ETHERTYPE_IPV4 || a[4] != 6 || a[5] != 4 {
            return;
        }
        let Some(c) = self.config else { return };
        let op = get16(a, 6);
        let sha = mac_at(a, 8);
        let spa = ip_at(a, 14);
        let tpa = ip_at(a, 24);
        let usable = spa != ZERO_IP && spa != c.address && sha[0] & 1 == 0;
        if usable && (self.entries.contains_key(&spa) || tpa == c.address) {
            self.learn(spa, sha, now);
        }
        if op == 1 && tpa == c.address {
            let f = self.arp_frame(2, sha, sha, spa);
            self.out.push_back(f);
        }
    }

    fn learn(&mut self, ip: Ip, mac: [u8; 6], now: u64) {
        if self.entries.len() >= ARP_ENTRIES && !self.entries.contains_key(&ip) {
            self.entries.retain(|_, e| e.expires > now);
            if self.entries.len() >= ARP_ENTRIES
                && let Some(first) = self.entries.keys().next().copied()
            {
                self.entries.remove(&first);
            }
        }
        self.entries.insert(ip, Entry { mac, expires: now + ARP_ENTRY_MS, asked: false });
        if let Some(p) = self.pending.remove(&ip) {
            for mut f in p.frames {
                f[..6].copy_from_slice(&mac);
                self.out.push_back(f);
            }
        }
    }

    /// Asks again for what is still unanswered, and returns the addresses given up on (their held
    /// packets are dropped).
    pub(crate) fn arp_tick(&mut self, now: u64) -> Vec<Ip> {
        let mut failed = Vec::new();
        let mut ask = Vec::new();
        for (ip, p) in self.pending.iter_mut() {
            if now >= p.next {
                if p.sent >= ARP_ATTEMPTS {
                    failed.push(*ip);
                } else {
                    p.sent += 1;
                    p.next = now + ARP_RETRY_MS;
                    ask.push(*ip);
                }
            }
        }
        for ip in &failed {
            self.pending.remove(ip);
        }
        for ip in ask {
            self.request(ip);
        }
        failed
    }

    pub(crate) fn arp_deadline(&self) -> Option<u64> {
        self.pending.values().map(|p| p.next).min()
    }

    /// What ARP believes about `ip` now (for tests and diagnostics).
    pub(crate) fn arp_lookup(&self, ip: Ip, now: u64) -> Option<[u8; 6]> {
        self.entries.get(&ip).filter(|e| e.expires > now).map(|e| e.mac)
    }

    /// A new address makes what ARP learnt and holds meaningless.
    pub(crate) fn forget(&mut self) {
        self.entries.clear();
        self.pending.clear();
    }
}
