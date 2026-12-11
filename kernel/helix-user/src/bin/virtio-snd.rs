//! The sound card's driver (docs/ampliacion.md, D4): QEMU's virtio-sound, by the virtio 1.2
//! specification (OASIS, 5.14), as a task in ring 3, as the other drivers are. It does not wait
//! for interrupts: it looks at its queues every few ticks and sleeps in between.
//!
//! It uses the device's first output stream. Its buffer is shared with the kernel
//! (sound-protocol.rs): the kernel writes the samples there and says how far they go; the driver
//! hands the device each whole period as soon as it is there, as Linux's virtio_snd does, and
//! says how much the device has given back. The kernel's commands (the stream's parameters,
//! prepare, start, stop) come on its control channel, and each is answered.
//!
//! Slot 0: to the kernel. Slot 1: the device. Slot 2: the kernel's commands.
#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU64, Ordering, fence};

use helix_user::irq::Interrupts;
use helix_user::sound::{self, CAPTURE_FIRST, Command, Info, SHARED_PAGES, SHARED_PAGES_CAPTURE, control, kind, start};
use helix_user::{
    device_config, dma, error, exit, map_device, send, share, sleep_until, time, try_receive, write, yield_now,
};

const SOUND: u64 = 0;
const DEVICE: u64 = 1;
const CONTROL: u64 = 2;

/// Where its device's registers go (one BAR every 16 MiB), and its DMA pages: the control
/// queue's, the transmit queue's, then the pages shared with the kernel.
const DEVICE_AT: u64 = 0x50_0000_0000;
const DMA_AT: u64 = 0x60_0000_0000;
/// The control queue's page, the transmit queue's, the receive queue's (G2), then the pages shared
/// with the kernel: room for the capture buffer always, shared only if there is an input stream.
const DMA_PAGES: usize = 3 + SHARED_PAGES_CAPTURE as usize;
const SHARED_AT: u64 = DMA_AT + 3 * 4096;
/// Each queue's page: its descriptors, its available ring, its used ring, then its buffers.
const QUEUE_SIZE: u16 = 64;
const AVAIL: u64 = 0x400;
const USED: u64 = 0x800;
const BUFFERS: u64 = 0xc00;
/// The control queue's request and response, in its page.
const REQUEST: u64 = BUFFERS;
const RESPONSE: u64 = BUFFERS + 0x100;
/// The transmit queue's headers and statuses, one slot of 16 bytes each, in its page.
const SLOTS: usize = 16;
/// A held request the device has given back already.
const GONE: u16 = u16::MAX;
/// Ticks between two looks at the queues (a tick is about half a millisecond).
const LOOK_EVERY: u64 = 8;

const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_SOUND: u16 = 0x1059;

// The common configuration (virtio 1.2, 4.1.4.3).
const DEVICE_FEATURE_SELECT: u64 = 0x00;
const DEVICE_FEATURE: u64 = 0x04;
const DRIVER_FEATURE_SELECT: u64 = 0x08;
const DRIVER_FEATURE: u64 = 0x0c;
/// D3: the device's MSI-X vector for changes of its configuration, and the selected queue's.
const MSIX_CONFIG: u64 = 0x10;
const QUEUE_MSIX_VECTOR: u64 = 0x1a;
const NO_VECTOR: u16 = 0xffff;
const DEVICE_STATUS: u64 = 0x14;
const QUEUE_SELECT: u64 = 0x16;
const QUEUE_SIZE_REG: u64 = 0x18;
const QUEUE_ENABLE: u64 = 0x1c;
const QUEUE_NOTIFY_OFF: u64 = 0x1e;
const QUEUE_DESC: u64 = 0x20;
const QUEUE_DRIVER: u64 = 0x28;
const QUEUE_DEVICE: u64 = 0x30;

const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FEATURES_OK: u8 = 8;
const NEXT: u16 = 1;
const DEVICE_WRITES: u16 = 2;

// Its requests (virtio 1.2, 5.14.6).
const PCM_INFO: u32 = 0x0100;
const PCM_SET_PARAMS: u32 = 0x0101;
const PCM_PREPARE: u32 = 0x0102;
const PCM_RELEASE: u32 = 0x0103;
const PCM_START: u32 = 0x0104;
const PCM_STOP: u32 = 0x0105;
const OUTPUT: u8 = 0;
/// G2: VIRTIO_SND_D_INPUT.
const INPUT: u8 = 1;
/// A virtio_snd_pcm_info, and the most streams asked about.
const INFO_SIZE: usize = 32;
const MOST_STREAMS: u32 = 10;

