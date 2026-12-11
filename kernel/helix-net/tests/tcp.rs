//! TCP between two stacks on the bench: handshakes, bulk transfer through loss and reordering,
//! closing in every order, resets, timeouts, the backlog and a closed window.

mod common;

use common::*;
use helix_net::{Error, Handle, Stack};
use std::time::Instant;

/// One end of a transfer, written as a program using the stack would be: write all of `data`,
/// then shut the write side; read until the peer's FIN.
struct Pump {
    h: Handle,
    data: Vec<u8>,
    sent: usize,
    shut: bool,
    got: Vec<u8>,
    eof: bool,
    reading: bool,
}

impl Pump {
    fn new(h: Handle, data: Vec<u8>) -> Pump {
        Pump { h, data, sent: 0, shut: false, got: Vec::new(), eof: false, reading: true }
    }

    fn work(&mut self, s: &mut Stack, now: u64) {
        while self.sent < self.data.len() {
            let end = (self.sent + 65536).min(self.data.len());
            match s.send(self.h, &self.data[self.sent..end], now) {
                Ok(n) => self.sent += n,
                Err(Error::WouldBlock) => break,
                Err(e) => panic!("send: {e:?}"),
            }
        }
        if self.sent == self.data.len() && !self.shut {
            s.shutdown_write(self.h, now).unwrap();
            self.shut = true;
        }
        let mut buf = [0u8; 32768];
        while self.reading && !self.eof {
            match s.recv(self.h, &mut buf) {
                Ok(0) => self.eof = true,
                Ok(n) => self.got.extend_from_slice(&buf[..n]),
                Err(Error::WouldBlock) => break,
                Err(e) => panic!("recv: {e:?}"),
            }
        }
    }
}

/// Stack 1 listens on `port`; stack 0 connects. Returns (client, server, listener).
fn connect(net: &mut Net, port: u16) -> (Handle, Handle, Handle) {
    let l = net.stacks[1].tcp_listen(port, 8).unwrap();
    let now = net.now;
    let c = net.stacks[0].tcp_connect(address(1), port, now).unwrap();
    assert!(!net.stacks[0].events(c).writable);
    assert_eq!(net.stacks[0].send(c, b"too early", now), Err(Error::WouldBlock));
    let mut accepted = None;
    assert!(net.run_until(10_000, |n| {
        if accepted.is_none()
            && let Ok((h, ip, p)) = n.stacks[1].tcp_accept(l)
        {
            assert_eq!((ip, p), n.stacks[0].local(c).unwrap());
            accepted = Some(h);
        }
        accepted.is_some() && n.stacks[0].events(c).writable
    }));
    let s = accepted.unwrap();
    assert_eq!(net.stacks[1].remote(s), net.stacks[0].local(c));
    assert_eq!(net.stacks[0].remote(c), Some((address(1).into(), port)));
    (c, s, l)
}

fn flags_seen(net: &Net, i: usize, since: u64, flag: u8) -> usize {
    net.sent_since(i, since).iter().filter(|k| matches!(k, Kind::Tcp { flags } if flags & flag != 0)).count()
}

#[test]
fn four_mib_each_way_through_loss_and_reordering() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, s, l) = connect(&mut net, 8080);
    let (_, port) = net.stacks[0].local(c).unwrap();
    assert!((32768..=60999).contains(&port));

    net.loss_per_thousand = 50;
    net.reorder_per_thousand = 30;
    let mut a = Pump::new(c, pattern(4 << 20, 11));
    let mut b = Pump::new(s, pattern(4 << 20, 22));
    let start = net.now;
    let wall = Instant::now();
    assert!(net.run_until(3_600_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[0], now);
        b.work(&mut n.stacks[1], now);
        a.eof && b.eof
    }));
    println!(
        "8 MiB moved in {} ms of fake time ({:?} real), {} frames lost on purpose",
        net.now - start,
        wall.elapsed(),
        net.lost
    );
    assert!(net.lost > 200, "the loss really happened");
    assert_eq!(a.got.len(), b.data.len());
    assert_eq!(b.got.len(), a.data.len());
    assert!(a.got == b.data && b.got == a.data, "data differs");

    // Both ends closed: once the FINs are acknowledged and TIME_WAIT is over, nothing is left
    // but the listener.
    let now = net.now;
    net.stacks[0].close(c, now);
    net.stacks[1].close(s, now);
    assert!(net.run_until(60_000, |n| n.stacks[0].socket_count() == 0 && n.stacks[1].socket_count() == 1));
    assert_eq!(net.stacks[0].events(c).error, Some(Error::Closed));
    net.stacks[1].close(l, net.now);
    assert_eq!(net.stacks[1].socket_count(), 0);
    assert_eq!(net.spins, 0);
}

