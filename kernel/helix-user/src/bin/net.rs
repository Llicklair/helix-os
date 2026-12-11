//! The network stack's task (hito N15): `helix-net`, the stack written here, between the
//! driver (`virtio-net`: frames through the shared rings of net-protocol.rs) and the kernel
//! (the Linux personality's AF_INET sockets, as requests). One loop polls the frames, the
//! kernel's requests and the stack's timers, and sleeps a timer tick when a pass found nothing.
//!
//! Slot 0: requests from the kernel. Slot 1: answers to it. Slot 2: EVENTs to it, unasked, when
//! a socket the kernel holds can do something else. Slot 3: the driver's READY, with its shared
//! pages; a second READY means the driver was started again, and the old pages are let go.
//! N18: slot 4, if the kernel gave it, is a second card's driver, the same way: the stack's
//! second interface, from its first READY on. What the kernel is told of the network (R1) is the
//! first card's.
//! Its argument: a seed for the stack (initial sequence numbers, ports, DHCP's transaction).
#![no_std]
#![no_main]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use helix_net::{Addr, Error, Events, Handle, Stack};
use helix_user::heap::Heap;
use helix_user::net::{
    self as proto, Answer, HEADER, RX_FREE, RX_READY, Request, SLOT_BYTES, SLOTS, TX_FREE, TX_READY, control, errno,
    events, op, rx_buffer, slot_at, tx_buffer,
};
use helix_user::{error, exit, receive, send, sleep_until, time, try_receive, unmap, write, yield_now};

#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const EVENTS: u64 = 2;
const DRIVER: u64 = 3;
/// N18: the second card's driver, if there is one.
const SECOND_DRIVER: u64 = 4;

/// A timer tick, in nanoseconds (the kernel's APIC timer: 0x8000 · 16 counts of QEMU's 1 GHz
/// clock).
const TICK_NS: u64 = 524_288;

fn now_ms() -> u64 {
    time() * TICK_NS / 1_000_000
}

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

/// The driver's shared pages, while that driver lasts.
#[derive(Clone, Copy)]
struct Frames {
    base: usize,
    pages: u64,
}

/// A card: the slot its driver's READY comes on, its shared pages (None before the first READY of
/// a second card), its address, and a frame the stack made that its send buffers had no room for.
struct Card {
    slot: u64,
    frames: Option<Frames>,
    mac: [u8; 6],
    pending: Option<Vec<u8>>,
}

fn mac_of(frames: &Frames) -> [u8; 6] {
    unsafe { core::slice::from_raw_parts((frames.base + control::MAC) as *const u8, 6) }.try_into().unwrap()
}

/// One pass over card `i`: its cable, a new READY of its driver, the frames that came in, and the
/// stack's frames for it into its free send buffers. Whether there was anything to do.
fn pass_card(stack: &mut Stack, cards: &mut Vec<Card>, i: usize, now: u64, message: &mut [u8; 64]) -> bool {
    let mut work = false;
    let card = &mut cards[i];
    let got = try_receive(card.slot, message);
    if got.len >= 0 {
        if let Some((next, _)) = frames_from(&got, &message[..got.len as usize]) {
            match card.frames.replace(next) {
                Some(old) => {
                    unmap(old.base as u64, old.pages);
                }
                // N18: the second card's first READY: the stack's interface `i`.
                None => {
                    card.mac = mac_of(&next);
                    let n = stack.add_interface(card.mac, now);
                    write(&alloc::format!("net: a second card, interface {n}"));
                }
            }
            card.pending = None; // what was half sent went with the old driver
        }
        work = true;
    } else if got.len == error::BAD_CAP && i > 0 {
        // No second card: nothing to look at.
        cards.truncate(i);
        return false;
    } else if got.len != error::AGAIN {
        fail("net: the driver's channel is gone");
    }
    let Some(frames) = card.frames else { return work };
    let iface = i;
    // R1: the cable, as the driver sees it.
    let carrier = link_of(&frames);
    if carrier != stack.carrier_on(iface) {
        stack.set_carrier_on(iface, carrier, now);
        write(if carrier { "net: the cable is in" } else { "net: the cable is out" });
        work = true;
    }
    // Frames that came in.
    while let Some(e) = RX_READY.pop(frames.base) {
        let (buffer, length) = (e >> 16, (e & 0xffff) as usize);
        if buffer < proto::RX_BUFFERS && length <= proto::FRAME_MAX {
            let at = frames.base + rx_buffer(buffer) + HEADER;
            stack.receive_on(iface, unsafe { core::slice::from_raw_parts(at as *const u8, length) }, now);
        }
        RX_FREE.push(frames.base, buffer);
        work = true;
    }
    work
}

