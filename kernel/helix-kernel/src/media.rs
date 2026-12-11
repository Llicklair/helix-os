//! USB sticks (docs/ampliacion.md, D8): the kernel passes messages and nothing more. The xHCI
//! driver (helix-user's xhci, D5) speaks USB mass storage and says on a notices channel when a
//! stick is ready, pulled out or ejected (media-protocol.rs); a file server of its own, `fat`
//! (FAT32 and exFAT; since E2 and E3, ext2 to ext4 and NTFS read only), serves it as the stick's volume
//! (storage.rs, MEDIA), at /media/<name>.
//!
//! A kernel thread, `media`, looks at the notices every 100 ms:
//! - ATTACHED: it starts `fat` with a page of parameters (the owner, the stick's number, the
//!   clock), asks it what the volume is (MEDIUM), and makes /media/<name> in the system's writable
//!   layer (the kernel's own request: /media is nobody's and a data place, helixfs.py). The name is
//!   the label, or the serial number (ext4's, its UUID), as udisks. The owner is the person in front (`person`).
//! - DETACHED (pulled out without ejecting): `fat` stops; what waited for it, and what asks after,
//!   gets EIO; the name stays in /media until it is ejected or the stick comes back.
//! - Ejecting is umount2 of /media/<name> by its owner (linux.rs): UNMOUNT to `fat` (EBUSY if
//!   something is open, but with MNT_DETACH), `fat` stops, EJECT to the driver, and the name goes.
//!   The thread does it, and the call waits, as /dev/helix/login does.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::ipc::{self, MESSAGE, Message};
use crate::storage::{self, MEDIA, SYSTEM, protocol};
use crate::{memory, sched};

// Both sides include the same file, each using its half.
#[allow(dead_code)]
pub mod protocol_media {
    include!("../../media-protocol.rs");
}

use protocol_media::{Attached, Medium, kind, param};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
const EPERM: i64 = 1;
const EIO: i64 = 5;
const EBUSY: i64 = 16;
const EINVAL: i64 = 22;
/// umount2's flag: away even if something is open.
const MNT_DETACH: u64 = 2;

/// The driver's channels for its stick: requests to it, its answers, its notices to the kernel.
#[derive(Clone, Copy)]
struct Lane {
    to_driver: u16,
    from_driver: u16,
    notices: u16,
}

/// The stick mounted, or that was until it was pulled out.
struct Mounted {
    number: u32,
    name: Vec<u8>,
    uid: u32,
    /// Pulled out without ejecting: everything of it gives EIO until it is ejected or comes back.
    gone: bool,
    kind: u8,
}

/// An ejection asked by a process (umount2): the task, the path, its uid, whether by force, and
/// the answer once there is one.
struct Ask {
    task: u64,
    path: Vec<u8>,
    uid: u32,
    force: bool,
    answer: Option<i64>,
}

/// A login (/dev/helix/login): the task that entered, as whom, and at which console.
#[derive(Clone, Copy)]
struct Login {
    task: u64,
    uid: u32,
    gid: u32,
    console: u8,
}

static LANE: Global<Option<Lane>> = Global::new(None);
static MOUNTED: Global<Option<Mounted>> = Global::new(None);
static ASKS: Global<Vec<Ask>> = Global::new(Vec::new());
static LOGINS: Global<Vec<Login>> = Global::new(Vec::new());
static THREAD: AtomicU64 = AtomicU64::new(0);
/// The parameters page `fat` reads (media-protocol.rs, PARAMS_AT).
static PARAMS: AtomicU64 = AtomicU64::new(0);
/// Sticks mounted so far: a stick's handles carry it (storage.rs), so that one of a stick before
/// it gives EIO.
static MOUNTS: AtomicU64 = AtomicU64::new(0);

fn lane() -> Option<Lane> {
    without_interrupts(|| unsafe { *LANE.get() })
}

fn mounted() -> &'static mut Option<Mounted> {
    unsafe { &mut *MOUNTED.get() }
}

fn asks() -> &'static mut Vec<Ask> {
    unsafe { &mut *ASKS.get() }
}

