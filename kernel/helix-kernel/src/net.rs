//! The network, outside the kernel (docs/nucleo.md, hito N15). The kernel has no network
//! code: it starts two tasks and passes messages between them and the Linux personality,
//! exactly as storage.rs does for the disk.
//!
//! - `virtio-net`, the driver, gets the NIC by a capability (pci.rs) and moves Ethernet
//!   frames in and out of its device's DMA rings. It shares those rings and the frame
//!   buffers with the stack through a grant on its READY message (net-protocol.rs).
//! - `net`, the stack, speaks Ethernet, ARP, IPv4, ICMP, UDP, TCP and DHCP. It answers the
//!   kernel's socket requests (net-protocol.rs), and sends EVENT messages, unasked, when a
//!   socket's readiness changes.
//! - A Linux task's AF_INET socket calls to an address that is not 127.0.0.0/8 come here
//!   (sockets.rs): the request goes to `net` with a transfer slot, the task waits, and
//!   `net`'s answer wakes it. What cannot be done yet is EAGAIN; the kernel then waits for an
//!   EVENT about that socket before it lets the task ask again.
//! - A keeper, a kernel thread, starts the driver again when it ends (R1: a download that was
//!   cut finishes on a fresh one). The stack keeps running and gets a new READY.
//!
//! The network is off until `up()` is called (R5: nothing leaves before). The normal boots
//! never start any of this; the N15 test boot does (tests_n15.rs). The driver is `virtio-net`,
//! or `e1000` for a card of Intel's e1000 family (ampliacion.md, D2).
//!
//! ampliacion.md, R1: the network as a service. The system starts the driver and the stack in
//! every boot with a card (`service`), and nothing goes out until it is on: the person turns it
//! on or off (person.rs, a proposal `network on|off`), and that is remembered on the data volume,
//! in /home/.helix/network. The stack tells the kernel, unasked, the cable, whether it is on, what
//! DHCP gave and the counters (`state`), which /sys/class/net, /proc/net, /etc/resolv.conf, the
//! interfaces' ioctls and netlink say to programs (netif.rs).
//!
//! Who the kernel sees: the slot table (Waiting/Answered/Abandoned) is storage.rs's, and so is
//! how an answer wakes the one thread that waited for it. On top of it a readiness table keeps
//! the last events bits of each handle, and every thread waiting on a handle, so an EVENT wakes
//! all of them (poll and epoll on a socket wait this way).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, Cap, DEVICE, GRANT, MESSAGE, Message, RECEIVE, SEND};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, SHARED, USER, WRITABLE};
use crate::sched::{self, Ending};
use crate::{pci, programs, storage, task};

// Both sides include the same file, each using its half.
#[allow(dead_code)]
pub mod protocol {
    include!("../../net-protocol.rs");
}

use protocol::{Answer, Request, SLOT_BYTES, SLOT_PAGES, SLOTS, State, op};

/// QEMU's virtio-net, the modern (virtio 1.0) one.
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_NET: u16 = 0x1041;
/// ampliacion.md, D2: Intel's e1000 family, the cards its driver knows (82540EM, 82545EM and
/// 82574L).
const INTEL: u16 = 0x8086;
/// Mejora 14: and the I219s of the 300 series (Cannon Point), the Z390's (e1000/pch.rs).
const E1000_CARDS: [u16; 7] = [0x100e, 0x100f, 0x10d3, 0x15bb, 0x15bc, 0x15bd, 0x15be];
/// Hito N16: QEMU's RTL8139 (a C+), whose driver is Linux's, untouched: Ubuntu's 8139cp.ko, run
/// by linuxkpi, both from the sealed disk.
const REALTEK: u16 = 0x10ec;
const RTL8139: u16 = 0x8139;
const LINUXKPI: &[u8] = b"/usr/lib/helix/linuxkpi";
const MODULE: &[u8] = b"/usr/lib/helix/linux/8139cp.ko";
/// Hito N17: a driver of Windows, untouched: virtio-win's netkvm.sys, run by ndiskpi, both from the
/// sealed disk. For QEMU's virtio-net, when the boot says so (a boot file `ndiskpi`, or N17's
/// `n17.boot`); Hélix's own virtio-net is its driver otherwise.
const NDISKPI: &[u8] = b"/usr/lib/helix/ndiskpi";
const NETKVM: &[u8] = b"/usr/lib/helix/windows/netkvm.sys";
/// Where linuxkpi finds the module, and ndiskpi the driver (their main.rs): above OWNER_PAGE.
const KO_AT: u64 = 0x20_0000_0000;

/// Whether this boot runs QEMU's virtio-net with NetKVM (N17).
pub fn windows_driver_wanted() -> bool {
    ["ndiskpi", "n17.boot", "n18.boot"].iter().any(|f| crate::files::get(f).is_some())
}

