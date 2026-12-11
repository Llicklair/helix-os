//! ARP (answers, the cache, holding packets, giving up) and ICMP (echo answered, raw handles).

mod common;

use common::*;
use helix_net::{Error, Stack};

const HOST: [u8; 4] = [10, 0, 2, 100];
const HOST_MAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x64];

/// A stack configured by the fake server, then taken off the bench to talk to it frame by frame.
fn configured() -> (Stack, u64) {
    let mut net = Net::new(1);
    net.bring_up();
    let now = net.now;
    (net.stacks.remove(0), now)
}

fn drain(s: &mut Stack, now: u64) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| s.poll(now)).collect()
}

#[test]
fn answers_arp_for_its_address_and_learns_who_asked() {
    let (mut s, now) = configured();
    s.receive(&arp_frame(1, BROADCAST, HOST_MAC, HOST, [0; 6], [10, 0, 2, 99]), now);
    assert!(drain(&mut s, now).is_empty(), "a request for another address gets no answer");
    assert_eq!(s.arp_entry(HOST, now), None, "and teaches nothing new");

    s.receive(&arp_frame(1, BROADCAST, HOST_MAC, HOST, [0; 6], address(0)), now);
    let out = drain(&mut s, now);
    assert_eq!(out.len(), 1);
    let r = &out[0];
    assert_eq!(r[..6], HOST_MAC);
    assert_eq!(r[6..12], mac(0));
    assert_eq!(r.len(), 60);
    let a = &r[14..];
    assert_eq!(be16(a, 6), 2);
    assert_eq!(a[8..14], mac(0));
    assert_eq!(a[14..18], address(0));
    assert_eq!(a[18..24], HOST_MAC);
    assert_eq!(a[24..28], HOST);

    assert_eq!(s.arp_entry(HOST, now), Some(HOST_MAC));
    assert_eq!(s.arp_entry(HOST, now + 59_000), Some(HOST_MAC));
    assert_eq!(s.arp_entry(HOST, now + 61_000), None, "entries expire");
}

#[test]
fn holds_a_packet_until_arp_answers() {
    let (mut s, now) = configured();
    let u = s.udp_bind(0).unwrap();
    s.udp_send_to(u, HOST, 7, b"first", now).unwrap();
    s.udp_send_to(u, HOST, 7, b"second", now).unwrap();
    let out = drain(&mut s, now);
    assert_eq!(
        out.iter().map(|f| classify(f)).collect::<Vec<_>>(),
        vec![Kind::Arp { op: 1, spa: address(0), tpa: HOST }]
    );
    assert_eq!(out[0][..6], BROADCAST);

    s.receive(&arp_frame(2, mac(0), HOST_MAC, HOST, mac(0), address(0)), now + 1);
    let out = drain(&mut s, now + 1);
    assert_eq!(out.len(), 2);
    for (f, body) in out.iter().zip([&b"first"[..], b"second"]) {
        assert_eq!(classify(f), Kind::Udp { dst: (HOST, 7) });
        assert_eq!(f[..6], HOST_MAC);
        assert_eq!(&ip_packet(f).unwrap()[28..], body);
    }
    // Known now: the next one goes straight out.
    s.udp_send_to(u, HOST, 7, b"third", now + 2).unwrap();
    assert_eq!(drain(&mut s, now + 2).len(), 1);
}

#[test]
fn gives_up_on_an_address_nobody_has() {
    let mut net = Net::new(1);
    net.bring_up();
    let start = net.now;
    let h = net.stacks[0].tcp_connect([10, 0, 2, 77], 80, start).unwrap();
    assert!(net.run_until(10_000, |n| n.stacks[0].events(h).error.is_some()));
    assert_eq!(net.stacks[0].events(h).error, Some(Error::NoRoute));
    let asks: Vec<_> = net.sent[0]
        .iter()
        .filter(|(t, f)| *t >= start && classify(f) == Kind::Arp { op: 1, spa: address(0), tpa: [10, 0, 2, 77] })
        .map(|(t, _)| *t - start)
        .collect();
    assert_eq!(asks, vec![0, 1_000, 2_000]);
    assert!(net.now - start <= 3_100);
    // Nothing for that address ever reached the wire but ARP (N2: IPv6's own frames aside).
    assert!(net.sent_since(0, start).iter().all(|k| matches!(k, Kind::Arp { .. } | Kind::Ipv6)));
}

