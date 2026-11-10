//! Mejora 13, phase 3 (S3, docs/nucleo.md): TLB shootdown. Threads of one address space run on
//! several CPUs at once, so when one takes a page away (munmap) or takes rights from it
//! (mprotect, W^X's alternation), every other CPU that runs that address space may still
//! translate with what it had. The call does not go back to ring 3 until each of them has
//! flushed its TLB, and the frames the page had are not handed out again until then either.
//!
//! How, with the big kernel lock: the CPU that changes (it has the lock) gathers what changed
//! during its entry to the kernel (`changed`, `drop_later`), and at the end of the entry
//! (`finish`, trap.rs) asks each CPU that runs one of those address spaces to flush, with a FLUSH
//! interrupt, and waits until each has. The others are, then, in ring 3 or in their idle loop
//! (the FLUSH comes in, trap.rs), or waiting for the lock with interrupts off: that wait looks at
//! its own request on every turn (bkl.rs). So none ever waits for one that cannot answer, which
//! an interrupt alone would not give: a CPU that waits for the lock, interrupts off, would never
//! take it, and the one with the lock would wait for it for ever.
//!
//! Every switch already loads CR3 (trap_common), which flushes the whole TLB: a CPU holds entries
//! only of the address space it runs now (`PerCpu::root`), and only those are asked.

use core::sync::atomic::Ordering;

use crate::arch::Global;
use crate::{apic, memory, smp, trap};

/// The address spaces whose mappings changed in this entry while other CPUs ran them, and the
/// page entries whose frames go once they have flushed. Fixed tables, never the heap: when one
/// is full, the flush is done there and then (`finish`), and the tables are empty again.
struct Pending {
    roots: [u64; 4],
    count: usize,
    entries: [u64; 512],
    held: usize,
}

static PENDING: Global<Pending> = Global::new(Pending { roots: [0; 4], count: 0, entries: [0; 512], held: 0 });

/// Whether a CPU other than this one runs address space `root` now (and so may translate with
/// its entries). Under the big kernel lock.
#[inline(always)]
pub fn remote(root: u64) -> bool {
    smp::any_other(|c| c.root == root)
}

/// A mapping of `root` went or lost rights, and another CPU runs it: they flush before this
/// entry to the kernel ends.
pub fn changed(root: u64) {
    let p = unsafe { &mut *PENDING.get() };
    if p.roots[..p.count].contains(&root) {
        return;
    }
    if p.count == p.roots.len() {
        finish();
    }
    let p = unsafe { &mut *PENDING.get() };
    p.roots[p.count] = root;
    p.count += 1;
}

/// The frame of page entry `entry`, which another CPU may still reach through its TLB, goes (as
/// memory::release lets an entry go) once every CPU has flushed: at `finish`. The mapping is
/// already gone (or changed) when it comes here, and `changed` was told first. With the table
/// full, the flush is done now, and it covers this entry too: its frame goes at once. Kept
/// instead, it would wait with nothing owed (`owed` is false after a flush) for the next flush
/// of some later entry: the first boot of phase 3 saw it as a frame N8.5 found free only after.
pub fn drop_later(entry: u64) {
    let p = unsafe { &mut *PENDING.get() };
    if p.held == p.entries.len() {
        finish();
        memory::drop_entry_now(entry);
        return;
    }
    p.entries[p.held] = entry;
    p.held += 1;
}

/// Whether a flush is owed (on every way out of the kernel: one load).
#[inline(always)]
pub fn owed() -> bool {
    unsafe { (*PENDING.get()).count != 0 }
}

/// The flush: each other CPU that runs one of the changed address spaces flushes its TLB, and
/// this one waits until all have; then the frames go. Under the big kernel lock, interrupts off.
#[inline(never)]
pub fn finish() {
    let p = unsafe { &mut *PENDING.get() };
    let roots = &p.roots[..p.count];
    let me = smp::this().index as usize;
    let mut asked = [0u64; smp::MAX_CPUS];
    for i in 0..smp::MAX_CPUS {
        let c = smp::cpu(i);
        if i == me || !c.online.load(Ordering::Acquire) || !roots.contains(&c.root) {
            continue;
        }
        asked[i] = c.flush_wanted.fetch_add(1, Ordering::AcqRel) + 1;
        apic::send_vector(c.apic_id, trap::FLUSH as u8);
    }
    for (i, &wanted) in asked.iter().enumerate() {
        if wanted != 0 {
            let c = smp::cpu(i);
            while c.flush_done.load(Ordering::Acquire) < wanted {
                core::hint::spin_loop();
            }
        }
    }
    let held = p.held;
    p.count = 0;
    p.held = 0;
    for &entry in &p.entries[..held] {
        memory::drop_entry_now(entry);
    }
}