/// The channels for a controller's stick (input.rs gives them to the first xHCI driver): requests
/// to the driver, its answers, its notices. Made once, with the thread that looks at them.
pub fn channels() -> Option<(u16, u16, u16)> {
    if let Some(l) = lane() {
        return Some((l.to_driver, l.from_driver, l.notices));
    }
    let l = Lane { to_driver: ipc::create()?, from_driver: ipc::create()?, notices: ipc::create()? };
    let frame = memory::alloc_frame()?;
    unsafe { core::ptr::write_bytes(memory::virt(frame), 0, memory::PAGE as usize) };
    PARAMS.store(frame, Ordering::SeqCst);
    without_interrupts(|| unsafe { *LANE.get() = Some(l) });
    let thread = sched::spawn_kernel("media", thread, 0, false)?;
    THREAD.store(thread, Ordering::SeqCst);
    Some((l.to_driver, l.from_driver, l.notices))
}

/// Word `i` of the parameters page becomes `v`.
fn set_param(i: usize, v: u64) {
    let frame = PARAMS.load(Ordering::Relaxed);
    if frame != 0 {
        unsafe { (memory::virt(frame) as *mut u64).add(i).write_volatile(v) };
    }
}

/// CLOCK_REALTIME now, for `fat`: storage.rs calls it before each request to the stick.
pub fn tick_clock() {
    let ns = crate::linux::realtime_base_ns() + crate::trap::TICKS.load(Ordering::Relaxed) * crate::linux::NS_PER_TICK;
    set_param(param::NOW_NS, ns);
}

/// Linux's login: task `task` entered as `uid` and `gid` (linux.rs, /dev/helix/login).
pub fn entered(task: u64, uid: u32, gid: u32) {
    let console = crate::consoles::front();
    without_interrupts(|| {
        let logins = unsafe { &mut *LOGINS.get() };
        logins.retain(|l| sched::running(l.task) && l.task != task);
        logins.push(Login { task, uid, gid, console });
    })
}

/// The person in front: who entered at the console in front and is still there (the last one, if
/// several), or without consoles (outside the system boot) the last one who entered and is still
/// there; with nobody, helix (1000), whose are the programs the kernel starts.
pub fn person() -> (u32, u32) {
    let consoles = crate::consoles::enabled();
    let front = crate::consoles::front();
    without_interrupts(|| {
        let logins = unsafe { &*LOGINS.get() };
        logins
            .iter()
            .rev()
            .filter(|l| sched::running(l.task))
            .find(|l| !consoles || l.console == front)
            .map_or((1000, 1000), |l| (l.uid, l.gid))
    })
}

/// What `ls /media` should know: the stick mounted, its name, its file system and whether it was
/// pulled out (procfs and the tests).
pub fn state() -> Option<(String, &'static str, bool, u32)> {
    without_interrupts(|| {
        mounted().as_ref().map(|m| {
            let kind = protocol_media::medium_name(m.kind);
            (String::from_utf8_lossy(&m.name).into_owned(), kind, m.gone, m.uid)
        })
    })
}

/// umount2 of `path` (absolute) by a process of uid `uid` (linux.rs): the answer once the thread
/// has one (0 or an error), else None, and the task waits (it is woken).
pub fn umount(task: u64, path: &[u8], uid: u32, flags: u64) -> Option<i64> {
    let answer = without_interrupts(|| {
        let a = asks();
        let i = a.iter().position(|x| x.task == task)?;
        if a[i].answer.is_some() { a.remove(i).answer } else { Some(i64::MIN) }
    });
    match answer {
        Some(i64::MIN) => return None, // asked, not answered yet
        Some(r) => return Some(r),
        None => {}
    }
    if path.is_empty() || THREAD.load(Ordering::Relaxed) == 0 {
        return Some(-EINVAL);
    }
    without_interrupts(|| {
        asks().push(Ask { task, path: path.to_vec(), uid, force: flags & MNT_DETACH != 0, answer: None });
    });
    sched::wake_thread(THREAD.load(Ordering::Relaxed));
    None
}

fn message(data: &[u8]) -> Message {
    let mut m = Message { len: data.len(), data: [0; MESSAGE], from: 0, cap: None, grant: None };
    m.data[..data.len()].copy_from_slice(data);
    m
}

/// What waits on a channel is dropped: the pages a message brings, let go.
fn drain(channel: u16) {
    while let Some(m) = ipc::pop(channel) {
        if let Some(g) = m.grant {
            let grant = ipc::take_grant(g);
            for &frame in &grant.frames[..grant.count] {
                memory::let_go(frame);
            }
        }
    }
}