/// Which driver of somebody else's a card has: Linux's (N16) or Windows's (N17).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Foreign {
    Linux,
    Windows,
}

/// The driver of network card `device`: its task's name and its program (built into the kernel);
/// or, for a driver of somebody else's, which (`foreign_driver`).
fn driver_program(device: u16) -> Result<(&'static str, &'static [u8]), Foreign> {
    match pci::get(device) {
        Some(d) if d.vendor == REALTEK && d.device == RTL8139 => Err(Foreign::Linux),
        Some(d) if d.vendor == INTEL && E1000_CARDS.contains(&d.device) => Ok(("e1000", programs::E1000)),
        _ if windows_driver_wanted() => Err(Foreign::Windows),
        _ => Ok(("virtio-net", programs::VIRTIO_NET)),
    }
}

/// Hito N16 and N17: the program that runs a foreign driver (linuxkpi, ndiskpi) and the frames of
/// the driver's file, read from the sealed disk the first time they are needed and kept, so that
/// the keeper starts the driver again without the disk.
pub struct ForeignDriver {
    pub program: Vec<u8>,
    pub file: Vec<u64>,
}
static LINUX_DRIVER: Global<Option<ForeignDriver>> = Global::new(None);
static WINDOWS_DRIVER: Global<Option<ForeignDriver>> = Global::new(None);

pub fn foreign_driver(which: Foreign) -> Result<&'static ForeignDriver, &'static str> {
    let (kept, runner, file, no_runner, no_file) = match which {
        Foreign::Linux => {
            (&LINUX_DRIVER, LINUXKPI, MODULE, "no linuxkpi on the sealed disk", "no 8139cp.ko on the sealed disk")
        }
        Foreign::Windows => {
            (&WINDOWS_DRIVER, NDISKPI, NETKVM, "no ndiskpi on the sealed disk", "no netkvm.sys on the sealed disk")
        }
    };
    let kept = unsafe { &mut *kept.get() };
    if kept.is_none() {
        let (frames, attributes, _) = storage::read_file(runner).map_err(|_| no_runner)?;
        let mut program = Vec::with_capacity(attributes.size as usize);
        for (i, &frame) in frames.iter().enumerate() {
            let n = (attributes.size as usize).saturating_sub(i * PAGE as usize).min(PAGE as usize);
            program.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
        }
        storage::drop_file(frames);
        let (file, _, _) = storage::read_file(file).map_err(|_| no_file)?;
        *kept = Some(ForeignDriver { program, file });
    }
    Ok(kept.as_ref().unwrap())
}

fn foreign_name(which: Foreign) -> &'static str {
    match which {
        Foreign::Linux => "linuxkpi",
        Foreign::Windows => "ndiskpi",
    }
}

/// A request's slot, as storage.rs's: free, a thread waiting for the answer, its answer there,
/// or abandoned (the thread ended first, so the answer only frees the slot).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    Waiting { owner: u64, tag: u32 },
    Answered { owner: u64, tag: u32, answer: Answer },
    Abandoned { tag: u32 },
}

/// A network card and its driver (N18: there can be two).
struct Card {
    device: u16,
    /// The driver's two channels: the kernel sends it nothing (it only has its device and the
    /// stack's channel), but the keeper needs them to start it again with the same capabilities.
    driver_to_stack: u16,
    /// The kernel to the driver: FAIL_AFTER (R1).
    control: u16,
    driver: u64,
    restarts: u64,
    /// How the last driver to end ended.
    stopped: Option<Ending>,
}

/// The most cards the stack takes: its driver slots (3 and 4, helix-user/src/bin/net.rs).
const MOST_CARDS: usize = 2;

struct Net {
    /// The first is the one programs see (R1's state, /sys/class/net); a packet leaves by the one
    /// whose subnet has its destination (helix-net).
    cards: Vec<Card>,
    /// The kernel's three channels with the stack.
    to_stack: u16,
    answers: u16,
    events: u16,
    stack: u64,
    keeper: u64,
    slots: [Slot; SLOTS],
    frames: [[u64; SLOT_PAGES as usize]; SLOTS],
    next_tag: u32,
    /// The last events bits of each handle `net` told us of, and the threads waiting on it.
    ready: BTreeMap<u32, u32>,
    waiters: BTreeMap<u32, Vec<u64>>,
    /// Set once `up()` has been sent.
    up: bool,
}

static NET: Global<Option<Net>> = Global::new(None);
/// The channels the kernel takes the stack's messages from (u16::MAX before it starts): apart
/// from NET, because every send looks at them.
#[unsafe(link_section = ".data.hot")]
static ANSWERS: AtomicU16 = AtomicU16::new(u16::MAX);
#[unsafe(link_section = ".data.hot")]
static EVENTS: AtomicU16 = AtomicU16::new(u16::MAX);

fn net() -> Option<&'static mut Net> {
    unsafe { (*NET.get()).as_mut() }
}