/// The stack's frames for card `i`, into its driver's free send buffers.
fn send_card(stack: &mut Stack, card: &mut Card, iface: usize, now: u64) -> bool {
    let Some(frames) = card.frames else { return false };
    let mut work = false;
    loop {
        let Some(frame) = card.pending.take().or_else(|| stack.poll_on(iface, now)) else { break };
        work = true;
        let Some(buffer) = TX_FREE.pop(frames.base) else {
            card.pending = Some(frame); // all buffers with the device: on a later pass
            break;
        };
        let length = frame.len().min(proto::FRAME_MAX);
        let at = frames.base + tx_buffer(buffer) + HEADER;
        unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), at as *mut u8, length) };
        if !TX_READY.push(frames.base, buffer << 16 | length as u32) {
            TX_FREE.push(frames.base, buffer); // cannot happen: as many entries as buffers
            card.pending = Some(frame);
            break;
        }
    }
    work
}

fn errno_of(e: Error) -> i64 {
    -match e {
        Error::WouldBlock => errno::EAGAIN,
        Error::Refused => errno::ECONNREFUSED,
        Error::Reset => errno::ECONNRESET,
        Error::TimedOut => errno::ETIMEDOUT,
        Error::NotConnected => errno::ENOTCONN,
        Error::AddressInUse => errno::EADDRINUSE,
        Error::InvalidInput => errno::EINVAL,
        Error::NoRoute => errno::EHOSTUNREACH,
        Error::Closed => errno::EPIPE,
        Error::NoBuffer => errno::ENOBUFS,
        Error::NotUp => errno::ENETDOWN,
    }
}

fn bits(e: Events) -> u32 {
    let mut b = 0;
    if e.readable {
        b |= events::READABLE;
    }
    if e.writable {
        b |= events::WRITABLE;
    }
    if e.hangup {
        b |= events::HANGUP;
    }
    if let Some(err) = e.error {
        b |= ((-errno_of(err)) as u32) << events::ERROR_SHIFT;
    }
    b
}

/// The sockets the kernel holds, and what it was last told each can do (None: nothing told
/// since it last heard EAGAIN, so that the next change is told even if it looks the same).
struct Held {
    told: BTreeMap<u32, Option<u32>>,
}

impl Held {
    fn add(&mut self, h: Handle) {
        self.told.insert(h.0, None);
    }

    /// Tells the kernel what changed, six at a time. What could not be sent stays to tell.
    fn tell(&mut self, stack: &Stack) -> bool {
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for (&h, told) in self.told.iter() {
            let now = bits(stack.events(Handle(h)));
            if *told != Some(now) && (told.is_some() || now != 0) {
                pairs.push((h, now));
            }
        }
        let mut sent = false;
        for chunk in pairs.chunks(proto::event_message::MOST) {
            let (m, n) = proto::event(chunk);
            if send(EVENTS, &m[..n]) != 0 {
                break; // the kernel's queue is full: told on a later pass
            }
            for &(h, b) in chunk {
                self.told.insert(h, Some(b));
            }
            sent = true;
        }
        sent
    }
}

fn slot(n: u8) -> Option<&'static mut [u8]> {
    ((n as usize) < SLOTS)
        .then(|| unsafe { core::slice::from_raw_parts_mut(slot_at(n as usize) as *mut u8, SLOT_BYTES) })
}

