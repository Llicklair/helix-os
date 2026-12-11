//! DHCP against a fake of QEMU's user network, and the rule that nothing leaves before `up`.

mod common;

use common::*;
use helix_net::{Error, Stack};

#[test]
fn nothing_leaves_before_up_and_nothing_is_taken_in() {
    let mut s = Stack::new(mac(0), 1);
    // An ARP request for the address QEMU would give, and a ping: both must be ignored.
    s.receive(&arp_frame(1, BROADCAST, SERVER_MAC, GATEWAY, [0; 6], address(0)), 5);
    s.receive(&icmp_frame(mac(0), SERVER_MAC, GATEWAY, address(0), echo(8, 1, 1, b"x")), 6);
    for now in [0, 10, 10_000, 1_000_000] {
        assert_eq!(s.poll(now), None);
        assert_eq!(s.next_timeout(now), None);
    }
    assert!(!s.is_up());
    assert_eq!(s.config(), None);
    assert_eq!(s.tcp_connect(GATEWAY, 80, 10), Err(Error::NotUp));
    let u = s.udp_bind(0).unwrap();
    assert_eq!(s.udp_send_to(u, GATEWAY, 53, b"q", 10), Err(Error::NotUp));
}

#[test]
fn dhcp_gets_exactly_what_qemu_gives() {
    let mut net = Net::new(1);
    let start = net.now;
    net.stacks[0].up(start);
    assert!(net.run_until(10_000, |n| n.stacks[0].config().is_some()));
    assert_eq!(net.stacks[0].config(), Some(qemu_config(0)));
    assert_eq!(net.server.too_short, 0, "QEMU ignores DHCP messages shorter than 548 bytes");
    assert_eq!((net.server.discovers, net.server.requests), (1, 1));

    // Only DHCP went out: a DISCOVER and a REQUEST, both broadcast, from 0.0.0.0, with the
    // broadcast flag, and the REQUEST naming the offer and the server.
    // (N2: IPv6's own frames, duplicate detection and router solicitations, aside.)
    let sent: Vec<_> = net.sent[0].iter().map(|(_, f)| f.clone()).filter(|f| classify(f) != Kind::Ipv6).collect();
    assert_eq!(
        sent.iter().map(|f| classify(f)).collect::<Vec<_>>(),
        vec![Kind::Dhcp { message: 1 }, Kind::Dhcp { message: 3 }]
    );
    for f in &sent {
        assert_eq!(f[..6], BROADCAST);
        let p = ip_packet(f).unwrap();
        assert_eq!(p[12..16], [0, 0, 0, 0]);
        assert_eq!(p[16..20], [255; 4]);
        let bootp = &p[28..];
        assert_eq!(bootp.len(), 548);
        assert_eq!(be16(bootp, 10), 0x8000);
        assert_eq!(bootp[28..34], mac(0));
        let wanted = dhcp_option(bootp, 55).unwrap();
        for code in [1, 3, 6, 51] {
            assert!(wanted.contains(&code));
        }
    }
    let request = &ip_packet(&sent[1]).unwrap()[28..];
    assert_eq!(dhcp_option(request, 50), Some(&address(0)[..]));
    assert_eq!(dhcp_option(request, 54), Some(&GATEWAY[..]));

    // Bound and idle: nothing more leaves for a minute.
    let bound = net.now;
    net.run_until(60_000, |_| false);
    // (N2: but for IPv6's last router solicitations, three in all.)
    assert_eq!(net.sent_since(0, bound + 1).into_iter().filter(|k| *k != Kind::Ipv6).collect::<Vec<_>>(), vec![]);
    assert_eq!(net.spins, 0);
}

#[test]
fn dhcp_retries_with_growing_waits() {
    let mut net = Net::new(1);
    net.server.ignore_discovers = 3;
    net.stacks[0].up(net.now);
    assert!(net.run_until(60_000, |n| n.stacks[0].config().is_some()));
    assert_eq!(net.stacks[0].config(), Some(qemu_config(0)));
    let times: Vec<u64> =
        net.sent[0].iter().filter(|(_, f)| classify(f) == Kind::Dhcp { message: 1 }).map(|(t, _)| *t).collect();
    assert_eq!(times.len(), 4);
    let waits: Vec<u64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    // About 2, 4 and 8 seconds, each within a quarter either way.
    for (wait, base) in waits.iter().zip([2_000, 4_000, 8_000]) {
        assert!(*wait >= base * 3 / 4 && *wait <= base * 5 / 4, "waits {waits:?}");
    }
}

#[test]
fn the_lease_is_renewed_with_the_server_at_t1() {
    let mut net = Net::new(1);
    net.bring_up();
    let bound = net.now;
    // T1 is half of QEMU's 24 hours.
    assert!(net.run_until(13 * 3600 * 1000, |n| n.server.requests >= 2));
    let renewal = net.sent[0].iter().find(|(t, f)| *t > bound && classify(f) == Kind::Dhcp { message: 3 }).unwrap();
    let elapsed = renewal.0 - bound;
    assert!((43_190_000..=43_210_000).contains(&elapsed), "renewed after {elapsed} ms");
    // Renewing is unicast to the server, from our address, with ciaddr set and no broadcast flag.
    let f = &renewal.1;
    assert_eq!(f[..6], SERVER_MAC);
    let p = ip_packet(f).unwrap();
    assert_eq!(p[12..16], address(0));
    assert_eq!(p[16..20], GATEWAY);
    let bootp = &p[28..];
    assert_eq!(bootp[12..16], address(0));
    assert_eq!(be16(bootp, 10), 0);
    assert!(dhcp_option(bootp, 50).is_none());
    net.run_until(1_000, |_| false);
    assert_eq!(net.stacks[0].config(), Some(qemu_config(0)));
}

#[test]
fn several_stacks_get_consecutive_addresses() {
    let mut net = Net::new(3);
    net.bring_up();
    for i in 0..3 {
        assert_eq!(net.stacks[i].config(), Some(qemu_config(i)));
    }
}