fn channel() -> Result<u16, &'static str> {
    ipc::create().ok_or("no room for another channel")
}

/// The NIC on the PCI bus: a virtio-net, or else a card of the e1000 family (D2); None when
/// there is none (the normal boots).
pub fn find_device() -> Option<u16> {
    find_devices().first().copied()
}

/// N18: every NIC the network takes, in that order (a virtio-net, one of the e1000 family, the
/// RTL8139), at most MOST_CARDS.
pub fn find_devices() -> Vec<u16> {
    pci::init();
    let mut found: Vec<u16> = pci::find(VIRTIO_VENDOR, VIRTIO_NET).into_iter().collect();
    found.extend(E1000_CARDS.iter().find_map(|&card| pci::find(INTEL, card)));
    found.extend(pci::find(REALTEK, RTL8139));
    found.truncate(MOST_CARDS);
    found
}

fn spawn_driver(c: &Card, arg: u64) -> Result<u64, &'static str> {
    spawn_driver_with(c.driver_to_stack, c.device, c.control, arg)
}

/// A network card's driver, with `net`'s channel, its card and the kernel's control channel; for a
/// driver of somebody else's, its runner with the driver's file (`spawn_foreign`).
pub fn spawn_driver_with(to_stack: u16, device: u16, control: u16, arg: u64) -> Result<u64, &'static str> {
    let caps = [
        Cap { channel: to_stack, rights: SEND | GRANT },
        Cap { channel: device, rights: DEVICE },
        Cap { channel: control, rights: RECEIVE },
    ];
    match driver_program(device) {
        Ok((name, program)) => task::spawn(name, program, arg, false, &caps),
        Err(which) => {
            let foreign = foreign_driver(which)?;
            spawn_foreign(which, &foreign.program, &foreign.file, &caps, arg)
        }
    }
}

/// Hito N16, D2, and N17, W2: a foreign driver's runner with another file (its frames, as read
/// from the disk): the test of one whose name of a function was changed.
pub fn spawn_foreign_with(
    which: Foreign,
    file: &[u64],
    to_stack: u16,
    device: u16,
    control: u16,
    arg: u64,
) -> Result<u64, &'static str> {
    let caps = [
        Cap { channel: to_stack, rights: SEND | GRANT },
        Cap { channel: device, rights: DEVICE },
        Cap { channel: control, rights: RECEIVE },
    ];
    spawn_foreign(which, &foreign_driver(which)?.program, file, &caps, arg)
}

/// The runner with the driver's file mapped read-only at KO_AT, its frames held once more for it
/// (they go when it ends; the kept ones stay).
fn spawn_foreign(which: Foreign, program: &[u8], file: &[u64], caps: &[Cap], arg: u64) -> Result<u64, &'static str> {
    let mut pages: Vec<(u64, u64, u64)> = file
        .iter()
        .enumerate()
        .map(|(i, &frame)| {
            memory::hold(frame);
            (KO_AT + i as u64 * PAGE, frame, USER | NO_EXECUTE | SHARED)
        })
        .collect();
    // A driver of Windows reads the time where Windows keeps it, on the page its kernel shares
    // with every driver (memory::WINDOWS_SHARED_PAGE): ndiskpi's own, which it keeps up to date.
    if which == Foreign::Windows {
        let Some(frame) = memory::alloc_frame() else {
            for &(_, frame, _) in &pages {
                memory::let_go(frame);
            }
            return Err("out of memory");
        };
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
        pages.push((memory::WINDOWS_SHARED_PAGE, frame, USER | WRITABLE | NO_EXECUTE));
    }
    let spawned = task::spawn_with(foreign_name(which), program, arg, false, caps, &pages);
    if spawned.is_err() {
        // The driver's frames had one more holder for it. Not the Windows page: if it was mapped
        // before the spawn failed, it went with the address space (one frame is lost if not).
        for &(virt, frame, _) in &pages {
            if virt != memory::WINDOWS_SHARED_PAGE {
                memory::let_go(frame);
            }
        }
    }
    spawned
}

/// Hito N16: the RTL8139, if there is one.
pub fn rtl8139() -> Option<u16> {
    pci::init();
    pci::find(REALTEK, RTL8139)
}

/// Hito N17: QEMU's virtio-net, if there is one.
pub fn virtio_net() -> Option<u16> {
    pci::init();
    pci::find(VIRTIO_VENDOR, VIRTIO_NET)
}