#[test]
fn a_graceful_close_in_turn() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, s, _) = connect(&mut net, 80);
    let mut a = Pump::new(c, pattern(100_000, 1));
    let mut b = Pump::new(s, Vec::new());
    b.shut = true; // the server answers only after the request is complete
    assert!(net.run_until(10_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[0], now);
        b.work(&mut n.stacks[1], now);
        b.eof
    }));
    assert_eq!(b.got, a.data);
    assert!(!net.stacks[1].events(s).hangup, "half closed: the server can still send");
    // The server answers after the client's FIN, then closes too.
    let now = net.now;
    assert_eq!(net.stacks[1].send(s, b"200 OK", now), Ok(6));
    net.stacks[1].shutdown_write(s, now).unwrap();
    assert_eq!(net.stacks[1].send(s, b"more", now), Err(Error::Closed));
    assert!(net.run_until(10_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[0], now);
        a.eof
    }));
    // The client sent its FIN first, so the server's FIN puts it in TIME_WAIT now.
    let time_wait = net.now;
    assert_eq!(a.got, b"200 OK");
    assert!(net.stacks[0].events(c).hangup);
    let mut buf = [0u8; 8];
    assert_eq!(net.stacks[0].recv(c, &mut buf), Ok(0));

    // The client closed first, so it waits in TIME_WAIT; the server is done at once.
    let now = net.now;
    net.stacks[0].close(c, now);
    net.stacks[1].close(s, now);
    net.run_until(100, |_| false);
    assert_eq!(net.stacks[0].socket_count(), 1);
    assert_eq!(net.stacks[1].socket_count(), 1);
    assert!(net.run_until(5_000, |n| n.stacks[0].socket_count() == 0));
    assert!((1_900..2_100).contains(&(net.now - time_wait)), "TIME_WAIT lasts about 2 s");
}

#[test]
fn both_ends_close_at_once() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, s, _) = connect(&mut net, 81);
    net.latency_ms = 5;
    let now = net.now;
    net.stacks[0].shutdown_write(c, now).unwrap();
    net.stacks[1].shutdown_write(s, now).unwrap();
    assert!(net.run_until(1_000, |n| n.stacks[0].events(c).hangup && n.stacks[1].events(s).hangup));
    let mut buf = [0u8; 8];
    assert_eq!(net.stacks[0].recv(c, &mut buf), Ok(0));
    assert_eq!(net.stacks[1].recv(s, &mut buf), Ok(0));
    let now = net.now;
    net.stacks[0].close(c, now);
    net.stacks[1].close(s, now);
    // Each side sent its FIN before it saw the other's: both pass through CLOSING to TIME_WAIT.
    net.run_until(100, |_| false);
    assert_eq!((net.stacks[0].socket_count(), net.stacks[1].socket_count()), (1, 2));
    assert!(net.run_until(5_000, |n| n.stacks[0].socket_count() == 0 && n.stacks[1].socket_count() == 1));
    assert_eq!(flags_seen(&net, 0, 0, 0x04), 0, "no resets");
    assert_eq!(flags_seen(&net, 1, 0, 0x04), 0, "no resets");
}

