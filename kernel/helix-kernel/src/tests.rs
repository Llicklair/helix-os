//! The boot test of hitos N1 to N8 (docs/nucleo.md; N2 to N8 in tests2.rs to tests8.rs): each check says
//! PASS or FAIL on the serial port as `HELIX-KERNEL: N1.x ...`, and the last line is the
//! verdict. Any unexpected
//! exception stops the kernel on the spot (trap.rs), so getting to the end is part of it.

use alloc::alloc::{Layout, alloc, dealloc};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use helix_bootinfo::BootInfo;

use crate::arch::{self, EXIT_FAIL, EXIT_PASS};
use crate::memory::{self, PAGE, WRITABLE};
use crate::{heap, sched, trap};

const STRESS_ALLOCATIONS: u64 = 100_000;
const STRESS_SWITCHES: u64 = 10_000;

pub struct Report {
    failed: bool,
}

impl Report {
    /// Check `n` of hito `hito` ("N1", "N2"): a line on the serial port, which the screen shows
    /// too (screen.rs, mejora 14).
    pub fn check(&mut self, hito: &str, n: u32, name: &str, ok: bool, detail: core::fmt::Arguments) {
        kprintln!("HELIX-KERNEL: {hito}.{n} {name}: {} ({detail})", if ok { "PASS" } else { "FAIL" });
        self.failed |= !ok;
    }

    /// Whether a check has failed so far.
    pub fn failed(&self) -> bool {
        self.failed
    }
}

/// A small, fixed sequence of pseudo-random numbers (xorshift): every boot does the same.
struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

static SPINS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// Once N1 is done the spinners only sleep, and leave the CPU to N2's tasks.
static SPIN: AtomicBool = AtomicBool::new(true);

/// A thread that never gives the CPU up: only the timer can take it away.
extern "sysv64" fn spinner(i: u64) -> ! {
    while SPIN.load(Ordering::Relaxed) {
        SPINS[i as usize].fetch_add(1, Ordering::Relaxed);
        core::hint::spin_loop();
    }
    loop {
        sched::sleep(1_000_000);
    }
}

/// Sleeps `n` timer ticks; the other threads run meanwhile.
pub fn wait_ticks(n: u64) {
    let until = trap::TICKS.load(Ordering::Relaxed) + n;
    while trap::TICKS.load(Ordering::Relaxed) < until {
        sched::sleep(until - trap::TICKS.load(Ordering::Relaxed));
    }
}

