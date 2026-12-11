//! IPv6 for a card (docs/ampliacion.md, N2), from the RFCs, sans-IO as the rest of the stack:
//! - its link-local address (fe80::/64 and the card's MAC as an EUI-64, RFC 4291), and one of each
//!   prefix a router gives to make one with (SLAAC, RFC 4862), each checked first for a duplicate
//!   (DAD: a neighbour solicitation from ::, one second, RFC 4862 5.4);
//! - routers asked for (three router solicitations, four seconds apart, RFC 4861 6.3.7) and their
//!   advertisements taken: the default router, the prefixes (A flag), the MTU, and the DNS servers
//!   (RDNSS, RFC 8106);
//! - neighbour discovery (RFC 4861 7): who has an address (solicitations to its solicited-node
//!   group, three a second apart, the packets for it waiting meanwhile), and the answers to those
//!   that ask for ours;
//! - ICMPv6 (RFC 4443): echo answered.
//!
//! UDP and TCP over it are lib.rs's (N2b), with the IPv4 ones. What it does not do yet: privacy
//! addresses (RFC 8981), DHCPv6, fragments (they are dropped), extension headers (a packet with
//! one is not looked at).

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;

use crate::wire::{ETH_HEADER, MTU, fold, get16, get32, mac_at, put16, sum};

pub type Ip6 = [u8; 16];

pub(crate) const ETHERTYPE_IPV6: u16 = 0x86dd;
const HEADER: usize = 40;
const ICMPV6: u8 = 58;
const ECHO_REQUEST: u8 = 128;
const ECHO_REPLY: u8 = 129;
const ROUTER_SOLICITATION: u8 = 133;
const ROUTER_ADVERTISEMENT: u8 = 134;
const NEIGHBOR_SOLICITATION: u8 = 135;
const NEIGHBOR_ADVERTISEMENT: u8 = 136;
/// Options of neighbour discovery.
const SOURCE_LINK: u8 = 1;
const TARGET_LINK: u8 = 2;
const PREFIX_INFO: u8 = 3;
const OPTION_MTU: u8 = 5;
const RDNSS: u8 = 25;

pub const UNSPECIFIED: Ip6 = [0; 16];
pub const ALL_NODES: Ip6 = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
pub const ALL_ROUTERS: Ip6 = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];

/// RFC 4861 10: the protocol's constants, in milliseconds.
const RTR_SOLICITATION_INTERVAL: u64 = 4000;
const MAX_RTR_SOLICITATIONS: u8 = 3;
const RETRANS_TIMER: u64 = 1000;
const MAX_MULTICAST_SOLICIT: u8 = 3;
const REACHABLE_TIME: u64 = 30_000;
/// Packets kept for a neighbour not resolved yet (RFC 4861 7.2.2: at least one).
const QUEUED_MOST: usize = 8;

/// What a card has of IPv6, as programs would be told it (N2b, `ip -6 addr`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config6 {
    pub link_local: Ip6,
    /// Addresses made from routers' prefixes: (address, prefix length).
    pub global: Vec<(Ip6, u8)>,
    pub router: Option<Ip6>,
    pub dns: Vec<Ip6>,
    pub mtu: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Its duplicate detection runs until then.
    Tentative(u64),
    Ready,
}

#[derive(Clone, Debug)]
struct Address {
    ip: Ip6,
    prefix: u8,
    state: State,
    /// When it is no longer valid (u64::MAX: never: the link-local one).
    valid_until: u64,
}

struct Neighbor {
    mac: Option<[u8; 6]>,
    /// Resolving: solicitations sent, when the next goes, and the packets that wait for it.
    tries: u8,
    next: u64,
    waiting: VecDeque<Vec<u8>>,
    /// Reachable until then (an answer to a solicitation of ours; others say less).
    until: u64,
}

