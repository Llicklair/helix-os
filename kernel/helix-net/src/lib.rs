//! Hélix's network stack (hito N15, docs/nucleo.md): Ethernet II, ARP, IPv4, ICMP, UDP, TCP and
//! the DHCP client, written here from the RFCs.
//!
//! It is "sans-IO": it never touches a device, a clock or a system call. The `net` task feeds it
//! the frames it receives (`receive`) and the time in milliseconds, and sends the frames that
//! `poll` hands back until it says `None`; `next_timeout` says when to call `poll` again if nothing
//! arrives. Nothing leaves before `up`, and after it only DHCP and ARP until a program asks
//! (docs/nucleo.md, R5).
#![cfg_attr(not(test), no_std)]

extern crate alloc;

mod dhcp;
mod link;
mod ring;
mod tcp;
mod wire;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use dhcp::{Change, Dhcp};
use link::{Link, TcpHeader};
use tcp::{ACK, FIN, RST, SYN, Segment, State, Tcb};
use wire::*;

pub type Ip = [u8; 4];

/// What DHCP gave the stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub address: Ip,
    pub netmask: Ip,
    pub gateway: Ip,
    pub dns: Ip,
    pub lease_secs: u32,
}

/// A socket of the stack. Handles only grow: one is never given out twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Handle(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    WouldBlock,
    Refused,
    Reset,
    TimedOut,
    NotConnected,
    AddressInUse,
    InvalidInput,
    NoRoute,
    Closed,
    NoBuffer,
    NotUp,
}

/// What a handle is ready for, as `poll(2)` would say it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    pub readable: bool,
    pub writable: bool,
    pub hangup: bool,
    pub error: Option<Error>,
}

/// Ephemeral ports, as Linux's default `ip_local_port_range`.
const EPHEMERAL_FIRST: u16 = 32768;
const EPHEMERAL_LAST: u16 = 60999;
const MAX_BACKLOG: usize = 128;
const UDP_QUEUE_BYTES: usize = 256 * 1024;
const UDP_QUEUE_DATAGRAMS: usize = 512;
const ICMP_QUEUE: usize = 64;
/// The largest UDP payload in one unfragmented packet.
const UDP_MAX: usize = MTU - IP_HEADER - 8;
/// Segments one connection may produce per `poll` round, so one busy connection does not starve
/// the others.
const SEGMENTS_PER_ROUND: usize = 64;
const LOOPBACK_ROUNDS: usize = 64;

enum Socket {
    Tcp(Box<Tcb>),
    Listen(Listener),
    Udp(Udp),
    Icmp(Raw),
}

struct Listener {
    port: u16,
    backlog: usize,
    /// Connections that finished their handshake, in order, waiting for `tcp_accept`.
    ready: VecDeque<u32>,
}

struct Udp {
    port: u16,
    queue: VecDeque<(Ip, u16, Vec<u8>)>,
    bytes: usize,
    error: Option<Error>,
}

struct Raw {
    queue: VecDeque<(Ip, Vec<u8>)>,
}

pub struct Stack {
    link: Link,
    rng: Rng,
    secret: u64,
    up: bool,
    /// ampliacion.md, R1: whether the card has a link (a cable), as its driver says.
    carrier: bool,
    dhcp: Dhcp,
    sockets: BTreeMap<u32, Socket>,
    next_handle: u32,
    /// (local port, remote address, remote port) to the connection's handle.
    connections: BTreeMap<(u16, Ip, u16), u32>,
    listeners: BTreeMap<u16, u32>,
    udp_ports: BTreeMap<u16, u32>,
}

impl Stack {
    /// `seed` makes the initial sequence numbers, ephemeral ports and DHCP transaction ids.
    pub fn new(mac: [u8; 6], seed: u64) -> Stack {
        let mut rng = Rng::new(seed);
        let secret = rng.next();
        let dhcp = Dhcp::new(mac, rng.next());
        let ip_id = rng.next() as u16;
        Stack {
            link: Link::new(mac, ip_id),
            rng,
            secret,
            up: false,
            carrier: true,
            dhcp,
            sockets: BTreeMap::new(),
            next_handle: 1,
            connections: BTreeMap::new(),
            listeners: BTreeMap::new(),
            udp_ports: BTreeMap::new(),
        }
    }