fn request(op: u8, length: u64, position: u64) -> protocol::Request {
    protocol::Request { op, slot: 0, tag: 0, handle: 0, position, length, path: 0, confined: 0, cred: 0 }
}

/// A name for /media: the label, its `/` and what is not printable as `_`; without one, the
/// serial number.
fn name_of(label: &[u8], serial: &[u8]) -> Vec<u8> {
    let label: Vec<u8> = String::from_utf8_lossy(label)
        .trim()
        .chars()
        .map(|c| if c == '/' || c.is_control() { '_' } else { c })
        .collect::<String>()
        .into_bytes();
    if label.is_empty() || label == b"." || label == b".." { serial.to_vec() } else { label }
}

/// The system's /media/<name>: made or removed by the kernel itself.
fn place(name: &[u8], make: bool) -> i64 {
    let mut path = b"/media/".to_vec();
    path.extend_from_slice(name);
    let r = if make { request(protocol::op::MKDIR, 0, 0o700) } else { request(protocol::op::UNLINK, 1, 0) };
    match storage::call_on(SYSTEM, r, Some(&path), &[]) {
        Ok((n, slot)) => {
            storage::free(slot);
            n
        }
        Err(_) => -EIO,
    }
}

/// A stick is ready: its server, its name, its place.
fn attach(l: Lane, a: Attached) {
    // One that was here and was not ejected goes first.
    if mounted().is_some() {
        forget_mounted();
    }
    let (uid, gid) = person();
    set_param(param::UID, uid as u64);
    set_param(param::GID, gid as u64);
    set_param(param::NUMBER, a.number as u64);
    set_param(param::READ_ONLY, a.read_only as u64);
    tick_clock();
    drain(l.from_driver);
    let mount = MOUNTS.fetch_add(1, Ordering::SeqCst) + 1;
    if let Err(why) = storage::start_media(l.to_driver, l.from_driver, PARAMS.load(Ordering::Relaxed), mount) {
        kprintln!("HELIX-KERNEL: media: stick {}: its file server did not start: {why}", a.number);
        return;
    }
    let medium = match storage::call_on(MEDIA, request(protocol::op::MEDIUM, 0, 0), None, &[]) {
        Ok((n, slot)) if n >= protocol_media::MEDIUM as i64 => {
            let mut b = [0u8; protocol_media::MEDIUM];
            storage::data(slot, 0, &mut b);
            storage::free(slot);
            Some(Medium::decode(&b))
        }
        Ok((n, slot)) => {
            storage::free(slot);
            kprintln!("HELIX-KERNEL: media: stick {}: no FAT32, exFAT, ext or NTFS on it ({n}); not mounted", a.number);
            None
        }
        Err(why) => {
            kprintln!("HELIX-KERNEL: media: stick {}: {why}", a.number);
            None
        }
    };
    let Some(m) = medium else {
        storage::stop_media(false);
        return;
    };
    let name = name_of(&m.label[..m.label_len], &m.serial[..m.serial_len]);
    let made = place(&name, true);
    if made < 0 && made != protocol::error::EXISTS {
        kprintln!("HELIX-KERNEL: media: /media/{} could not be made ({made})", String::from_utf8_lossy(&name));
    }
    let mut prefix = b"/media/".to_vec();
    prefix.extend_from_slice(&name);
    storage::media_mounted(prefix.clone(), mount);
    // I2: /media/<name> is there now.
    crate::inotify::changed(crate::inotify_logic::Change::Created { path: &prefix, folder: true });
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().replace('\0', "");
    kprintln!(
        "HELIX-KERNEL: media: stick {} ({:04x}:{:04x}, {} {}, {} MiB{}) at /media/{}: {}, label \"{}\", serial {}, the person's in front ({uid}:{gid}){}",
        a.number,
        a.vendor,
        a.product,
        text(&a.inquiry[..8]),
        text(&a.inquiry[8..]),
        a.sectors >> 11,
        if a.read_only { ", write-protected" } else { "" },
        String::from_utf8_lossy(&name),
        protocol_media::medium_name(m.kind),
        String::from_utf8_lossy(&m.label[..m.label_len]),
        String::from_utf8_lossy(&m.serial[..m.serial_len]),
        if m.read_only { ", read only" } else { "" },
    );
    without_interrupts(|| {
        *mounted() = Some(Mounted { number: a.number, name, uid, gone: false, kind: m.kind });
    });
}