pub struct Ipv6 {
    mac: [u8; 6],
    addresses: Vec<Address>,
    router: Option<(Ip6, u64)>,
    dns: Vec<(Ip6, u64)>,
    mtu: u32,
    neighbors: BTreeMap<Ip6, Neighbor>,
    solicit: Option<(u8, u64)>,
    hop_limit: u8,
    /// Frames to send, whole (Ethernet II).
    pub out: VecDeque<Vec<u8>>,
    /// Packets to us that are not ICMPv6 (for N2b's transports): (source, destination, next
    /// header, payload).
    pub delivered: VecDeque<(Ip6, Ip6, u8, Vec<u8>)>,
}

/// The EUI-64 interface identifier of a MAC (RFC 4291 2.5.1): ff:fe in the middle, the U/L bit
/// turned.
pub fn eui64(mac: [u8; 6]) -> [u8; 8] {
    [mac[0] ^ 2, mac[1], mac[2], 0xff, 0xfe, mac[3], mac[4], mac[5]]
}

/// fe80::/64 with the MAC's identifier.
pub fn link_local(mac: [u8; 6]) -> Ip6 {
    let mut ip = [0u8; 16];
    ip[0] = 0xfe;
    ip[1] = 0x80;
    ip[8..].copy_from_slice(&eui64(mac));
    ip
}

/// The solicited-node group of an address (RFC 4291 2.7.1): ff02::1:ffXX:XXXX.
pub fn solicited_node(ip: &Ip6) -> Ip6 {
    let mut g = [0u8; 16];
    g[0] = 0xff;
    g[1] = 2;
    g[11] = 1;
    g[12] = 0xff;
    g[13..].copy_from_slice(&ip[13..]);
    g
}

/// The MAC of a multicast group (RFC 2464 7): 33:33 and its last four bytes.
pub fn multicast_mac(ip: &Ip6) -> [u8; 6] {
    [0x33, 0x33, ip[12], ip[13], ip[14], ip[15]]
}

pub fn is_multicast(ip: &Ip6) -> bool {
    ip[0] == 0xff
}

pub fn is_link_local(ip: &Ip6) -> bool {
    ip[0] == 0xfe && ip[1] & 0xc0 == 0x80
}

fn ip6_at(b: &[u8], at: usize) -> Ip6 {
    b[at..at + 16].try_into().unwrap()
}

/// Whether `ip` is in `prefix`/`len`.
fn within(ip: &Ip6, prefix: &Ip6, len: u8) -> bool {
    let (bytes, bits) = ((len / 8) as usize, len % 8);
    ip[..bytes] == prefix[..bytes] && (bits == 0 || (ip[bytes] ^ prefix[bytes]) >> (8 - bits) == 0)
}

/// The ICMPv6 (or UDP, TCP) checksum, with its pseudo-header (RFC 8200 8.1).
pub fn checksum6(src: &Ip6, dst: &Ip6, next: u8, payload: &[u8]) -> u16 {
    let mut acc = sum(src, 0);
    acc = sum(dst, acc);
    acc += payload.len() as u64;
    acc += next as u64;
    fold(sum(payload, acc))
}

impl Ipv6 {
    pub fn new(mac: [u8; 6]) -> Ipv6 {
        Ipv6 {
            mac,
            addresses: Vec::new(),
            router: None,
            dns: Vec::new(),
            mtu: MTU as u32,
            neighbors: BTreeMap::new(),
            solicit: None,
            hop_limit: 64,
            out: VecDeque::new(),
            delivered: VecDeque::new(),
        }
    }

    /// The card is up: its link-local address, checked; then routers are asked for.
    pub fn up(&mut self, now: u64) {
        *self = Ipv6::new(self.mac);
        let ll = link_local(self.mac);
        self.addresses.push(Address {
            ip: ll,
            prefix: 64,
            state: State::Tentative(now + RETRANS_TIMER),
            valid_until: u64::MAX,
        });
        self.send_dad(&ll, now);
        self.solicit = Some((0, now + RETRANS_TIMER));
    }

    pub fn down(&mut self) {
        *self = Ipv6::new(self.mac);
    }