/// R1, before the network starts: a driver started with ROGUE touches the byte after its
/// device's registers, and must be stopped there. How it ended, or why it could not be tried.
pub fn rogue() -> Result<Option<Ending>, &'static str> {
    let device = find_device().ok_or("no network card (virtio-net or e1000)")?;
    let scratch = channel()?;
    let id = spawn_driver_with(scratch, device, scratch, protocol::start::ROGUE)?;
    // Up to about a minute: a foreign driver trespasses only once its driver has started on the
    // card (NetKVM's MiniportInitializeEx, under emulation, takes seconds).
    for _ in 0..12_000 {
        if !sched::running(id) {
            break;
        }
        sched::sleep(10);
    }
    if sched::running(id) {
        return Err("the ROGUE driver is still running");
    }
    pci::stop(device);
    Ok(sched::reap(id))
}

/// R1: the driver stops after `count` more frames handed to its device, now (the kernel's
/// FAIL_AFTER message on its control channel). False with no network, or a full channel.
pub fn fail_after_now(count: u32) -> bool {
    fail_after_now_on(0, count)
}

/// N18: the same, to card `card`'s driver.
pub fn fail_after_now_on(card: usize, count: u32) -> bool {
    let Some(c) = net().and_then(|n| n.cards.get(card)) else { return false };
    let data = protocol::fail_after(count);
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    let pushed = ipc::push(c.control, message);
    sched::wake(c.control);
    pushed
}

/// The driver's argument: its start number, plus FAIL_AFTER for the test (R1).
fn driver_arg(number: u64, fail_after: u64) -> u64 {
    number & protocol::start::NUMBER | (fail_after << protocol::start::FAIL_AFTER_SHIFT) & protocol::start::FAIL_AFTER
}

/// Starts the driver and the stack (and the keeper), if there is a NIC. With no NIC, does
/// nothing and says so: there is no network.
pub fn start() -> Result<(), &'static str> {
    if net().is_some() {
        return Err("started already");
    }
    let devices = find_devices();
    if devices.is_empty() {
        kprintln!("HELIX-KERNEL: net: no network card (virtio-net, e1000 or RTL8139) on the PCI bus; no network");
        return Ok(());
    }
    let mut frames = [[0u64; SLOT_PAGES as usize]; SLOTS];
    for slot in frames.iter_mut() {
        for frame in slot.iter_mut() {
            *frame = memory::alloc_frame().ok_or("out of memory")?;
            unsafe { core::ptr::write_bytes(memory::virt(*frame), 0, PAGE as usize) };
        }
    }
    let mut cards = Vec::new();
    for device in devices {
        let (driver_to_stack, control) = (channel()?, channel()?);
        cards.push(Card { device, driver_to_stack, control, driver: 0, restarts: 0, stopped: None });
    }
    let mut n = Net {
        cards,
        to_stack: channel()?,
        answers: channel()?,
        events: channel()?,
        stack: 0,
        keeper: 0,
        slots: [Slot::Free; SLOTS],
        frames,
        next_tag: 1,
        ready: BTreeMap::new(),
        waiters: BTreeMap::new(),
        up: false,
    };
    // A card whose driver does not start (N18.5: the seal would not give its file) is left out,
    // and the network goes on with the others; with none, it does not start.
    let mut first_error = None;
    n.cards.retain_mut(|c| match spawn_driver(c, driver_arg(0, fail_after())) {
        Ok(id) => {
            c.driver = id;
            true
        }
        Err(why) => {
            kprintln!("HELIX-KERNEL: net: the driver of card (device {}) did not start: {why}", c.device);
            first_error.get_or_insert(why);
            false
        }
    });
    if n.cards.is_empty() {
        return Err(first_error.unwrap_or("no card"));
    }
    // The transfer slots, the kernel's pages, in the stack's half: it reads what is sent there
    // and writes what it receives. Borrowed: not the stack's to free.
    let mut pages = Vec::new();
    for (s, slot) in n.frames.iter().enumerate() {
        for (p, &frame) in slot.iter().enumerate() {
            pages.push((protocol::slot_at(s) + p as u64 * PAGE, frame, USER | WRITABLE | NO_EXECUTE | BORROWED));
        }
    }
    // Its slot 3 is the first card's driver, and slot 4 the second's (N18).
    let mut caps = alloc::vec![
        Cap { channel: n.to_stack, rights: RECEIVE },
        Cap { channel: n.answers, rights: SEND },
        Cap { channel: n.events, rights: SEND },
    ];
    caps.extend(n.cards.iter().map(|c| Cap { channel: c.driver_to_stack, rights: RECEIVE }));
    n.stack = task::spawn_with("net", programs::NET, crate::arch::cycles() /* a seed */, false, &caps, &pages)?;
    if n.cards.len() > 1 {
        kprintln!("HELIX-KERNEL: net: {} cards, each with its driver: {:?}", n.cards.len(), drivers_of(&n));
    }
    let drivers: Vec<u64> = n.cards.iter().map(|c| c.driver).collect();
    ANSWERS.store(n.answers, Ordering::Relaxed);
    EVENTS.store(n.events, Ordering::Relaxed);
    without_interrupts(|| unsafe { *NET.get() = Some(n) });
    let keeper = sched::spawn_kernel("net keeper", keeper, 0, false).ok_or("no thread for the keeper")?;
    without_interrupts(|| net().unwrap().keeper = keeper);
    for driver in drivers {
        sched::keep(driver, keeper);
    }
    Ok(())
}