#[test]
fn answers_an_echo_request() {
    let mut net = Net::new(1);
    net.bring_up();
    let body: Vec<u8> = (0..56).collect();
    let ping = icmp_frame(mac(0), SERVER_MAC, GATEWAY, address(0), echo(8, 0x4242, 7, &body));
    let now = net.now;
    net.stacks[0].receive(&ping, now);
    assert!(net.run_until(1_000, |n| n.server.received.iter().any(|f| classify(f) == Kind::Icmp { kind: 0 })));
    let reply = net.server.received.iter().find(|f| classify(f) == Kind::Icmp { kind: 0 }).unwrap();
    let p = ip_packet(reply).unwrap();
    assert_eq!(internet_checksum(&p[..20]), 0);
    assert_eq!(p[8], 64, "TTL 64");
    assert_eq!(be16(p, 6) & 0x4000, 0x4000, "DF set");
    assert_eq!(p[12..16], address(0));
    assert_eq!(p[16..20], GATEWAY);
    let icmp = &p[20..];
    assert_eq!(internet_checksum(icmp), 0);
    assert_eq!((icmp[0], icmp[1], be16(icmp, 4), be16(icmp, 6)), (0, 0, 0x4242, 7));
    assert_eq!(&icmp[8..], &body[..]);
}

#[test]
fn raw_icmp_sends_a_request_and_receives_the_reply_with_its_ip_header() {
    let mut net = Net::new(1);
    net.bring_up();
    let h = net.stacks[0].icmp_open().unwrap();
    let request = echo(8, 0x0bb0, 1, b"helix ping payload");
    assert_eq!(net.stacks[0].icmp_send(h, GATEWAY, &request, net.now), Ok(request.len()));
    assert!(net.run_until(1_000, |n| n.stacks[0].events(h).readable));
    let mut buf = [0u8; 1500];
    let (n, from) = net.stacks[0].icmp_recv(h, &mut buf).unwrap();
    assert_eq!(from, GATEWAY);
    let p = &buf[..n];
    assert_eq!(p[0], 0x45);
    assert_eq!(be16(p, 2) as usize, n);
    assert_eq!(p[9], 1);
    assert_eq!(p[12..16], GATEWAY);
    assert_eq!(p[16..20], address(0));
    let icmp = &p[20..];
    assert_eq!((icmp[0], be16(icmp, 4), be16(icmp, 6)), (0, 0x0bb0, 1));
    assert_eq!(&icmp[8..], b"helix ping payload");
    assert_eq!(net.stacks[0].icmp_recv(h, &mut buf), Err(Error::WouldBlock));
    // A reply is not answered.
    assert!(!net.server.received.iter().any(|f| classify(f) == Kind::Icmp { kind: 8 } && f[6..12] == SERVER_MAC));

    // Truncation keeps the start of the packet.
    net.stacks[0].icmp_send(h, GATEWAY, &request, net.now).unwrap();
    assert!(net.run_until(1_000, |n| n.stacks[0].events(h).readable));
    let mut small = [0u8; 10];
    assert_eq!(net.stacks[0].icmp_recv(h, &mut small), Ok((10, GATEWAY)));
    assert_eq!(small[0], 0x45);
}

#[test]
fn bad_checksums_are_dropped() {
    let (mut s, now) = configured();
    let mut ping = icmp_frame(mac(0), SERVER_MAC, GATEWAY, address(0), echo(8, 1, 1, b"abcd"));
    ping[14 + 20 + 8] ^= 0xff;
    s.receive(&ping, now);
    assert!(drain(&mut s, now).is_empty());
    let mut bad_ip = icmp_frame(mac(0), SERVER_MAC, GATEWAY, address(0), echo(8, 1, 1, b"abcd"));
    bad_ip[14 + 8] = 1; // TTL changed, header checksum not
    s.receive(&bad_ip, now);
    assert!(drain(&mut s, now).is_empty());
}

#[test]
fn port_unreachable_fails_a_connect_in_progress() {
    let mut net = Net::new(1);
    net.bring_up();
    let now = net.now;
    let h = net.stacks[0].tcp_connect(GATEWAY, 25, now).unwrap();
    net.run_until(10, |_| false);
    let (_, syn) = net.sent[0].iter().find(|(t, f)| *t >= now && classify(f) == Kind::Tcp { flags: 0x02 }).unwrap();
    let quoted = &ip_packet(syn).unwrap()[..28];
    let mut m = vec![3, 3, 0, 0, 0, 0, 0, 0];
    m.extend_from_slice(quoted);
    let now = net.now;
    net.stacks[0].receive(&icmp_frame(mac(0), SERVER_MAC, GATEWAY, address(0), m), now);
    assert_eq!(net.stacks[0].events(h).error, Some(Error::Refused));
    assert!(net.stacks[0].events(h).hangup);
}
