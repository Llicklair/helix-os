//! N2b (docs/ampliacion.md): UDP and TCP over IPv6 between two stacks on one link, by their
//! link-local addresses (neighbour discovery finds each other), and one listener that takes
//! connections of both families.

mod common;

use common::*;
use helix_net::Addr;
use helix_net::ipv6::link_local;

/// Two stacks up (DHCP for IPv4), their link-local addresses ready.
fn two() -> Net {
    let mut net = Net::new(2);
    net.bring_up();
    assert!(net.run_until(5_000, |n| n.stacks.iter().all(|s| s.ipv6_on(0).is_some())), "IPv6 did not come up");
    net
}

fn v6(n: usize) -> Addr {
    Addr(link_local(mac(n)))
}

#[test]
fn udp_over_ipv6() {
    let mut net = two();
    let b = net.stacks[1].udp_bind(7000).unwrap();
    let a = net.stacks[0].udp_bind(0).unwrap();
    let now = net.now;
    net.stacks[0].udp_send_to(a, v6(1), 7000, b"hola, seis", now).unwrap();
    let mut buf = [0u8; 64];
    let mut got = None;
    assert!(net.run_until(3_000, |n| {
        got = n.stacks[1].udp_recv_from(b, &mut buf).ok();
        got.is_some()
    }));
    let (len, from, port) = got.unwrap();
    assert_eq!((&buf[..len], from), (&b"hola, seis"[..], v6(0)));
    assert!(from.ipv4().is_none());
    // And back, to where it came from.
    let now = net.now;
    net.stacks[1].udp_send_to(b, from, port, b"de vuelta", now).unwrap();
    assert!(net.run_until(3_000, |n| {
        got = n.stacks[0].udp_recv_from(a, &mut buf).ok();
        got.is_some()
    }));
    assert_eq!((&buf[..got.unwrap().0], got.unwrap().1), (&b"de vuelta"[..], v6(1)));
}

#[test]
fn tcp_over_ipv6() {
    let mut net = two();
    let l = net.stacks[1].tcp_listen(80, 4).unwrap();
    let now = net.now;
    let c = net.stacks[0].tcp_connect(v6(1), 80, now).unwrap();
    let mut accepted = None;
    assert!(net.run_until(5_000, |n| {
        accepted = n.stacks[1].tcp_accept(l).ok();
        accepted.is_some()
    }));
    let (s, from, _) = accepted.unwrap();
    assert_eq!(from, v6(0));
    assert_eq!(net.stacks[0].remote(c).unwrap().0, v6(1));
    assert_eq!(net.stacks[0].local(c).unwrap().0, v6(0));
    // Both ways, more than one segment's worth.
    let data: Vec<u8> = (0..5000u32).map(|i| (i * 7) as u8).collect();
    let mut sent = 0;
    let mut back = Vec::new();
    assert!(net.run_until(10_000, |n| {
        let now = n.now;
        if sent < data.len() {
            sent += n.stacks[0].send(c, &data[sent..], now).unwrap_or(0);
        }
        let mut buf = [0u8; 2048];
        while let Ok(k) = n.stacks[1].recv(s, &mut buf) {
            if k == 0 {
                break;
            }
            back.extend_from_slice(&buf[..k]);
        }
        back.len() == data.len()
    }));
    assert_eq!(back, data);
    let now = net.now;
    net.stacks[1].send(s, b"ok", now).unwrap();
    let mut buf = [0u8; 8];
    let mut n_read = 0;
    assert!(net.run_until(3_000, |n| {
        n_read = n.stacks[0].recv(c, &mut buf).unwrap_or(0);
        n_read > 0
    }));
    assert_eq!(&buf[..n_read], b"ok");
}

#[test]
fn one_listener_both_families() {
    let mut net = two();
    let l = net.stacks[1].tcp_listen(8080, 8).unwrap();
    let now = net.now;
    let four = net.stacks[0].tcp_connect(address(1), 8080, now).unwrap();
    let six = net.stacks[0].tcp_connect(v6(1), 8080, now).unwrap();
    let mut from = Vec::new();
    assert!(net.run_until(5_000, |n| {
        while let Ok((_, a, _)) = n.stacks[1].tcp_accept(l) {
            from.push(a);
        }
        from.len() == 2
    }));
    assert!(net.stacks[0].events(four).writable && net.stacks[0].events(six).writable);
    from.sort();
    let mut want = vec![Addr::v4(address(0)), v6(0)];
    want.sort();
    assert_eq!(from, want);
}