/// Each card's driver's name, in order.
fn drivers_of(n: &Net) -> Vec<&'static str> {
    n.cards.iter().map(|c| driver_program(c.device).map_or_else(foreign_name, |(name, _)| name)).collect()
}

/// The keeper: whenever a card's driver has ended, its device stops reaching memory, and a new
/// one starts with the next start number (R1). The stack keeps running and gets a new READY; the
/// other card (N18) is not touched.
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        let n = net().expect("the network is started");
        let keeper = n.keeper;
        let two = n.cards.len() > 1;
        for (i, c) in n.cards.iter_mut().enumerate() {
            if sched::running(c.driver) {
                continue;
            }
            pci::stop(c.device);
            let ending = sched::reap(c.driver);
            let number = without_interrupts(|| {
                c.stopped = ending;
                c.restarts += 1;
                c.restarts
            });
            let which = if two { alloc::format!(" of card {i}") } else { alloc::string::String::new() };
            // The restart carries no FAIL_AFTER: the download that was cut finishes this time.
            match spawn_driver(c, driver_arg(number, 0)) {
                Ok(id) => {
                    without_interrupts(|| c.driver = id);
                    sched::keep(id, keeper);
                    kprintln!(
                        "HELIX-KERNEL: net: the driver{which} ended ({ending:?}); started again (start {number})"
                    );
                }
                Err(why) => kprintln!("HELIX-KERNEL: net: the driver{which} ended and cannot start again: {why}"),
            }
        }
        sched::sleep(2000);
    }
}

/// The driver is stopped in the middle of its `count`th frame sent from the next start (R1).
/// The N15 test boot sets it before a download; 0 (the default) never stops it.
static FAIL_AFTER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn fail_after() -> u64 {
    FAIL_AFTER.load(Ordering::Relaxed)
}

/// Makes the next driver stop after `count` frames (R1); 0 takes it back. Takes effect on the
/// next start, so the test sets it before the driver is restarted into a download.
pub fn fail_after_set(count: u64) {
    FAIL_AFTER.store(count & 0xffff, Ordering::Relaxed);
}

/// Whether the network has been started (there was a NIC).
pub fn started() -> bool {
    net().is_some()
}

/// The network card's driver's name, once the network is started (ampliacion.md, A1).
pub fn driver_name() -> Option<&'static str> {
    net().map(|n| drivers_of(n)[0])
}

/// N18: how many cards the network has (0 before it starts).
pub fn cards() -> usize {
    net().map_or(0, |n| n.cards.len())
}

/// N18: card `card`'s driver: its task, its name, the times it was started again and how the
/// last one ended.
pub fn card(card: usize) -> Option<(u64, &'static str, u64, Option<Ending>)> {
    let n = net()?;
    let name = *drivers_of(n).get(card)?;
    without_interrupts(|| n.cards.get(card).map(|c| (c.driver, name, c.restarts, c.stopped)))
}

/// What `config` said last (ampliacion.md, A1: /proc/helix/net, read where nothing may wait).
static LAST_CONFIG: Global<Option<Config>> = Global::new(None);

pub fn last_config() -> Option<Config> {
    without_interrupts(|| unsafe { *LAST_CONFIG.get() })
}

/// (times the driver was started again, how the last one ended).
pub fn restarts() -> (u64, Option<Ending>) {
    without_interrupts(|| net().map_or((0, None), |n| (n.cards[0].restarts, n.cards[0].stopped)))
}

/// The tasks: (driver, stack).
pub fn tasks() -> (u64, u64) {
    net().map_or((0, 0), |n| (n.cards[0].driver, n.stack))
}

/// R1: the network's state, as the stack last said it; None before it has (or with no card).
static STATE: Global<Option<State>> = Global::new(None);

pub fn state() -> Option<State> {
    without_interrupts(|| unsafe { *STATE.get() })
}

/// R1: what the person asked last (1 on, 2 off; 0 nothing new), for the network's thread.
static WANTED: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static SERVICE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
const REMEMBERED: &[u8] = b"/home/.helix/network";
/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// R1: whether the network is the system's service (`service`), not a test's own (hito N15's
/// boot starts it itself, on a lab network whose /etc/resolv.conf its tree fixes).
pub fn is_service() -> bool {
    SERVICE.load(Ordering::Relaxed) != 0
}

/// R1: the system's network: the driver and the stack, if there is a card, and on if the person
/// left it on (from the system's start: a kernel thread does it all).
pub fn service() {
    if SERVICE.load(Ordering::Relaxed) == 0
        && let Some(t) = sched::spawn_kernel("network", service_thread, 0, false)
    {
        SERVICE.store(t, Ordering::Relaxed);
    }
}

