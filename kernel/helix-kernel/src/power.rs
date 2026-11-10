//! Powering off and rebooting (docs/ampliacion.md, E1), by ACPI: helix-boot gives the RSDP, and
//! from its tables the kernel takes the FADT's PM1 control registers and reset register, and the
//! two SLP_TYP values of the DSDT's \_S5 (the one thing of AML it reads: the package right after
//! the name). Powering off writes SLP_TYP with SLP_EN to PM1a (and PM1b); rebooting, the FADT's
//! reset register, or else 0xCF9 and the keyboard controller.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch;
use crate::memory;

static RSDP: AtomicU64 = AtomicU64::new(0);

/// Where helix-boot found the ACPI tables (0: none).
pub fn init(rsdp: u64) {
    RSDP.store(rsdp, Ordering::Relaxed);
}

fn byte(at: u64) -> u8 {
    unsafe { memory::virt(at).read_volatile() }
}
fn dword(at: u64) -> u32 {
    u32::from_le_bytes([byte(at), byte(at + 1), byte(at + 2), byte(at + 3)])
}
fn qword(at: u64) -> u64 {
    dword(at) as u64 | (dword(at + 4) as u64) << 32
}
fn signature(at: u64, s: &[u8; 4]) -> bool {
    (0..4).all(|i| byte(at + i as u64) == s[i])
}

/// What the tables say about powering off and rebooting.
#[derive(Debug, Clone, Copy, Default)]
pub struct Power {
    pub pm1a: u16,
    pub pm1b: u16,
    /// \_S5's SLP_TYPa and SLP_TYPb.
    pub slp: Option<(u16, u16)>,
    /// The reset register: its address space (0 memory, 1 I/O), its address, and its value.
    pub reset: Option<(u8, u64, u8)>,
}

/// The table with signature `s`, from the RSDT or the XSDT.
fn table(s: &[u8; 4]) -> Option<u64> {
    let rsdp = RSDP.load(Ordering::Relaxed);
    if rsdp == 0 || (0..8).any(|i| byte(rsdp + i) != b"RSD PTR "[i as usize]) {
        return None;
    }
    let (root, wide) = if byte(rsdp + 15) >= 2 && qword(rsdp + 24) != 0 {
        (qword(rsdp + 24), true)
    } else {
        (dword(rsdp + 16) as u64, false)
    };
    let length = dword(root + 4) as u64;
    let size = if wide { 8 } else { 4 };
    (0..(length.saturating_sub(36)) / size).map(|i| root + 36 + i * size).find_map(|at| {
        let t = if wide { qword(at) } else { dword(at) as u64 };
        signature(t, s).then_some(t)
    })
}

/// \_S5's two values: the package after the name, its first two elements (BytePrefix n, Zero,
/// One or Ones).
fn sleep_type(dsdt: u64) -> Option<(u16, u16)> {
    let length = dword(dsdt + 4) as u64;
    let at = (dsdt + 36..dsdt + length.saturating_sub(4)).find(|&a| signature(a, b"_S5_"))?;
    let mut p = at + 4;
    if byte(p) != 0x12 {
        return None; // not a PackageOp
    }
    p += 1;
    p += 1 + (byte(p) >> 6) as u64; // its PkgLength
    p += 1; // NumElements
    let mut element = || {
        let v = match byte(p) {
            0x0a => {
                p += 1;
                byte(p) as u16
            }
            0x00 => 0,
            0x01 => 1,
            0xff => 0xff,
            _ => return None,
        };
        p += 1;
        Some(v)
    };
    Some((element()?, element()?))
}

/// What the tables say, if there are tables.
pub fn power() -> Option<Power> {
    let fadt = table(b"FACP")?;
    let length = dword(fadt + 4) as u64;
    let dsdt = if length >= 148 && qword(fadt + 140) != 0 { qword(fadt + 140) } else { dword(fadt + 40) as u64 };
    let supports_reset = dword(fadt + 112) & (1 << 10) != 0;
    Some(Power {
        pm1a: dword(fadt + 64) as u16,
        pm1b: dword(fadt + 68) as u16,
        slp: (dsdt != 0 && signature(dsdt, b"DSDT")).then(|| sleep_type(dsdt)).flatten(),
        reset: (supports_reset && length >= 129).then(|| (byte(fadt + 116), qword(fadt + 120), byte(fadt + 128))),
    })
}

fn outw(port: u16, value: u16) {
    unsafe { core::arch::asm!("out dx, ax", in("dx") port, in("ax") value) };
}

fn stop() -> ! {
    loop {
        arch::disable_interrupts();
        arch::halt();
    }
}

/// The machine powers off (ACPI S5); if it cannot, the kernel stops here. The other CPUs stop
/// first (mejora 13), here and in `reboot` and `halt`.
pub fn power_off() -> ! {
    arch::disable_interrupts();
    crate::smp::stop_others();
    let p = power().unwrap_or_default();
    match p.slp {
        Some((a, b)) if p.pm1a != 0 => {
            kprintln!("HELIX-KERNEL: power: off (ACPI S5: PM1a_CNT {:#x}, SLP_TYP {a}/{b})", p.pm1a);
            outw(p.pm1a, a << 10 | 1 << 13);
            if p.pm1b != 0 {
                outw(p.pm1b, b << 10 | 1 << 13);
            }
        }
        _ => kprintln!("HELIX-KERNEL: power: no ACPI way to power off ({p:?}); the kernel stops"),
    }
    stop()
}

/// The machine starts again: the FADT's reset register, else 0xCF9, else the keyboard
/// controller's reset line.
pub fn reboot() -> ! {
    arch::disable_interrupts();
    crate::smp::stop_others();
    let p = power().unwrap_or_default();
    kprintln!("HELIX-KERNEL: power: reboot (reset register {:?})", p.reset);
    match p.reset {
        Some((1, port, value)) => arch::outb(port as u16, value),
        Some((0, at, value)) => unsafe { memory::virt(at).write_volatile(value) },
        _ => {}
    }
    arch::outb(0xcf9, 0x06);
    arch::outb(0x64, 0xfe);
    stop()
}

/// The kernel stops (LINUX_REBOOT_CMD_HALT): the machine stays on.
pub fn halt() -> ! {
    arch::disable_interrupts();
    crate::smp::stop_others();
    kprintln!("HELIX-KERNEL: power: halted");
    stop()
}