    /// The network is turned on: DHCP starts. Before this, nothing is sent and nothing received.
    pub fn up(&mut self, now_ms: u64) {
        if !self.up {
            self.up = true;
            self.dhcp.start(now_ms);
        }
    }

    pub fn is_up(&self) -> bool {
        self.up
    }

    /// R1: the network off: nothing more is sent or received, DHCP stops and the address goes.
    pub fn down(&mut self) {
        self.up = false;
        self.dhcp.stop();
        self.link.config = None;
        self.link.out.clear();
    }

    /// R1: the card has a link, or not, as its driver last saw. Without one nothing goes out (it
    /// waits), and the address stays, as on Linux. When it comes back with the network on, DHCP
    /// asks again from the start, and the address stays until it answers.
    pub fn set_carrier(&mut self, carrier: bool, now_ms: u64) {
        if carrier == self.carrier {
            return;
        }
        self.carrier = carrier;
        if carrier && self.up {
            self.dhcp.restart(now_ms);
        }
    }

    pub fn carrier(&self) -> bool {
        self.carrier
    }

    /// None until DHCP has an ACK (and again if the lease is lost).
    pub fn config(&self) -> Option<Config> {
        self.link.config
    }

    /// One Ethernet II frame, without its FCS.
    pub fn receive(&mut self, frame: &[u8], now_ms: u64) {
        if !self.up || !self.carrier || frame.len() < ETH_HEADER {
            return;
        }
        let dst = mac_at(frame, 0);
        if dst != self.link.mac && dst != BROADCAST_MAC {
            return;
        }
        match get16(frame, 12) {
            ETHERTYPE_ARP => self.link.arp_input(&frame[ETH_HEADER..], now_ms),
            ETHERTYPE_IPV4 => self.ip_input(&frame[ETH_HEADER..], now_ms),
            _ => {}
        }
        self.sweep();
    }

    /// The next frame to send; call until `None`.
    pub fn poll(&mut self, now_ms: u64) -> Option<Vec<u8>> {
        if !self.up || !self.carrier {
            return None;
        }
        if self.link.out.is_empty() {
            self.run(now_ms);
        }
        self.link.out.pop_front()
    }

    /// Milliseconds from `now_ms` until `poll` has timer work (0: it has work now). None: nothing
    /// will happen until a frame arrives or the caller acts.
    pub fn next_timeout(&self, now_ms: u64) -> Option<u64> {
        if !self.up {
            return None;
        }
        if !self.link.out.is_empty() || !self.link.loopback.is_empty() {
            return Some(0);
        }
        let mut next = [self.dhcp.deadline(), self.link.arp_deadline()].into_iter().flatten().min();
        for s in self.sockets.values() {
            if let Socket::Tcp(t) = s {
                if t.plan().is_some() {
                    return Some(0);
                }
                next = [next, t.deadline()].into_iter().flatten().min();
            }
        }
        next.map(|t| t.saturating_sub(now_ms))
    }

    // Timers first, then what loops back to ourselves, then what the connections have to send.
    fn run(&mut self, now: u64) {
        let (message, change) = self.dhcp.timer(now);
        if let Some(c) = change {
            self.apply(c);
        }
        if let Some(m) = message {
            let _ = self.link.send_udp((m.src, dhcp::CLIENT_PORT), (m.dst, dhcp::SERVER_PORT), &m.payload, now);
        }
        for hop in self.link.arp_tick(now) {
            self.unreachable_hop(hop);
        }
        for _ in 0..LOOPBACK_ROUNDS {
            while let Some(f) = self.link.loopback.pop_front() {
                self.ip_input(&f[ETH_HEADER..], now);
            }
            self.output(now);
            if !self.link.out.is_empty() || self.link.loopback.is_empty() {
                break;
            }
        }
        self.sweep();
    }

