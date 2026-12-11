//! PCI (docs/nucleo.md, hito N5): the kernel finds the devices and hands each to its
//! driver, a task, by a capability (ipc::DEVICE). It knows nothing of what a device does. It
//! reads the configuration space the PCI standard defines, sizes the memory ranges (BARs) the
//! firmware gave each device, maps them into the driver's address space, and gives the
//! driver pages for DMA whose physical addresses it is told.
//!
//! When a driver ends, its device's bus mastering is turned off, so that the device stops
//! reaching memory. The pages it had for DMA are not freed with it: the device may have been
//! writing to them. They are let go when the next holder of the device asks for pages of its
//! own, which a driver does once it has reset its device.
//!
//! Without an IOMMU, a device can reach any memory: a driver is isolated by the processor,
//! not on the bus (said in docs/nucleo.md).

use alloc::vec::Vec;

use crate::arch::{self, Global, without_interrupts};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, SHARED, UNCACHED, USER, USER_END, WRITABLE};
use crate::sched;

const ADDRESS: u16 = 0xcf8;
const DATA: u16 = 0xcfc;
const COMMAND: u8 = 0x04;
const MEMORY_SPACE: u32 = 1 << 1;
const BUS_MASTER: u32 = 1 << 2;
/// The largest range of registers a driver gets mapped.
const MAX_BAR: u64 = 16 << 20;
/// The most pages for DMA one call gives.
pub const MAX_DMA_PAGES: u64 = 64;
/// Hito N16: in `dma`'s count of pages, asks for them as one run of frames, below 4 GiB.
pub const CONTIGUOUS: u64 = 1 << 63;
/// ampliacion.md, D7: the PC's i8042 keyboard controller, not a PCI device: a device
/// capability with this number gives its two ports (syscall.rs, PORT_IN and PORT_OUT), and
/// nothing else (no registers to map, no DMA).
pub const LEGACY_I8042: u16 = 0xff00;

/// Whether an i8042 controller is there: its status port does not float at 0xff.
pub fn i8042_present() -> bool {
    crate::arch::inb(0x64) != 0xff
}

pub struct Device {
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
    pub vendor: u16,
    pub device: u16,
    /// Its class code: class, subclass and programming interface (ampliacion.md, D1: an NVMe
    /// controller is 01 08 02, whoever made it).
    pub class: [u8; 3],
    /// Each memory BAR: (physical address, size); (0, 0) for none or an I/O one.
    pub bars: [(u64, u64); 6],
    /// The frames given for its DMA, and the task each was given to.
    dma: Vec<(u64, u64)>,
}

static DEVICES: Global<Vec<Device>> = Global::new(Vec::new());

fn address(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    1 << 31 | (bus as u32) << 16 | (slot as u32) << 11 | (function as u32) << 8 | (offset as u32 & 0xfc)
}

fn read(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    without_interrupts(|| {
        arch::outl(ADDRESS, address(bus, slot, function, offset));
        arch::inl(DATA)
    })
}

fn write(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    without_interrupts(|| {
        arch::outl(ADDRESS, address(bus, slot, function, offset));
        arch::outl(DATA, value);
    })
}

/// The memory BARs of a general device (header type 0), sized the standard way: all ones
/// written, what sticks read back, the old value put back, with decoding off meanwhile.
fn bars(bus: u8, slot: u8, function: u8) -> [(u64, u64); 6] {
    let mut out = [(0, 0); 6];
    let command = read(bus, slot, function, COMMAND);
    write(bus, slot, function, COMMAND, command & !0x3 & 0xffff);
    let mut i = 0;
    while i < 6 {
        let offset = 0x10 + 4 * i as u8;
        let low = read(bus, slot, function, offset);
        if low & 1 != 0 {
            i += 1; // I/O space: not for drivers here
            continue;
        }
        let wide = (low >> 1) & 3 == 2;
        write(bus, slot, function, offset, u32::MAX);
        let mask_low = read(bus, slot, function, offset);
        write(bus, slot, function, offset, low);
        let (mut base, mut mask) = ((low & !0xf) as u64, (mask_low & !0xf) as u64 | 0xffff_ffff_0000_0000);
        if wide && i < 5 {
            let high = read(bus, slot, function, offset + 4);
            write(bus, slot, function, offset + 4, u32::MAX);
            let mask_high = read(bus, slot, function, offset + 4);
            write(bus, slot, function, offset + 4, high);
            base |= (high as u64) << 32;
            mask = mask & 0xffff_ffff | (mask_high as u64) << 32;
        }
        if mask_low != 0 {
            out[i] = (base, (!mask).wrapping_add(1));
        }
        i += if wide { 2 } else { 1 };
    }
    write(bus, slot, function, COMMAND, command & 0xffff);
    out
}

