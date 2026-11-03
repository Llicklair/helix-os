//! The boot test of mejora 12 (docs/nucleo.md): every kernel stack is handed out zeroed. K1 (a
//! stack on frames that had data is all zeros), K2 (50 new processes of `abre 1000`, none slower
//! than twice their median), K3 (everything before it in this boot passed) and K4 (measured).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::memory::{self, KERNEL_STACK_PAGES, PAGE};
use crate::tests::Report;
use crate::tests_m7::{ok, sh, text};
use crate::tests_m11::cycles_of;
use crate::{arch, storage};

const NAMES: [&str; 4] = ["zeroed, even over data", "no slow commands", "the others as before", "measured"];

/// K2: the command, and how many times; each is a new process.
const ABRE: &str = "/usr/bin/linux-check abre 1000 /disk/dir/a.txt";
const TIMES: usize = 50;
/// K4: how many stacks are handed out at once to measure what one takes.
const STACKS: usize = 16;

/// K1: 4 free frames filled with 0xA5 and let go, then a kernel stack. The frame allocator
/// hands out the lowest free frame from where it last took one, so the stack gets those 4;
/// when they span two words of its bitmap, or a page table is made for the stack, it may not,
/// and it is tried again. (attempts, whether the stack got the 4, whether its pages are zeros)
fn over_data() -> (u32, bool, bool) {
    for attempt in 1..=8 {
        let (got, zero) = arch::without_interrupts(|| {
            let mut dirty = Vec::new();
            for _ in 0..KERNEL_STACK_PAGES {
                let Some(frame) = memory::alloc_frame() else { break };
                unsafe { core::ptr::write_bytes(memory::virt(frame), 0xa5, PAGE as usize) };
                dirty.push(frame);
            }
            dirty.iter().copied().for_each(memory::free_frame);
            let Some((slot, top)) = memory::alloc_kernel_stack() else { return (0, false) };
            let (mut got, mut zero) = (0, true);
            for p in 1..=KERNEL_STACK_PAGES {
                let at = top - p * PAGE;
                if memory::page(memory::root(), at).is_some_and(|(frame, _)| dirty.contains(&frame)) {
                    got += 1;
                }
                let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, PAGE as usize) };
                zero &= bytes.iter().all(|&b| b == 0);
            }
            memory::free_kernel_stack(slot);
            (got, zero)
        });
        if got == KERNEL_STACK_PAGES {
            return (attempt, true, zero);
        }
    }
    (8, false, false)
}

/// K4: the cycles handing out one kernel stack takes, zeroing it, of `STACKS` taken at once.
/// (cycles each, how many were taken)
fn stack_cycles() -> (u64, usize) {
    arch::without_interrupts(|| {
        let mut taken = Vec::with_capacity(STACKS);
        let t0 = arch::cycles();
        for _ in 0..STACKS {
            match memory::alloc_kernel_stack() {
                Some(stack) => taken.push(stack),
                None => break,
            }
        }
        let t = arch::cycles() - t0;
        let n = taken.len();
        taken.into_iter().for_each(|(slot, _)| memory::free_kernel_stack(slot));
        (if n == 0 { 0 } else { t / n as u64 }, n)
    })
}

pub fn run(r: &mut Report) {
    let before = r.failed();
    let (attempts, got, zero) = over_data();
    r.check("M12", 1, NAMES[0], got && zero, format_args!(
        "4 free frames filled with 0xA5 and let go, then a kernel stack: it got those 4 ({}), in {attempts} attempt(s); its {} KiB are zeros ({})",
        ok(got), KERNEL_STACK_PAGES * PAGE / 1024, ok(zero)));
    let (median, worst) = if storage::started() {
        let mut each = Vec::with_capacity(TIMES);
        let mut all = true;
        for _ in 0..TIMES {
            let ran = sh(ABRE);
            let said = text(&ran.stdout);
            all &= ran.code() == 0 && said.contains("1000 of 1000 times");
            each.push(cycles_of(said));
        }
        let mut sorted = each.clone();
        sorted.sort_unstable();
        let (median, worst) = (sorted[TIMES / 2], sorted[TIMES - 1]);
        let mut list = String::new();
        for c in &each {
            let _ = write!(list, " {c}");
        }
        let fine = all && median > 0 && worst <= 2 * median;
        r.check("M12", 2, NAMES[1], fine, format_args!(
            "`{ABRE}` {TIMES} times, each a new process, all opened and read 1000 of 1000 times ({}): median {median}, the worst {worst} cycles each, at most twice the median ({}); each:{list}",
            ok(all), ok(worst <= 2 * median)));
        (median, worst)
    } else {
        r.check("M12", 2, NAMES[1], false, format_args!("the disk did not start (N5)"));
        (0, 0)
    };
    r.check(
        "M12",
        3,
        NAMES[2],
        !before,
        format_args!("everything before mejora 12 in this boot passed ({})", ok(!before)),
    );
    let (cycles, n) = stack_cycles();
    r.check("M12", 4, NAMES[3], cycles > 0 && median > 0, format_args!(
        "handing out a kernel stack, zeroed: {cycles} cycles each ({n} at once); `abre` (K2): median {median}, the worst {worst} cycles each"));
}