    fn output(&mut self, now: u64) {
        let link = &mut self.link;
        for s in self.sockets.values_mut() {
            let Socket::Tcp(t) = s else { continue };
            t.tick(now);
            for _ in 0..SEGMENTS_PER_ROUND {
                let Some(p) = t.plan() else { break };
                let header = TcpHeader {
                    local: t.local,
                    remote: t.remote,
                    seq: p.seq,
                    ack: if p.flags & ACK != 0 { t.rcv_nxt() } else { 0 },
                    flags: p.flags,
                    window: t.rcv_window() as u16,
                    mss: p.mss,
                };
                let tcb: &Tcb = t;
                // A segment that cannot be routed counts as sent and lost: the timer tries again.
                let _ = link.send_tcp(&header, p.len, |buf| tcb.copy_out(p.seq, buf), now);
                t.commit(&p, now);
            }
        }
    }

    /// Frees what nobody holds any more and forgets closed connections, so their ports and
    /// addresses can be used again.
    fn sweep(&mut self) {
        let mut dead = Vec::new();
        for (&h, s) in &self.sockets {
            if let Socket::Tcp(t) = s
                && t.state == State::Closed
            {
                let key = (t.local.1, t.remote.0, t.remote.1);
                if self.connections.get(&key) == Some(&h) {
                    self.connections.remove(&key);
                }
                if t.orphan {
                    dead.push(h);
                }
            }
        }
        for h in dead {
            self.sockets.remove(&h);
        }
    }

    fn apply(&mut self, change: Change) {
        match change {
            Change::Bound(c) => {
                if self.link.config.map(|old| old.address) != Some(c.address) {
                    self.link.forget();
                }
                self.link.config = Some(c);
            }
            Change::Lost => {
                self.link.config = None;
                self.link.forget();
            }
        }
    }

    /// ARP gave up on a next hop: connections still opening through it fail.
    fn unreachable_hop(&mut self, hop: Ip) {
        for s in self.sockets.values_mut() {
            if let Socket::Tcp(t) = s
                && t.state == State::SynSent
                && self.link.next_hop(t.remote.0) == Some(hop)
            {
                t.fail(Error::NoRoute);
            }
        }
    }

    fn new_handle(&mut self) -> u32 {
        loop {
            let h = self.next_handle;
            self.next_handle = self.next_handle.wrapping_add(1).max(1);
            if !self.sockets.contains_key(&h) {
                return h;
            }
        }
    }

    // RFC 6528: a clock that ticks every 4 microseconds plus a keyed hash of the connection, so
    // sequence numbers neither repeat for a reused pair nor say anything about other connections.
    fn isn(&self, local: (Ip, u16), remote: (Ip, u16), now: u64) -> u32 {
        let addresses = ((u32::from_be_bytes(local.0) as u64) << 32) | u32::from_be_bytes(remote.0) as u64;
        let ports = ((local.1 as u64) << 16) | remote.1 as u64;
        let f = mix(self.secret ^ addresses ^ mix(ports ^ self.secret.rotate_left(17)));
        (now.wrapping_mul(250) as u32).wrapping_add(f as u32)
    }

    fn ephemeral(&mut self, taken: impl Fn(&Stack, u16) -> bool) -> Result<u16, Error> {
        let span = (EPHEMERAL_LAST - EPHEMERAL_FIRST) as u32 + 1;
        let start = (self.rng.next() % span as u64) as u32;
        for i in 0..span {
            let port = EPHEMERAL_FIRST + ((start + i) % span) as u16;
            if !taken(self, port) {
                return Ok(port);
            }
        }
        Err(Error::AddressInUse)
    }

    fn tcp_port_taken(&self, port: u16) -> bool {
        self.listeners.contains_key(&port)
            || self.connections.range((port, ZERO_IP, 0)..=(port, BROADCAST_IP, u16::MAX)).next().is_some()
    }

    // Receiving.

    fn ip_input(&mut self, p: &[u8], now: u64) {
        let Some(ip) = parse_ipv4(p) else { return };
        // A packet from a broadcast or multicast address is bogus (RFC 1122 3.2.1.3); answering
        // it would make every host answer at once.
        if ip.src[0] >= 224 || (self.link.config.is_some() && self.link.is_broadcast(ip.src)) {
            return;
        }
        let for_us = match self.link.config {
            Some(c) => ip.dst == c.address || self.link.is_broadcast(ip.dst),
            // Without an address only DHCP can be for us, whatever it is sent to.
            None => ip.proto == PROTO_UDP,
        };
        if !for_us {
            return;
        }
        match ip.proto {
            PROTO_ICMP => self.icmp_input(&ip, now),
            PROTO_UDP => self.udp_input(&ip, now),
            PROTO_TCP => self.tcp_input(&ip, now),
            _ => {}
        }
    }