pub fn run(info: &BootInfo) -> ! {
    let mut r = Report { failed: false };
    // Mejora 7: a boot of the chain of one writable disk (kernel/m7.sh) tests only that.
    if let Some(boot) = crate::tests_m7::chain_boot() {
        arch::enable_interrupts();
        crate::tests_m7::run(&mut r, boot);
        verdict(r)
    }
    // Mejora 8: a boot of the chain of snapshots (kernel/m8.sh) tests only that.
    if let Some(boot) = crate::tests_m8::chain_boot() {
        arch::enable_interrupts();
        crate::tests_m8::run(&mut r, boot);
        verdict(r)
    }
    // Hito N11: a boot of a disk the host changed (kernel/n11.sh) tests only that.
    if let Some(boot) = crate::tests11::changed_boot() {
        arch::enable_interrupts();
        crate::tests11::changed(&mut r, &boot);
        verdict(r)
    }
    // Hito N12: the boot of the screen, the keyboard and the mouse (kernel/n12.sh).
    if crate::tests_n12::boot() {
        arch::enable_interrupts();
        crate::tests_n12::run(&mut r);
        verdict(r)
    }
    // Hito N13: the boot of the desktop (kernel/n13.sh).
    if crate::tests_n13::boot() {
        arch::enable_interrupts();
        crate::tests_n13::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, C1: the boot of the windows of programs (kernel/c1.sh).
    if crate::tests_c1::boot() {
        arch::enable_interrupts();
        crate::tests_c1::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, O1: the boot of GNOME's applications (kernel/o1.sh).
    if crate::tests_o1::boot() {
        arch::enable_interrupts();
        crate::tests_o1::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, W2: the boot of the programs of Windows with windows (kernel/w2.sh).
    if crate::tests_w2::boot() {
        arch::enable_interrupts();
        crate::tests_w2::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, J1: the boot of Hélix's browser (kernel/j1.sh).
    if crate::tests_j1::boot() {
        arch::enable_interrupts();
        crate::tests_j1::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, X1: the boot of the programs of X11 (kernel/x1.sh).
    if crate::tests_x1::boot() {
        arch::enable_interrupts();
        crate::tests_x1::run(&mut r);
        verdict(r)
    }
    // Hito N15: the boot of the network (kernel/n15.sh).
    if crate::tests_n15::boot() {
        arch::enable_interrupts();
        crate::tests_n15::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, D5: the boot of USB's keyboard and mouse (kernel/d5.sh).
    if crate::tests_d5::boot() {
        arch::enable_interrupts();
        crate::tests_d5::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, D8: the boot of USB sticks (kernel/d8.sh).
    if crate::tests_d8::boot() {
        arch::enable_interrupts();
        crate::tests_d8::run_d8(&mut r);
        verdict(r)
    }
    // ampliacion.md, D6: the boot of a SATA disk on AHCI (kernel/d6.sh).
    if crate::tests_d6::boot() {
        arch::enable_interrupts();
        crate::tests_d6::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, R1: the boots of the network as a service (kernel/r1.sh).
    if let Some(boot) = crate::tests_r1::boot() {
        arch::enable_interrupts();
        crate::tests_r1::run(&mut r, boot);
        verdict(r)
    }
    // ampliacion.md, R2 and S2: the boots of the desktop's settings (kernel/r2.sh, kernel/s2.sh).
    if let Some(which) = crate::tests_settings::boot() {
        arch::enable_interrupts();
        crate::tests_settings::run(&mut r, &which);
        verdict(r)
    }
    // ampliacion.md, B1, L1 and U2: the system boot with their tests (b1.boot, l1.boot, u2.boot).
    if let Some(boot) = crate::tests_b1::boot() {
        arch::enable_interrupts();
        crate::tests_b1::run(&mut r, &boot);
        verdict(r)
    }
    if crate::tests_l1::boot() {
        arch::enable_interrupts();
        crate::tests_l1::run(&mut r);
        verdict(r)
    }
    if let Some(boot) = crate::tests_u2::boot() {
        arch::enable_interrupts();
        crate::tests_u2::run(&mut r, boot);
        verdict(r)
    }
    // ampliacion.md, F1 and T1: F1.2, F1.3 and T1.3 in the system boot (f1.boot, kernel/f1.sh).
    if let Some(boot) = crate::tests_f1::boot() {
        arch::enable_interrupts();
        crate::tests_f1::run(&mut r, boot);
        verdict(r)
    }
    // ampliacion.md, I1: the boots of the installer (kernel/i1.sh): before the system boot, because
    // its second boot's ESP has system.boot too, as an installed system's does.
    if let Some(boot) = crate::tests_i1::boot() {
        arch::enable_interrupts();
        crate::tests_i1::run(&mut r, boot);
        verdict(r)
    }
    // docs/nucleo.md, N21: the rescue, which the loader starts when no slot can boot: not a test,
    // and before the system boot, whose system.boot its boot partition has too.
    if crate::slots::rescue() {
        arch::enable_interrupts();
        crate::rescue::run();
    }
    // ampliacion.md, B1: the system boot (system.boot), the one a person uses: not a test.
    if crate::startup::boot() {
        arch::enable_interrupts();
        crate::startup::run();
    }
    // Not a test: lost wakeups, for development (kernel/wakes.sh).
    if crate::wakes::boot() {
        arch::enable_interrupts();
        crate::wakes::run();
    }
    // Not a test: the system, for a person to look at and use (kernel/preview.sh).
    if crate::preview::boot() {
        arch::enable_interrupts();
        crate::preview::run();
    }
    // ampliacion.md, A1: the boots of installed programs (kernel/a1.sh).
    if let Some(boot) = crate::tests_a1::boot() {
        arch::enable_interrupts();
        crate::tests_a1::run(&mut r, boot);
        verdict(r)
    }
    // ampliacion.md, A3: the boot of installing programs of Ubuntu (kernel/a3.sh).
    if crate::tests_a3::boot() {
        arch::enable_interrupts();
        crate::tests_a3::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, U1: the boots of users and the login (kernel/u1.sh).
    if let Some(boot) = crate::tests_u1::boot() {
        arch::enable_interrupts();
        crate::tests_u1::run(&mut r, boot);
        verdict(r)
    }
    // ampliacion.md, V1: the boots of the data volume, /home (kernel/v1.sh).
    if let Some(boot) = crate::tests_v1::boot() {
        arch::enable_interrupts();
        crate::tests_v1::run(&mut r, boot);
        verdict(r)
    }
    // ampliacion.md, D7: the boot of the PS/2 keyboard (kernel/d7.sh).
    if crate::tests_d7::boot() {
        arch::enable_interrupts();
        crate::tests_d7::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, E1: the boots of powering off and rebooting (kernel/e1.sh).
    if crate::tests_e1::boot() {
        arch::enable_interrupts();
        crate::tests_e1::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, K1: the boot of the terminal on the screen (kernel/k1.sh).
    if crate::tests_k1::boot() {
        arch::enable_interrupts();
        crate::tests_k1::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, the second batch: one order, on Hélix and on Linux (kernel/both.sh).
    if crate::tests_both::boot() {
        arch::enable_interrupts();
        crate::tests_both::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, P1: the boot of the person's channel (kernel/p1.sh).
    if crate::tests_p1::boot() {
        arch::enable_interrupts();
        crate::tests_p1::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, D4: the boot of sound (kernel/d4.sh).
    if crate::tests_d4::boot() {
        arch::enable_interrupts();
        crate::tests_d4::run(&mut r);
        verdict(r)
    }
    // Hito N16: the boot of a driver of Linux, untouched (kernel/n16.sh).
    if crate::tests_n16::boot() {
        arch::enable_interrupts();
        crate::tests_n16::run(&mut r);
        verdict(r)
    }
    // Hito N17: the boot of a driver of Windows, untouched (kernel/n17.sh).
    if crate::tests_n17::boot() {
        arch::enable_interrupts();
        crate::tests_n17::run(&mut r);
        verdict(r)
    }
    // Hito N18: the boot of the unification, two foreign drivers and two programs (kernel/n18.sh).
    if crate::tests_n18::boot() {
        arch::enable_interrupts();
        crate::tests_n18::run(&mut r);
        verdict(r)
    }
    // ampliacion.md, H1: the boot of sound on HD Audio (kernel/h1.sh).
    if crate::tests_h1::boot() {
        arch::enable_interrupts();
        crate::tests_h1::run(&mut r);
        verdict(r)
    }
    // Mejora 14: the boot of the internal disks (kernel/m14.sh) tests only those.
    if crate::tests_m14::disks_boot() {
        arch::enable_interrupts();
        crate::tests_m14::disks(&mut r);
        verdict(r)
    }
    // Mejora 11: the boot of a disk that can be written (kernel/m11.sh) tests only its C3.
    if crate::tests_m11::written_boot() {
        arch::enable_interrupts();
        crate::tests_m11::written(&mut r);
        verdict(r)
    }
    let (free, total) = memory::frame_counts();
    r.check(
        "N1",
        1,
        "boot",
        true,
        format_args!(
            "own UEFI loader, out of the firmware, serial; kernel at {:#x}, {} segments",
            info.segments[0].virt, info.segment_count
        ),
    );

    // --- N1.2 memory
    let frames_ok = frames(&mut Random(0x9e37_79b9_7f4a_7c15));
    let pages_ok = pages();
    let heap_ok = heap_blocks(&mut Random(0xdead_beef_cafe_f00d));
    r.check("N1", 2, "memory", frames_ok && pages_ok && heap_ok, format_args!(
        "{} MiB in {total} frames, {free} free; own page tables at {:#x}, physical memory mapped up to {} GiB; frames {}, pages {}, heap {}",
        total * PAGE / (1 << 20), memory::root(), memory::direct_end() >> 30,
        ok(frames_ok), ok(pages_ok), ok(heap_ok)));

    // --- N1.3 interrupts: a breakpoint comes back, and the timer beats.
    arch::breakpoint();
    let breakpoints = trap::BREAKPOINTS.load(Ordering::Relaxed);
    arch::enable_interrupts();
    let t0 = trap::TICKS.load(Ordering::Relaxed);
    wait_ticks(100);
    let t1 = trap::TICKS.load(Ordering::Relaxed);
    r.check(
        "N1",
        3,
        "interrupts",
        breakpoints == 1 && t1 >= t0 + 100,
        format_args!("breakpoint handled and returned: {breakpoints}; timer ticks {t0} -> {t1}"),
    );

    // --- N1.4 preemption: two threads that never yield both move.
    sched::spawn_kernel("spinner 1", spinner, 0, false).expect("no kernel stack for a thread");
    sched::spawn_kernel("spinner 2", spinner, 1, false).expect("no kernel stack for a thread");
    wait_ticks(60);
    let a = [SPINS[0].load(Ordering::Relaxed), SPINS[1].load(Ordering::Relaxed)];
    wait_ticks(60);
    let b = [SPINS[0].load(Ordering::Relaxed), SPINS[1].load(Ordering::Relaxed)];
    let moving = a[0] > 0 && a[1] > 0 && b[0] > a[0] && b[1] > a[1];
    r.check(
        "N1",
        4,
        "preemption",
        moving,
        format_args!(
            "thread 1: {} -> {} spins, thread 2: {} -> {}; {} switches",
            a[0],
            b[0],
            a[1],
            b[1],
            sched::switches()
        ),
    );

    // --- N1.5 health: allocations and frees under preemption, many switches, nothing lost.
    let (frames_before, _) = memory::frame_counts();
    let heap_before = heap::free_bytes();
    let switches_before = sched::switches();
    let verified = stress(&mut Random(0x0123_4567_89ab_cdef));
    kprintln!(
        "HELIX-KERNEL: health: allocations done at tick {}, {} switches so far",
        trap::TICKS.load(Ordering::Relaxed),
        sched::switches() - switches_before
    );
    while sched::switches() < switches_before + STRESS_SWITCHES {
        sched::sleep(1);
    }
    let (frames_after, _) = memory::frame_counts();
    let heap_after = heap::free_bytes();
    let switched = sched::switches() - switches_before;
    r.check("N1", 5, "health", verified && frames_after == frames_before && heap_after == heap_before, format_args!(
        "{STRESS_ALLOCATIONS} verified allocations and frees: {}; {switched} context switches; free frames {frames_before} -> {frames_after}, free heap {heap_before} -> {heap_after} bytes; no unexpected exception",
        ok(verified)));

    // --- N1.6 is counted outside (kernel/run.sh): lines of code, and no dependencies.

    cpus_started(&mut r);

    SPIN.store(false, Ordering::Relaxed);
    // Mejora 14: the PC's boot (kernel/real.sh), what P1 to P6 ask after N1, and nothing else.
    if let Some(boot) = crate::tests_m14::real_boot() {
        crate::tests_m14::real(&mut r, &boot);
        verdict(r)
    }
    // A run for one hito while it is built (kernel/run.sh with ONLY=N10, N11, M9, M10, M11, M12 or SYS (the
    // system, docs/ampliacion.md), a
    // boot file `only`): the disk, then that hito alone (for M11, after N11's checks, its C4). It
    // is never a pass.
    if let Some((only, _)) = crate::files::get("only") {
        let sys = only.starts_with(b"SYS");
        // Mejora 13 (kernel/m13.sh with ONLY=M13): N8's threads four times, then S2 to S4.
        let m13 = only.starts_with(b"M13");
        let (n11, m9, m10, m11, m12) = (
            only.starts_with(b"N11"),
            only.starts_with(b"M9"),
            only.starts_with(b"M10"),
            only.starts_with(b"M11"),
            only.starts_with(b"M12"),
        );
        let which = if n11 {
            "N11"
        } else if m9 {
            "M9"
        } else if m10 {
            "M10"
        } else if m11 {
            "M11"
        } else if m12 {
            "M12"
        } else if m13 {
            "M13"
        } else if sys {
            "SYS"
        } else {
            "N10"
        };
        kprintln!("HELIX-KERNEL: only {which} (a run while it is built)");
        match crate::storage::start() {
            Ok(()) if n11 => crate::tests11::run(&mut r),
            Ok(()) if m9 => crate::tests_m9::run(&mut r),
            Ok(()) if m10 => crate::tests_m10::run(&mut r),
            Ok(()) if m11 => {
                let n11 = n11_passed(&mut r);
                crate::tests_m11::run(&mut r, n11)
            }
            Ok(()) if m12 => crate::tests_m12::run(&mut r),
            Ok(()) if m13 => {
                for _ in 0..4 {
                    crate::tests8::run(&mut r);
                }
                crate::tests_m13::run(&mut r);
            }
            Ok(()) if sys => crate::tests_sys::run(&mut r),
            Ok(()) => crate::tests10::run(&mut r),
            Err(why) => kprintln!("HELIX-KERNEL: the disk did not start: {why}"),
        }
        kprintln!("HELIX-KERNEL: ONLY {}", if r.failed { "FAIL" } else { "DONE" });
        arch::exit(EXIT_FAIL);
    }
    crate::tests2::run(&mut r);
    cpus_ran("after N2");
    registers_across_cpus();
    crate::tests3::run(&mut r);
    let waits = crate::tests_m13::lock_waits();
    crate::tests4::run(&mut r);
    crate::tests_m13::tell_lock_waits("during N4's test (its cases and the rest)", &waits);
    crate::tests5::run(&mut r);
    crate::tests6::run(&mut r);
    crate::tests7::run(&mut r);
    crate::tests8::run(&mut r);
    crate::tests9::run(&mut r);
    crate::tests10::run(&mut r);
    let n11 = n11_passed(&mut r);
    crate::tests_m9::run(&mut r);
    crate::tests_m10::run(&mut r);
    crate::tests_m11::run(&mut r, n11);
    crate::tests_m7::readonly(&mut r);
    crate::tests_m12::run(&mut r);
    crate::tests_m13::run(&mut r);
    cpus_ran("in the whole boot");
    // Mejora 14: on a boot from the stick, its driver writes nowhere but its results (P2).
    if crate::storage::on_stick() {
        crate::tests_m14::stick(&mut r);
        crate::tests_m14::keyboard(&mut r);
    }
    verdict(r)
}

/// Mejora 13, phase 2, while it is built (none of its criteria, and not part of the verdict):
/// which CPUs ran tasks so far, and how much. With more than one, every CPU should have.
fn cpus_ran(when: &str) {
    use core::fmt::Write;
    let mut line = alloc::string::String::new();
    let mut all = true;
    crate::smp::each(|c| {
        all &= c.to_task > 0 && c.user_ticks > 0;
        let _ = write!(
            line,
            "{}cpu {}: {} switches to a task, {} ticks in ring 3",
            if line.is_empty() { "" } else { "; " },
            c.index,
            c.to_task,
            c.user_ticks
        );
    });
    let verdict = if all { "PASS" } else { "FAIL" };
    kprintln!("HELIX-KERNEL: M13-dev tasks on every CPU, {when}: {verdict} ({line})");
}

/// Mejora 13, while it is built (no criterion, not part of the verdict): each task's x87, SSE and
/// AVX registers stay its own across many switches and CPUs. Eight `fpu-wide` tasks at once,
/// four with values of their own and four with the registers as at reset (the parts a save
/// marks as such, arch.rs), each checking after every one of its turns.
fn registers_across_cpus() {
    use core::fmt::Write;
    const SEEDS: [u64; 8] =
        [0x0123_4567_89ab_cdef, 0, 0xfedc_ba98_7654_3210, 0, 0x0f1e_2d3c_4b5a_6978, 0, 0x8796_a5b4_c3d2_e1f0, 0];
    let ids = SEEDS.map(|seed| {
        crate::task::spawn("fpu-wide", crate::programs::FPU_WIDE, seed, false, &[]).expect("fpu-wide starts")
    });
    while ids.iter().any(|&id| sched::running(id)) {
        sched::sleep(10);
    }
    let cpus = ids.map(sched::ran_on);
    let endings = ids.map(sched::wait);
    let wrong: u64 =
        endings.iter().map(|e| if let Some(sched::Ending::Exited(n)) = e { *n } else { u64::MAX / 16 }).sum();
    let mut line = alloc::string::String::new();
    for (i, mask) in cpus.iter().enumerate() {
        let _ = write!(line, "{}", if i == 0 { "" } else { " " });
        for c in 0..16 {
            if mask & 1 << c != 0 {
                let _ = write!(line, "{c}");
            }
        }
    }
    let online = {
        let mut n = 0;
        crate::smp::each(|_| n += 1);
        n
    };
    // With more than one CPU, at least one task has to have run on two of them.
    let moved = online == 1 || cpus.iter().any(|m| m.count_ones() > 1);
    let verdict = if wrong == 0 && moved { "PASS" } else { "FAIL" };
    kprintln!(
        "HELIX-KERNEL: M13-dev registers kept across CPUs: {verdict} (8 tasks at once, 4 with x87, SSE and AVX values of their own and 4 with them as at reset, 10000 turns each: {wrong} times not as left; the CPUs each ran on: {line})"
    );
}

/// Mejora 13, S1: every CPU of the MADT started at boot (smp::start) and said it was up, as it
/// should be, within the limit; with one CPU, nothing to start.
fn cpus_started(r: &mut Report) {
    let s = crate::smp::summary();
    let Some(listed) = s.listed else {
        r.check(
            "M13",
            1,
            "the CPUs start",
            false,
            format_args!("no MADT: the loader found no ACPI tables, or they are not as they should be"),
        );
        return;
    };
    let ids = crate::smp::Ids(&s.madt[..listed.min(crate::smp::MAX_CPUS)]);
    let others = s.cpus - 1;
    let fine = s.this_listed && s.left_out == 0 && s.stopped.is_none() && s.up == others && s.sound == others;
    if others == 0 {
        r.check(
            "M13",
            1,
            "the CPUs start",
            fine,
            format_args!(
                "{listed} CPU in the MADT (APIC id {ids}), cpu 0 (this one, APIC id {}, listed: {}): nothing to start",
                s.this,
                ok(s.this_listed)
            ),
        );
        return;
    }
    r.check("M13", 1, "the CPUs start", fine, format_args!(
        "{listed} CPUs in the MADT (APIC ids {ids}), cpu 0 (this one, APIC id {}, listed: {}), {} left out; {others} started with INIT, start-up, start-up from the loader's page below 1 MiB: {} said they were up, the slowest {} cycles after its first start-up (limit {} timer periods, ~2 s); {} of them found themselves in long mode on their own stack, GDT, task state and block, on the kernel's page tables, with CR4, EFER and XCR0 as cpu 0's{}{}",
        s.this, ok(s.this_listed), s.left_out, s.up, s.slowest, crate::smp::TO_SAY_UP, s.sound,
        if s.stopped.is_some() { "; stopped: " } else { "" }, s.stopped.unwrap_or("")));
}

/// Hito N11's checks of a normal boot, and whether they all passed (mejora 11, C4).
fn n11_passed(r: &mut Report) -> bool {
    let mut own = Report { failed: false };
    crate::tests11::run(&mut own);
    r.failed |= own.failed;
    !own.failed
}

fn verdict(r: Report) -> ! {
    let code = if r.failed { EXIT_FAIL } else { EXIT_PASS };
    kprintln!("HELIX-KERNEL: {}", if r.failed { "FAIL" } else { "PASS" });
    if crate::storage::on_stick() {
        // Mejora 14: all of it saved on the stick first (P2), said after without HELIX-, so
        // that the screen keeps what was saved. Then QEMU ends; a PC, which has no
        // isa-debug-exit, starts again (P1).
        match crate::storage::save_log() {
            Some(bytes) => {
                let (kept, dropped) = crate::log::kept();
                kprintln!(
                    "log: {bytes} bytes saved on the stick's third partition, of {kept} kept ({dropped} did not fit)"
                )
            }
            None => kprintln!("log: the stick's driver did not say it saved the log"),
        }
        arch::outl(0xf4, code);
        crate::power::reboot()
    }
    arch::exit(code)
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}

/// Every frame handed out once: tag each with its own address, check that no tag was
/// overwritten and that no address came twice, then give them all back.
fn frames(rng: &mut Random) -> bool {
    let (before, _) = memory::frame_counts();
    let n = (before / 4).min(20_000) as usize;
    let mut got: Vec<u64> = Vec::with_capacity(n);
    for _ in 0..n {
        let Some(f) = memory::alloc_frame() else { return false };
        let tag = f ^ rng.next();
        unsafe {
            (memory::virt(f) as *mut u64).write(f);
            (memory::virt(f + PAGE - 8) as *mut u64).write(tag);
        }
        got.push(f);
        got.push(tag);
    }
    let intact = got.chunks(2).all(|p| unsafe {
        (memory::virt(p[0]) as *const u64).read() == p[0]
            && (memory::virt(p[0] + PAGE - 8) as *const u64).read() == p[1]
    });
    let mut addrs: Vec<u64> = got.chunks(2).map(|p| p[0]).collect();
    addrs.sort_unstable();
    let unique = addrs.windows(2).all(|w| w[0] != w[1]);
    for f in addrs {
        memory::free_frame(f);
    }
    intact && unique && memory::frame_counts().0 == before
}

/// Map a fresh frame at an unused address, see it through both mappings, unmap it.
fn pages() -> bool {
    let root = memory::root();
    let at = 0xffff_d000_0000_0000;
    let Some(f) = memory::alloc_frame() else { return false };
    memory::map(root, at, f, WRITABLE);
    unsafe { (at as *mut u64).write_volatile(0x4845_4c49_5850_4147) };
    let seen = unsafe { (memory::virt(f) as *const u64).read_volatile() } == 0x4845_4c49_5850_4147;
    let translated = memory::translate(root, at + 0x123) == Some(f + 0x123);
    let unmapped = memory::unmap(root, at) == Some(f) && memory::translate(root, at).is_none();
    memory::free_frame(f);
    seen && translated && unmapped
}

/// Blocks that do not overlap: allocate many of random sizes, fill each with its own
/// pattern, check that they are disjoint and intact, free them, and the heap is whole again.
fn heap_blocks(rng: &mut Random) -> bool {
    let before = heap::free_bytes();
    let mut blocks: Vec<(usize, usize)> = Vec::with_capacity(1000);
    for i in 0..1000 {
        let size = 1 + (rng.next() % 4096) as usize;
        let p = unsafe { alloc(Layout::from_size_align(size, 16).unwrap()) };
        if p.is_null() {
            return false;
        }
        unsafe { core::ptr::write_bytes(p, i as u8, size) };
        blocks.push((p as usize, size));
    }
    let intact = blocks
        .iter()
        .enumerate()
        .all(|(i, &(p, size))| (0..size).all(|k| unsafe { *((p + k) as *const u8) } == i as u8));
    let mut sorted = blocks.clone();
    sorted.sort_unstable();
    let disjoint = sorted.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0);
    drop(sorted); // the heap has to be whole again below
    for (p, size) in blocks {
        unsafe { dealloc(p as *mut u8, Layout::from_size_align(size, 16).unwrap()) };
    }
    intact && disjoint && heap::free_bytes() == before
}

/// Random allocations and frees, up to 256 alive at once, each filled with a word of its
/// own (its number) and checked whole when freed, while the timer keeps switching threads.
fn stress(rng: &mut Random) -> bool {
    const LIVE: usize = 256;
    let mut live: [(usize, usize, u64); LIVE] = [(0, 0, 0); LIVE];
    let mut good = true;
    let layout = |words: usize| Layout::from_size_align(words * 8, 16).unwrap();
    let intact = |p: usize, words: usize, tag: u64| (0..words).all(|k| unsafe { *(p as *const u64).add(k) } == tag);
    for n in 0..STRESS_ALLOCATIONS {
        if n % 20_000 == 0 {
            kprintln!(
                "HELIX-KERNEL: health: {n} of {STRESS_ALLOCATIONS} allocations, tick {}",
                trap::TICKS.load(Ordering::Relaxed)
            );
        }
        let slot = (rng.next() % LIVE as u64) as usize;
        let (p, words, tag) = live[slot];
        if p != 0 {
            good &= intact(p, words, tag);
            unsafe { dealloc(p as *mut u8, layout(words)) };
        }
        let words = 1 + (rng.next() % 128) as usize; // 8 bytes to 1 KiB
        let tag = n ^ 0x4845_4c49_5800_0000;
        let q = unsafe { alloc(layout(words)) };
        if q.is_null() {
            return false;
        }
        for k in 0..words {
            unsafe { (q as *mut u64).add(k).write(tag) };
        }
        live[slot] = (q as usize, words, tag);
    }
    for (p, words, tag) in live {
        if p != 0 {
            good &= intact(p, words, tag);
            unsafe { dealloc(p as *mut u8, layout(words)) };
        }
    }
    good
}
