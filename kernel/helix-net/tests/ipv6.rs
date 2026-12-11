//! N2 (docs/ampliacion.md): a card's IPv6 (ipv6.rs) against a router made from RFC 4861 and 4862:
//! its link-local address and duplicate detection, router solicitations, SLAAC from an
//! advertisement (with RDNSS and MTU), neighbour discovery both ways, echo, and a duplicate found.

use helix_net::ipv6::{self, ALL_NODES, ALL_ROUTERS, Ip6, Ipv6, UNSPECIFIED, checksum6, link_local, solicited_node};

const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
const ROUTER_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
const ROUTER: Ip6 = [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
const PREFIX: Ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const DNS: Ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x53];

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

/// A frame's IPv6 packet, its checksum checked: (src, dst, hop limit, ICMPv6 message).
fn icmp(f: &[u8]) -> (Ip6, Ip6, u8, Vec<u8>) {
    assert_eq!(be16(f, 12), 0x86dd);
    let p = &f[14..];
    assert_eq!(p[0] >> 4, 6);
    assert_eq!(p[6], 58);
    let len = be16(p, 4) as usize;
    let (src, dst): (Ip6, Ip6) = (p[8..24].try_into().unwrap(), p[24..40].try_into().unwrap());
    let m = p[40..40 + len].to_vec();
    assert_eq!(checksum6(&src, &dst, 58, &m), 0, "ICMPv6 checksum");
    (src, dst, p[7], m)
}

/// An IPv6 packet with an ICMPv6 message, its checksum made.
fn packet(src: Ip6, dst: Ip6, hops: u8, mut m: Vec<u8>) -> Vec<u8> {
    m[2] = 0;
    m[3] = 0;
    let c = checksum6(&src, &dst, 58, &m);
    m[2..4].copy_from_slice(&c.to_be_bytes());
    let mut p = vec![0x60, 0, 0, 0];
    p.extend_from_slice(&(m.len() as u16).to_be_bytes());
    p.extend_from_slice(&[58, hops]);
    p.extend_from_slice(&src);
    p.extend_from_slice(&dst);
    p.extend_from_slice(&m);
    p
}

/// The router's advertisement: lifetime 1800 s, its MAC, MTU 1480, the prefix (A, valid 1 day,
/// preferred 4 h) and a DNS server.
fn advertisement() -> Vec<u8> {
    let mut m = vec![134, 0, 0, 0, 64, 0, 0x07, 0x08, 0, 0, 0, 0, 0, 0, 0, 0];
    m.extend_from_slice(&[1, 1]);
    m.extend_from_slice(&ROUTER_MAC);
    m.extend_from_slice(&[5, 1, 0, 0, 0, 0, 0x05, 0xc8]);
    let mut prefix = vec![3, 4, 64, 0xc0];
    prefix.extend_from_slice(&86_400u32.to_be_bytes());
    prefix.extend_from_slice(&14_400u32.to_be_bytes());
    prefix.extend_from_slice(&[0; 4]);
    prefix.extend_from_slice(&PREFIX);
    m.extend_from_slice(&prefix);
    let mut rdnss = vec![25, 3, 0, 0];
    rdnss.extend_from_slice(&3600u32.to_be_bytes());
    rdnss.extend_from_slice(&DNS);
    m.extend_from_slice(&rdnss);
    m
}

fn drain(n: &mut Ipv6) -> Vec<Vec<u8>> {
    n.out.drain(..).collect()
}

fn global() -> Ip6 {
    let mut g = PREFIX;
    g[8..].copy_from_slice(&ipv6::eui64(MAC));
    g
}

/// Up, its link-local address checked, the router's advertisement taken, the global address
/// checked: ready at `now`.
fn configured() -> (Ipv6, u64) {
    let mut n = Ipv6::new(MAC);
    n.up(0);
    n.tick(1000);
    n.input(&packet(ROUTER, ALL_NODES, 255, advertisement()), ROUTER_MAC, 1100);
    n.tick(2100);
    drain(&mut n);
    (n, 2100)
}

#[test]
fn link_local_and_routers() {
    let mut n = Ipv6::new(MAC);
    n.up(0);
    let ll = link_local(MAC);
    assert_eq!(ll, [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0x50, 0x54, 0x00, 0xff, 0xfe, 0x12, 0x34, 0x56]);
    // Duplicate detection first: a solicitation for it, from ::, to its solicited-node group.
    let out = drain(&mut n);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0][..6], [0x33, 0x33, 0xff, 0x12, 0x34, 0x56]);
    let (src, dst, hops, m) = icmp(&out[0]);
    assert_eq!((src, dst, hops, m[0]), (UNSPECIFIED, solicited_node(&ll), 255, 135));
    assert_eq!(m[8..24], ll);
    assert!(n.config().is_none(), "tentative: not usable yet");
    // A second later it is ready, and routers are asked for, from it.
    n.tick(1000);
    assert_eq!(n.config().unwrap().link_local, ll);
    let out = drain(&mut n);
    let (src, dst, _, m) = icmp(&out[0]);
    assert_eq!((src, dst, m[0]), (ll, ALL_ROUTERS, 133));
    assert_eq!(m[8..16], [1, 1, 0x52, 0x54, 0x00, 0x12, 0x34, 0x56], "its source link-layer address");
    // Again 4 s later, and once more, and no more.
    let times: Vec<u64> = (1..20)
        .map(|s| s * 1000)
        .filter(|&t| {
            n.tick(t);
            !drain(&mut n).is_empty()
        })
        .collect();
    assert_eq!(times, vec![5000, 9000]);
}