    fn icmp_input(&mut self, ip: &Ipv4, now: u64) {
        let m = ip.payload;
        if m.len() < 8 || checksum(m) != 0 || self.link.config.is_none() {
            return;
        }
        // Like a Linux raw socket: every handle gets every ICMP packet, IP header included.
        for s in self.sockets.values_mut() {
            if let Socket::Icmp(r) = s
                && r.queue.len() < ICMP_QUEUE
            {
                r.queue.push_back((ip.src, ip.packet.to_vec()));
            }
        }
        match m[0] {
            8 if m[1] == 0 && !self.link.is_broadcast(ip.dst) => {
                let mut reply = m.to_vec();
                reply[0] = 0;
                put16(&mut reply, 2, 0);
                let c = checksum(&reply);
                put16(&mut reply, 2, c);
                let _ = self.link.send_icmp(ip.src, &reply, now);
            }
            3 => self.unreachable(m[1], &m[8..]),
            _ => {}
        }
    }

    /// Destination unreachable (RFC 792) about a packet we sent, whose header and first eight
    /// bytes come back in `inner`. RFC 1122 4.2.3.9: only a connection still opening fails.
    fn unreachable(&mut self, code: u8, inner: &[u8]) {
        if inner.len() < IP_HEADER {
            return;
        }
        let ihl = ((inner[0] & 0x0f) as usize) * 4;
        if inner.len() < ihl + 8 {
            return;
        }
        let dst = ip_at(inner, 16);
        let sport = get16(inner, ihl);
        let dport = get16(inner, ihl + 2);
        match inner[9] {
            PROTO_TCP => {
                if let Some(h) = self.connections.get(&(sport, dst, dport))
                    && let Some(Socket::Tcp(t)) = self.sockets.get_mut(h)
                    && t.state == State::SynSent
                {
                    t.fail(if matches!(code, 2 | 3) { Error::Refused } else { Error::NoRoute });
                }
            }
            PROTO_UDP if code == 3 => {
                if let Some(h) = self.udp_ports.get(&sport)
                    && let Some(Socket::Udp(u)) = self.sockets.get_mut(h)
                {
                    u.error = Some(Error::Refused);
                }
            }
            _ => {}
        }
    }

    fn udp_input(&mut self, ip: &Ipv4, now: u64) {
        let u = ip.payload;
        if u.len() < 8 {
            return;
        }
        let len = get16(u, 4) as usize;
        if len < 8 || len > u.len() {
            return;
        }
        let u = &u[..len];
        // RFC 768: a zero checksum means the sender computed none.
        if get16(u, 6) != 0 && fold(sum(u, pseudo(ip.src, ip.dst, PROTO_UDP, len))) != 0 {
            return;
        }
        let (sport, dport, data) = (get16(u, 0), get16(u, 2), &u[8..]);
        if dport == dhcp::CLIENT_PORT && sport == dhcp::SERVER_PORT {
            if let Some(change) = self.dhcp.input(data, ip.src, now) {
                self.apply(change);
            }
            return;
        }
        if self.link.config.is_none() {
            return;
        }
        match self.udp_ports.get(&dport) {
            Some(h) => {
                if let Some(Socket::Udp(s)) = self.sockets.get_mut(h)
                    && s.queue.len() < UDP_QUEUE_DATAGRAMS
                    && s.bytes + data.len() <= UDP_QUEUE_BYTES
                {
                    s.bytes += data.len();
                    s.queue.push_back((ip.src, sport, data.to_vec()));
                }
            }
            None if !self.link.is_broadcast(ip.dst) => {
                // Port unreachable, with the offending header and eight bytes (RFC 792).
                let ihl = ip.packet.len() - ip.payload.len();
                let quoted = &ip.packet[..(ihl + 8).min(ip.packet.len())];
                let mut m = Vec::with_capacity(8 + quoted.len());
                m.extend_from_slice(&[3, 3, 0, 0, 0, 0, 0, 0]);
                m.extend_from_slice(quoted);
                let c = checksum(&m);
                put16(&mut m, 2, c);
                let _ = self.link.send_icmp(ip.src, &m, now);
            }
            None => {}
        }
    }

