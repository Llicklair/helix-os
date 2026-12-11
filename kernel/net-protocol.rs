// How the network's pieces talk (hito N15, docs/nucleo.md). Included by helix-user's
// `virtio-net` (the driver) and `net` (the stack's task), and by the kernel, which starts both
// and turns Linux's AF_INET sockets into requests to `net`. Messages are 64 bytes at most.
//
// Frames, driver and `net`: no messages per frame (a round trip costs about 90 000 cycles).
// The driver's DMA pages, shared with `net` with its READY message: a control page with four
// rings, then the receive buffers, then the send buffers. The device writes received frames
// into the receive buffers and reads frames to send from the send buffers: `net` reads and
// writes them in place. Both sides poll the rings (there are no interrupts yet).
//
// Sockets, the kernel and `net`: like files and `fs`. A request names a transfer slot (pages
// of the kernel's, mapped into `net`) for its data. `net` answers every request at once: what
// cannot be done yet is EAGAIN, and the kernel waits for an EVENT about that socket before it
// asks again.

/// One buffer: the virtio-net header (virtio 1.0, 5.1.6, with VIRTIO_F_VERSION_1) and one
/// Ethernet frame without its FCS. Two to a page.
pub const BUFFER: usize = 2048;
pub const HEADER: usize = 12;
/// The largest frame: 1514 bytes (MTU 1500 and the Ethernet header).
pub const FRAME_MAX: usize = 1514;
pub const RX_PAGES: u64 = 15;
pub const TX_PAGES: u64 = 15;
pub const RX_BUFFERS: u32 = (RX_PAGES as u32) * 2;
pub const TX_BUFFERS: u32 = (TX_PAGES as u32) * 2;
/// What the driver shares with `net`: the control page, then the receive buffers, then the
/// send buffers (31 pages; a grant carries 32 at most).
pub const SHARED_PAGES: u64 = 1 + RX_PAGES + TX_PAGES;

/// Where each buffer is, from the start of the shared pages.
pub const fn rx_buffer(n: u32) -> usize {
    4096 + n as usize * BUFFER
}
pub const fn tx_buffer(n: u32) -> usize {
    4096 + RX_PAGES as usize * 4096 + n as usize * BUFFER
}

/// The control page: four single-producer, single-consumer rings of u32 entries. A ring is its
/// head (the next place its producer writes, only the producer changes it), its tail (the next
/// place its consumer reads, only the consumer changes it), and RING entries.
pub mod control {
    pub const RING: u32 = 64;
    /// Driver to `net`: a received frame, `buffer << 16 | length` (the frame, after the header).
    pub const RX_READY: usize = 0x000;
    /// `net` to driver: a receive buffer `net` is done with, to give back to the device.
    pub const RX_FREE: usize = 0x200;
    /// `net` to driver: a frame to send, `buffer << 16 | length`, written at the buffer's
    /// HEADER offset (the driver writes the header).
    pub const TX_READY: usize = 0x400;
    /// Driver to `net`: a send buffer the device is done with.
    pub const TX_FREE: usize = 0x600;
    /// The device's MAC address (6 bytes), then the driver's counters, u64 each: frames
    /// received, frames sent, received frames dropped (no ring room), restarts seen.
    pub const MAC: usize = 0x800;
    pub const COUNTERS: usize = 0x808;
    /// ampliacion.md, R1: bytes received and bytes handed to send (u64 each, the frames
    /// without the virtio header), and whether the card has a link, a cable (u32: 1 or 0), as
    /// the driver last looked.
    pub const RX_BYTES: usize = 0x828;
    pub const TX_BYTES: usize = 0x830;
    pub const LINK: usize = 0x838;
}

/// One ring of the control page, at `base` (the control page's address in this task).
pub struct Ring {
    pub at: usize,
}

impl Ring {
    fn word(&self, base: usize, offset: usize) -> &core::sync::atomic::AtomicU32 {
        unsafe { &*((base + self.at + offset) as *const core::sync::atomic::AtomicU32) }
    }

    /// Puts `v` in: false when the ring is full.
    pub fn push(&self, base: usize, v: u32) -> bool {
        use core::sync::atomic::Ordering;
        let head = self.word(base, 0).load(Ordering::Relaxed);
        let tail = self.word(base, 4).load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= control::RING {
            return false;
        }
        self.word(base, 8 + (head % control::RING) as usize * 4).store(v, Ordering::Relaxed);
        self.word(base, 0).store(head.wrapping_add(1), Ordering::Release);
        true
    }

