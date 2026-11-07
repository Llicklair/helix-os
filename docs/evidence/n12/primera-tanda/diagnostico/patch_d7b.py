# Diagnostic only (never committed), on top of patch_d7.py: a trace of linux-check's signals
# (kill, take, sigreturn), and in the dump what HANDLED holds in each task's memory.
K = "C:/Users/marcos/dev/helix-os-n5/kernel/"

def edit(path, old, new):
    p = K + path
    s = open(p, encoding="utf-8").read()
    assert s.count(old) == 1, (path, old[:60])
    open(p, "w", encoding="utf-8", newline="\n").write(s.replace(old, new))

edit("helix-kernel/src/signals.rs", """            Effect::Handle(action) => {
                if !push_frame(t, frame, sig, action, info, None) {
                    return Taken::Ended(SIGSEGV);
                }
""", """            Effect::Handle(action) => {
                let (id, name) = sched::current_task();
                let f0 = unsafe { &*frame };
                let (rip0, rsp0, v0, cs0) = (f0.rip, f0.rsp, f0.vector, f0.cs);
                if !push_frame(t, frame, sig, action, info, None) {
                    return Taken::Ended(SIGSEGV);
                }
                if name == "linux-check" {
                    kprintln!(
                        "DIAG: {id} takes {sig} at rip {rip0:#x} rsp {rsp0:#x} vector {v0:#x} cs {cs0:#x} cr3 {:#x} root {:#x}; the handler at rip {:#x} rsp {:#x}",
                        crate::arch::cr3(), sched::current_root(), unsafe { (*frame).rip }, unsafe { (*frame).rsp }
                    );
                }
""")
edit("helix-kernel/src/signals.rs", """    f.vector = 0; // not 0x80: back by iretq, which puts rcx and r11 back too
""", """    f.vector = 0; // not 0x80: back by iretq, which puts rcx and r11 back too
    if sched::current_name() == "linux-check" {
        kprintln!("DIAG: {} sigreturn to rip {:#x} rsp {:#x}", sched::current_task().0, f.rip, f.rsp);
    }
""")
edit("helix-kernel/src/signals.rs", """    match woken {
        Some(taker) => {""", """    if sched::current_name() == "linux-check" {
        kprintln!("DIAG: {me} sends {sig} to {pid}: taker {woken:?}, tick {}", crate::trap::TICKS.load(core::sync::atomic::Ordering::Relaxed));
    }
    match woken {
        Some(taker) => {""")
edit("helix-kernel/src/sched.rs", """            let sig = t.linux.as_deref().map(|l| (l.pid, l.signals.pending, l.signals.blocked));
""", """            let sig = t.linux.as_deref().map(|l| (l.pid, l.signals.pending, l.signals.blocked));
            if t.linux.is_some() && t.ending.is_none() {
                let handled = memory::translate(t.root, 0x5555_5560_a450);
                let value = handled.map(|p| unsafe { *(memory::virt(p) as *const u64) });
                kprintln!("DIAG: id {} root {:#x}: HANDLED at {handled:#x?} holds {value:?}; its rip maps to {:#x?}", t.id, t.root, memory::lookup(t.root, f.rip));
            }
""")
edit("helix-kernel/src/tests7.rs", """    let pauses: [&[u8]; 8] = [b"0", b"50000", b"200000", b"500000", b"1000000", b"2000000", b"5000000", b"20000000"];""",
     """    let pauses: [&[u8]; 8] = [b"0", b"50000", b"100000", b"200000", b"250000", b"300000", b"400000", b"500000"];""")
print("patched b")