    fn tcp_input(&mut self, ip: &Ipv4, now: u64) {
        let t = ip.payload;
        if t.len() < 20 || fold(sum(t, pseudo(ip.src, ip.dst, PROTO_TCP, t.len()))) != 0 {
            return;
        }
        let offset = (t[12] >> 4) as usize * 4;
        if offset < 20 || offset > t.len() {
            return;
        }
        let seg = Segment {
            seq: get32(t, 4),
            ack: get32(t, 8),
            flags: t[13] & 0x3f,
            window: get16(t, 14),
            mss: mss_option(&t[20..offset]),
            data: &t[offset..],
        };
        let local = (ip.dst, get16(t, 2));
        let remote = (ip.src, get16(t, 0));
        if let Some(&h) = self.connections.get(&(local.1, remote.0, remote.1))
            && self.tcp_segment(h, &seg, now)
        {
            return;
        }
        if self.link.is_broadcast(ip.dst) {
            return;
        }
        if seg.has(SYN)
            && !seg.has(ACK)
            && !seg.has(RST)
            && let Some(&l) = self.listeners.get(&local.1)
        {
            self.tcp_syn(l, local, remote, &seg, now);
            return;
        }
        // Nothing here (RFC 9293 3.10.7.1): a reset, unless it is one.
        if !seg.has(RST) {
            let len = seg.data.len() as u32 + seg.has(SYN) as u32 + seg.has(FIN) as u32;
            let (seq, ack, flags) =
                if seg.has(ACK) { (seg.ack, 0, RST) } else { (0, seg.seq.wrapping_add(len), RST | ACK) };
            let header = TcpHeader { local, remote, seq, ack, flags, window: 0, mss: None };
            let _ = self.link.send_tcp(&header, 0, |_| {}, now);
        }
    }

    /// A segment for an existing connection. False: the connection is closed, and the segment
    /// is treated as if nothing were there.
    fn tcp_segment(&mut self, h: u32, seg: &Segment, now: u64) -> bool {
        let Some(Socket::Tcp(t)) = self.sockets.get_mut(&h) else { return false };
        if t.state == State::Closed {
            return false;
        }
        let was = t.state;
        if let Some(r) = t.input(seg, now) {
            let header = TcpHeader {
                local: t.local,
                remote: t.remote,
                seq: r.seq,
                ack: r.ack,
                flags: r.flags,
                window: 0,
                mss: None,
            };
            let _ = self.link.send_tcp(&header, 0, |_| {}, now);
        }
        let mut ready = None;
        if was == State::SynReceived && !matches!(t.state, State::SynReceived | State::Closed) {
            // The handshake is done: from now on the connection waits for `tcp_accept`, and is
            // no longer the stack's alone.
            if let Some(p) = t.parent {
                t.orphan = false;
                ready = Some(p);
            }
        }
        if t.orphan && t.unread() > 0 && t.state != State::Closed {
            // Data for a connection the caller closed has nobody to read it (Linux resets too).
            let r = t.abort_rst();
            let header = TcpHeader {
                local: t.local,
                remote: t.remote,
                seq: r.seq,
                ack: r.ack,
                flags: r.flags,
                window: 0,
                mss: None,
            };
            let _ = self.link.send_tcp(&header, 0, |_| {}, now);
            t.abort();
        }
        if let Some(p) = ready
            && let Some(Socket::Listen(l)) = self.sockets.get_mut(&p)
        {
            l.ready.push_back(h);
        }
        true
    }