    /// Takes the oldest entry out, if there is one.
    pub fn pop(&self, base: usize) -> Option<u32> {
        use core::sync::atomic::Ordering;
        let tail = self.word(base, 4).load(Ordering::Relaxed);
        let head = self.word(base, 0).load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        let v = self.word(base, 8 + (tail % control::RING) as usize * 4).load(Ordering::Relaxed);
        self.word(base, 4).store(tail.wrapping_add(1), Ordering::Release);
        Some(v)
    }
}

pub const RX_READY: Ring = Ring { at: control::RX_READY };
pub const RX_FREE: Ring = Ring { at: control::RX_FREE };
pub const TX_READY: Ring = Ring { at: control::TX_READY };
pub const TX_FREE: Ring = Ring { at: control::TX_FREE };

/// What the driver is started with, as its argument.
pub mod start {
    /// Touch the first byte after its device's registers, which is nobody's: it must be
    /// stopped there (R1).
    pub const ROGUE: u64 = 1 << 61;
    /// Stop after this many frames sent (R1: a driver stopped in the middle of a download).
    /// 0 is never. The kernel's keeper starts it again without it.
    pub const FAIL_AFTER_SHIFT: u64 = 32;
    pub const FAIL_AFTER: u64 = 0xffff << FAIL_AFTER_SHIFT;
    /// Its start number, counted by the kernel's keeper.
    pub const NUMBER: u64 = 0xffff_ffff;
}

pub mod kind {
    /// Driver to `net`: it is ready, with its start number (`ready`); the shared pages come
    /// with it. A second READY means the driver was started again: the old pages are gone.
    pub const READY: u8 = 1;
    /// The kernel to the driver, on its control channel (its third capability): stop after
    /// `count` more frames handed to the device (R1, a driver stopped in the middle of a
    /// download). The keeper's next start has none.
    pub const FAIL_AFTER: u8 = 2;
}

pub fn fail_after(count: u32) -> [u8; 8] {
    let mut m = [0u8; 8];
    m[0] = kind::FAIL_AFTER;
    put32(&mut m, 4, count);
    m
}
pub fn read_fail_after(m: &[u8]) -> Option<u32> {
    (m.len() >= 8 && m[0] == kind::FAIL_AFTER).then(|| word32(m, 4))
}

fn word32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn word64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn ready(number: u32) -> [u8; 8] {
    let mut m = [0u8; 8];
    m[0] = kind::READY;
    put32(&mut m, 4, number);
    m
}
pub fn read_ready(m: &[u8]) -> Option<u32> {
    (m.len() >= 8 && m[0] == kind::READY).then(|| word32(m, 4))
}

// --- Sockets: the kernel and `net` --------------------------------------------------------

/// Transfer slots: pages of the kernel's mapped into `net`, one slot per request in flight.
/// A request's data (what is sent, what is received) is in its slot.
pub const SLOTS: usize = 4;
pub const SLOT_PAGES: u64 = 16;
pub const SLOT_BYTES: usize = SLOT_PAGES as usize * 4096;
/// Where the slots are in `net`.
pub const TRANSFER_AREA: u64 = 0x3100_0000_0000;
pub const fn slot_at(slot: usize) -> u64 {
    TRANSFER_AREA + (slot as u64) * SLOT_PAGES * 4096
}

