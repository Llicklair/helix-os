//! UDP: round trips between two stacks, ephemeral ports, checksums and port unreachable.

mod common;

use common::*;
use helix_net::Error;
use std::collections::HashSet;

#[test]
fn a_datagram_goes_there_and_back() {
    let mut net = Net::new(2);
    net.bring_up();
    let a = net.stacks[0].udp_bind(0).unwrap();
    let b = net.stacks[1].udp_bind(7000).unwrap();
    let (_, a_port) = net.stacks[0].local(a).unwrap();
    assert!((32768..=60999).contains(&a_port));
    assert_eq!(net.stacks[1].local(b), Some((address(1).into(), 7000)));

    let now = net.now;
    assert_eq!(net.stacks[0].udp_send_to(a, address(1), 7000, b"hello, b", now), Ok(8));
    assert!(net.run_until(1_000, |n| n.stacks[1].events(b).readable));
    let mut buf = [0u8; 64];
    let (len, from, port) = net.stacks[1].udp_recv_from(b, &mut buf).unwrap();
    assert_eq!((&buf[..len], from, port), (&b"hello, b"[..], address(0).into(), a_port));

    let now = net.now;
    net.stacks[1].udp_send_to(b, from, port, b"hello back", now).unwrap();
    assert!(net.run_until(1_000, |n| n.stacks[0].events(a).readable));
    let (len, from, port) = net.stacks[0].udp_recv_from(a, &mut buf).unwrap();
    assert_eq!((&buf[..len], from, port), (&b"hello back"[..], address(1).into(), 7000));
    assert_eq!(net.stacks[0].udp_recv_from(a, &mut buf), Err(Error::WouldBlock));

    // One datagram per call, cut to the buffer; the rest of it is gone.
    let now = net.now;
    let big = pattern(1472, 3);
    net.stacks[0].udp_send_to(a, address(1), 7000, &big, now).unwrap();
    net.stacks[0].udp_send_to(a, address(1), 7000, b"next", now).unwrap();
    assert_eq!(net.stacks[0].udp_send_to(a, address(1), 7000, &pattern(1473, 3), now), Err(Error::InvalidInput));
    assert!(net.run_until(1_000, |n| n.stacks[1].events(b).readable));
    let mut small = [0u8; 100];
    assert_eq!(net.stacks[1].udp_recv_from(b, &mut small), Ok((100, address(0).into(), a_port)));
    assert_eq!(&small[..], &big[..100]);
    assert!(net.run_until(1_000, |n| n.stacks[1].events(b).readable));
    assert_eq!(net.stacks[1].udp_recv_from(b, &mut small), Ok((4, address(0).into(), a_port)));
}

#[test]
fn ephemeral_ports_are_distinct_and_in_range() {
    let mut net = Net::new(1);
    net.bring_up();
    let s = &mut net.stacks[0];
    let mut ports = HashSet::new();
    for _ in 0..200 {
        let h = s.udp_bind(0).unwrap();
        let (_, port) = s.local(h).unwrap();
        assert!((32768..=60999).contains(&port));
        assert!(ports.insert(port));
    }
    let fixed = s.udp_bind(5353).unwrap();
    assert_eq!(s.udp_bind(5353), Err(Error::AddressInUse));
    s.close(fixed, 0);
    assert!(s.udp_bind(5353).is_ok(), "a closed port can be bound again");
    // Handles are never reused.
    let a = s.udp_bind(0).unwrap();
    s.close(a, 0);
    let b = s.udp_bind(0).unwrap();
    assert!(b > a);
    assert!(s.events(a).hangup);
}

#[test]
fn a_closed_port_answers_port_unreachable() {
    let mut net = Net::new(2);
    net.bring_up();
    let a = net.stacks[0].udp_bind(0).unwrap();
    let now = net.now;
    net.stacks[0].udp_send_to(a, address(1), 9999, b"anyone?", now).unwrap();
    assert!(net.run_until(1_000, |n| n.stacks[0].events(a).error.is_some()));
    let unreachable = net.sent[1].iter().find(|(_, f)| classify(f) == Kind::Icmp { kind: 3 }).unwrap();
    let icmp = &ip_packet(&unreachable.1).unwrap()[20..];
    assert_eq!(icmp[1], 3, "code 3: port unreachable");
    assert_eq!(internet_checksum(icmp), 0);
    assert_eq!(net.stacks[0].take_error(a), Some(Error::Refused));
    assert_eq!(net.stacks[0].take_error(a), None);
}

#[test]
fn a_zero_checksum_is_accepted_and_a_wrong_one_is_not() {
    let mut net = Net::new(1);
    net.bring_up();
    let h = net.stacks[0].udp_bind(4000).unwrap();
    let now = net.now;
    let unchecked = udp_frame(mac(0), SERVER_MAC, (GATEWAY, 53), (address(0), 4000), b"no sum", false);
    net.stacks[0].receive(&unchecked, now);
    let mut wrong = udp_frame(mac(0), SERVER_MAC, (GATEWAY, 53), (address(0), 4000), b"bad sum", true);
    wrong[14 + 20 + 8] ^= 1;
    net.stacks[0].receive(&wrong, now);
    let mut buf = [0u8; 16];
    assert_eq!(net.stacks[0].udp_recv_from(h, &mut buf), Ok((6, GATEWAY.into(), 53)));
    assert_eq!(net.stacks[0].udp_recv_from(h, &mut buf), Err(Error::WouldBlock));

    // What the stack sends carries a checksum that verifies.
    net.stacks[0].udp_send_to(h, GATEWAY, 53, b"query", now).unwrap();
    net.run_until(100, |_| false);
    let (_, f) = net.sent[0].iter().find(|(_, f)| classify(f) == Kind::Udp { dst: (GATEWAY, 53) }).unwrap();
    let p = ip_packet(f).unwrap();
    let udp = &p[20..];
    assert_ne!(be16(udp, 6), 0);
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&p[12..20]);
    pseudo.extend_from_slice(&[0, 17]);
    pseudo.extend_from_slice(&(udp.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(udp);
    assert_eq!(internet_checksum(&pseudo), 0);
}
