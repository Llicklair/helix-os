# Diagnostic only (never committed), on top of patch_d7.py (on a clean tree): an in-memory ring
# of linux-check's traps (in and out), kill, take and sigreturn, kept only in each run's first
# 3000 ticks and printed by the watchdog. Nothing is printed while it runs.
K = "C:/Users/marcos/dev/helix-os-n5/kernel/"

def edit(path, old, new):
    p = K + path
    s = open(p, encoding="utf-8").read()
    assert s.count(old) == 1, (path, old[:60])
    open(p, "w", encoding="utf-8", newline="\n").write(s.replace(old, new))

edit("helix-kernel/src/sched.rs", "/// DIAG (never committed): every thread, as the scheduler sees it.\n",
'''/// DIAG (never committed): the last events of linux-check's tasks, in each run's first ticks.
const RING_LEN: usize = 6000;
static RING: Global<([[u64; 6]; RING_LEN], usize)> = Global::new(([[0; 6]; RING_LEN], 0));
pub static RUN_START: AtomicU64 = AtomicU64::new(u64::MAX);

/// A new run: the ring starts again.
pub fn ring_start() {
    without_interrupts(|| unsafe {
        (*RING.get()).1 = 0;
        RUN_START.store(TICKS.load(Ordering::Relaxed), Ordering::Relaxed);
    })
}

#[inline(always)]
pub fn note(kind: u64, a: u64, b: u64, c: u64) {
    let Some(t) = (unsafe { (*SCHED.get()).as_ref() }).and_then(|s| s.slots[s.current].as_ref()) else { return };
    if t.name != "linux-check" {
        return;
    }
    let now = TICKS.load(Ordering::Relaxed);
    if now.wrapping_sub(RUN_START.load(Ordering::Relaxed)) > 3000 {
        return;
    }
    let r = unsafe { &mut *RING.get() };
    if r.1 < RING_LEN {
        let flags = t.signal_ready as u64 | (t.restarting as u64) << 1 | (t.wake_at != 0) as u64 * 4 | (t.blocked_on.is_some() as u64) << 3;
        r.0[r.1] = [kind | flags << 16, t.id, now, a, b, c];
        r.1 += 1;
    }
}

pub fn dump_ring() {
    let r = unsafe { &*RING.get() };
    kprintln!("DIAG: the ring has {} events (kind | flags<<16: 1 signal_ready, 2 restarting, 4 asleep, 8 blocked)", r.1);
    for k in 0..r.1 {
        let e = r.0[k];
        kprintln!("DIAG: ring {k}: kind {} flags {} id {} tick {} {:#x} {:#x} {:#x}", e[0] & 0xffff, e[0] >> 16, e[1], e[2], e[3], e[4], e[5]);
    }
}

/// DIAG (never committed): every thread, as the scheduler sees it.
''')
edit("helix-kernel/src/sched.rs", """            let sig = t.linux.as_deref().map(|l| (l.pid, l.signals.pending, l.signals.blocked));
""", """            let sig = t.linux.as_deref().map(|l| (l.pid, l.signals.pending, l.signals.blocked));
            if t.linux.is_some() && t.ending.is_none() {
                let handled = memory::translate(t.root, 0x5555_5560_a450);
                let value = handled.map(|p| unsafe { *(memory::virt(p) as *const u64) });
                kprintln!("DIAG: id {} root {:#x}: HANDLED at {handled:x?} holds {value:?}", t.id, t.root);
            }
""")
# trap.rs: the way in and out of every trap.
edit("helix-kernel/src/trap.rs", """extern "sysv64" fn trap_entry(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };""", """extern "sysv64" fn trap_entry(frame: *mut TrapFrame) -> *mut TrapFrame {
    let (v, rip, rax) = unsafe { ((*frame).vector, (*frame).rip, (*frame).rax) };
    sched::note(v, rip, rax, unsafe { (*frame).rdi });
    let out = trap_inner(frame);
    let (v2, rip2, rax2) = unsafe { ((*out).vector, (*out).rip, (*out).rax) };
    sched::note(1000 + v, rip2, rax2, v2 | (out as u64) << 16);
    out
}

#[inline(always)]
fn trap_inner(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };""")
edit("helix-kernel/src/signals.rs", """    let from = sched::linux_of(me).and_then(|s| s.confinement.clone());
    let Some(t) = (pid as i64 > 0).then(|| sched::linux_of(pid)).flatten() else { return done(frame, -ESRCH) };
""", """    let from = sched::linux_of(me).and_then(|s| s.confinement.clone());
    sched::note(2000, pid, sig, sched::linux_of(pid).is_some() as u64);
    let Some(t) = (pid as i64 > 0).then(|| sched::linux_of(pid)).flatten() else { return done(frame, -ESRCH) };
""")
edit("helix-kernel/src/signals.rs", """    match woken {
        Some(taker) => {""", """    sched::note(2001, woken.unwrap_or(0), sig, 0);
    match woken {
        Some(taker) => {""")
edit("helix-kernel/src/signals.rs", """            Effect::Handle(action) => {
                if !push_frame(t, frame, sig, action, info, None) {
                    return Taken::Ended(SIGSEGV);
                }
""", """            Effect::Handle(action) => {
                let (rip0, v0) = unsafe { ((*frame).rip, (*frame).vector) };
                if !push_frame(t, frame, sig, action, info, None) {
                    return Taken::Ended(SIGSEGV);
                }
                sched::note(2002, sig as u64, rip0, v0);
""")
edit("helix-kernel/src/signals.rs", """    f.vector = 0; // not 0x80: back by iretq, which puts rcx and r11 back too
""", """    f.vector = 0; // not 0x80: back by iretq, which puts rcx and r11 back too
    sched::note(2003, f.rip, f.rsp, 0);
""")
edit("helix-kernel/src/tests7.rs", """            sched::dump();
""", """            sched::dump();
            if dumped == 0 {
                sched::dump_ring();
            }
""")
edit("helix-kernel/src/tests7.rs", """            let t0 = ticks();
            LAST.store(t0, Relaxed);
""", """            let t0 = ticks();
            LAST.store(t0, Relaxed);
            sched::ring_start();
""")
edit("helix-kernel/src/tests7.rs", """    let pauses: [&[u8]; 8] = [b"0", b"50000", b"200000", b"500000", b"1000000", b"2000000", b"5000000", b"20000000"];""",
     """    let pauses: [&[u8]; 8] = [b"0", b"50000", b"100000", b"200000", b"250000", b"300000", b"400000", b"500000"];""")
print("patched d")