/// R1: the person approved turning the network on (or off): the network's thread does it, and
/// remembers it.
pub fn want(on: bool) {
    WANTED.store(if on { 1 } else { 2 }, Ordering::SeqCst);
    match SERVICE.load(Ordering::Relaxed) {
        0 => service(),
        t => sched::wake_thread(t),
    }
}

/// Whether the person left the network on, as the data volume remembers.
fn remembered() -> bool {
    let Ok((frames, attributes, _)) = crate::storage::read_file(REMEMBERED) else { return false };
    let on = attributes.size >= 2 && unsafe { core::slice::from_raw_parts(memory::virt(frames[0]), 2) } == b"on";
    crate::storage::drop_file(frames);
    on
}

/// Keeps `on` on the data volume, of user 0 and 0600, as approvals.rs keeps its list.
fn remember(on: bool) {
    use crate::storage::protocol::{Request as FsRequest, op as fs};
    let call = |op: u8, handle: u64, position: u64, length: u64, path: Option<&[u8]>, data: &[u8]| {
        let r = FsRequest { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 };
        match crate::storage::call_with(r, path, data) {
            Ok((n, slot)) => {
                crate::storage::free(slot);
                n
            }
            Err(_) => -5,
        }
    };
    if !crate::storage::data_volume() {
        return;
    }
    call(fs::MKDIR, 0, 0o700, 0, Some(b"/home/.helix"), &[]);
    call(fs::CHOWN, 0, 0, 0, Some(b"/home/.helix"), &[]);
    let text: &[u8] = if on { b"on\n" } else { b"off\n" };
    let handle = call(fs::CREATE, 0, 0o600, 1 | 0o100 | 0o1000, Some(REMEMBERED), &[]);
    if handle >= 0 {
        call(fs::WRITE, handle as u64, 0, text.len() as u64, None, text);
        call(fs::CLOSE, handle as u64, 0, 0, None, &[]);
        call(fs::CHOWN, 0, 0, 0, Some(REMEMBERED), &[]);
        call(fs::CHMOD, 0, 0o600, 0, Some(REMEMBERED), &[]);
        call(fs::SYNC, 0, 0, 0, None, &[]);
    }
}

extern "sysv64" fn service_thread(_: u64) -> ! {
    if !started()
        && let Err(why) = start()
    {
        kprintln!("HELIX-NET: the network did not start: {why}");
    }
    if started() && remembered() {
        kprintln!("HELIX-NET: on, as the person left it");
        let _ = up();
    } else if started() {
        kprintln!("HELIX-NET: off until the person turns it on (a proposal `network on`)");
    }
    loop {
        match WANTED.swap(0, Ordering::SeqCst) {
            1 => {
                let r = up();
                kprintln!("HELIX-NET: turned on by the person: {r:?}");
                remember(true);
            }
            2 => {
                let r = down();
                kprintln!("HELIX-NET: turned off by the person: {r:?}");
                remember(false);
            }
            _ => sched::nap(60 * SECOND, || WANTED.load(Ordering::SeqCst) != 0),
        }
    }
}

/// R1: turns the network off: nothing more is sent, and the address goes. From a kernel thread.
pub fn down() -> Result<(), &'static str> {
    let was = without_interrupts(|| net().map(|n| core::mem::replace(&mut n.up, false)));
    if was != Some(true) {
        return Ok(());
    }
    let (result, slot) = call(request(op::DOWN, 0, [0; 4], 0, 0))?;
    free(slot);
    if result < 0 { Err("the stack would not go down") } else { Ok(()) }
}

/// Turns the network on: DHCP starts (R5). Sent once; later calls do nothing. From a kernel
/// thread: it waits for the answer.
pub fn up() -> Result<(), &'static str> {
    let already = without_interrupts(|| match net() {
        Some(n) if !n.up => {
            n.up = true;
            false
        }
        Some(_) => true,
        None => true,
    });
    if already {
        return if started() { Ok(()) } else { Err("no network") };
    }
    let (result, slot) = call(request(op::UP, 0, [0; 4], 0, 0))?;
    free(slot);
    if result < 0 { Err("the stack would not come up") } else { Ok(()) }
}

/// What DHCP gave: address, netmask, gateway, DNS, and the lease in seconds.
pub type Config = ([u8; 4], [u8; 4], [u8; 4], [u8; 4], u32);

/// What DHCP gave, or None before it has. From a kernel thread.
pub fn config() -> Option<Config> {
    let config = config_on(0)?;
    without_interrupts(|| unsafe { *LAST_CONFIG.get() = Some(config) });
    Some(config)
}