/// The stick mounted is no more: its server stopped, its name out of /media.
fn forget_mounted() {
    let Some(m) = without_interrupts(|| mounted().take()) else { return };
    storage::stop_media(true);
    // I2: what watched the stick's files hears IN_UNMOUNT; /media's watchers, that it went.
    let mut prefix = b"/media/".to_vec();
    prefix.extend_from_slice(&m.name);
    crate::inotify::changed(crate::inotify_logic::Change::Unmounted { under: &prefix });
    if place(&m.name, false) == 0 {
        crate::inotify::changed(crate::inotify_logic::Change::Deleted { path: &prefix, folder: true });
    }
}

/// Ejecting, as process `ask` asked.
fn eject(l: Lane, path: &[u8], uid: u32, force: bool) -> i64 {
    let Some((name, number, owner, gone)) =
        without_interrupts(|| mounted().as_ref().map(|m| (m.name.clone(), m.number, m.uid, m.gone)))
    else {
        return -EINVAL;
    };
    let mut prefix = b"/media/".to_vec();
    prefix.extend_from_slice(&name);
    if path != prefix.as_slice() {
        return -EINVAL;
    }
    if uid != owner {
        return -EPERM;
    }
    if !gone {
        tick_clock();
        match storage::call_on(MEDIA, request(protocol::op::UNMOUNT, force as u64, 0), None, &[]) {
            Ok((n, slot)) => {
                storage::free(slot);
                if n == protocol::error::BUSY {
                    return -EBUSY;
                }
                if n < 0 {
                    kprintln!("HELIX-KERNEL: media: stick {number}: unmounting it said {n}; ejected anyway");
                }
            }
            Err(why) => kprintln!("HELIX-KERNEL: media: stick {number}: {why}; ejected anyway"),
        }
        // The driver flushes and stops the medium; it says when.
        ipc::push(l.to_driver, message(&protocol_media::about(kind::EJECT, number)));
        sched::wake(l.to_driver);
        let mut waited = 0;
        while waited < 5 * SECOND {
            if notices(l, Some(number)) {
                break;
            }
            sched::sleep(SECOND / 20);
            waited += SECOND / 20;
        }
    }
    forget_mounted();
    kprintln!("HELIX-KERNEL: media: stick {number} ejected; /media/{} is gone", String::from_utf8_lossy(&name));
    0
}

/// The driver's notices: what each says is done. With `ejected`, whether that stick's EJECTED came.
fn notices(l: Lane, ejected: Option<u32>) -> bool {
    let mut came = false;
    while let Some(m) = ipc::pop(l.notices) {
        let b = &m.data[..m.len.min(MESSAGE)];
        if let Some(a) = protocol_media::read_attached(b) {
            attach(l, a);
            continue;
        }
        match protocol_media::read_about(b) {
            Some((kind::DETACHED, n)) => {
                let ours = without_interrupts(|| match mounted().as_mut() {
                    Some(m) if m.number == n && !m.gone => {
                        m.gone = true;
                        true
                    }
                    _ => false,
                });
                if ours {
                    storage::stop_media(false);
                    kprintln!("HELIX-KERNEL: media: stick {n} pulled out without ejecting: what uses it gets EIO");
                }
            }
            Some((kind::EJECTED, n)) if ejected == Some(n) => came = true,
            _ => {}
        }
    }
    came
}

extern "sysv64" fn thread(_: u64) -> ! {
    loop {
        let Some(l) = lane() else {
            sched::sleep(SECOND);
            continue;
        };
        notices(l, None);
        let next = without_interrupts(|| {
            asks().iter().find(|a| a.answer.is_none()).map(|a| (a.task, a.path.clone(), a.uid, a.force))
        });
        if let Some((task, path, uid, force)) = next {
            let r = eject(l, &path, uid, force);
            without_interrupts(|| {
                if let Some(a) = asks().iter_mut().find(|a| a.task == task && a.answer.is_none()) {
                    a.answer = Some(r);
                }
                asks().retain(|a| sched::running(a.task));
            });
            sched::wake_task(task);
            continue;
        }
        sched::nap(SECOND / 10, || without_interrupts(|| asks().iter().any(|a| a.answer.is_none())));
    }
}