    pub fn config(&self) -> Option<Config6> {
        let ready = |a: &&Address| a.state == State::Ready;
        let link_local = self.addresses.iter().filter(ready).find(|a| is_link_local(&a.ip))?.ip;
        Some(Config6 {
            link_local,
            global: self
                .addresses
                .iter()
                .filter(ready)
                .filter(|a| !is_link_local(&a.ip))
                .map(|a| (a.ip, a.prefix))
                .collect(),
            router: self.router.map(|r| r.0),
            dns: self.dns.iter().map(|d| d.0).collect(),
            mtu: self.mtu,
        })
    }

    /// Whether `ip` is one of its addresses (ready ones, unless `tentative`).
    fn ours(&self, ip: &Ip6, tentative: bool) -> bool {
        self.addresses.iter().any(|a| a.ip == *ip && (tentative || a.state == State::Ready))
    }

    /// Whether a frame to `mac` is for this card: its own MAC, or a group it is in (all nodes, the
    /// solicited-node group of one of its addresses).
    pub fn wants_mac(&self, mac: [u8; 6]) -> bool {
        mac == self.mac
            || mac == multicast_mac(&ALL_NODES)
            || self.addresses.iter().any(|a| mac == multicast_mac(&solicited_node(&a.ip)))
    }

    /// When `tick` has work next.
    pub fn deadline(&self) -> Option<u64> {
        let dad = self.addresses.iter().filter_map(|a| match a.state {
            State::Tentative(t) => Some(t),
            State::Ready => None,
        });
        let resolving = self.neighbors.values().filter(|n| n.mac.is_none()).map(|n| n.next);
        let expiring = self
            .addresses
            .iter()
            .map(|a| a.valid_until)
            .chain(self.router.map(|r| r.1))
            .chain(self.dns.iter().map(|d| d.1))
            .filter(|&t| t != u64::MAX);
        dad.chain(resolving).chain(self.solicit.map(|s| s.1)).chain(expiring).min()
    }

    /// Its timers: duplicate detection done, router solicitations, neighbour solicitations again
    /// (or the packets waiting dropped), and what a router gave running out.
    pub fn tick(&mut self, now: u64) {
        for a in &mut self.addresses {
            if let State::Tentative(t) = a.state
                && t <= now
            {
                a.state = State::Ready;
            }
        }
        self.addresses.retain(|a| a.valid_until > now);
        if self.router.is_some_and(|r| r.1 <= now) {
            self.router = None;
        }
        self.dns.retain(|d| d.1 > now);
        if let Some((sent, at)) = self.solicit
            && at <= now
        {
            // A router solicitation from the link-local address once it is ready.
            if self.config().is_some() {
                let src = link_local(self.mac);
                let mut rs = alloc::vec![ROUTER_SOLICITATION, 0, 0, 0, 0, 0, 0, 0];
                rs.extend_from_slice(&[SOURCE_LINK, 1]);
                rs.extend_from_slice(&self.mac);
                self.send_icmp(&src, &ALL_ROUTERS, rs, 255, now);
                self.solicit =
                    (sent + 1 < MAX_RTR_SOLICITATIONS).then_some((sent + 1, now + RTR_SOLICITATION_INTERVAL));
            } else {
                self.solicit = Some((sent, now + RETRANS_TIMER));
            }
        }
        let mut gone = Vec::new();
        let mut again = Vec::new();
        for (ip, n) in &mut self.neighbors {
            if n.mac.is_some() || n.next > now {
                continue;
            }
            if n.tries >= MAX_MULTICAST_SOLICIT {
                gone.push(*ip);
            } else {
                n.tries += 1;
                n.next = now + RETRANS_TIMER;
                again.push(*ip);
            }
        }
        for ip in gone {
            self.neighbors.remove(&ip);
        }
        for ip in again {
            self.send_solicitation(&ip, now);
        }
    }

    /// N2b: the address of ours a packet to `dst` leaves from.
    pub fn source(&self, dst: &Ip6) -> Option<Ip6> {
        self.source_for(dst)
    }

    /// N2b: a packet from `src` (one of ours: a connection's), as `send`.
    pub fn send_as(&mut self, src: &Ip6, dst: &Ip6, next: u8, payload: &[u8], now: u64) -> bool {
        let hops = self.hop_limit;
        self.send_from(src, dst, next, payload, hops, now)
    }