    fn tcp_syn(&mut self, l: u32, local: (Ip, u16), remote: (Ip, u16), seg: &Segment, now: u64) {
        let Some(Socket::Listen(listener)) = self.sockets.get(&l) else { return };
        let opening = self
            .sockets
            .values()
            .filter(|s| matches!(s, Socket::Tcp(t) if t.parent == Some(l) && t.state == State::SynReceived))
            .count();
        if listener.ready.len() + opening >= listener.backlog {
            // A full backlog drops the SYN: the client sends it again later (as Linux does).
            return;
        }
        let iss = self.isn(local, remote, now);
        let mut t = Tcb::passive(local, remote, iss, seg);
        t.parent = Some(l);
        // Until its handshake finishes, nobody but the stack knows this connection.
        t.orphan = true;
        let h = self.new_handle();
        self.connections.insert((local.1, remote.0, remote.1), h);
        self.sockets.insert(h, Socket::Tcp(Box::new(t)));
    }

    // TCP.

    /// Starts the handshake; `events` says writable once it is done, or the error.
    pub fn tcp_connect(&mut self, remote: Ip, port: u16, now_ms: u64) -> Result<Handle, Error> {
        let Some(c) = self.link.config.filter(|_| self.up) else { return Err(Error::NotUp) };
        if port == 0 || remote == ZERO_IP || remote[0] >= 224 || self.link.is_broadcast(remote) {
            return Err(Error::InvalidInput);
        }
        if remote != c.address && (remote[0] == 127 || self.link.next_hop(remote).is_none()) {
            return Err(Error::NoRoute);
        }
        let lport = self.ephemeral(|s, p| s.tcp_port_taken(p))?;
        let local = (c.address, lport);
        let iss = self.isn(local, (remote, port), now_ms);
        let h = self.new_handle();
        self.connections.insert((lport, remote, port), h);
        self.sockets.insert(h, Socket::Tcp(Box::new(Tcb::connect(local, (remote, port), iss))));
        Ok(Handle(h))
    }

    /// Listens on `local_port` (0: an ephemeral one) of any address we have.
    pub fn tcp_listen(&mut self, local_port: u16, backlog: usize) -> Result<Handle, Error> {
        let port = match local_port {
            0 => self.ephemeral(|s, p| s.tcp_port_taken(p))?,
            p if self.tcp_port_taken(p) => return Err(Error::AddressInUse),
            p => p,
        };
        let h = self.new_handle();
        self.listeners.insert(port, h);
        let backlog = backlog.clamp(1, MAX_BACKLOG);
        self.sockets.insert(h, Socket::Listen(Listener { port, backlog, ready: VecDeque::new() }));
        Ok(Handle(h))
    }

    /// The oldest connection that finished its handshake, with the peer's address and port.
    pub fn tcp_accept(&mut self, listener: Handle) -> Result<(Handle, Ip, u16), Error> {
        let Some(Socket::Listen(l)) = self.sockets.get_mut(&listener.0) else { return Err(Error::InvalidInput) };
        let h = l.ready.pop_front().ok_or(Error::WouldBlock)?;
        match self.sockets.get_mut(&h) {
            Some(Socket::Tcp(t)) => {
                t.parent = None;
                Ok((Handle(h), t.remote.0, t.remote.1))
            }
            _ => Err(Error::WouldBlock),
        }
    }

    /// Queues bytes to send (maybe fewer than given). WouldBlock: the send buffer is full, or
    /// the handshake is not done yet.
    pub fn send(&mut self, h: Handle, data: &[u8], _now_ms: u64) -> Result<usize, Error> {
        match self.sockets.get_mut(&h.0) {
            Some(Socket::Tcp(t)) => t.send(data),
            Some(Socket::Listen(_)) | Some(Socket::Udp(_)) => Err(Error::NotConnected),
            _ => Err(Error::InvalidInput),
        }
    }

    /// Received bytes. 0: the peer closed and everything was read. WouldBlock: nothing yet.
    pub fn recv(&mut self, h: Handle, buf: &mut [u8]) -> Result<usize, Error> {
        match self.sockets.get_mut(&h.0) {
            Some(Socket::Tcp(t)) => t.recv(buf),
            Some(Socket::Listen(_)) => Err(Error::NotConnected),
            _ => Err(Error::InvalidInput),
        }
    }

