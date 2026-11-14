//! The volumes' space (docs/ampliacion.md, S2): what statfs and /proc/helix/disk say of each.
//!
//! Since hito N13, statfs answered the same of every path: 1 GiB of 4 KiB blocks, half free. With
//! the system started, a kernel thread asks each volume's file server what its disk is (DISK: its
//! blocks and the free ones, of helixfs's 4 KiB), and statfs answers that of the volume the path
//! is on (V1: /home is the data volume's). The system's volume is sealed and its disk does not
//! change (what is written goes to the layer in memory): it is asked once. The data volume is asked
//! every 10 s. Until the first answer, and in the test boots, statfs answers as before.

use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{Global, without_interrupts};
use crate::sched;
use crate::storage::protocol::{DiskInfo, Request, op};
use crate::storage::{self, DATA, SYSTEM};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;

/// Each volume's (blocks, free blocks), once its server has said.
static SPACE: Global<[Option<(u64, u64)>; 2]> = Global::new([None, None]);
static THREAD: AtomicU64 = AtomicU64::new(0);

/// With the system (system.rs): the thread that asks.
pub fn start() {
    if THREAD.load(Ordering::SeqCst) == 0
        && let Some(t) = sched::spawn_kernel("space", asker, 0, false)
    {
        THREAD.store(t, Ordering::SeqCst);
    }
}

fn ask(v: usize) -> Option<(u64, u64)> {
    let request =
        Request { op: op::DISK, slot: 0, tag: 0, handle: 0, position: 0, length: 0, path: 0, confined: 0, cred: 0 };
    let (n, slot) = storage::call_on(v, request, None, &[]).ok()?;
    let mut data = [0u8; DiskInfo::SIZE];
    storage::data(slot, 0, &mut data);
    storage::free(slot);
    if n != DiskInfo::SIZE as i64 {
        return None;
    }
    let d = DiskInfo::decode(&data);
    (d.blocks > 0).then_some((d.blocks, d.free_blocks))
}

extern "sysv64" fn asker(_: u64) -> ! {
    loop {
        for v in [SYSTEM, DATA] {
            let known = without_interrupts(|| unsafe { (*SPACE.get())[v].is_some() });
            if (v == SYSTEM && known) || (v == DATA && !storage::data_volume()) {
                continue;
            }
            if let Some(s) = ask(v) {
                without_interrupts(|| unsafe { (*SPACE.get())[v] = Some(s) });
            }
        }
        sched::sleep(10 * SECOND);
    }
}

/// (blocks, free blocks) of the volume `path` (absolute) is on, if its server has said.
pub fn of_path(path: &[u8]) -> Option<(u64, u64)> {
    let v = storage::volume_of(path);
    without_interrupts(|| unsafe { (*SPACE.get())[v] })
}

/// /proc/helix/disk's lines of the volumes, in blocks of 4 KiB.
pub fn lines() -> String {
    let all = without_interrupts(|| unsafe { *SPACE.get() });
    let mut out = String::new();
    for (name, v) in [("system", SYSTEM), ("data", DATA)] {
        if let Some((blocks, free)) = all[v] {
            out += &format!("volume {name} blocks {blocks} free {free}\n");
        }
    }
    out
}
