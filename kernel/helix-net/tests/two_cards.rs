//! N18 (docs/nucleo.md): one stack with two cards, each on its own cable with its own QEMU user
//! network (10.0.2.0/24 and 10.0.3.0/24). Each card has its own DHCP; a packet leaves by the card
//! whose subnet has its destination (else the first card with a gateway), from that card's
//! address; and two downloads, one by each card, go on at once without a frame on the other cable.

mod common;

use common::*;
use helix_net::{Error, Handle, Ip, Stack};

/// A fake of QEMU's user network at 10.0.`net`.2, as `common::Slirp` but on any subnet: DHCP from
/// .15 on, and ARP for its gateway.
struct Lan {
    net: u8,
    leases: Vec<[u8; 6]>,
}

impl Lan {
    fn gateway(&self) -> Ip {
        [10, 0, self.net, 2]
    }

    fn mac(&self) -> [u8; 6] {
        [0x52, 0x55, 10, 0, self.net, 2]
    }

    fn handle(&mut self, f: &[u8]) -> Vec<Vec<u8>> {
        if f.len() >= 42 && be16(f, 12) == 0x0806 {
            let a = &f[14..];
            let tpa: Ip = a[24..28].try_into().unwrap();
            if be16(a, 6) == 1 && tpa == self.gateway() {
                let sha: [u8; 6] = a[8..14].try_into().unwrap();
                let spa: Ip = a[14..18].try_into().unwrap();
                return vec![arp_frame(2, sha, self.mac(), tpa, sha, spa)];
            }
            return vec![];
        }
        let Some(p) = ip_packet(f) else { return vec![] };
        let ihl = (p[0] & 15) as usize * 4;
        let body = &p[ihl..];
        if p[9] != 17 || be16(body, 2) != 67 {
            return vec![];
        }
        let bp = &body[8..];
        let chaddr: [u8; 6] = bp[28..34].try_into().unwrap();
        let index = self.leases.iter().position(|m| *m == chaddr).unwrap_or_else(|| {
            self.leases.push(chaddr);
            self.leases.len() - 1
        });
        let given = [10, 0, self.net, 15 + index as u8];
        let reply = match dhcp_option(bp, 53).map_or(0, |d| d[0]) {
            1 => 2,
            3 => 5,
            _ => return vec![],
        };
        let mut r = vec![0u8; 548];
        r[..3].copy_from_slice(&[2, 1, 6]);
        r[4..8].copy_from_slice(&bp[4..8]);
        r[16..20].copy_from_slice(&given);
        r[20..24].copy_from_slice(&self.gateway());
        r[28..34].copy_from_slice(&chaddr);
        r[236..240].copy_from_slice(&[99, 130, 83, 99]);
        let mut o = vec![53, 1, reply, 54, 4];
        o.extend_from_slice(&self.gateway());
        o.extend_from_slice(&[1, 4, 255, 255, 255, 0, 3, 4]);
        o.extend_from_slice(&self.gateway());
        o.extend_from_slice(&[6, 4, 10, 0, self.net, 3, 51, 4]);
        o.extend_from_slice(&86400u32.to_be_bytes());
        o.push(255);
        r[240..240 + o.len()].copy_from_slice(&o);
        vec![udp_frame(BROADCAST, self.mac(), (self.gateway(), 67), ([255; 4], 68), &r, true)]
    }
}

const CLIENT: [[u8; 6]; 2] = [[0x52, 0x54, 0, 0x12, 0x34, 0x56], [0x52, 0x54, 0, 0x12, 0x34, 0x57]];
const SERVER: [[u8; 6]; 2] = [[0x52, 0x54, 0, 0xaa, 0, 0], [0x52, 0x54, 0, 0xaa, 0, 1]];

/// The client with its two cards, and on each cable a fake QEMU network and a server stack.
struct Bench {
    now: u64,
    client: Stack,
    servers: [Stack; 2],
    lans: [Lan; 2],
    /// Every frame on each cable, and which card or node put it there.
    wire: [Vec<Vec<u8>>; 2],
}

impl Bench {
    fn new() -> Bench {
        let mut client = Stack::new(CLIENT[0], 0x5eed);
        assert_eq!(client.add_interface(CLIENT[1], 1_000), 1);
        assert_eq!(client.interfaces(), 2);
        Bench {
            now: 1_000,
            client,
            servers: [Stack::new(SERVER[0], 0xbeef), Stack::new(SERVER[1], 0xcafe)],
            lans: [Lan { net: 2, leases: Vec::new() }, Lan { net: 3, leases: Vec::new() }],
            wire: [Vec::new(), Vec::new()],
        }
    }