    fn source_for(&self, dst: &Ip6) -> Option<Ip6> {
        let ready = |a: &&Address| a.state == State::Ready;
        if is_link_local(dst) || is_multicast(dst) {
            return self.addresses.iter().filter(ready).find(|a| is_link_local(&a.ip)).map(|a| a.ip);
        }
        self.addresses
            .iter()
            .filter(ready)
            .find(|a| !is_link_local(&a.ip))
            .or_else(|| self.addresses.iter().filter(ready).find(|a| is_link_local(&a.ip)))
            .map(|a| a.ip)
    }

    /// The neighbour a packet to `dst` goes to: itself if it is on the link, else the router.
    fn next_hop(&self, dst: &Ip6) -> Option<Ip6> {
        if is_link_local(dst) || self.addresses.iter().any(|a| !is_link_local(&a.ip) && within(dst, &a.ip, a.prefix)) {
            return Some(*dst);
        }
        self.router.map(|r| r.0)
    }

    /// A packet to `dst` (`next` its next header): from the right address of ours, to its
    /// neighbour's MAC, resolved first if it must be. False if there is no way.
    pub fn send(&mut self, dst: &Ip6, next: u8, payload: &[u8], now: u64) -> bool {
        let Some(src) = self.source_for(dst) else { return false };
        self.send_from(&src, dst, next, payload, self.hop_limit, now)
    }

    fn packet(&self, src: &Ip6, dst: &Ip6, next: u8, payload: &[u8], hops: u8) -> Vec<u8> {
        let mut p = alloc::vec![0u8; HEADER + payload.len()];
        p[0] = 0x60;
        put16(&mut p, 4, payload.len() as u16);
        p[6] = next;
        p[7] = hops;
        p[8..24].copy_from_slice(src);
        p[24..40].copy_from_slice(dst);
        p[HEADER..].copy_from_slice(payload);
        p
    }

    fn frame(&self, to: [u8; 6], packet: &[u8]) -> Vec<u8> {
        let mut f = alloc::vec![0u8; ETH_HEADER + packet.len()];
        f[0..6].copy_from_slice(&to);
        f[6..12].copy_from_slice(&self.mac);
        put16(&mut f, 12, ETHERTYPE_IPV6);
        f[ETH_HEADER..].copy_from_slice(packet);
        f
    }

    fn send_from(&mut self, src: &Ip6, dst: &Ip6, next: u8, payload: &[u8], hops: u8, now: u64) -> bool {
        if HEADER + payload.len() > self.mtu as usize {
            return false; // no fragments
        }
        let packet = self.packet(src, dst, next, payload, hops);
        if is_multicast(dst) {
            let f = self.frame(multicast_mac(dst), &packet);
            self.out.push_back(f);
            return true;
        }
        let Some(hop) = self.next_hop(dst) else { return false };
        match self.neighbors.get_mut(&hop) {
            Some(Neighbor { mac: Some(mac), .. }) => {
                let mac = *mac;
                let f = self.frame(mac, &packet);
                self.out.push_back(f);
            }
            Some(n) => {
                if n.waiting.len() >= QUEUED_MOST {
                    n.waiting.pop_front();
                }
                n.waiting.push_back(packet);
            }
            None => {
                let mut waiting = VecDeque::new();
                waiting.push_back(packet);
                self.neighbors
                    .insert(hop, Neighbor { mac: None, tries: 1, next: now + RETRANS_TIMER, waiting, until: 0 });
                self.send_solicitation(&hop, now);
            }
        }
        true
    }

    fn send_icmp(&mut self, src: &Ip6, dst: &Ip6, mut message: Vec<u8>, hops: u8, now: u64) {
        put16(&mut message, 2, 0);
        let c = checksum6(src, dst, ICMPV6, &message);
        put16(&mut message, 2, c);
        let _ = self.send_from(src, dst, ICMPV6, &message, hops, now);
    }