/// Finds every device on every bus (once).
pub fn init() {
    if !devices().is_empty() {
        return;
    }
    let mut found = Vec::new();
    for bus in 0..=255u8 {
        for slot in 0..32u8 {
            for function in 0..8u8 {
                let id = read(bus, slot, function, 0);
                if id & 0xffff == 0xffff {
                    if function == 0 {
                        break;
                    }
                    continue;
                }
                let header = (read(bus, slot, function, 0x0c) >> 16) & 0xff;
                let class = read(bus, slot, function, 0x08);
                let bars = if header & 0x7f == 0 { bars(bus, slot, function) } else { [(0, 0); 6] };
                found.push(Device {
                    bus,
                    slot,
                    function,
                    vendor: id as u16,
                    device: (id >> 16) as u16,
                    class: [(class >> 24) as u8, (class >> 16) as u8, (class >> 8) as u8],
                    bars,
                    dma: Vec::new(),
                });
                if function == 0 && header & 0x80 == 0 {
                    break; // not a multi-function device
                }
            }
        }
    }
    without_interrupts(|| unsafe { *DEVICES.get() = found });
}

fn devices() -> &'static mut Vec<Device> {
    unsafe { &mut *DEVICES.get() }
}

/// The number of the first device with this vendor and device id.
pub fn find(vendor: u16, device: u16) -> Option<u16> {
    devices().iter().position(|d| d.vendor == vendor && d.device == device).map(|i| i as u16)
}

/// The number of the first device of this class code (class, subclass and interface).
pub fn find_class(class: [u8; 3]) -> Option<u16> {
    devices().iter().position(|d| d.class == class).map(|i| i as u16)
}

/// The numbers of every device with this vendor and device id, in the bus's order (hito N12:
/// a keyboard and a tablet of virtio share theirs).
pub fn find_all(vendor: u16, device: u16) -> alloc::vec::Vec<u16> {
    (0..devices().len() as u16)
        .filter(|&i| devices()[i as usize].vendor == vendor && devices()[i as usize].device == device)
        .collect()
}

/// The numbers of every device of this class code, in the bus's order (ampliacion.md, D5: every
/// xHCI controller).
pub fn find_all_class(class: [u8; 3]) -> alloc::vec::Vec<u16> {
    (0..devices().len() as u16).filter(|&i| devices()[i as usize].class == class).collect()
}

pub fn get(n: u16) -> Option<&'static Device> {
    devices().get(n as usize).map(|d| &*d)
}

pub fn count() -> usize {
    devices().len()
}

/// The device's whole configuration space (256 bytes), as the PCI standard lays it out.
pub fn config(n: u16, out: &mut [u8; 256]) -> bool {
    let Some(d) = get(n) else { return false };
    for i in 0..64 {
        out[i * 4..i * 4 + 4].copy_from_slice(&read(d.bus, d.slot, d.function, (i * 4) as u8).to_le_bytes());
    }
    true
}

/// Maps BAR `bar` of device `n` into the address space `root` at `at`, uncached, for ring
/// 3 to read and write and never to run, and turns on the device's memory decoding and bus
/// mastering. Says its size; `None` if there is no such BAR or the place is not free.
pub fn map_bar(n: u16, bar: u64, root: u64, at: u64) -> Option<u64> {
    let d = get(n)?;
    let (phys, size) = *d.bars.get(bar as usize)?;
    if size == 0 || size > MAX_BAR || at % PAGE != 0 || at.checked_add(size)? > USER_END || at < PAGE {
        return None;
    }
    let pages = size.div_ceil(PAGE);
    if (0..pages).any(|p| memory::page(root, at + p * PAGE).is_some()) {
        return None;
    }
    // Hito N16: a window is mapped by whole pages, so a window of less than a page brings the rest
    // of its page with it. If another device has registers there, its driver would reach them
    // (the RTL8139's window is 256 bytes): refused, and said, rather than given.
    let (first, end) = (phys & !(PAGE - 1), (phys + size).next_multiple_of(PAGE));
    let shared =
        devices().iter().enumerate().filter(|&(m, _)| m != n as usize).find_map(|(_, other)| {
            other.bars.iter().find(|&&(b, s)| s != 0 && b < end && b + s > first).map(|_| other)
        });
    if let Some(other) = shared {
        kprintln!(
            "HELIX-KERNEL: pci: {:04x}:{:04x}'s BAR {bar} ({phys:#x}, {size} bytes) shares its page with {:04x}:{:04x}'s registers: not mapped",
            d.vendor,
            d.device,
            other.vendor,
            other.device
        );
        return None;
    }
    for p in 0..pages {
        memory::map(root, at + p * PAGE, phys + p * PAGE, USER | WRITABLE | NO_EXECUTE | UNCACHED | BORROWED);
    }
    let command = read(d.bus, d.slot, d.function, COMMAND);
    write(d.bus, d.slot, d.function, COMMAND, (command | MEMORY_SPACE | BUS_MASTER) & 0xffff);
    Some(size)
}