    /// Sends a FIN once the queued data is out; receiving goes on.
    pub fn shutdown_write(&mut self, h: Handle, _now_ms: u64) -> Result<(), Error> {
        match self.sockets.get_mut(&h.0) {
            Some(Socket::Tcp(t)) => t.shutdown(),
            Some(Socket::Listen(_)) => Err(Error::NotConnected),
            _ => Err(Error::InvalidInput),
        }
    }

    /// The handle is gone for the caller. A connection closes gracefully (or with a reset if it
    /// had unread data) and the stack frees it when it is done; a listener resets the connections
    /// nobody accepted.
    pub fn close(&mut self, h: Handle, now_ms: u64) {
        match self.sockets.get_mut(&h.0) {
            Some(Socket::Tcp(t)) => {
                if t.close() {
                    let r = t.abort_rst();
                    let header = TcpHeader {
                        local: t.local,
                        remote: t.remote,
                        seq: r.seq,
                        ack: r.ack,
                        flags: r.flags,
                        window: 0,
                        mss: None,
                    };
                    let _ = self.link.send_tcp(&header, 0, |_| {}, now_ms);
                    t.abort();
                }
            }
            Some(Socket::Listen(l)) => {
                let port = l.port;
                self.listeners.remove(&port);
                self.sockets.remove(&h.0);
                for s in self.sockets.values_mut() {
                    if let Socket::Tcp(t) = s
                        && t.parent == Some(h.0)
                    {
                        let r = t.abort_rst();
                        let header = TcpHeader {
                            local: t.local,
                            remote: t.remote,
                            seq: r.seq,
                            ack: r.ack,
                            flags: r.flags,
                            window: 0,
                            mss: None,
                        };
                        let _ = self.link.send_tcp(&header, 0, |_| {}, now_ms);
                        t.abort();
                        t.orphan = true;
                    }
                }
            }
            Some(Socket::Udp(u)) => {
                let port = u.port;
                self.udp_ports.remove(&port);
                self.sockets.remove(&h.0);
            }
            Some(Socket::Icmp(_)) => {
                self.sockets.remove(&h.0);
            }
            None => {}
        }
        self.sweep();
    }

    pub fn local(&self, h: Handle) -> Option<(Ip, u16)> {
        let address = self.link.address();
        match self.sockets.get(&h.0)? {
            Socket::Tcp(t) => Some(t.local),
            Socket::Listen(l) => Some((address, l.port)),
            Socket::Udp(u) => Some((address, u.port)),
            Socket::Icmp(_) => Some((address, 0)),
        }
    }

    pub fn remote(&self, h: Handle) -> Option<(Ip, u16)> {
        match self.sockets.get(&h.0)? {
            Socket::Tcp(t) => Some(t.remote),
            _ => None,
        }
    }

    // UDP.

    /// Binds `local_port` (0: an ephemeral one) of any address we have.
    pub fn udp_bind(&mut self, local_port: u16) -> Result<Handle, Error> {
        let port = match local_port {
            0 => self.ephemeral(|s, p| s.udp_ports.contains_key(&p))?,
            p if self.udp_ports.contains_key(&p) => return Err(Error::AddressInUse),
            p => p,
        };
        let h = self.new_handle();
        self.udp_ports.insert(port, h);
        self.sockets.insert(h, Socket::Udp(Udp { port, queue: VecDeque::new(), bytes: 0, error: None }));
        Ok(Handle(h))
    }

    /// Sends one datagram (at most 1472 bytes: the stack does not fragment).
    pub fn udp_send_to(&mut self, h: Handle, remote: Ip, port: u16, data: &[u8], now_ms: u64) -> Result<usize, Error> {
        let Some(Socket::Udp(u)) = self.sockets.get(&h.0) else { return Err(Error::InvalidInput) };
        let Some(c) = self.link.config.filter(|_| self.up) else { return Err(Error::NotUp) };
        if port == 0 || remote == ZERO_IP || data.len() > UDP_MAX {
            return Err(Error::InvalidInput);
        }
        let src = (c.address, u.port);
        self.link.send_udp(src, (remote, port), data, now_ms)?;
        Ok(data.len())
    }