    /// Who has `target`: to its solicited-node group, from our link-local address (or :: while
    /// it is tentative).
    fn send_solicitation(&mut self, target: &Ip6, now: u64) {
        let src = self.source_for(target).unwrap_or(UNSPECIFIED);
        let mut ns = alloc::vec![NEIGHBOR_SOLICITATION, 0, 0, 0, 0, 0, 0, 0];
        ns.extend_from_slice(target);
        if src != UNSPECIFIED {
            ns.extend_from_slice(&[SOURCE_LINK, 1]);
            ns.extend_from_slice(&self.mac);
        }
        self.send_icmp(&src, &solicited_node(target), ns, 255, now);
    }

    /// Duplicate detection of `ip`: a solicitation for it from ::.
    fn send_dad(&mut self, ip: &Ip6, now: u64) {
        let mut ns = alloc::vec![NEIGHBOR_SOLICITATION, 0, 0, 0, 0, 0, 0, 0];
        ns.extend_from_slice(ip);
        self.send_icmp(&UNSPECIFIED, &solicited_node(ip), ns, 255, now);
    }

    /// An IPv6 packet that came in (after the Ethernet header), from `from` (its MAC).
    pub fn input(&mut self, p: &[u8], from: [u8; 6], now: u64) {
        if p.len() < HEADER || p[0] >> 4 != 6 {
            return;
        }
        let len = get16(p, 4) as usize;
        if HEADER + len > p.len() {
            return;
        }
        let (next, hops, src, dst) = (p[6], p[7], ip6_at(p, 8), ip6_at(p, 24));
        let payload = &p[HEADER..HEADER + len];
        let for_us =
            self.ours(&dst, true) || dst == ALL_NODES || self.addresses.iter().any(|a| dst == solicited_node(&a.ip));
        if !for_us {
            return;
        }
        if next != ICMPV6 {
            if self.ours(&dst, false) {
                self.delivered.push_back((src, dst, next, payload.to_vec()));
            }
            return;
        }
        if payload.len() < 4 || checksum6(&src, &dst, ICMPV6, payload) != 0 {
            return;
        }
        match payload[0] {
            ECHO_REQUEST if self.ours(&dst, false) || dst == ALL_NODES => {
                let mut reply = payload.to_vec();
                reply[0] = ECHO_REPLY;
                let from = if self.ours(&dst, false) { dst } else { self.source_for(&src).unwrap_or(dst) };
                reply[2] = 0;
                reply[3] = 0;
                let c = checksum6(&from, &src, ICMPV6, &reply);
                put16(&mut reply, 2, c);
                let hops = self.hop_limit;
                let _ = self.send_from(&from, &src, ICMPV6, &reply, hops, now);
            }
            ROUTER_ADVERTISEMENT if hops == 255 && is_link_local(&src) => self.advertisement(&src, payload, now),
            NEIGHBOR_SOLICITATION if hops == 255 && payload.len() >= 24 => {
                let target = ip6_at(payload, 8);
                if !self.ours(&target, true) {
                    return;
                }
                // Someone else doing DAD for an address of ours that is still tentative: it is
                // theirs (RFC 4862 5.4.3).
                if src == UNSPECIFIED {
                    if !self.ours(&target, false) {
                        self.addresses.retain(|a| a.ip != target);
                        return;
                    }
                } else if let Some(mac) = option(payload, 24, SOURCE_LINK) {
                    self.learn(&src, mac, false, now);
                }
                if !self.ours(&target, false) {
                    return;
                }
                let mut na = alloc::vec![NEIGHBOR_ADVERTISEMENT, 0, 0, 0, 0, 0, 0, 0];
                na[4] = if src == UNSPECIFIED { 0x20 } else { 0x60 }; // solicited (if asked), override
                na.extend_from_slice(&target);
                na.extend_from_slice(&[TARGET_LINK, 1]);
                na.extend_from_slice(&self.mac);
                let to = if src == UNSPECIFIED { ALL_NODES } else { src };
                self.send_icmp(&target, &to, na, 255, now);
            }
            NEIGHBOR_ADVERTISEMENT if hops == 255 && payload.len() >= 24 => {
                let target = ip6_at(payload, 8);
                // An answer for an address we are checking: someone has it.
                if self.addresses.iter().any(|a| a.ip == target && matches!(a.state, State::Tentative(_))) {
                    self.addresses.retain(|a| a.ip != target);
                    return;
                }
                let mac = option(payload, 24, TARGET_LINK).unwrap_or(from);
                self.learn(&target, mac, payload[4] & 0x40 != 0, now);
            }
            _ => {}
        }
    }