/// N18: what card `card`'s DHCP gave (the request's handle says which), or None before it has.
pub fn config_on(card: usize) -> Option<Config> {
    let (result, slot) = call(request(op::CONFIG, card as u32, [0; 4], 0, 0)).ok()?;
    if result < 0 {
        free(slot);
        return None;
    }
    let mut cfg = [0u8; 20];
    data(slot, &mut cfg);
    free(slot);
    let four = |i: usize| [cfg[i], cfg[i + 1], cfg[i + 2], cfg[i + 3]];
    Some((four(0), four(4), four(8), four(12), u32::from_le_bytes([cfg[16], cfg[17], cfg[18], cfg[19]])))
}

/// Whether the kernel takes the messages sent to `channel` (the stack's answers). In line, on
/// the way of every send.
#[inline(always)]
pub fn listens_answers(channel: u16) -> bool {
    ANSWERS.load(Ordering::Relaxed) == channel
}

/// Whether the kernel takes the messages sent to `channel` (the stack's events).
#[inline(always)]
pub fn listens_events(channel: u16) -> bool {
    EVENTS.load(Ordering::Relaxed) == channel
}

/// An answer from the stack: its slot gets it, and whoever waits runs (storage.rs's `answer`).
pub fn answer(m: &Message) {
    let Some(a) = Answer::decode(&m.data[..m.len]) else { return };
    let Some(n) = net() else { return };
    let Some(slot) = n.slots.iter_mut().position(|s| {
        matches!(
            *s,
            Slot::Waiting { tag, .. } | Slot::Abandoned { tag } if tag == a.tag
        )
    }) else {
        return;
    };
    match n.slots[slot] {
        Slot::Waiting { owner, tag } if tag == a.tag => {
            n.slots[slot] = Slot::Answered { owner, tag, answer: a };
            sched::wake_task(owner);
        }
        Slot::Abandoned { tag } if tag == a.tag => n.slots[slot] = Slot::Free,
        _ => {}
    }
}

/// An EVENT message from the stack: the readiness table is updated, and every thread waiting on
/// a handle whose readiness changed is woken (poll and epoll on a socket).
pub fn event(m: &Message) {
    // R1: the network's state, as the stack says it.
    if let Some(state) = State::decode(&m.data[..m.len]) {
        let before = without_interrupts(|| unsafe { (*STATE.get()).replace(state) });
        if before.is_none_or(|b| b.link != state.link) {
            kprintln!("HELIX-NET: the cable: {}", if state.link { "in" } else { "out" });
        }
        if before.is_none_or(|b| b.address != state.address) && state.address != [0; 4] {
            let [a, b, c, d] = state.address;
            kprintln!("HELIX-NET: the address: {a}.{b}.{c}.{d}");
        }
        return;
    }
    let Some(n) = net() else { return };
    let mut pairs = [(0u32, 0u32); protocol::event_message::MOST];
    let Some(count) = protocol::read_event(&m.data[..m.len], &mut pairs) else { return };
    for &(handle, events) in &pairs[..count] {
        n.ready.insert(handle, events);
        if let Some(waiters) = n.waiters.remove(&handle) {
            for id in waiters {
                sched::wake_task(id);
            }
        }
    }
}

/// Why a request could not go (storage.rs's `NotSent`).
pub enum NotSent {
    /// Every slot is in use: try again later.
    Busy,
    /// There is no stack.
    Down,
}

fn request(op: u8, handle: u32, ip: [u8; 4], port: u16, length: u32) -> Request {
    Request { op, slot: 0, tag: 0, handle, ip: protocol::mapped(ip), port, length }
}

/// A request to send (its slot, tag and length filled in here), with `data` in the slot (at
/// most SLOT_BYTES, what is sent); the slot it got. `owner` is the task the answer wakes.
pub fn ask(owner: u64, mut request: Request, data: &[u8]) -> Result<u8, NotSent> {
    without_interrupts(|| {
        let n = net().ok_or(NotSent::Down)?;
        if !sched::running(n.stack) {
            return Err(NotSent::Down);
        }
        let s = n.slots.iter().position(|s| *s == Slot::Free).ok_or(NotSent::Busy)?;
        if ipc::queued(n.to_stack) == ipc::QUEUE {
            return Err(NotSent::Busy);
        }
        let tag = n.next_tag;
        n.next_tag = n.next_tag.wrapping_add(1).max(1);
        request.slot = s as u8;
        request.tag = tag;
        let data = &data[..data.len().min(SLOT_BYTES)];
        write_slot(&n.frames[s], data);
        // A send carries at most a slot; a receive asks for at most a slot. Either way, never
        // past what the slot holds.
        request.length = request.length.min(SLOT_BYTES as u32);
        ipc::push(n.to_stack, message_of(&request));
        n.slots[s] = Slot::Waiting { owner, tag };
        sched::wake(n.to_stack);
        Ok(s as u8)
    })
}