#[test]
fn connecting_to_a_closed_port_is_refused() {
    let mut net = Net::new(2);
    net.bring_up();
    let now = net.now;
    let c = net.stacks[0].tcp_connect(address(1), 4444, now).unwrap();
    assert!(net.run_until(5_000, |n| n.stacks[0].events(c).error.is_some()));
    let e = net.stacks[0].events(c);
    assert_eq!(e.error, Some(Error::Refused));
    assert!(e.hangup && e.readable && !e.writable);
    assert!(net.now - now < 100, "a reset ends the attempt at once");
    assert_eq!(flags_seen(&net, 1, now, 0x04), 1);
    assert_eq!(net.stacks[0].take_error(c), Some(Error::Refused));
    let mut buf = [0u8; 4];
    assert_eq!(net.stacks[0].recv(c, &mut buf), Ok(0));
    net.stacks[0].close(c, net.now);
    assert_eq!(net.stacks[0].socket_count(), 0);
}

#[test]
fn a_peer_that_vanishes_times_out() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, _s, _) = connect(&mut net, 82);
    net.cut = true;
    let now = net.now;
    assert_eq!(net.stacks[0].send(c, &pattern(10_000, 5), now), Ok(10_000));
    assert!(net.run_until(3_600_000, |n| n.stacks[0].events(c).error.is_some()));
    assert_eq!(net.stacks[0].events(c).error, Some(Error::TimedOut));
    let took = net.now - now;
    // Ten retransmissions with the RTO doubling from its 200 ms floor.
    println!("gave up after {took} ms");
    assert!((100_000..400_000).contains(&took), "gave up after {took} ms");
    let mut buf = [0u8; 4];
    assert_eq!(net.stacks[0].recv(c, &mut buf), Err(Error::TimedOut));
    assert_eq!(net.stacks[0].recv(c, &mut buf), Ok(0));
    assert_eq!(net.stacks[0].send(c, b"x", net.now), Err(Error::Closed));
}

#[test]
fn a_connect_to_a_silent_host_times_out() {
    let mut net = Net::new(2);
    net.bring_up();
    // The host answers ARP but drops everything else.
    net.loss_per_thousand = 0;
    let now = net.now;
    let c = net.stacks[0].tcp_connect(address(1), 83, now).unwrap();
    net.run_until(1, |_| false);
    net.cut = true;
    assert!(net.run_until(600_000, |n| n.stacks[0].events(c).error.is_some()));
    assert_eq!(net.stacks[0].events(c).error, Some(Error::TimedOut));
    let syns = net.sent_since(0, now).iter().filter(|k| **k == Kind::Tcp { flags: 0x02 }).count();
    assert_eq!(syns, 6, "the SYN and five retransmissions");
    println!("connect gave up after {} ms", net.now - now);
}

#[test]
fn three_connections_to_one_listener_at_once() {
    let mut net = Net::new(2);
    net.bring_up();
    let l = net.stacks[1].tcp_listen(8000, 3).unwrap();
    let now = net.now;
    let clients: Vec<Handle> = (0..3).map(|_| net.stacks[0].tcp_connect(address(1), 8000, now).unwrap()).collect();
    let mut servers = Vec::new();
    assert!(net.run_until(10_000, |n| {
        while let Ok((h, _, port)) = n.stacks[1].tcp_accept(l) {
            servers.push((h, port));
        }
        servers.len() == 3
    }));
    assert_eq!(net.stacks[1].tcp_accept(l), Err(Error::WouldBlock));
    let mut pumps: Vec<(Pump, Pump)> = clients
        .iter()
        .map(|&c| {
            let port = net.stacks[0].local(c).unwrap().1;
            let &(s, _) = servers.iter().find(|(_, p)| *p == port).unwrap();
            (Pump::new(c, pattern(200_000, port as u64)), Pump::new(s, pattern(150_000, port as u64 + 1)))
        })
        .collect();
    net.loss_per_thousand = 20;
    assert!(net.run_until(600_000, |n| {
        let now = n.now;
        for (a, b) in pumps.iter_mut() {
            a.work(&mut n.stacks[0], now);
            b.work(&mut n.stacks[1], now);
        }
        pumps.iter().all(|(a, b)| a.eof && b.eof)
    }));
    for (a, b) in &pumps {
        assert!(a.got == b.data && b.got == a.data);
    }
}