    /// One datagram, cut to `buf`, with its sender.
    pub fn udp_recv_from(&mut self, h: Handle, buf: &mut [u8]) -> Result<(usize, Ip, u16), Error> {
        let Some(Socket::Udp(u)) = self.sockets.get_mut(&h.0) else { return Err(Error::InvalidInput) };
        let (ip, port, data) = u.queue.pop_front().ok_or(Error::WouldBlock)?;
        u.bytes -= data.len();
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        Ok((n, ip, port))
    }

    // Raw ICMP.

    pub fn icmp_open(&mut self) -> Result<Handle, Error> {
        let h = self.new_handle();
        self.sockets.insert(h, Socket::Icmp(Raw { queue: VecDeque::new() }));
        Ok(Handle(h))
    }

    /// Sends an ICMP message exactly as given: type, code, checksum and body are the caller's.
    pub fn icmp_send(&mut self, h: Handle, remote: Ip, icmp: &[u8], now_ms: u64) -> Result<usize, Error> {
        let Some(Socket::Icmp(_)) = self.sockets.get(&h.0) else { return Err(Error::InvalidInput) };
        if self.link.config.filter(|_| self.up).is_none() {
            return Err(Error::NotUp);
        }
        if icmp.len() < 8 || icmp.len() > MTU - IP_HEADER || remote == ZERO_IP {
            return Err(Error::InvalidInput);
        }
        self.link.send_icmp(remote, icmp, now_ms)?;
        Ok(icmp.len())
    }

    /// One received ICMP packet as a whole IPv4 packet (header included), cut to `buf`, with
    /// its sender.
    pub fn icmp_recv(&mut self, h: Handle, buf: &mut [u8]) -> Result<(usize, Ip), Error> {
        let Some(Socket::Icmp(r)) = self.sockets.get_mut(&h.0) else { return Err(Error::InvalidInput) };
        let (src, packet) = r.queue.pop_front().ok_or(Error::WouldBlock)?;
        let n = packet.len().min(buf.len());
        buf[..n].copy_from_slice(&packet[..n]);
        Ok((n, src))
    }

    /// What `h` is ready for. A handle the stack does not know (closed, or never given) is
    /// hung up with `Closed`.
    pub fn events(&self, h: Handle) -> Events {
        match self.sockets.get(&h.0) {
            Some(Socket::Tcp(t)) => t.events(),
            Some(Socket::Listen(l)) => Events { readable: !l.ready.is_empty(), ..Events::default() },
            Some(Socket::Udp(u)) => {
                Events { readable: !u.queue.is_empty(), writable: true, hangup: false, error: u.error }
            }
            Some(Socket::Icmp(r)) => Events { readable: !r.queue.is_empty(), writable: true, ..Events::default() },
            None => Events { hangup: true, error: Some(Error::Closed), ..Events::default() },
        }
    }

    // Additions to the agreed interface.

    /// The pending error of `h`, cleared once read: what `getsockopt(SO_ERROR)` gives. After a
    /// failed non-blocking connect it is Refused, TimedOut or NoRoute.
    pub fn take_error(&mut self, h: Handle) -> Option<Error> {
        match self.sockets.get_mut(&h.0)? {
            Socket::Tcp(t) => t.error.take(),
            Socket::Udp(u) => u.error.take(),
            _ => None,
        }
    }

    /// How many sockets the stack still holds, including closed connections it has not freed
    /// yet (TIME_WAIT, a FIN not yet acknowledged, handshakes not yet accepted).
    pub fn socket_count(&self) -> usize {
        self.sockets.len()
    }

    /// The MAC address ARP believes `ip` has now.
    pub fn arp_entry(&self, ip: Ip, now_ms: u64) -> Option<[u8; 6]> {
        self.link.arp_lookup(ip, now_ms)
    }
}

/// The MSS option of a SYN (RFC 9293 3.2), if it has one.
fn mss_option(mut o: &[u8]) -> Option<u16> {
    while let Some(&kind) = o.first() {
        match kind {
            0 => return None,
            1 => o = &o[1..],
            _ => {
                let len = *o.get(1)? as usize;
                if len < 2 || len > o.len() {
                    return None;
                }
                if kind == 2 && len == 4 {
                    return Some(get16(o, 2));
                }
                o = &o[len..];
            }
        }
    }
    None
}