/// What a request asks.
pub mod op {
    /// Turn the network on: DHCP starts (R5: nothing leaves before). Answer 0.
    pub const UP: u8 = 1;
    /// The address DHCP gave: answer 0 with it in `Answer::ip` (and in the slot: address,
    /// netmask, gateway, DNS, 4 bytes each, then the lease in seconds), -ENETDOWN before.
    pub const CONFIG: u8 = 2;
    /// A TCP connection to `ip`:`port`, the handshake started: answer the handle.
    pub const TCP_CONNECT: u8 = 3;
    /// Listen on `port` with `length` as the backlog: answer the handle.
    pub const TCP_LISTEN: u8 = 4;
    /// A connection waiting on listener `handle`: answer its handle, with its peer.
    pub const ACCEPT: u8 = 5;
    /// Send `length` bytes from the slot: answer how many were taken.
    pub const SEND: u8 = 6;
    /// Receive up to `length` bytes into the slot: answer how many (0 is the end).
    pub const RECV: u8 = 7;
    /// UDP on `port` (0 is any): answer the handle; `Answer::port` is the port.
    pub const UDP_BIND: u8 = 8;
    /// One datagram of `length` bytes from the slot to `ip`:`port`.
    pub const SEND_TO: u8 = 9;
    /// One datagram into the slot (up to `length`): answer its length, with its sender.
    pub const RECV_FROM: u8 = 10;
    /// A raw ICMP socket: answer the handle.
    pub const ICMP_OPEN: u8 = 11;
    /// An ICMP message of `length` bytes from the slot to `ip`.
    pub const ICMP_SEND: u8 = 12;
    /// One ICMP packet, with its IPv4 header, into the slot: answer its length, with its sender.
    pub const ICMP_RECV: u8 = 13;
    /// No more sending on `handle` (TCP: FIN after what is queued).
    pub const SHUTDOWN_WRITE: u8 = 14;
    /// `handle` is no longer the kernel's. Answer 0.
    pub const CLOSE: u8 = 15;
    /// Where `handle` is: answer 0, its address and port in `ip`/`port`, its peer's in
    /// `peer_ip`/`peer_port`.
    pub const NAMES: u8 = 16;
    /// What can be done with `handle` now: answer the `events` bits.
    pub const EVENTS: u8 = 17;
    /// ampliacion.md, R1: the network off: nothing is sent from now on, and the address goes.
    /// Answer 0.
    pub const DOWN: u8 = 18;
    /// N18: RECV with MSG_PEEK: the bytes stay to be received (Wine's server peeks one byte of
    /// every socket that becomes readable, to tell data from the end). Answer as RECV.
    pub const PEEK: u8 = 19;
    /// RECV_FROM with MSG_PEEK: the datagram stays. Answer as RECV_FROM.
    pub const PEEK_FROM: u8 = 20;
}

/// ampliacion.md, R1: from `net` to the kernel, unasked, when it changes (and every few
/// seconds, for the counters): the cable, whether the network is on, what DHCP gave, the MAC
/// address and the driver's counters. The kernel keeps the last one, for /sys/class/net and the
/// rest (linux.rs, procfs.rs).
pub mod state_message {
    pub const KIND: u8 = 0x41;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub link: bool,
    pub on: bool,
    pub address: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub lease: u32,
    pub mac: [u8; 6],
    pub rx_frames: u64,
    pub tx_frames: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

impl State {
    pub fn encode(&self) -> [u8; 64] {
        let mut m = [0u8; 64];
        m[0] = state_message::KIND;
        m[1] = self.link as u8;
        m[2] = self.on as u8;
        m[4..8].copy_from_slice(&self.address);
        m[8..12].copy_from_slice(&self.mask);
        m[12..16].copy_from_slice(&self.gateway);
        m[16..20].copy_from_slice(&self.dns);
        put32(&mut m, 20, self.lease);
        m[24..30].copy_from_slice(&self.mac);
        for (i, v) in [self.rx_frames, self.tx_frames, self.rx_bytes, self.tx_bytes].into_iter().enumerate() {
            put64(&mut m, 32 + i * 8, v);
        }
        m
    }

    pub fn decode(m: &[u8]) -> Option<State> {
        if m.len() < 64 || m[0] != state_message::KIND {
            return None;
        }
        let four = |at: usize| [m[at], m[at + 1], m[at + 2], m[at + 3]];
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&m[24..30]);
        Some(State {
            link: m[1] != 0,
            on: m[2] != 0,
            address: four(4),
            mask: four(8),
            gateway: four(12),
            dns: four(16),
            lease: word32(m, 20),
            mac,
            rx_frames: word64(m, 32),
            tx_frames: word64(m, 40),
            rx_bytes: word64(m, 48),
            tx_bytes: word64(m, 56),
        })
    }
}

/// What a socket can do now, as bits.
pub mod events {
    pub const READABLE: u32 = 1;
    pub const WRITABLE: u32 = 2;
    pub const HANGUP: u32 = 4;
    /// The rest: an error (a positive errno) in bits 8 and up.
    pub const ERROR_SHIFT: u32 = 8;
}

/// From `net` to the kernel, unasked: what some sockets can do now (up to 6 at a time).
/// Sent when that changes; the kernel wakes whoever waits on them.
pub mod event_message {
    pub const KIND: u8 = 0x40;
    pub const MOST: usize = 6;
}

/// N2b (docs/ampliacion.md): an address of either family, as helix-net's `Addr`: IPv6's 16 bytes,
/// IPv4's mapped (::ffff:a.b.c.d).
pub type Address = [u8; 16];

/// IPv4's `ip`, mapped.
pub fn mapped(ip: [u8; 4]) -> Address {
    let mut a = [0u8; 16];
    a[10] = 0xff;
    a[11] = 0xff;
    a[12..].copy_from_slice(&ip);
    a
}