/// Copies `data` into the slot's frames, page by page.
fn write_slot(frames: &[u64; SLOT_PAGES as usize], data: &[u8]) {
    let mut done = 0;
    while done < data.len() {
        let (page, within) = (done / PAGE as usize, done % PAGE as usize);
        let n = (PAGE as usize - within).min(data.len() - done);
        unsafe { core::ptr::copy_nonoverlapping(data[done..].as_ptr(), memory::virt(frames[page]).add(within), n) };
        done += n;
    }
}

fn message_of(request: &Request) -> Message {
    let data = request.encode();
    let mut message = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    message.data[..data.len()].copy_from_slice(&data);
    message
}

/// The answer in `slot`, once it has come (the slot stays the caller's until `free`).
pub fn collect(slot: u8) -> Option<Answer> {
    without_interrupts(|| match net()?.slots.get(slot as usize)? {
        Slot::Answered { answer, .. } => Some(*answer),
        _ => None,
    })
}

pub fn free(slot: u8) {
    without_interrupts(|| {
        if let Some(n) = net() {
            n.slots[slot as usize] = Slot::Free;
        }
    })
}

/// `out.len()` bytes of the data `slot` holds (what was received), from the start.
pub fn data(slot: u8, out: &mut [u8]) {
    let Some(n) = net() else { return };
    let frames = &n.frames[slot as usize];
    let mut done = 0;
    while done < out.len() && done < SLOT_BYTES {
        let (page, within) = (done / PAGE as usize, done % PAGE as usize);
        let k = (PAGE as usize - within).min(out.len() - done);
        let src = unsafe { memory::virt(frames[page]).add(within) };
        unsafe { core::ptr::copy_nonoverlapping(src, out[done..].as_mut_ptr(), k) };
        done += k;
    }
}

/// From a kernel thread: asks and waits for the answer. Gives (result, slot); the caller frees
/// the slot.
pub fn call(request: Request) -> Result<(i64, u8), &'static str> {
    let me = sched::current_task().0;
    let slot = loop {
        match ask(me, request, &[]) {
            Ok(slot) => break slot,
            Err(NotSent::Busy) => sched::sleep(1),
            Err(NotSent::Down) => return Err("the network stack is not running"),
        }
    };
    loop {
        if let Some(answer) = collect(slot) {
            return Ok((answer.result, slot));
        }
        sched::sleep(1);
    }
}

/// What the stack last said handle `handle` can do now (the events bits of net-protocol.rs);
/// 0 if nothing is known yet.
pub fn events(handle: u32) -> u32 {
    without_interrupts(|| net().map_or(0, |n| n.ready.get(&handle).copied().unwrap_or(0)))
}

/// The error (a positive errno) the stack reported in handle `handle`'s events, if any.
pub fn error_of(handle: u32) -> i64 {
    (events(handle) >> protocol::events::ERROR_SHIFT) as i64
}

/// Task `id` waits for handle `handle`'s readiness to change (an EVENT wakes it).
pub fn wait_ready(handle: u32, id: u64) {
    without_interrupts(|| {
        if let Some(n) = net() {
            let waiters = n.waiters.entry(handle).or_default();
            if !waiters.contains(&id) {
                waiters.push(id);
            }
        }
    })
}

/// Closes handle `handle` in the stack without waiting (nobody waits for the answer): a
/// network socket let go (sockets.rs's Drop). Its readiness and its waiters go, and the slot
/// the CLOSE takes is freed when its answer comes (as an abandoned request is).
pub fn close_handle(handle: u32) {
    without_interrupts(|| {
        let Some(n) = net() else { return };
        n.ready.remove(&handle);
        n.waiters.remove(&handle);
        if !sched::running(n.stack) {
            return;
        }
        let Some(s) = n.slots.iter().position(|x| *x == Slot::Free) else { return };
        if ipc::queued(n.to_stack) == ipc::QUEUE {
            return;
        }
        let tag = n.next_tag;
        n.next_tag = n.next_tag.wrapping_add(1).max(1);
        let mut req = request(op::CLOSE, handle, [0; 4], 0, 0);
        req.slot = s as u8;
        req.tag = tag;
        ipc::push(n.to_stack, message_of(&req));
        n.slots[s] = Slot::Abandoned { tag };
        sched::wake(n.to_stack);
    })
}

/// A Linux task was freed: its waiting slots are abandoned (the answer, when it comes, frees
/// them), and it is taken off every handle's waiters.
pub fn ended(id: u64) {
    let Some(n) = net() else { return };
    without_interrupts(|| {
        for slot in n.slots.iter_mut() {
            match *slot {
                Slot::Waiting { owner, tag } if owner == id => *slot = Slot::Abandoned { tag },
                Slot::Answered { owner, .. } if owner == id => *slot = Slot::Free,
                _ => {}
            }
        }
        for waiters in n.waiters.values_mut() {
            waiters.retain(|&w| w != id);
        }
    })
}