#[test]
fn slaac_from_an_advertisement() {
    let mut n = Ipv6::new(MAC);
    n.up(0);
    n.tick(1000);
    drain(&mut n);
    n.input(&packet(ROUTER, ALL_NODES, 255, advertisement()), ROUTER_MAC, 1100);
    // The prefix gives an address, checked first.
    let out = drain(&mut n);
    let (src, _, _, m) = icmp(&out[0]);
    assert_eq!((src, m[0]), (UNSPECIFIED, 135));
    assert_eq!(m[8..24], global());
    assert!(n.config().unwrap().global.is_empty());
    n.tick(2100);
    let c = n.config().unwrap();
    assert_eq!(c.global, vec![(global(), 64)]);
    assert_eq!((c.router, c.dns, c.mtu), (Some(ROUTER), vec![DNS], 1480));
    // An advertisement with hop limit other than 255 is not a router's (RFC 4861 6.1.2).
    let mut n2 = Ipv6::new(MAC);
    n2.up(0);
    n2.tick(1000);
    n2.input(&packet(ROUTER, ALL_NODES, 64, advertisement()), ROUTER_MAC, 1100);
    n2.tick(2100);
    assert!(n2.config().unwrap().router.is_none());
}

#[test]
fn neighbours_both_ways() {
    let (mut n, now) = configured();
    // Someone asks for our address: an advertisement back, solicited and overriding.
    let asker: Ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9];
    let asker_mac = [2, 0, 0, 0, 0, 9];
    let mut ns = vec![135, 0, 0, 0, 0, 0, 0, 0];
    ns.extend_from_slice(&global());
    ns.extend_from_slice(&[1, 1]);
    ns.extend_from_slice(&asker_mac);
    n.input(&packet(asker, solicited_node(&global()), 255, ns), asker_mac, now);
    let out = drain(&mut n);
    assert_eq!(out[0][..6], asker_mac, "to its MAC, learned from its option");
    let (src, dst, _, m) = icmp(&out[0]);
    assert_eq!((src, dst, m[0], m[4]), (global(), asker, 136, 0x60));
    assert_eq!(m[24..32], [2, 1, 0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
    // A packet to a neighbour not known yet: a solicitation first, the packet waiting.
    let other: Ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x22];
    let other_mac = [2, 0, 0, 0, 0, 0x22];
    assert!(n.send(&other, 17, b"hola", now));
    let out = drain(&mut n);
    assert_eq!(out.len(), 1);
    let (_, dst, _, m) = icmp(&out[0]);
    assert_eq!((dst, m[0]), (solicited_node(&other), 135));
    let mut na = vec![136, 0, 0, 0, 0x60, 0, 0, 0];
    na.extend_from_slice(&other);
    na.extend_from_slice(&[2, 1]);
    na.extend_from_slice(&other_mac);
    n.input(&packet(other, global(), 255, na), other_mac, now + 10);
    let out = drain(&mut n);
    assert_eq!(out.len(), 1, "the packet that waited");
    assert_eq!(out[0][..6], other_mac);
    assert_eq!(out[0][14 + 6], 17);
    assert_eq!(&out[0][14 + 40..], b"hola");
    // Off the link: through the router, whose MAC its advertisement gave.
    let far: Ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    assert!(n.send(&far, 17, b"lejos", now));
    let out = drain(&mut n);
    assert_eq!(out[0][..6], ROUTER_MAC);
}

#[test]
fn echo_and_nobody_answering() {
    let (mut n, now) = configured();
    let pinger: Ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    let echo = vec![128, 0, 0, 0, 0x12, 0x34, 0, 1, b'p', b'i', b'n', b'g'];
    n.input(&packet(pinger, global(), 64, echo), ROUTER_MAC, now);
    let out = drain(&mut n);
    let (src, dst, _, m) = icmp(&out[0]);
    assert_eq!((src, dst, m[0]), (global(), pinger, 129));
    assert_eq!(m[4..], [0x12, 0x34, 0, 1, b'p', b'i', b'n', b'g']);
    // A neighbour that never answers: three solicitations a second apart, then given up.
    let silent: Ip6 = [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x77];
    assert!(n.send(&silent, 17, b"x", now));
    let mut asks = drain(&mut n).len();
    for t in 1..6 {
        n.tick(now + t * 1000);
        asks += drain(&mut n).len();
    }
    assert_eq!(asks, 3);
    assert!(n.deadline().is_none_or(|d| d > now + 6000));
}

#[test]
fn a_duplicate_is_not_used() {
    let mut n = Ipv6::new(MAC);
    n.up(0);
    drain(&mut n);
    // While its link-local address is tentative, someone says it has it.
    let ll = link_local(MAC);
    let mut na = vec![136, 0, 0, 0, 0x20, 0, 0, 0];
    na.extend_from_slice(&ll);
    na.extend_from_slice(&[2, 1, 9, 9, 9, 9, 9, 9]);
    n.input(&packet(ll, ALL_NODES, 255, na), [9; 6], 500);
    n.tick(1000);
    assert!(n.config().is_none(), "no link-local address: it was someone else's");
}