/// The IPv4 address `a` maps, if it maps one.
pub fn ipv4_of(a: &Address) -> Option<[u8; 4]> {
    (a[..10] == [0; 10] && a[10..12] == [0xff, 0xff]).then(|| a[12..].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub op: u8,
    pub slot: u8,
    pub tag: u32,
    pub handle: u32,
    pub ip: Address,
    pub port: u16,
    pub length: u32,
}

pub const REQUEST: usize = 36;

impl Request {
    pub fn encode(&self) -> [u8; REQUEST] {
        let mut m = [0u8; REQUEST];
        m[0] = self.op;
        m[1] = self.slot;
        put32(&mut m, 4, self.tag);
        put32(&mut m, 8, self.handle);
        m[12..28].copy_from_slice(&self.ip);
        m[28..30].copy_from_slice(&self.port.to_le_bytes());
        put32(&mut m, 32, self.length);
        m
    }
    pub fn decode(m: &[u8]) -> Option<Request> {
        if m.len() < REQUEST || m[0] == 0 || m[0] == event_message::KIND {
            return None;
        }
        Some(Request {
            op: m[0],
            slot: m[1],
            tag: word32(m, 4),
            handle: word32(m, 8),
            ip: m[12..28].try_into().unwrap(),
            port: u16::from_le_bytes([m[28], m[29]]),
            length: word32(m, 32),
        })
    }
}

/// `net`'s answer to one request: `result` is a value, or a negative errno.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub tag: u32,
    pub result: i64,
    pub ip: Address,
    pub port: u16,
    pub peer_ip: Address,
    pub peer_port: u16,
}

pub const ANSWER: usize = 52;

impl Answer {
    pub fn encode(&self) -> [u8; ANSWER] {
        let mut m = [0u8; ANSWER];
        m[0] = 0x80; // an answer
        put32(&mut m, 4, self.tag);
        put64(&mut m, 8, self.result as u64);
        m[16..32].copy_from_slice(&self.ip);
        m[32..34].copy_from_slice(&self.port.to_le_bytes());
        m[34..50].copy_from_slice(&self.peer_ip);
        m[50..52].copy_from_slice(&self.peer_port.to_le_bytes());
        m
    }
    pub fn decode(m: &[u8]) -> Option<Answer> {
        (m.len() >= ANSWER && m[0] == 0x80).then(|| Answer {
            tag: word32(m, 4),
            result: word64(m, 8) as i64,
            ip: m[16..32].try_into().unwrap(),
            port: u16::from_le_bytes([m[32], m[33]]),
            peer_ip: m[34..50].try_into().unwrap(),
            peer_port: u16::from_le_bytes([m[50], m[51]]),
        })
    }
}

/// An EVENT message: up to `event_message::MOST` pairs of (handle, events bits).
pub fn event(pairs: &[(u32, u32)]) -> ([u8; 56], usize) {
    let mut m = [0u8; 56];
    m[0] = event_message::KIND;
    let n = pairs.len().min(event_message::MOST);
    m[1] = n as u8;
    for (i, &(h, e)) in pairs[..n].iter().enumerate() {
        put32(&mut m, 8 + i * 8, h);
        put32(&mut m, 12 + i * 8, e);
    }
    (m, 8 + n * 8)
}
pub fn read_event(m: &[u8], out: &mut [(u32, u32); event_message::MOST]) -> Option<usize> {
    if m.len() < 8 || m[0] != event_message::KIND {
        return None;
    }
    let n = (m[1] as usize).min(event_message::MOST).min((m.len() - 8) / 8);
    for (i, pair) in out.iter_mut().take(n).enumerate() {
        *pair = (word32(m, 8 + i * 8), word32(m, 12 + i * 8));
    }
    Some(n)
}

/// Linux's numbers for what `net` answers (the kernel passes them on as they are).
pub mod errno {
    pub const EINVAL: i64 = 22;
    pub const EAGAIN: i64 = 11;
    pub const EPIPE: i64 = 32;
    pub const EADDRINUSE: i64 = 98;
    pub const ENETDOWN: i64 = 100;
    pub const ENETUNREACH: i64 = 101;
    pub const ECONNRESET: i64 = 104;
    pub const ENOBUFS: i64 = 105;
    pub const ENOTCONN: i64 = 107;
    pub const ETIMEDOUT: i64 = 110;
    pub const ECONNREFUSED: i64 = 111;
    pub const EHOSTUNREACH: i64 = 113;
    pub const EBADF: i64 = 9;
}
