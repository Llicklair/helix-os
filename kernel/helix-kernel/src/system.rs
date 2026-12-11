//! Hélix as a system (docs/ampliacion.md, S1): once the disk is there, the kernel starts
//! helix-launch, the service manager of the sealed disk (/usr/bin/helix-launch), as the first
//! Linux process of the system, and keeps it: a keeper thread starts it again whenever it ends.
//! Only in a boot of the system (the boot file `system`), never in the test boots, which count
//! the Linux tasks left.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use alloc::vec::Vec;

use crate::sched;
use crate::signals::{self, Info, SI_USER};
use crate::task;

const MANAGER: &[u8] = b"/usr/bin/helix-launch";
const SIGTERM: u8 = 15;

/// The manager's task, 0 when there is none; how many times it was started; whether it is
/// being stopped (then it is not started again).
static RUNNING: AtomicU64 = AtomicU64::new(0);
static STARTS: AtomicU64 = AtomicU64::new(0);
static STOPPING: AtomicBool = AtomicBool::new(false);
static KEEPER: AtomicU64 = AtomicU64::new(0);
/// ampliacion.md, B1: the system boot's manager, with the desktop (`--desktop`), and of the
/// system's account (startup.rs).
static DESKTOP: AtomicBool = AtomicBool::new(false);

fn spawn() -> Result<u64, &'static str> {
    const ENV: [&[u8]; 2] = [b"PATH=/bin:/usr/bin", b"HOME=/"];
    let id = if DESKTOP.load(Ordering::SeqCst) {
        let me = crate::startup::SYSTEM_ACCOUNT;
        let creds = crate::users::Credentials::of(me, me, &[me]);
        task::spawn_from_disk_as(MANAGER, &[b"helix-launch", b"--desktop"], &ENV, Vec::new(), &creds)?
    } else {
        task::spawn_from_disk(MANAGER, &[b"helix-launch"], &ENV, Vec::new())?
    };
    RUNNING.store(id, Ordering::SeqCst);
    let n = STARTS.fetch_add(1, Ordering::SeqCst) + 1;
    kprintln!("HELIX-KERNEL: system: helix-launch started (process {id}, start {n})");
    let keeper = KEEPER.load(Ordering::SeqCst);
    if keeper != 0 {
        sched::keep(id, keeper);
    }
    Ok(id)
}

/// Starts the service manager, and its keeper. From a kernel thread, once the disk is there.
pub fn start() -> Result<u64, &'static str> {
    if RUNNING.load(Ordering::SeqCst) != 0 {
        return Err("the system is started already");
    }
    STOPPING.store(false, Ordering::SeqCst);
    let keeper = sched::spawn_kernel("system keeper", keeper, 0, false).ok_or("no thread for the keeper")?;
    KEEPER.store(keeper, Ordering::SeqCst);
    // ampliacion.md, R1: the network, as a service of the system (off until the person says).
    crate::net::service();
    // ampliacion.md, S2: the sound card's driver, if there is a card, for helix-sound to play on
    // (until now only D4's test boot started it).
    match crate::sound::start() {
        Ok(task) => kprintln!("HELIX-KERNEL: system: the sound card's driver started (task {task})"),
        Err(why) => kprintln!("HELIX-KERNEL: system: no sound: {why}"),
    }
    // ampliacion.md, S2: whether the network may put the clock in time, and the volumes' space.
    crate::clock::service();
    crate::space::start();
    spawn()
}

/// ampliacion.md, B1: `start`, for the system boot: the manager with its desktop, of the
/// system's account.
pub fn start_desktop() -> Result<u64, &'static str> {
    DESKTOP.store(true, Ordering::SeqCst);
    start()
}

/// The manager's process now (0: none), and how many times it has been started.
pub fn manager() -> (u64, u64) {
    (RUNNING.load(Ordering::SeqCst), STARTS.load(Ordering::SeqCst))
}

/// SIGTERM to the manager, which stops its services and ends; it is not started again.
pub fn stop() {
    STOPPING.store(true, Ordering::SeqCst);
    let id = RUNNING.load(Ordering::SeqCst);
    if id != 0 {
        signals::send_process(id, SIGTERM, Info { code: SI_USER, pid: 0, status: 0, value: 0 });
    }
}

/// Whenever the manager has ended, it is freed and, unless the system is stopping, started
/// again.
extern "sysv64" fn keeper(_: u64) -> ! {
    loop {
        let id = RUNNING.load(Ordering::SeqCst);
        if id != 0
            && !sched::running(id)
            && let Some(ending) = sched::reap(id)
        {
            RUNNING.store(0, Ordering::SeqCst);
            if STOPPING.load(Ordering::SeqCst) {
                kprintln!("HELIX-KERNEL: system: helix-launch ended ({ending:?}), as asked");
            } else {
                kprintln!("HELIX-KERNEL: system: helix-launch ended ({ending:?}); started again");
                if let Err(why) = spawn() {
                    kprintln!("HELIX-KERNEL: system: helix-launch cannot start again: {why}");
                }
            }
        }
        sched::sleep(500);
    }
}