    /// One millisecond: what each node has to send goes on its cable and arrives at once.
    fn step(&mut self) {
        let now = self.now;
        for cable in 0..2 {
            let mut frames = std::collections::VecDeque::new();
            while let Some(f) = self.client.poll_on(cable, now) {
                frames.push_back((0, f));
            }
            while let Some(f) = self.servers[cable].poll(now) {
                frames.push_back((1, f));
            }
            while let Some((from, f)) = frames.pop_front() {
                self.wire[cable].push(f.clone());
                let dst: [u8; 6] = f[..6].try_into().unwrap();
                if from != 0 && (dst == CLIENT[cable] || dst == BROADCAST) {
                    self.client.receive_on(cable, &f, now);
                }
                if from != 1 && (dst == SERVER[cable] || dst == BROADCAST) {
                    self.servers[cable].receive(&f, now);
                }
                if dst == self.lans[cable].mac() || dst == BROADCAST {
                    for reply in self.lans[cable].handle(&f) {
                        frames.push_back((2, reply));
                    }
                }
            }
        }
        self.now += 1;
    }

    fn run_until(&mut self, limit_ms: u64, mut done: impl FnMut(&mut Bench) -> bool) -> bool {
        let end = self.now + limit_ms;
        while self.now < end {
            if done(self) {
                return true;
            }
            self.step();
        }
        false
    }

    fn bring_up(&mut self) {
        let now = self.now;
        self.client.up(now);
        for s in &mut self.servers {
            s.up(now);
        }
        let up = self.run_until(30_000, |b| {
            b.client.config_on(0).is_some()
                && b.client.config_on(1).is_some()
                && b.servers.iter().all(|s| s.config().is_some())
        });
        assert!(up, "DHCP did not finish on both cables");
    }
}

fn subnet(ip: Ip) -> u8 {
    ip[2]
}

/// The IPv4 addresses of a frame, if it has a packet.
fn addresses(f: &[u8]) -> Option<(Ip, Ip)> {
    let p = ip_packet(f)?;
    Some((p[12..16].try_into().unwrap(), p[16..20].try_into().unwrap()))
}

#[test]
fn each_card_gets_its_own_address() {
    let mut b = Bench::new();
    b.bring_up();
    let (a0, a1) = (b.client.config_on(0).unwrap(), b.client.config_on(1).unwrap());
    assert_eq!(subnet(a0.address), 2);
    assert_eq!(subnet(a1.address), 3);
    assert_eq!(a1.gateway, [10, 0, 3, 2]);
    // The first card's is the one said without `_on`.
    assert_eq!(b.client.config(), Some(a0));
    // DHCP of each card only on its own cable.
    for (cable, w) in b.wire.iter().enumerate() {
        for f in w {
            if let Some((src, dst)) = addresses(f) {
                for ip in [src, dst] {
                    assert!(ip == [0; 4] || ip == [255; 4] || subnet(ip) == 2 + cable as u8, "{ip:?} on cable {cable}");
                }
            }
        }
    }
}

#[test]
fn a_connection_leaves_by_the_card_of_its_subnet() {
    let mut b = Bench::new();
    b.bring_up();
    let (a0, a1) = (b.client.config_on(0).unwrap().address, b.client.config_on(1).unwrap().address);
    let now = b.now;
    let to_0 = b.client.tcp_connect([10, 0, 2, 2], 80, now).unwrap();
    let to_1 = b.client.tcp_connect([10, 0, 3, 2], 80, now).unwrap();
    // Elsewhere: the first card with a gateway.
    let away = b.client.tcp_connect([93, 184, 216, 34], 80, now).unwrap();
    assert_eq!(b.client.local(to_0).unwrap().0, a0);
    assert_eq!(b.client.local(to_1).unwrap().0, a1);
    assert_eq!(b.client.local(away).unwrap().0, a0);
    let before = [b.wire[0].len(), b.wire[1].len()];
    b.run_until(50, |_| false);
    let syns_to = |cable: usize, dst: Ip| {
        b.wire[cable][before[cable]..]
            .iter()
            .filter(|f| addresses(f).is_some_and(|(_, d)| d == dst) && f[23] == 6)
            .count()
    };
    assert!(syns_to(1, [10, 0, 3, 2]) > 0, "no SYN to 10.0.3.2 on the second cable");
    assert_eq!(syns_to(0, [10, 0, 3, 2]), 0);
    assert!(syns_to(0, [93, 184, 216, 34]) > 0);
    assert_eq!(syns_to(1, [93, 184, 216, 34]), 0);
}