#[test]
fn the_backlog_holds_back_extra_handshakes() {
    let mut net = Net::new(2);
    net.bring_up();
    let l = net.stacks[1].tcp_listen(8001, 1).unwrap();
    let now = net.now;
    let first = net.stacks[0].tcp_connect(address(1), 8001, now).unwrap();
    let second = net.stacks[0].tcp_connect(address(1), 8001, now).unwrap();
    net.run_until(500, |_| false);
    assert!(net.stacks[0].events(first).writable);
    assert!(!net.stacks[0].events(second).writable, "its SYN was dropped");
    assert!(net.stacks[1].events(l).readable);
    let (h, _, _) = net.stacks[1].tcp_accept(l).unwrap();
    assert_eq!(net.stacks[1].remote(h), net.stacks[0].local(first));
    // The second SYN comes again after the client's timer, and finds room.
    assert!(net.run_until(5_000, |n| n.stacks[0].events(second).writable && n.stacks[1].events(l).readable));
    let (h2, _, _) = net.stacks[1].tcp_accept(l).unwrap();
    assert_eq!(net.stacks[1].remote(h2), net.stacks[0].local(second));
}

#[test]
fn closing_with_unread_data_resets_the_peer() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, s, _) = connect(&mut net, 84);
    let now = net.now;
    net.stacks[0].send(c, b"never read", now).unwrap();
    assert!(net.run_until(1_000, |n| n.stacks[1].events(s).readable));
    let now = net.now;
    net.stacks[1].close(s, now);
    assert!(net.run_until(1_000, |n| n.stacks[0].events(c).error.is_some()));
    assert_eq!(net.stacks[0].events(c).error, Some(Error::Reset));
    assert!(net.stacks[0].events(c).hangup);
    let mut buf = [0u8; 4];
    assert_eq!(net.stacks[0].recv(c, &mut buf), Err(Error::Reset));
    assert_eq!(net.stacks[1].socket_count(), 1);
}

#[test]
fn a_slow_reader_closes_the_window_and_the_sender_waits() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, s, _) = connect(&mut net, 85);
    let mut a = Pump::new(c, pattern(1 << 20, 9));
    let mut b = Pump::new(s, Vec::new());
    b.reading = false;
    // Enough for the receive buffer to fill and the window to close.
    net.run_until(5_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[0], now);
        b.work(&mut n.stacks[1], now);
        false
    });
    assert!(a.sent < a.data.len(), "the sender is held back");
    assert!(!net.stacks[0].events(c).writable || a.sent < a.data.len());
    let probes_from = net.now;
    net.run_until(20_000, |_| false);
    assert!(net.sent_since(0, probes_from).iter().any(|k| matches!(k, Kind::Tcp { .. })), "window probes");
    assert!(net.stacks[0].events(c).error.is_none(), "probing never gives up on a live peer");
    b.reading = true;
    assert!(net.run_until(60_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[0], now);
        b.work(&mut n.stacks[1], now);
        b.eof
    }));
    assert!(b.got == a.data);
}

#[test]
fn a_connection_to_our_own_address_never_reaches_the_wire() {
    let mut net = Net::new(1);
    net.bring_up();
    net.max_jump_ms = Some(10);
    let l = net.stacks[0].tcp_listen(9000, 4).unwrap();
    let now = net.now;
    let c = net.stacks[0].tcp_connect(address(0), 9000, now).unwrap();
    let mut server = None;
    assert!(net.run_until(1_000, |n| {
        if server.is_none() {
            server = n.stacks[0].tcp_accept(l).ok().map(|(h, _, _)| h);
        }
        server.is_some() && n.stacks[0].events(c).writable
    }));
    let mut a = Pump::new(c, pattern(300_000, 1));
    let mut b = Pump::new(server.unwrap(), pattern(300_000, 2));
    assert!(net.run_until(60_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[0], now);
        b.work(&mut n.stacks[0], now);
        a.eof && b.eof
    }));
    assert!(a.got == b.data && b.got == a.data);
    assert!(!net.sent_since(0, now).iter().any(|k| matches!(k, Kind::Tcp { .. })));
}