/// One request, served at once.
fn serve(stack: &mut Stack, held: &mut Held, r: &Request, now: u64) -> Answer {
    let mut a = Answer { tag: r.tag, ..Answer::default() };
    let Some(data) = slot(r.slot) else {
        a.result = -errno::EINVAL;
        return a;
    };
    let len = (r.length as usize).min(SLOT_BYTES);
    let h = Handle(r.handle);
    let result: Result<i64, Error> = match r.op {
        op::UP => {
            stack.up(now);
            Ok(0)
        }
        // ampliacion.md, R1: the network off.
        op::DOWN => {
            stack.down();
            Ok(0)
        }
        // N18: the handle says which card (0, the first, as before).
        op::CONFIG => match stack.config_on(r.handle as usize) {
            Some(c) => {
                for (i, ip) in [c.address, c.netmask, c.gateway, c.dns].iter().enumerate() {
                    data[i * 4..i * 4 + 4].copy_from_slice(ip);
                }
                data[16..20].copy_from_slice(&c.lease_secs.to_le_bytes());
                a.ip = proto::mapped(c.address);
                Ok(0)
            }
            None => Err(Error::NotUp),
        },
        op::TCP_CONNECT => stack.tcp_connect(Addr(r.ip), r.port, now).map(|n| {
            held.add(n);
            n.0 as i64
        }),
        op::TCP_LISTEN => stack.tcp_listen(r.port, (r.length as usize).max(1)).map(|n| {
            held.add(n);
            n.0 as i64
        }),
        op::ACCEPT => stack.tcp_accept(h).map(|(n, ip, port)| {
            held.add(n);
            (a.peer_ip, a.peer_port) = (ip.0, port);
            n.0 as i64
        }),
        op::SEND => stack.send(h, &data[..len], now).map(|n| n as i64),
        op::RECV => stack.recv(h, &mut data[..len]).map(|n| n as i64),
        op::PEEK => stack.peek(h, &mut data[..len]).map(|n| n as i64),
        op::UDP_BIND => stack.udp_bind(r.port).map(|n| {
            held.add(n);
            a.port = stack.local(n).map_or(0, |(_, p)| p);
            n.0 as i64
        }),
        op::SEND_TO => stack.udp_send_to(h, Addr(r.ip), r.port, &data[..len], now).map(|n| n as i64),
        op::RECV_FROM => stack.udp_recv_from(h, &mut data[..len]).map(|(n, ip, port)| {
            (a.peer_ip, a.peer_port) = (ip.0, port);
            n as i64
        }),
        op::PEEK_FROM => stack.udp_peek_from(h, &mut data[..len]).map(|(n, ip, port)| {
            (a.peer_ip, a.peer_port) = (ip.0, port);
            n as i64
        }),
        op::ICMP_OPEN => stack.icmp_open().map(|n| {
            held.add(n);
            n.0 as i64
        }),
        // Raw ICMP is IPv4's (ping); an address that maps none goes nowhere.
        op::ICMP_SEND => match proto::ipv4_of(&r.ip) {
            Some(ip) => stack.icmp_send(h, ip, &data[..len], now).map(|n| n as i64),
            None => Err(Error::InvalidInput),
        },
        op::ICMP_RECV => stack.icmp_recv(h, &mut data[..len]).map(|(n, ip)| {
            a.peer_ip = proto::mapped(ip);
            n as i64
        }),
        op::SHUTDOWN_WRITE => stack.shutdown_write(h, now).map(|_| 0),
        op::CLOSE => {
            stack.close(h, now);
            held.told.remove(&h.0);
            Ok(0)
        }
        op::NAMES => {
            if let Some((ip, port)) = stack.local(h) {
                (a.ip, a.port) = (ip.0, port);
            }
            if let Some((ip, port)) = stack.remote(h) {
                (a.peer_ip, a.peer_port) = (ip.0, port);
            }
            Ok(0)
        }
        op::EVENTS => Ok(bits(stack.events(h)) as i64),
        _ => Err(Error::InvalidInput),
    };
    a.result = result.unwrap_or_else(errno_of);
    // Not yet: whatever this socket can do next is told, even if it looks as before.
    if a.result == -errno::EAGAIN
        && let Some(told) = held.told.get_mut(&h.0)
    {
        *told = None;
    }
    a
}