fn read8(at: u64) -> u8 {
    unsafe { (at as *const u8).read_volatile() }
}
fn read16(at: u64) -> u16 {
    unsafe { (at as *const u16).read_volatile() }
}
fn read32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}
fn read64(at: u64) -> u64 {
    unsafe { (at as *const u64).read_volatile() }
}
fn write8(at: u64, v: u8) {
    unsafe { (at as *mut u8).write_volatile(v) }
}
fn write16(at: u64, v: u16) {
    unsafe { (at as *mut u16).write_volatile(v) }
}
fn write32(at: u64, v: u32) {
    unsafe { (at as *mut u32).write_volatile(v) }
}
fn write64(at: u64, v: u64) {
    write32(at, v as u32);
    write32(at + 4, (v >> 32) as u32);
}

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

fn trespass(beyond: u64) -> ! {
    let byte = unsafe { (beyond as *const u8).read_volatile() };
    exit(byte as u64)
}

struct Layout {
    common: u64,
    notify: u64,
    notify_multiplier: u32,
    device: u64,
    /// The first byte after the common configuration's BAR, which is nobody's.
    beyond: u64,
    /// D3: the device's interrupts, with MSI-X entry 0 written if it could be.
    interrupts: Interrupts,
}

/// Where its configurations and notifications are, as the device's capabilities in its
/// configuration space say (virtio 1.2, 4.1.4).
fn layout() -> Layout {
    let mut config = [0u8; 256];
    if device_config(DEVICE, &mut config) != 256 {
        fail("virtio-snd: no device");
    }
    let u16_at = |at: usize| u16::from_le_bytes([config[at], config[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(config[at..at + 4].try_into().unwrap());
    if u16_at(0) != VIRTIO_VENDOR || u16_at(2) != VIRTIO_SOUND {
        fail("virtio-snd: the device is not a virtio sound card");
    }
    // Each BAR a capability names, mapped once: (where, its size).
    let mut mapped = [0u64; 6];
    let mut map = |bar: usize| -> (u64, u64) {
        if bar >= 6 {
            fail("virtio-snd: a capability names no BAR");
        }
        if mapped[bar] == 0 {
            let size = map_device(DEVICE, bar as u64, DEVICE_AT + bar as u64 * (16 << 20));
            if size <= 0 {
                fail("virtio-snd: cannot map the device's registers");
            }
            mapped[bar] = size as u64;
        }
        (DEVICE_AT + bar as u64 * (16 << 20), mapped[bar])
    };
    let (mut common, mut notify, mut multiplier, mut device, mut beyond) = (0, 0, 0, 0, 0);
    // The capability list: status bit 4 says it is there, at 0x34.
    let mut at = if config[0x06] & 0x10 != 0 { config[0x34] as usize & !3 } else { 0 };
    let mut seen = 0;
    while at >= 0x40 && at + 16 <= 256 && seen < 48 {
        if config[at] == 0x09 {
            let (kind, bar, offset) = (config[at + 3], config[at + 4] as usize, u32_at(at + 8) as u64);
            match kind {
                1 => {
                    let (base, size) = map(bar);
                    common = base + offset;
                    beyond = base + size;
                }
                2 => {
                    notify = map(bar).0 + offset;
                    multiplier = u32_at(at + 16);
                }
                4 => device = map(bar).0 + offset,
                _ => {}
            }
        }
        at = config[at + 1] as usize & !3;
        seen += 1;
    }
    if common == 0 || notify == 0 || device == 0 {
        fail("virtio-snd: not a virtio 1.0 device");
    }
    // D3: its interrupts, as virtio-blk's (never a reason to fail).
    let interrupts = Interrupts::with_entry_zero(DEVICE, &config, |bar| mapped[bar] != 0);
    Layout { common, notify, notify_multiplier: multiplier, device, beyond, interrupts }
}

/// One virtqueue (virtio 1.2, 2.7), in a page of its own, with its descriptors chained as each
/// request needs.
struct Queue {
    at: u64,
    phys: u64,
    notify: u16,
    notify_at: u64,
    free: [u16; QUEUE_SIZE as usize],
    free_count: usize,
    /// Each chain's length, by its head.
    chain: [u8; QUEUE_SIZE as usize],
    next_avail: u16,
    last_used: u16,
}

impl Queue {
    /// Queue `index`; D3: its interrupts on MSI-X entry 0 if `interrupts` (and whether the device
    /// took it).
    fn new(l: &Layout, index: u16, at: u64, phys: u64, interrupts: bool) -> (Queue, bool) {
        write16(l.common + QUEUE_SELECT, index);
        if read16(l.common + QUEUE_SIZE_REG) < QUEUE_SIZE {
            fail("virtio-snd: a queue of the device is too small");
        }
        write16(l.common + QUEUE_SIZE_REG, QUEUE_SIZE);
        let taken = interrupts && {
            write16(l.common + QUEUE_MSIX_VECTOR, 0);
            read16(l.common + QUEUE_MSIX_VECTOR) == 0
        };
        // Without its interrupts, none: the driver looks.
        write16(at + AVAIL, if taken { 0 } else { 1 });
        write64(l.common + QUEUE_DESC, phys);
        write64(l.common + QUEUE_DRIVER, phys + AVAIL);
        write64(l.common + QUEUE_DEVICE, phys + USED);
        write16(l.common + QUEUE_ENABLE, 1);
        let notify_at = l.notify + read16(l.common + QUEUE_NOTIFY_OFF) as u64 * l.notify_multiplier as u64;
        let mut free = [0u16; QUEUE_SIZE as usize];
        for (i, f) in free.iter_mut().enumerate() {
            *f = i as u16;
        }
        let queue = Queue {
            at,
            phys,
            notify: index,
            notify_at,
            free,
            free_count: QUEUE_SIZE as usize,
            chain: [0; QUEUE_SIZE as usize],
            next_avail: 0,
            last_used: 0,
        };
        (queue, taken)
    }

    /// Puts a request in: its parts (physical address, length, whether the device writes it),
    /// chained. Its head, or None with too few descriptors free.
    fn push(&mut self, parts: &[(u64, u32, bool)]) -> Option<u16> {
        if parts.is_empty() || parts.len() > self.free_count {
            return None;
        }
        let mut ids = [0u16; QUEUE_SIZE as usize];
        for id in ids.iter_mut().take(parts.len()) {
            self.free_count -= 1;
            *id = self.free[self.free_count];
        }
        for (i, &(addr, len, writes)) in parts.iter().enumerate() {
            let d = self.at + ids[i] as u64 * 16;
            let last = i + 1 == parts.len();
            write64(d, addr);
            write32(d + 8, len);
            write16(d + 12, if writes { DEVICE_WRITES } else { 0 } | if last { 0 } else { NEXT });
            write16(d + 14, if last { 0 } else { ids[i + 1] });
        }
        let head = ids[0];
        self.chain[head as usize] = parts.len() as u8;
        write16(self.at + AVAIL + 4 + (self.next_avail % QUEUE_SIZE) as u64 * 2, head);
        self.next_avail = self.next_avail.wrapping_add(1);
        fence(Ordering::SeqCst);
        write16(self.at + AVAIL + 2, self.next_avail);
        Some(head)
    }

    fn kick(&self) {
        fence(Ordering::SeqCst);
        write16(self.notify_at, self.notify);
    }

    /// A request the device gave back, its head; its descriptors are free again.
    fn take(&mut self) -> Option<u16> {
        if read16(self.at + USED + 2) == self.last_used {
            return None;
        }
        fence(Ordering::SeqCst);
        let head = read32(self.at + USED + 4 + (self.last_used % QUEUE_SIZE) as u64 * 8) as u16 % QUEUE_SIZE;
        self.last_used = self.last_used.wrapping_add(1);
        let mut id = head;
        for _ in 0..self.chain[head as usize] {
            self.free[self.free_count] = id;
            self.free_count += 1;
            id = read16(self.at + id as u64 * 16 + 14);
        }
        self.chain[head as usize] = 0;
        Some(head)
    }
}

/// One direction of the card: its stream on the device, its queue, and where it is. G2: the driver
/// has one to play and, if the device has an input stream, one to record.
struct Stream {
    capture: bool,
    queue: Queue,
    info: Info,
    /// Its buffer's first page among the shared ones.
    base: usize,
    /// Its parameters, as the kernel set them.
    buffer_bytes: u64,
    period_bytes: u64,
    /// Since the last PREPARE (its tag): whether it may hand the device periods, whether it was
    /// started, the bytes handed and done (played, or captured).
    prepare: u32,
    prepared: bool,
    started: bool,
    handed: u64,
    done: u64,
    /// The requests the device holds, oldest first: (head, bytes), a ring of SLOTS.
    held: [(u16, u64); SLOTS],
    held_first: usize,
    held_count: usize,
}

impl Stream {
    fn new(capture: bool, queue: Queue, info: Info, base: usize) -> Stream {
        Stream {
            capture,
            queue,
            info,
            base,
            buffer_bytes: 0,
            period_bytes: 0,
            prepare: 0,
            prepared: false,
            started: false,
            handed: 0,
            done: 0,
            held: [(0, 0); SLOTS],
            held_first: 0,
            held_count: 0,
        }
    }

    /// The requests the device gave back: their bytes are done (played, or captured). It gives
    /// them back in order; one that came out of it is counted all the same.
    fn collect(&mut self) -> bool {
        let mut any = false;
        while let Some(head) = self.queue.take() {
            if let Some(i) =
                (0..self.held_count).map(|i| (self.held_first + i) % SLOTS).find(|&s| self.held[s].0 == head)
            {
                self.done += self.held[i].1;
                self.held[i] = (GONE, 0);
                any = true;
            }
            while self.held_count > 0 && self.held[self.held_first].0 == GONE {
                self.held_first = (self.held_first + 1) % SLOTS;
                self.held_count -= 1;
            }
        }
        any
    }

    /// Hands the device every whole period it may have: to play, what the kernel has given
    /// (GIVEN); to record, what the kernel has read (TAKEN), a buffer ahead. True if any.
    fn hand(&mut self, shared: &[u64]) -> bool {
        if !self.prepared || self.period_bytes == 0 || self.buffer_bytes == 0 {
            return false;
        }
        let word = |at: usize| unsafe { &*((SHARED_AT + at as u64) as *const AtomicU64) }.load(Ordering::Acquire);
        let limit = if self.capture { word(control::TAKEN) + self.buffer_bytes } else { word(control::GIVEN) };
        let periods = (self.buffer_bytes / self.period_bytes) as usize;
        let mut any = false;
        while limit >= self.handed + self.period_bytes && self.held_count < periods.min(SLOTS) {
            let slot = (self.held_first + self.held_count) % SLOTS;
            let header = self.queue.phys + BUFFERS + slot as u64 * 16;
            write32(self.queue.at + BUFFERS + slot as u64 * 16, self.info.stream);
            write64(self.queue.at + BUFFERS + slot as u64 * 16 + 8, 0);
            let mut parts = [(0u64, 0u32, false); 24];
            parts[0] = (header, 4, false);
            let mut n = 1;
            let (mut at, end) = (self.handed % self.buffer_bytes, self.handed % self.buffer_bytes + self.period_bytes);
            while at < end && n < parts.len() - 1 {
                // The buffer's pages are not together: each piece in its own page. The device
                // reads them to play, and writes them to record.
                let page = (at / 4096) as usize;
                let len = (end - at).min(4096 - at % 4096);
                parts[n] = (shared[self.base + page] + at % 4096, len as u32, self.capture);
                n += 1;
                at += len;
            }
            parts[n] = (header + 8, 8, true);
            n += 1;
            let Some(head) = self.queue.push(&parts[..n]) else { break };
            self.held[slot] = (head, self.period_bytes);
            self.held_count += 1;
            self.handed += self.period_bytes;
            any = true;
        }
        if any {
            self.queue.kick();
        }
        any
    }
}

/// A request of the control queue, waited for: the device's status, and its response in the
/// queue's page from RESPONSE.
fn ask(controlq: &mut Queue, request: &[u8], response: usize) -> u32 {
    let page = controlq.at;
    for (i, &b) in request.iter().enumerate() {
        write8(page + REQUEST + i as u64, b);
    }
    for i in 0..response as u64 {
        write8(page + RESPONSE + i, 0);
    }
    let phys = controlq.phys;
    let parts = [(phys + REQUEST, request.len() as u32, false), (phys + RESPONSE, response as u32, true)];
    if controlq.push(&parts).is_none() {
        fail("virtio-snd: the control queue is full");
    }
    controlq.kick();
    for _ in 0..20_000 {
        if controlq.take().is_some() {
            return read32(page + RESPONSE);
        }
        sleep_until(time() + 1);
    }
    fail("virtio-snd: the device did not answer a request")
}

/// A request about stream `stream`: its code and the stream.
fn stream_request(controlq: &mut Queue, stream: u32, code: u32) -> u32 {
    let mut r = [0u8; 8];
    r[..4].copy_from_slice(&code.to_le_bytes());
    r[4..].copy_from_slice(&stream.to_le_bytes());
    ask(controlq, &r, 4)
}

struct Driver {
    controlq: Queue,
    /// D3: the device's interrupts, for the periods it has played or recorded.
    interrupts: Interrupts,
    /// The shared pages' physical addresses: the control page, the buffer, and (G2) the capture
    /// buffer.
    shared: [u64; SHARED_PAGES_CAPTURE as usize],
    out: Stream,
    /// G2: the stream to record, if the device has an input stream.
    input: Option<Stream>,
}

impl Driver {
    /// What its streams can do: the first output one there is, and (G2) the first input one.
    fn find_streams(controlq: &mut Queue, streams: u32) -> (Info, Option<Info>) {
        let count = streams.min(MOST_STREAMS);
        let mut r = [0u8; 16];
        r[..4].copy_from_slice(&PCM_INFO.to_le_bytes());
        r[8..12].copy_from_slice(&count.to_le_bytes());
        r[12..16].copy_from_slice(&(INFO_SIZE as u32).to_le_bytes());
        if count == 0 || ask(controlq, &r, 4 + count as usize * INFO_SIZE) != sound::OK {
            fail("virtio-snd: the device says no streams");
        }
        let base = controlq.at + RESPONSE + 4;
        let info = |s: u64| {
            let at = base + s * INFO_SIZE as u64;
            Info {
                stream: s as u32,
                formats: read64(at + 8),
                rates: read64(at + 16),
                channels_min: read8(at + 25),
                channels_max: read8(at + 26),
            }
        };
        let first = |direction: u8| (0..count as u64).find(|&s| read8(base + s * INFO_SIZE as u64 + 24) == direction);
        let Some(output) = first(OUTPUT) else { fail("virtio-snd: the device has no output stream") };
        (info(output), first(INPUT).map(info))
    }

    /// A command of the kernel's, for the stream it names: done, and answered.
    fn command(&mut self, c: &Command) {
        let controlq = &mut self.controlq;
        let Some(stream) = (if c.capture { self.input.as_mut() } else { Some(&mut self.out) }) else {
            // A command for an input stream there is not (the kernel never sends one).
            send(SOUND, &sound::done(c.tag, 0x8001)); // VIRTIO_SND_S_BAD_MSG
            return;
        };
        let id = stream.info.stream;
        let status = match c.kind {
            kind::SET_PARAMS => {
                let mut r = [0u8; 24];
                r[..4].copy_from_slice(&PCM_SET_PARAMS.to_le_bytes());
                r[4..8].copy_from_slice(&id.to_le_bytes());
                r[8..12].copy_from_slice(&c.buffer_bytes.to_le_bytes());
                r[12..16].copy_from_slice(&c.period_bytes.to_le_bytes());
                (r[20], r[21], r[22]) = (c.channels, c.format, c.rate);
                let status = ask(controlq, &r, 4);
                if status == sound::OK {
                    stream.buffer_bytes = c.buffer_bytes as u64;
                    stream.period_bytes = c.period_bytes as u64;
                }
                status
            }
            kind::PREPARE => {
                // What the device still holds goes back first (virtio 1.2, 5.14.6.6.5).
                stream.prepared = false;
                if stream.started || stream.held_count > 0 {
                    stream_request(controlq, id, PCM_RELEASE);
                    for _ in 0..20_000 {
                        stream.collect();
                        if stream.held_count == 0 {
                            break;
                        }
                        sleep_until(time() + 1);
                    }
                    if stream.held_count > 0 {
                        fail("virtio-snd: the device kept its buffers after a release");
                    }
                }
                let status = stream_request(controlq, id, PCM_PREPARE);
                (stream.prepare, stream.prepared, stream.started, stream.handed, stream.done) =
                    (c.tag, status == sound::OK, false, 0, 0);
                status
            }
            kind::START => {
                stream.started = true;
                stream_request(controlq, id, PCM_START)
            }
            _ => {
                stream.prepared = false;
                stream_request(controlq, id, PCM_STOP)
            }
        };
        send(SOUND, &sound::done(c.tag, status));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let l = layout();
    if arg & start::ROGUE != 0 {
        // Not its own, and not its device's: it is stopped here.
        trespass(l.beyond);
    }
    write8(l.common + DEVICE_STATUS, 0);
    while read8(l.common + DEVICE_STATUS) != 0 {
        yield_now();
    }
    let mut phys = [0u64; DMA_PAGES];
    if dma(DEVICE, DMA_AT, &mut phys) != DMA_PAGES as i64 {
        fail("virtio-snd: no pages for DMA");
    }
    write8(l.common + DEVICE_STATUS, ACKNOWLEDGE);
    write8(l.common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
    write32(l.common + DEVICE_FEATURE_SELECT, 1);
    if read32(l.common + DEVICE_FEATURE) & 1 == 0 {
        fail("virtio-snd: the device does not offer virtio 1.0");
    }
    write32(l.common + DRIVER_FEATURE_SELECT, 0);
    write32(l.common + DRIVER_FEATURE, 0);
    write32(l.common + DRIVER_FEATURE_SELECT, 1);
    write32(l.common + DRIVER_FEATURE, 1); // VIRTIO_F_VERSION_1
    write8(l.common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK);
    if read8(l.common + DEVICE_STATUS) & FEATURES_OK == 0 {
        fail("virtio-snd: the device refused the features");
    }
    // Queue 0, control; queue 2, transmit; queue 3, receive (G2). The event queue (no jacks)
    // is not used.
    // D3: the transmit and receive queues' interrupts on MSI-X entry 0 (a period played or
    // recorded wakes the driver); the control queue's requests stay polled.
    let mut interrupts = l.interrupts;
    let msix = interrupts.msix() && interrupts.ready();
    if msix {
        write16(l.common + MSIX_CONFIG, NO_VECTOR);
    }
    let (controlq, _) = Queue::new(&l, 0, DMA_AT, phys[0], false);
    let (txq, on) = Queue::new(&l, 2, DMA_AT + 4096, phys[1], msix);
    let (rxq, _) = Queue::new(&l, 3, DMA_AT + 2 * 4096, phys[2], msix);
    interrupts.set_on(on);
    write8(l.common + DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);
    let streams = read32(l.device + 4);
    let mut shared = [0u64; SHARED_PAGES_CAPTURE as usize];
    shared.copy_from_slice(&phys[3..]);
    let mut controlq = controlq;
    let (output, input) = Driver::find_streams(&mut controlq, streams);
    let mut d = Driver {
        controlq,
        interrupts,
        shared,
        out: Stream::new(false, txq, output, 1),
        input: input.map(|info| Stream::new(true, rxq, info, CAPTURE_FIRST)),
    };
    // G2: with an input stream, the capture buffer shared too, and said after READY.
    let pages = if d.input.is_some() { SHARED_PAGES_CAPTURE } else { SHARED_PAGES };
    loop {
        match share(SOUND, &sound::ready(&d.out.info), SHARED_AT, pages, true) {
            0 => break,
            error::AGAIN => sleep_until(time() + 1),
            _ => fail("virtio-snd: cannot share its pages with the kernel"),
        }
    }
    if let Some(input) = &d.input {
        while send(SOUND, &sound::ready_in(&input.info)) == error::AGAIN {
            sleep_until(time() + 1);
        }
    }
    say_ready(&d.out.info, streams);
    let mut message = [0u8; 64];
    loop {
        let mut busy = false;
        loop {
            let got = try_receive(CONTROL, &mut message);
            if got.len < 0 {
                break;
            }
            if let Some(c) = Command::decode(&message[..got.len as usize]) {
                d.command(&c);
                busy = true;
            }
        }
        if d.out.collect() {
            send(SOUND, &sound::played(d.out.prepare, d.out.done));
            busy = true;
        }
        busy |= d.out.hand(&d.shared);
        // G2: what it recorded, said to the kernel, and the periods it may record into again.
        if let Some(input) = d.input.as_mut() {
            if input.collect() {
                send(SOUND, &sound::captured(input.prepare, input.done));
                busy = true;
            }
            busy |= input.hand(&d.shared);
        }
        if !busy {
            // D3: until it plays a period (its interrupt), LOOK_EVERY at most, as before.
            d.interrupts.wait_until(time() + LOOK_EVERY);
        }
    }
}

/// "virtio-snd: ready, ...", with what its stream can do.
fn say_ready(info: &Info, streams: u32) {
    struct Line {
        buf: [u8; 160],
        len: usize,
    }
    impl core::fmt::Write for Line {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let n = s.len().min(self.buf.len() - self.len);
            self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
            self.len += n;
            Ok(())
        }
    }
    let mut line = Line { buf: [0; 160], len: 0 };
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "virtio-snd: ready, stream {} of {streams}: formats {:#x}, rates {:#x}, {}..{} channels\n",
            info.stream, info.formats, info.rates, info.channels_min, info.channels_max
        ),
    );
    write(core::str::from_utf8(&line.buf[..line.len]).unwrap_or("virtio-snd: ready\n"));
}