#[test]
fn ports_and_handles() {
    let mut net = Net::new(2);
    net.bring_up();
    let s = &mut net.stacks[1];
    let l = s.tcp_listen(80, 4).unwrap();
    assert_eq!(s.tcp_listen(80, 4), Err(Error::AddressInUse));
    assert_eq!(s.local(l), Some((address(1).into(), 80)));
    assert_eq!(s.remote(l), None);
    assert_eq!(s.send(l, b"x", 0), Err(Error::NotConnected));
    assert_eq!(s.tcp_accept(l), Err(Error::WouldBlock));
    s.close(l, 0);
    let again = s.tcp_listen(80, 4).unwrap();
    assert!(again > l);
    assert_eq!(s.tcp_accept(l), Err(Error::InvalidInput));
    let e = net.stacks[0].tcp_listen(0, 1).unwrap();
    assert!((32768..=60999).contains(&net.stacks[0].local(e).unwrap().1));
    assert_eq!(net.stacks[0].tcp_connect([255, 255, 255, 255], 80, 0), Err(Error::InvalidInput));
    assert_eq!(net.stacks[0].tcp_connect(address(1), 0, 0), Err(Error::InvalidInput));
}

#[test]
fn a_connection_through_the_gateway_uses_its_mac() {
    let mut net = Net::new(1);
    net.bring_up();
    let now = net.now;
    net.stacks[0].tcp_connect([93, 184, 216, 34], 80, now).unwrap();
    net.run_until(50, |_| false);
    // ARP asks for the gateway, never for the far address; the SYN goes to the gateway's MAC.
    let syn = net.sent[0].iter().find(|(t, f)| *t >= now && classify(f) == Kind::Tcp { flags: 0x02 }).unwrap();
    assert_eq!(syn.1[..6], SERVER_MAC);
    let p = ip_packet(&syn.1).unwrap();
    assert_eq!(p[16..20], [93, 184, 216, 34]);
    let tcp = &p[20..];
    assert_eq!(tcp[12] >> 4, 6, "the SYN carries one option");
    assert_eq!(&tcp[20..24], &[2, 4, 0x05, 0xb4], "MSS 1460");
    assert!(net.sent_since(0, now).iter().all(|k| !matches!(k, Kind::Arp { tpa: [93, ..], .. })));
}

/// N18: what Wine's server does on every socket that becomes readable, a peek of one byte (to
/// tell data from the end), takes nothing: the reader gets every byte, the last ones (with the
/// server's FIN) too, and the end only after them.
#[test]
fn a_peek_takes_nothing() {
    let mut net = Net::new(2);
    net.bring_up();
    let (c, s, _) = connect(&mut net, 80);
    let data = pattern(200_000, 9);
    let mut a = Pump::new(s, data.clone());
    let mut got = Vec::new();
    let mut peeks = 0;
    let mut end = false;
    assert!(net.run_until(20_000, |n| {
        let now = n.now;
        a.work(&mut n.stacks[1], now);
        let mut one = [0u8; 1];
        match n.stacks[0].peek(c, &mut one) {
            Ok(1) => {
                peeks += 1;
                // The byte peeked is the next one received.
                let mut buf = [0u8; 3000];
                let k = n.stacks[0].recv(c, &mut buf).unwrap();
                assert_eq!(buf[0], one[0]);
                got.extend_from_slice(&buf[..k]);
            }
            Ok(0) => end = true,
            Ok(_) => unreachable!(),
            Err(Error::WouldBlock) => {}
            Err(e) => panic!("peek: {e:?}"),
        }
        end
    }));
    assert!(peeks > 10);
    assert_eq!(got, data, "every byte, the last ones too");
    let mut buf = [0u8; 8];
    assert_eq!(net.stacks[0].recv(c, &mut buf), Ok(0), "and the end after them");
}