    /// `ip` is at `mac`: what waited for it goes now.
    fn learn(&mut self, ip: &Ip6, mac: [u8; 6], solicited: bool, now: u64) {
        let n = self.neighbors.entry(*ip).or_insert(Neighbor {
            mac: None,
            tries: 0,
            next: 0,
            waiting: VecDeque::new(),
            until: 0,
        });
        n.mac = Some(mac);
        if solicited {
            n.until = now + REACHABLE_TIME;
        }
        let waiting: Vec<Vec<u8>> = n.waiting.drain(..).collect();
        for packet in waiting {
            let f = self.frame(mac, &packet);
            self.out.push_back(f);
        }
    }

    /// A router's advertisement: it, as default router if its lifetime says so; its prefixes,
    /// addresses of ours; its MTU and DNS servers.
    fn advertisement(&mut self, src: &Ip6, m: &[u8], now: u64) {
        if m.len() < 16 {
            return;
        }
        if m[4] != 0 {
            self.hop_limit = m[4];
        }
        let lifetime = get16(m, 6) as u64 * 1000;
        self.router = (lifetime > 0).then_some((*src, now + lifetime));
        self.solicit = None;
        let mut at = 16;
        while at + 8 <= m.len() {
            let (kind, len) = (m[at], m[at + 1] as usize * 8);
            if len == 0 || at + len > m.len() {
                break;
            }
            let o = &m[at..at + len];
            match kind {
                SOURCE_LINK if len >= 8 => self.learn(src, mac_at(o, 2), false, now),
                OPTION_MTU if len >= 8 => {
                    let mtu = get32(o, 4);
                    if (1280..=MTU as u32).contains(&mtu) {
                        self.mtu = mtu;
                    }
                }
                PREFIX_INFO if len >= 32 => {
                    let (prefix_len, autonomous) = (o[2], o[3] & 0x40 != 0);
                    let (valid, preferred) = (get32(o, 4), get32(o, 8));
                    let prefix = ip6_at(o, 16);
                    // RFC 4862 5.5.3: a /64 that says A, not link-local, preferred within valid.
                    if !autonomous || prefix_len != 64 || is_link_local(&prefix) || preferred > valid {
                        at += len;
                        continue;
                    }
                    let mut ip = prefix;
                    ip[8..].copy_from_slice(&eui64(self.mac));
                    let until = if valid == u32::MAX { u64::MAX } else { now + valid as u64 * 1000 };
                    match self.addresses.iter_mut().find(|a| a.ip == ip) {
                        Some(a) => a.valid_until = until,
                        None if valid > 0 => {
                            self.addresses.push(Address {
                                ip,
                                prefix: 64,
                                state: State::Tentative(now + RETRANS_TIMER),
                                valid_until: until,
                            });
                            self.send_dad(&ip, now);
                        }
                        None => {}
                    }
                }
                RDNSS if len >= 24 => {
                    let life = get32(o, 4) as u64 * 1000;
                    let mut k = 8;
                    while k + 16 <= len {
                        let server = ip6_at(o, k);
                        self.dns.retain(|d| d.0 != server);
                        if life > 0 {
                            self.dns.push((server, now + life));
                        }
                        k += 16;
                    }
                }
                _ => {}
            }
            at += len;
        }
    }
}

/// The link-layer address of option `kind` among the options from `at` of message `m`.
fn option(m: &[u8], mut at: usize, kind: u8) -> Option<[u8; 6]> {
    while at + 8 <= m.len() {
        let len = m[at + 1] as usize * 8;
        if len == 0 || at + len > m.len() {
            return None;
        }
        if m[at] == kind {
            return Some(mac_at(m, at + 2));
        }
        at += len;
    }
    None
}