/// The driver's READY in `m`, with its pages: the frames' place from now on.
/// R1: what the kernel is told of the network (net-protocol.rs, `State`): the cable, whether it
/// is on, what DHCP gave, the MAC address and the driver's counters.
fn state_of(stack: &Stack, frames: &Frames, mac: [u8; 6]) -> proto::State {
    let word = |at: usize| unsafe { ((frames.base + at) as *const u64).read_volatile() };
    let c = stack.config();
    proto::State {
        link: stack.carrier(),
        on: stack.is_up(),
        address: c.map_or([0; 4], |c| c.address),
        mask: c.map_or([0; 4], |c| c.netmask),
        gateway: c.map_or([0; 4], |c| c.gateway),
        dns: c.map_or([0; 4], |c| c.dns),
        lease: c.map_or(0, |c| c.lease_secs),
        mac,
        rx_frames: word(control::COUNTERS),
        tx_frames: word(control::COUNTERS + 8),
        rx_bytes: word(control::RX_BYTES),
        tx_bytes: word(control::TX_BYTES),
    }
}

/// R1: the card's link, as its driver last wrote it on the control page.
fn link_of(frames: &Frames) -> bool {
    let word = unsafe { ((frames.base + control::LINK) as *const u32).read_volatile() };
    word != 0
}

fn frames_from(got: &helix_user::Received, m: &[u8]) -> Option<(Frames, u32)> {
    let number = proto::read_ready(m)?;
    let (at, pages) = got.pages?;
    (pages >= proto::SHARED_PAGES).then_some((Frames { base: at as usize, pages }, number))
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(seed: u64) -> ! {
    let mut message = [0u8; 64];
    // The driver first: the stack needs the device's MAC address.
    let got = receive(DRIVER, &mut message);
    if got.len < 0 {
        fail("net: no driver");
    }
    let Some((first, _)) = frames_from(&got, &message[..got.len as usize]) else {
        fail("net: the driver's READY is wrong")
    };
    let mac = mac_of(&first);
    let mut stack = Stack::new(mac, seed);
    let mut cards = alloc::vec![
        Card { slot: DRIVER, frames: Some(first), mac, pending: None },
        Card { slot: SECOND_DRIVER, frames: None, mac: [0; 6], pending: None },
    ];
    let mut held = Held { told: BTreeMap::new() };
    write("net: ready");
    // R1: what the kernel was told last, and when.
    let mut told: Option<proto::State> = None;
    let mut told_at = 0u64;
    loop {
        let now = now_ms();
        let mut work = false;
        // Each card: its cable, its driver started again, and the frames that came in.
        let mut i = 0;
        while i < cards.len() {
            work |= pass_card(&mut stack, &mut cards, i, now, &mut message);
            i += 1;
        }
        // R1: the kernel told of any change of the first card (of the counters, at most every 2 s).
        if let Some(frames) = cards[0].frames {
            let state = state_of(&stack, &frames, cards[0].mac);
            let changed = told.is_none_or(|t| {
                (t.link, t.on, t.address, t.mask, t.gateway, t.dns)
                    != (state.link, state.on, state.address, state.mask, state.gateway, state.dns)
            });
            if (changed || (told != Some(state) && now >= told_at + 2000)) && send(EVENTS, &state.encode()) == 0 {
                told = Some(state);
                told_at = now;
            }
        }
        // The kernel's requests: a few a pass, so that frames are not kept waiting.
        for _ in 0..16 {
            let got = try_receive(REQUESTS, &mut message);
            if got.len < 0 {
                break;
            }
            work = true;
            let Some(r) = Request::decode(&message[..got.len as usize]) else { continue };
            let answer = serve(&mut stack, &mut held, &r, now);
            while send(ANSWERS, &answer.encode()) == error::AGAIN {
                yield_now(); // the kernel takes answers as they come
            }
        }
        // Frames to send, each by its card.
        for (iface, card) in cards.iter_mut().enumerate() {
            work |= send_card(&mut stack, card, iface, now);
        }
        if held.tell(&stack) {
            work = true;
        }
        if work {
            yield_now();
        } else {
            sleep_until(time() + 1);
        }
    }
}