#[test]
fn two_downloads_at_once_one_by_each_card() {
    let mut b = Bench::new();
    b.bring_up();
    let now = b.now;
    let data = [pattern(300_000, 7), pattern(300_000, 11)];
    let mut listeners = Vec::new();
    for s in &mut b.servers {
        listeners.push(s.tcp_listen(80, 4).unwrap());
    }
    let mut conns: Vec<Handle> = Vec::new();
    for cable in 0..2 {
        let server = b.servers[cable].config().unwrap().address;
        conns.push(b.client.tcp_connect(server, 80, now).unwrap());
    }
    let mut accepted: [Option<Handle>; 2] = [None, None];
    let mut sent = [0usize; 2];
    let mut got: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
    let mut eof = [false; 2];
    // Both transfers are under way at the same time.
    let mut both_moving = false;
    let done = b.run_until(120_000, |b| {
        let now = b.now;
        for cable in 0..2 {
            let s = &mut b.servers[cable];
            if accepted[cable].is_none()
                && let Ok((h, _, _)) = s.tcp_accept(listeners[cable])
            {
                accepted[cable] = Some(h);
            }
            if let Some(h) = accepted[cable] {
                while sent[cable] < data[cable].len() {
                    match s.send(h, &data[cable][sent[cable]..], now) {
                        Ok(n) => sent[cable] += n,
                        Err(Error::WouldBlock) => break,
                        Err(e) => panic!("send: {e:?}"),
                    }
                }
                if sent[cable] == data[cable].len() {
                    let _ = s.shutdown_write(h, now);
                }
            }
            let mut buf = [0u8; 16384];
            loop {
                match b.client.recv(conns[cable], &mut buf) {
                    Ok(0) => {
                        eof[cable] = true;
                        break;
                    }
                    Ok(n) => got[cable].extend_from_slice(&buf[..n]),
                    Err(Error::WouldBlock) => break,
                    Err(e) => panic!("recv: {e:?}"),
                }
            }
        }
        let moving = |c: usize| !got[c].is_empty() && got[c].len() < data[c].len();
        both_moving |= moving(0) && moving(1);
        eof[0] && eof[1]
    });
    assert!(done, "the downloads did not finish ({} and {} bytes)", got[0].len(), got[1].len());
    assert!(both_moving, "the two downloads never went on at the same time");
    assert!(got[0] == data[0] && got[1] == data[1], "a download is not what was sent");
    // Nothing of one cable's subnet on the other cable.
    for (cable, w) in b.wire.iter().enumerate() {
        for f in w {
            if let Some((src, dst)) = addresses(f)
                && src != [0; 4]
                && dst != [255; 4]
            {
                assert_eq!(subnet(src), 2 + cable as u8, "{src:?} on cable {cable}");
                assert_eq!(subnet(dst), 2 + cable as u8, "{dst:?} on cable {cable}");
            }
        }
    }
}

#[test]
fn a_card_without_its_cable_does_not_stop_the_other() {
    let mut b = Bench::new();
    b.bring_up();
    let now = b.now;
    b.client.set_carrier_on(0, false, now);
    assert!(!b.client.carrier_on(0) && b.client.carrier_on(1));
    let ping = b.client.icmp_open().unwrap();
    b.client.icmp_send(ping, [10, 0, 3, 2], &echo(8, 1, 1, b"n18"), now).unwrap();
    let before = b.wire[0].len();
    b.run_until(1_000, |_| false);
    assert!(
        b.wire[1].iter().any(|f| addresses(f).is_some_and(|(_, d)| d == [10, 0, 3, 2]) && f[23] == 1),
        "the ping did not leave by the second card"
    );
    // The first card, without its cable, sent nothing more (its server stack may still talk).
    assert!(b.wire[0][before..].iter().all(|f| f[6..12] != CLIENT[0]), "a card without its cable sent something");
}