/// `pages` fresh frames for the DMA of device `n`, mapped in `root` at `at` for task
/// `owner`, their physical addresses in `phys`. The frames given to earlier holders of the
/// device that have ended are let go first.
pub fn dma(n: u16, owner: u64, root: u64, at: u64, pages: u64, phys: &mut Vec<u64>) -> bool {
    // Hito N16: with CONTIGUOUS, the pages are one run of frames, below 4 GiB (memory::alloc_run).
    let contiguous = pages & CONTIGUOUS != 0;
    let pages = pages & !CONTIGUOUS;
    let Some(d) = devices().get_mut(n as usize) else { return false };
    if pages == 0 || pages > MAX_DMA_PAGES || at % PAGE != 0 || at < PAGE {
        return false;
    }
    let Some(end) = at.checked_add(pages * PAGE).filter(|&e| e <= USER_END) else { return false };
    if (at..end).step_by(PAGE as usize).any(|a| memory::page(root, a).is_some()) {
        return false;
    }
    d.dma.retain(|&(holder, frame)| {
        let keep = sched::running(holder);
        if !keep {
            memory::let_go(frame);
        }
        keep
    });
    if memory::frame_counts().0 < pages + 256 {
        return false;
    }
    let run = if contiguous {
        match memory::alloc_run(pages as usize) {
            Some(first) => Some(first),
            None => return false,
        }
    } else {
        None
    };
    for p in 0..pages {
        let frame = match run {
            Some(first) => first + p * PAGE,
            None => memory::alloc_frame().expect("frames were counted"),
        };
        unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
        // Two holders: the driver's page, and the device.
        memory::map(root, at + p * PAGE, frame, USER | WRITABLE | NO_EXECUTE | SHARED);
        memory::hold(frame);
        d.dma.push((owner, frame));
        phys.push(frame);
    }
    true
}

/// The driver of device `n` ended: the device stops reaching memory.
pub fn stop(n: u16) {
    if let Some(d) = get(n) {
        let command = read(d.bus, d.slot, d.function, COMMAND);
        write(d.bus, d.slot, d.function, COMMAND, command & !BUS_MASTER & 0xffff);
        // D3: how many interrupts it had (none: its driver polled, or they never came).
        let fired = crate::irq::count(n);
        if fired > 0 {
            kprintln!("HELIX-KERNEL: irq: {:04x}:{:04x} had {fired} interrupts", d.vendor, d.device);
        }
    }
}

/// D3: how device `n` interrupts, once the kernel turned it on (irq.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interrupts {
    /// MSI-X: on in its capability, with its table to be written by the driver (in the BAR the
    /// capability names, which it maps), entry by entry.
    MsiX,
    /// MSI: written here whole, in the capability.
    Msi,
}

const STATUS: u8 = 0x06;
const CAPABILITIES: u8 = 0x34;
const CAP_MSI: u8 = 0x05;
const CAP_MSIX: u8 = 0x11;
/// The command register's bit that turns the old interrupt line (INTx) off.
const INTX_DISABLE: u32 = 1 << 10;

/// Where capability `id` of device `n` starts in its configuration space, if it has one.
fn capability(n: u16, id: u8) -> Option<u8> {
    let d = get(n)?;
    let status = read(d.bus, d.slot, d.function, STATUS & 0xfc) >> 16;
    if status & (1 << 4) == 0 {
        return None;
    }
    let mut at = (read(d.bus, d.slot, d.function, CAPABILITIES) & 0xfc) as u8;
    // At most 48 capabilities fit in 256 bytes: a list that loops ends here.
    for _ in 0..48 {
        if at < 0x40 {
            return None;
        }
        let head = read(d.bus, d.slot, d.function, at);
        if head as u8 == id {
            return Some(at);
        }
        at = ((head >> 8) & 0xfc) as u8;
    }
    None
}

/// D3: device `n`'s interrupts on, to the message (`address`, `data`): MSI-X if it has it (its
/// table entries are the driver's to write, all masked until then), else MSI (written here).
/// The old interrupt line goes off. None if it has neither: its driver polls, as before.
pub fn enable_interrupts(n: u16, address: u32, data: u16) -> Option<Interrupts> {
    let d = get(n)?;
    let (b, s, f) = (d.bus, d.slot, d.function);
    let interrupts = if let Some(at) = capability(n, CAP_MSIX) {
        // Message control, the capability's upper half: enabled (bit 15), not masked as a
        // whole (bit 14). Each entry stays masked until the driver writes it.
        let head = read(b, s, f, at);
        write(b, s, f, at, (head & 0x3fff_ffff) | (1 << 31));
        Interrupts::MsiX
    } else {
        let at = capability(n, CAP_MSI)?;
        let head = read(b, s, f, at);
        let wide = head & (1 << 23) != 0; // 64-bit address capable
        write(b, s, f, at + 4, address);
        if wide {
            write(b, s, f, at + 8, 0);
            write(b, s, f, at + 12, data as u32);
        } else {
            write(b, s, f, at + 8, data as u32);
        }
        // Enabled (bit 16), one message (bits 20 to 22 at 0).
        write(b, s, f, at, (head & !(0x7 << 20)) | (1 << 16));
        Interrupts::Msi
    };
    let command = read(b, s, f, COMMAND);
    write(b, s, f, COMMAND, (command | INTX_DISABLE) & 0xffff);
    Some(interrupts)
}

/// Frames given for DMA and not let go yet.
pub fn dma_frames(n: u16) -> usize {
    get(n).map_or(0, |d| d.dma.len())
}
