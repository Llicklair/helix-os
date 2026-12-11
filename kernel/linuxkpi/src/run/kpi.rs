//! What linuxkpi gives a driver of Linux (docs/nucleo.md, hito N16): the 93 functions and data
//! that Ubuntu's 8139too.ko asks for, by name (`symbol`), each doing what Linux's does as far as
//! a network driver needs it, in one task of ring 3:
//! - one thread, and no interrupts: a lock is taken and let go at once (nobody else can be in),
//!   RCU has nothing to wait for, and the driver's interrupt handler is called by the loop
//!   (main.rs) instead of by the card;
//! - the structures it shares with the driver are whole, where Ubuntu's kernel has each member
//!   (layout.rs);
//! - what it cannot do, it says on the serial port, and goes on or stops as Linux would.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::arch::naked_asm;
use core::cell::UnsafeCell;

use linuxkpi::layout::{
    delayed_work, device, dql, napi_struct, net_device, netdev_hw_addr_list, netdev_queue, pci_dev, pci_device_id,
    pci_driver, resource, sk_buff, skb_shared_info, timer_list, work_struct,
};
use linuxkpi::printf;

use super::sys;

// ---- The state, one thread's -------------------------------------------------------------------

/// Its card, in slot 1 as every network driver's (net-protocol.rs: net in 0, the kernel's control in 2).
pub const DEVICE: u64 = 1;
const MMIO_AT: u64 = 0x5000_0000;
const DMA_AT: u64 = 0x6000_0000;
/// The packets' memory: DMA pages, in slots of 2 KiB (`pool_slot`).
const POOL_AT: u64 = 0x7000_0000;
const SLOT: u64 = 2048;
/// Where the driver's inline virt_to_page puts its `struct page`s (64 bytes each): linuxkpi gives
/// vmemmap_base this, and page_offset_base 0, so that a page's address says the address it was
/// computed from (`dma_map_page`), and nothing is ever there to read.
const VMEMMAP: u64 = 0x0000_7000_0000_0000;
const PAGE_STRUCT: u64 = 64;
/// Linux's NETDEV_ALIGN: the driver's private part starts here after the net_device.
const NETDEV_ALIGN: usize = 32;
/// NET_SKB_PAD (max(32, L1_CACHE_BYTES)) and NET_IP_ALIGN (0 on x86).
const SKB_PAD: usize = 64;

pub struct Irq {
    pub irq: u32,
    pub handler: u64,
    pub dev_id: u64,
    pub enabled: bool,
}

pub struct State {
    pub config: [u8; 256],
    pub pdev: u64,
    pub netdev: u64,
    pub irqs: Vec<Irq>,
    /// NAPI instances scheduled to be polled (`__napi_schedule`).
    pub polls: Vec<u64>,
    /// Delayed works queued, and the jiffy each is due at.
    pub works: Vec<(u64, u64)>,
    pub next_dma: u64,
    /// The register windows mapped for the driver: the BAR, its physical address, where it is, and
    /// its size.
    pub windows: Vec<(u64, u64, u64, u64)>,
    /// The DMA pages of the packets' pool (where, and their physical address), the free slots, and
    /// where the next page goes.
    pub pool: Vec<(u64, u64)>,
    pub free_slots: Vec<u64>,
    pub next_pool: u64,
    /// The driver's name (its pci_driver's), for dev_driver_string.
    pub driver_name: u64,
    /// The stack asked to send again (netif_schedule_queue).
    pub wake_tx: bool,
    pub frames_in: u64,
}

pub struct Cell(UnsafeCell<Option<State>>);
unsafe impl Sync for Cell {}
pub static STATE: Cell = Cell(UnsafeCell::new(None));

pub fn state() -> &'static mut State {
    unsafe {
        (*STATE.0.get()).get_or_insert_with(|| State {
            config: [0; 256],
            pdev: 0,
            netdev: 0,
            irqs: Vec::new(),
            polls: Vec::new(),
            works: Vec::new(),
            next_dma: DMA_AT,
            windows: Vec::new(),
            pool: Vec::new(),
            free_slots: Vec::new(),
            next_pool: POOL_AT,
            driver_name: 0,
            wake_tx: false,
            frames_in: 0,
        })
    }
}

// ---- Memory as the driver sees it -------------------------------------------------------------

pub fn r8(a: u64) -> u8 {
    unsafe { (a as *const u8).read_volatile() }
}
pub fn r16(a: u64) -> u16 {
    unsafe { (a as *const u16).read_unaligned() }
}
pub fn r32(a: u64) -> u32 {
    unsafe { (a as *const u32).read_unaligned() }
}
pub fn r64(a: u64) -> u64 {
    unsafe { (a as *const u64).read_unaligned() }
}
pub fn w8(a: u64, v: u8) {
    unsafe { (a as *mut u8).write_volatile(v) }
}
pub fn w16(a: u64, v: u16) {
    unsafe { (a as *mut u16).write_unaligned(v) }
}
pub fn w32(a: u64, v: u32) {
    unsafe { (a as *mut u32).write_unaligned(v) }
}
pub fn w64(a: u64, v: u64) {
    unsafe { (a as *mut u64).write_unaligned(v) }
}
fn set_bit(a: u64, bit: u32, on: bool) -> bool {
    let was = r64(a) & 1 << bit != 0;
    w64(a, if on { r64(a) | 1 << bit } else { r64(a) & !(1 << bit) });
    was
}
/// Every list head of a structure at `at` made empty, pointing at itself, as Linux's INIT_LIST_HEAD:
/// the driver's inline code walks them (netdev_for_each_mc_addr), and a zeroed head walks into
/// address 0 (seen on 2026-12-10: 8139cp's multicast filter read 0x28).
fn empty_lists(at: u64, heads: &[usize]) {
    for &h in heads {
        w64(at + h as u64, at + h as u64);
        w64(at + h as u64 + 8, at + h as u64);
    }
}
fn bytes(at: u64, n: usize) -> Vec<u8> {
    (0..n as u64).map(|i| r8(at + i)).collect()
}
fn c_string(at: u64) -> String {
    let mut out = Vec::new();
    let mut a = at;
    while at != 0 && out.len() < 256 && r8(a) != 0 {
        out.push(r8(a));
        a += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Zeroed memory for a structure of the driver's, that lives as long as the task (or is given
/// back with `free`): from linuxkpi's heap.
pub fn zalloc(size: usize) -> u64 {
    let layout = core::alloc::Layout::from_size_align(size.max(16), 64).unwrap();
    unsafe { alloc::alloc::alloc_zeroed(layout) as u64 }
}
fn free(at: u64, size: usize) {
    let layout = core::alloc::Layout::from_size_align(size.max(16), 64).unwrap();
    unsafe { alloc::alloc::dealloc(at as *mut u8, layout) }
}
/// A C string of ours, for the driver to read (never freed).
fn leak_c(text: &str) -> u64 {
    let mut b = Vec::from(text.as_bytes());
    b.push(0);
    Box::leak(b.into_boxed_slice()).as_ptr() as u64
}

pub fn fail(why: &str) -> ! {
    sys::say(&format!("linuxkpi: stopped: {why}"));
    sys::exit(1)
}

// ---- What the driver says ----------------------------------------------------------------------

/// The arguments of a variadic call, as `trampoline` saved them: the six registers, then the
/// stack.
struct Args {
    regs: *const u64,
    stack: *const u64,
    at: usize,
}
impl Iterator for Args {
    type Item = u64;
    fn next(&mut self) -> Option<u64> {
        let v = unsafe { if self.at < 6 { *self.regs.add(self.at) } else { *self.stack.add(self.at - 6) } };
        self.at += 1;
        Some(v)
    }
}

fn speak(prefix: &str, fmt: u64, args: &mut Args) -> i64 {
    let mut fmt_bytes = Vec::new();
    let mut a = fmt;
    while r8(a) != 0 && fmt_bytes.len() < 1024 {
        fmt_bytes.push(r8(a));
        a += 1;
    }
    let (_, text) = printf::format(&fmt_bytes, args, &|at, n| bytes(at, n));
    let text = text.trim_end_matches('\n');
    sys::say(&format!("linux: {prefix}{text}"));
    text.len() as i64
}

/// A variadic function of Linux's: its six registers saved where `$f` can read them in order, the
/// rest on the stack above the return address (the System V calling convention).
macro_rules! trampoline {
    ($name:ident, $f:ident) => {
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name() {
            naked_asm!(
                "push rbp",
                "mov rbp, rsp",
                "sub rsp, 48",
                "mov [rsp], rdi",
                "mov [rsp + 8], rsi",
                "mov [rsp + 16], rdx",
                "mov [rsp + 24], rcx",
                "mov [rsp + 32], r8",
                "mov [rsp + 40], r9",
                "mov rdi, rsp",
                "lea rsi, [rbp + 16]",
                "call {f}",
                "leave",
                "ret",
                f = sym $f,
            )
        }
    };
}

extern "C" fn printk_(regs: *const u64, stack: *const u64) -> i64 {
    let mut args = Args { regs, stack, at: 1 };
    speak("", unsafe { *regs }, &mut args)
}
extern "C" fn dev_say(regs: *const u64, stack: *const u64) -> i64 {
    let dev = unsafe { *regs };
    let name = c_string(r64(dev + device::INIT_NAME as u64));
    let mut args = Args { regs, stack, at: 2 };
    speak(&format!("8139too {name}: "), unsafe { *regs.add(1) }, &mut args)
}
extern "C" fn netdev_say(regs: *const u64, stack: *const u64) -> i64 {
    let dev = unsafe { *regs };
    let name = c_string(dev + net_device::NAME as u64);
    let mut args = Args { regs, stack, at: 2 };
    speak(&format!("{name}: "), unsafe { *regs.add(1) }, &mut args)
}
extern "C" fn warn_(regs: *const u64, stack: *const u64) -> i64 {
    let mut args = Args { regs, stack, at: 1 };
    speak("WARNING: ", unsafe { *regs }, &mut args)
}
trampoline!(printk, printk_);
trampoline!(warn_printk, warn_);
trampoline!(dev_message, dev_say);
trampoline!(netdev_message, netdev_say);

extern "C" fn quiet() -> i64 {
    0 // __dynamic_pr_debug and its kind: debugging messages, off as in Ubuntu's kernel
}

#[unsafe(naked)]
unsafe extern "C" fn just_return() {
    naked_asm!("ret") // __fentry__ (ftrace's hook) and __x86_return_thunk (a `ret` by another name)
}

// ---- Infrastructure ----------------------------------------------------------------------------

extern "C" fn stack_chk_fail() {
    fail("the driver's stack was overwritten (__stack_chk_fail)")
}
extern "C" fn fortify_panic(reason: u8) {
    fail(&format!("fortify_panic({reason}): a copy past the end of a buffer"))
}
extern "C" fn ubsan(data: u64) {
    sys::say(&format!(
        "linuxkpi: undefined behaviour in the driver (UBSAN), its data at {data:#x}; it goes on, as Linux does"
    ));
}
extern "C" fn nothing() {}
extern "C" fn memcpy_(dst: u64, src: u64, n: u64) -> u64 {
    unsafe { core::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, n as usize) };
    dst
}
extern "C" fn memcpy_fromio(dst: u64, src: u64, n: u64) {
    for i in 0..n {
        w8(dst + i, r8(src + i));
    }
}
extern "C" fn strnlen(s: u64, max: u64) -> u64 {
    (0..max).find(|&i| r8(s + i) == 0).unwrap_or(max)
}
extern "C" fn strscpy(dst: u64, src: u64, count: u64) -> i64 {
    if count == 0 {
        return -7; // -E2BIG
    }
    let n = strnlen(src, count);
    let copy = n.min(count - 1);
    memcpy_(dst, src, copy);
    w8(dst + copy, 0);
    if n >= count { -7 } else { n as i64 }
}
/// The CRC-32 of Ethernet, bit-reversed (lib/crc32.c's crc32_le: no inversion, the caller's).
extern "C" fn crc32_le(crc: u32, p: u64, len: u64) -> u32 {
    let mut c = crc;
    for i in 0..len {
        c ^= r8(p + i) as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
    }
    c
}

pub struct Data<const N: usize>(UnsafeCell<[u8; N]>);
unsafe impl<const N: usize> Sync for Data<N> {}
impl<const N: usize> Data<N> {
    pub fn at(&self) -> u64 {
        self.0.get() as u64
    }
}
/// Linux's byte_rev_table: each byte with its bits in the other order.
static BYTE_REV: Data<256> = Data(UnsafeCell::new({
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (i as u8).reverse_bits();
        i += 1;
    }
    t
}));
/// `jiffies`: Linux's count of HZ ticks (Ubuntu's HZ is 1000: milliseconds), which the driver reads
/// itself; main.rs moves it.
pub static JIFFIES: Data<8> = Data(UnsafeCell::new([0; 8]));
/// The struct kernel_param_ops of bool, int and arrays: the module's parameters point at them,
/// and linuxkpi never calls them (it sets use_io itself, main.rs).
static PARAM_OPS_BOOL: Data<32> = Data(UnsafeCell::new([0; 32]));
static PARAM_OPS_INT: Data<32> = Data(UnsafeCell::new([0; 32]));
static PARAM_ARRAY_OPS: Data<32> = Data(UnsafeCell::new([0; 32]));
/// system_percpu_wq: a pointer to a workqueue, which only goes back to queue_delayed_work_on.
static WORKQUEUE: Data<64> = Data(UnsafeCell::new([0; 64]));
static SYSTEM_WQ: Data<8> = Data(UnsafeCell::new([0; 8]));

pub fn jiffies() -> u64 {
    r64(JIFFIES.at())
}

extern "C" fn udelay(xloops: u64) {
    // udelay(n) is __const_udelay(n * 0x10c7), 0x10c7 being 2^32 / 10^6: microseconds, then
    // ticks of the kernel's timer (rounded up: at least as long as asked).
    let us = xloops / 0x10c7 + 1;
    let ticks = (us * 1000).div_ceil(sys::NS_PER_TICK);
    let end = sys::time() + ticks;
    while sys::time() < end {
        sys::yield_now();
    }
}

// ---- Locks and RCU: one thread -----------------------------------------------------------------

extern "C" fn lock_irqsave(_lock: u64) -> u64 {
    0
}

// ---- PCI ---------------------------------------------------------------------------------------

extern "C" fn pci_register_driver(drv: u64, _owner: u64, _name: u64) -> i32 {
    let s = state();
    if sys::device_config(DEVICE, &mut s.config) < 0 {
        sys::say("linuxkpi: no device was given to it");
        return 0;
    }
    let c = s.config;
    let (vendor, dev_id) = (u16::from_le_bytes([c[0], c[1]]) as u32, u16::from_le_bytes([c[2], c[3]]) as u32);
    let (sub_vendor, sub_device) =
        (u16::from_le_bytes([c[0x2c], c[0x2d]]) as u32, u16::from_le_bytes([c[0x2e], c[0x2f]]) as u32);
    let mut id = r64(drv + pci_driver::ID_TABLE as u64);
    let any = |want: u32, have: u32| want == 0xffff_ffff || want == have;
    while id != 0 && r32(id + pci_device_id::VENDOR as u64) != 0 {
        if any(r32(id + pci_device_id::VENDOR as u64), vendor)
            && any(r32(id + pci_device_id::DEVICE as u64), dev_id)
            && any(r32(id + pci_device_id::SUBVENDOR as u64), sub_vendor)
            && any(r32(id + pci_device_id::SUBDEVICE as u64), sub_device)
        {
            break;
        }
        id += pci_device_id::SIZE as u64;
    }
    if id == 0 || r32(id + pci_device_id::VENDOR as u64) == 0 {
        sys::say(&format!("linuxkpi: the driver does not take this card ({vendor:04x}:{dev_id:04x})"));
        return 0;
    }
    let pdev = zalloc(pci_dev::SIZE);
    w16(pdev + pci_dev::VENDOR as u64, vendor as u16);
    w16(pdev + pci_dev::DEVICE as u64, dev_id as u16);
    w16(pdev + pci_dev::SUBSYSTEM_VENDOR as u64, sub_vendor as u16);
    w16(pdev + pci_dev::SUBSYSTEM_DEVICE as u64, sub_device as u16);
    w32(pdev + pci_dev::CLASS as u64, u32::from_le_bytes([c[9], c[10], c[11], 0]));
    w8(pdev + pci_dev::REVISION as u64, c[8]);
    w32(pdev + pci_dev::IRQ as u64, c[0x3c] as u32);
    w64(pdev + pci_dev::DMA_MASK as u64, 0xffff_ffff);
    let dev = pdev + pci_dev::DEV as u64;
    w64(dev + device::INIT_NAME as u64, leak_c("0000:00:03.0"));
    w64(dev + device::KOBJ as u64, leak_c("0000:00:03.0")); // kobject.name, its first member
    w64(dev + device::DMA_MASK as u64, pdev + pci_dev::DMA_MASK as u64);
    w64(dev + device::COHERENT_DMA_MASK as u64, 0xffff_ffff);
    s.driver_name = r64(drv + pci_driver::NAME as u64);
    // Its resources, as Linux fills them from the BARs (pci_resource_start and _len are inline):
    // each memory BAR mapped now, as the kernel gives it, and kept for pci_iomap and ioremap.
    for bar in 0..6u64 {
        let raw = u32::from_le_bytes(c[0x10 + 4 * bar as usize..0x14 + 4 * bar as usize].try_into().unwrap());
        let res = pdev + pci_dev::RESOURCE as u64 + bar * resource::SIZE as u64;
        if raw & 1 != 0 {
            let port = (raw & !3) as u64;
            w64(res + resource::START as u64, port);
            w64(res + resource::END as u64, port + 0xff);
            w64(res + resource::FLAGS as u64, 0x100); // IORESOURCE_IO
            continue;
        }
        let at = MMIO_AT + bar * 0x10_0000;
        let size = sys::map_device(DEVICE, bar, at);
        if size > 0 {
            let phys = (raw & !0xf) as u64;
            w64(res + resource::START as u64, phys);
            w64(res + resource::END as u64, phys + size as u64 - 1);
            w64(res + resource::FLAGS as u64, 0x200); // IORESOURCE_MEM
            s.windows.push((bar, phys, at, size as u64));
            sys::say(&format!("linuxkpi: BAR {bar}, {size} bytes of registers at {phys:#x}, mapped at {at:#x}"));
        }
    }
    s.pdev = pdev;
    sys::say(&format!("linuxkpi: the driver takes the card {vendor:04x}:{dev_id:04x}, revision {:#x}: probe", c[8]));
    let probe: extern "C" fn(u64, u64) -> i32 = unsafe { core::mem::transmute(r64(drv + pci_driver::PROBE as u64)) };
    let r = probe(pdev, id);
    sys::say(&format!("linuxkpi: probe gave {r}"));
    0
}
extern "C" fn zero_ok() -> i32 {
    0
}
extern "C" fn pci_iomap(_pdev: u64, bar: i32, _max: u64) -> u64 {
    match state().windows.iter().find(|w| w.0 == bar as u64) {
        Some(&(_, _, at, _)) => at,
        None => {
            sys::say(&format!("linuxkpi: BAR {bar} is not a memory window that could be mapped"));
            0
        }
    }
}
extern "C" fn ioremap(phys: u64, size: u64) -> u64 {
    match state().windows.iter().find(|w| phys >= w.1 && phys + size <= w.1 + w.3) {
        Some(&(_, start, at, _)) => at + (phys - start),
        None => {
            sys::say(&format!("linuxkpi: ioremap of {phys:#x}, {size} bytes: not a window of its card"));
            0
        }
    }
}
extern "C" fn pci_read_config_word(_pdev: u64, at: i32, out: u64) -> i32 {
    let c = &state().config;
    let at = at as usize;
    w16(out, if at + 1 < 256 { u16::from_le_bytes([c[at], c[at + 1]]) } else { 0xffff });
    0
}
extern "C" fn pci_write_config_word(_pdev: u64, at: i32, value: u16) -> i32 {
    // Hélix gives a driver its device's configuration to read, not to write: said, and taken
    // as done (8139too writes only to quieten a power state it found on).
    sys::say(&format!("linuxkpi: the driver writes {value:#06x} at {at:#x} of the configuration: not done"));
    0
}

// ---- I/O and DMA -------------------------------------------------------------------------------

extern "C" fn ioread8(a: u64) -> u8 {
    r8(a)
}
extern "C" fn ioread16(a: u64) -> u16 {
    unsafe { (a as *const u16).read_volatile() }
}
extern "C" fn ioread32(a: u64) -> u32 {
    unsafe { (a as *const u32).read_volatile() }
}
extern "C" fn iowrite8(v: u8, a: u64) {
    w8(a, v)
}
extern "C" fn iowrite16(v: u16, a: u64) {
    unsafe { (a as *mut u16).write_volatile(v) }
}
extern "C" fn iowrite32(v: u32, a: u64) {
    unsafe { (a as *mut u32).write_volatile(v) }
}
extern "C" fn dma_alloc(_dev: u64, size: u64, handle: u64, _gfp: u32, _attrs: u64) -> u64 {
    let s = state();
    let pages = size.div_ceil(4096) as usize;
    let mut phys = [0u64; 64];
    if pages == 0 || pages > 64 || sys::dma(DEVICE, s.next_dma, sys::CONTIGUOUS, &mut phys[..pages]) != pages as i64 {
        sys::say(&format!("linuxkpi: no {size} bytes of DMA memory in one run"));
        return 0;
    }
    let at = s.next_dma;
    s.next_dma += (pages as u64 + 1) * 4096; // a page of nothing between two
    w64(handle, phys[0]);
    at
}

/// A slot of 2 KiB of DMA memory for a packet, zeroed, from the pool.
fn pool_slot() -> u64 {
    let s = state();
    if let Some(slot) = s.free_slots.pop() {
        unsafe { core::ptr::write_bytes(slot as *mut u8, 0, SLOT as usize) };
        return slot;
    }
    let mut phys = [0u64; 1];
    if sys::dma(DEVICE, s.next_pool, 0, &mut phys) != 1 {
        fail("no more DMA memory for packets");
    }
    let page = s.next_pool;
    s.pool.push((page, phys[0]));
    s.next_pool += 4096;
    s.free_slots.push(page + SLOT);
    page
}
/// The physical address of an address of the pool, if it is one.
fn pool_phys(virt: u64) -> Option<u64> {
    let page = virt & !0xfff;
    state().pool.iter().find(|&&(at, _)| at == page).map(|&(_, phys)| phys + (virt & 0xfff))
}
extern "C" fn dma_map_page(_dev: u64, page: u64, offset: u64, size: u64, _dir: u32, _attrs: u64) -> u64 {
    // The driver's inline virt_to_page, undone: page_offset_base is 0, vmemmap_base VMEMMAP.
    let virt = (page.wrapping_sub(VMEMMAP) / PAGE_STRUCT) * 4096 + offset;
    let last = virt + size.max(1) - 1;
    match (pool_phys(virt), pool_phys(last)) {
        (Some(phys), Some(end)) if end == phys + size.max(1) - 1 => phys,
        _ => {
            sys::say(&format!("linuxkpi: dma_map of {virt:#x}, {size} bytes: not in one DMA page of its own"));
            u64::MAX // DMA_MAPPING_ERROR
        }
    }
}
extern "C" fn no_vmalloc(_at: u64) -> bool {
    false
}
static PAGE_OFFSET_BASE: Data<8> = Data(UnsafeCell::new([0; 8]));
static PHYS_BASE: Data<8> = Data(UnsafeCell::new([0; 8]));
static VMEMMAP_BASE: Data<8> = Data(UnsafeCell::new(VMEMMAP.to_le_bytes()));

// ---- The network device ------------------------------------------------------------------------

const LINK_START: u32 = 0;
const LINK_PRESENT: u32 = 1;
const LINK_NOCARRIER: u32 = 2;
const QUEUE_DRV_XOFF: u32 = 0;

extern "C" fn alloc_etherdev(sizeof_priv: i32, txqs: u32, _rxqs: u32) -> u64 {
    let priv_at = net_device::SIZE.next_multiple_of(NETDEV_ALIGN);
    let dev = zalloc(priv_at + sizeof_priv as usize);
    let queues = zalloc(netdev_queue::SIZE * txqs as usize);
    for q in 0..txqs as u64 {
        w64(queues + q * netdev_queue::SIZE as u64 + netdev_queue::DEV as u64, dev);
    }
    w64(dev + net_device::_TX as u64, queues);
    empty_lists(dev, net_device::LIST_HEADS);
    // Its lists of addresses (unicast, multicast, its own): empty, as __hw_addr_init leaves them.
    for list in [net_device::UC, net_device::MC, net_device::DEV_ADDRS] {
        empty_lists(dev + list as u64, netdev_hw_addr_list::LIST_HEADS);
        w32(dev + list as u64 + netdev_hw_addr_list::COUNT as u64, 0);
    }
    w32(dev + net_device::NUM_TX_QUEUES as u64, txqs);
    w32(dev + net_device::REAL_NUM_TX_QUEUES as u64, txqs);
    w32(dev + net_device::MTU as u64, 1500);
    w32(dev + net_device::MIN_MTU as u64, 68);
    w32(dev + net_device::MAX_MTU as u64, 1500);
    w16(dev + net_device::TYPE as u64, 1); // ARPHRD_ETHER
    w8(dev + net_device::ADDR_LEN as u64, 6);
    w32(dev + net_device::TX_QUEUE_LEN as u64, 1000);
    for i in 0..6 {
        w8(dev + net_device::BROADCAST as u64 + i, 0xff);
    }
    w64(dev + net_device::DEV_ADDR as u64, zalloc(32));
    for (i, b) in b"eth%d\0".iter().enumerate() {
        w8(dev + net_device::NAME as u64 + i as u64, *b);
    }
    set_bit(dev + net_device::STATE as u64, LINK_PRESENT, true);
    set_bit(dev + net_device::STATE as u64, LINK_NOCARRIER, true);
    dev
}
extern "C" fn dev_addr_mod(dev: u64, offset: u32, addr: u64, len: u64) {
    let to = r64(dev + net_device::DEV_ADDR as u64);
    memcpy_(to + offset as u64, addr, len);
    memcpy_(dev + net_device::DEV_ADDR_SHADOW as u64 + offset as u64, addr, len);
}
extern "C" fn eth_validate_addr(dev: u64) -> i32 {
    let a = bytes(r64(dev + net_device::DEV_ADDR as u64), 6);
    if a[0] & 1 != 0 || a.iter().all(|&b| b == 0) { -99 } else { 0 } // -EADDRNOTAVAIL
}
extern "C" fn register_netdev(dev: u64) -> i32 {
    for (i, b) in b"eth0\0".iter().enumerate() {
        w8(dev + net_device::NAME as u64 + i as u64, *b);
    }
    w32(dev + net_device::IFINDEX as u64, 1);
    w8(dev + net_device::REG_STATE as u64, 1); // NETREG_REGISTERED
    state().netdev = dev;
    sys::say(&format!("linuxkpi: eth0 registered, its address {}", mac(dev)));
    0
}
pub fn mac(dev: u64) -> String {
    let a = bytes(r64(dev + net_device::DEV_ADDR as u64), 6);
    let parts: Vec<String> = a.iter().map(|b| format!("{b:02x}")).collect();
    parts.join(":")
}
extern "C" fn unregister_netdev(_dev: u64) {
    state().netdev = 0;
}
extern "C" fn free_netdev(_dev: u64) {}
fn queue(dev: u64) -> u64 {
    r64(dev + net_device::_TX as u64)
}
extern "C" fn netif_tx_wake_queue(txq: u64) {
    set_bit(txq + netdev_queue::STATE as u64, QUEUE_DRV_XOFF, false);
}
extern "C" fn netif_device_attach(dev: u64) {
    set_bit(dev + net_device::STATE as u64, LINK_PRESENT, true);
    netif_tx_wake_queue(queue(dev));
}
extern "C" fn netif_device_detach(dev: u64) {
    set_bit(dev + net_device::STATE as u64, LINK_PRESENT, false);
}
pub fn set_running(dev: u64) {
    set_bit(dev + net_device::STATE as u64, LINK_START, true);
}
pub fn carrier(dev: u64) -> bool {
    r64(dev + net_device::STATE as u64) & 1 << LINK_NOCARRIER == 0
}
extern "C" fn stats_to_stats64(to: u64, from: u64) {
    // Both are u64 counters in the same order; the 64-bit one has more at its end.
    let n = linuxkpi::layout::net_device_stats::SIZE.min(linuxkpi::layout::rtnl_link_stats64::SIZE) as u64;
    memcpy_(to, from, n);
}

// ---- Interrupts --------------------------------------------------------------------------------

extern "C" fn request_irq(irq: u32, handler: u64, _thread: u64, _flags: u64, _name: u64, dev_id: u64) -> i32 {
    state().irqs.push(Irq { irq, handler, dev_id, enabled: true });
    sys::say(&format!("linuxkpi: the driver's handler of IRQ {irq} is called by the loop (no interrupts yet)"));
    0
}
extern "C" fn free_irq(irq: u32, dev_id: u64) -> u64 {
    state().irqs.retain(|i| !(i.irq == irq && i.dev_id == dev_id));
    0
}
extern "C" fn disable_irq(irq: u32) {
    for i in state().irqs.iter_mut().filter(|i| i.irq == irq) {
        i.enabled = false;
    }
}
extern "C" fn enable_irq(irq: u32) {
    for i in state().irqs.iter_mut().filter(|i| i.irq == irq) {
        i.enabled = true;
    }
}

// ---- NAPI --------------------------------------------------------------------------------------

const NAPI_SCHED: u32 = 0;
const NAPI_MISSED: u32 = 1;
const NAPI_DISABLE: u32 = 2;
const NAPI_NPSVC: u32 = 3;

extern "C" fn napi_add(dev: u64, napi: u64, poll: u64, weight: i32) {
    empty_lists(napi, napi_struct::LIST_HEADS);
    w64(napi + napi_struct::DEV as u64, dev);
    w64(napi + napi_struct::POLL as u64, poll);
    w32(napi + napi_struct::WEIGHT as u64, weight as u32);
    // As Linux: added disabled (scheduled, so that nobody schedules it), until napi_enable.
    set_bit(napi + napi_struct::STATE as u64, NAPI_SCHED, true);
    set_bit(napi + napi_struct::STATE as u64, NAPI_NPSVC, true);
}
extern "C" fn napi_enable(napi: u64) {
    let s = napi + napi_struct::STATE as u64;
    set_bit(s, NAPI_SCHED, false);
    set_bit(s, NAPI_NPSVC, false);
}
extern "C" fn napi_disable(napi: u64) {
    let s = napi + napi_struct::STATE as u64;
    set_bit(s, NAPI_DISABLE, true);
    set_bit(s, NAPI_SCHED, true);
    set_bit(s, NAPI_NPSVC, true);
    set_bit(s, NAPI_DISABLE, false);
    state().polls.retain(|&n| n != napi);
}
extern "C" fn napi_schedule_prep(napi: u64) -> bool {
    let s = napi + napi_struct::STATE as u64;
    if r64(s) & 1 << NAPI_DISABLE != 0 {
        return false;
    }
    if set_bit(s, NAPI_SCHED, true) {
        set_bit(s, NAPI_MISSED, true);
        return false;
    }
    true
}
extern "C" fn napi_schedule(napi: u64) {
    let polls = &mut state().polls;
    if !polls.contains(&napi) {
        polls.push(napi);
    }
}
extern "C" fn napi_complete_done(napi: u64, _work: i32) -> bool {
    let s = napi + napi_struct::STATE as u64;
    if set_bit(s, NAPI_MISSED, false) {
        napi_schedule(napi); // more came while it polled: once more
        return false;
    }
    set_bit(s, NAPI_SCHED, false);
    state().polls.retain(|&n| n != napi);
    true
}

// ---- Packets -----------------------------------------------------------------------------------

/// An sk_buff with `len` bytes of room after NET_SKB_PAD, its skb_shared_info after them, as
/// __napi_alloc_skb makes it (head and struct apart).
pub fn new_skb(len: usize) -> u64 {
    let skb = zalloc(sk_buff::SIZE);
    let room = SKB_PAD + len;
    if (room + skb_shared_info::SIZE) as u64 > SLOT {
        fail(&format!("an sk_buff of {len} bytes, more than a slot of the pool"));
    }
    // Its data in DMA memory, so that the driver can give it to the card (dma_map_single).
    let head = pool_slot();
    w64(skb + sk_buff::HEAD as u64, head);
    w64(skb + sk_buff::DATA as u64, head + SKB_PAD as u64);
    w32(skb + sk_buff::TAIL as u64, SKB_PAD as u32);
    w32(skb + sk_buff::END as u64, room as u32);
    w32(skb + sk_buff::TRUESIZE as u64, (sk_buff::SIZE + room + skb_shared_info::SIZE) as u32);
    w32(skb + sk_buff::USERS as u64, 1);
    skb
}
pub fn free_skb(skb: u64) {
    state().free_slots.push(r64(skb + sk_buff::HEAD as u64));
    free(skb, sk_buff::SIZE);
}
extern "C" fn napi_alloc_skb(_napi: u64, len: u32, _gfp: u32) -> u64 {
    new_skb(len as usize)
}
extern "C" fn skb_put(skb: u64, len: u32) -> u64 {
    let tail = r32(skb + sk_buff::TAIL as u64);
    if tail as u64 + len as u64 > r32(skb + sk_buff::END as u64) as u64 {
        fail("skb_put past the end of its buffer (skb_over_panic)");
    }
    w32(skb + sk_buff::TAIL as u64, tail + len);
    w32(skb + sk_buff::LEN as u64, r32(skb + sk_buff::LEN as u64) + len);
    r64(skb + sk_buff::HEAD as u64) + tail as u64
}
extern "C" fn kfree_skb_reason(skb: u64, _reason: u32) {
    if skb != 0 {
        free_skb(skb);
    }
}
extern "C" fn eth_type_trans(skb: u64, dev: u64) -> u16 {
    let head = r64(skb + sk_buff::HEAD as u64);
    let data = r64(skb + sk_buff::DATA as u64);
    w64(skb + sk_buff::DEV as u64, dev);
    w16(skb + sk_buff::MAC_HEADER as u64, (data - head) as u16);
    w64(skb + sk_buff::DATA as u64, data + 14);
    w32(skb + sk_buff::LEN as u64, r32(skb + sk_buff::LEN as u64).saturating_sub(14));
    // PACKET_HOST 0, BROADCAST 1, MULTICAST 2, OTHERHOST 3: the low three bits.
    let dest = bytes(data, 6);
    let own = bytes(r64(dev + net_device::DEV_ADDR as u64), 6);
    let kind = if dest.iter().all(|&b| b == 0xff) {
        1
    } else if dest[0] & 1 != 0 {
        2
    } else if dest != own {
        3
    } else {
        0
    };
    let at = skb + sk_buff::PKT_TYPE as u64;
    w8(at, (r8(at) & !7) | kind);
    r16(data + 12) // h_proto, as it is in the frame (big-endian)
}
extern "C" fn netif_receive_skb(skb: u64) -> i32 {
    super::received(skb);
    0
}
extern "C" fn skb_copy_and_csum_dev(skb: u64, to: u64) {
    // A linear sk_buff with no checksum to fill in (linuxkpi gives the driver only those).
    memcpy_(to, r64(skb + sk_buff::DATA as u64), r32(skb + sk_buff::LEN as u64) as u64);
}

extern "C" fn netdev_alloc_skb(dev: u64, len: u32, _gfp: u32) -> u64 {
    let skb = new_skb(len as usize);
    w64(skb + sk_buff::DEV as u64, dev);
    skb
}
extern "C" fn napi_gro_receive(_napi: u64, skb: u64) -> u32 {
    super::received(skb);
    3 // GRO_NORMAL
}
extern "C" fn pskb_pull_tail(skb: u64, _delta: i32) -> u64 {
    // linuxkpi's sk_buffs are linear: nothing to bring into the head.
    r64(skb + sk_buff::HEAD as u64) + r32(skb + sk_buff::TAIL as u64) as u64
}
extern "C" fn netif_carrier_off(dev: u64) {
    set_bit(dev + net_device::STATE as u64, LINK_NOCARRIER, true);
}
extern "C" fn ethtool_get_link(dev: u64) -> u32 {
    carrier(dev) as u32
}
extern "C" fn netif_schedule_queue(_txq: u64) {
    state().wake_tx = true;
}
/// Byte queue limits (lib/dynamic_queue_limits.c), with no limit to find: linuxkpi keeps no queue
/// of its own short, so the limit is high, and never moves.
const DQL_LIMIT: u32 = 1 << 28;
extern "C" fn dql_reset(q: u64) {
    for at in [
        dql::NUM_QUEUED,
        dql::LAST_OBJ_CNT,
        dql::NUM_COMPLETED,
        dql::PREV_OVLIMIT,
        dql::PREV_NUM_QUEUED,
        dql::PREV_LAST_OBJ_CNT,
        dql::MIN_LIMIT,
    ] {
        w32(q + at as u64, 0);
    }
    w32(q + dql::LIMIT as u64, DQL_LIMIT);
    w32(q + dql::MAX_LIMIT as u64, DQL_LIMIT);
    w32(q + dql::ADJ_LIMIT as u64, DQL_LIMIT);
}
extern "C" fn dql_completed(q: u64, count: u32) {
    let done = r32(q + dql::NUM_COMPLETED as u64).wrapping_add(count);
    w32(q + dql::NUM_COMPLETED as u64, done);
    w32(q + dql::ADJ_LIMIT as u64, r32(q + dql::LIMIT as u64).wrapping_add(done));
}
extern "C" fn schedule_timeout(timeout: i64) -> i64 {
    let ticks = (timeout.max(0) as u64 * 1_000_000).div_ceil(sys::NS_PER_TICK);
    sys::sleep_until(sys::time() + ticks);
    0
}
extern "C" fn strchr(s: u64, c: i32) -> u64 {
    let mut a = s;
    loop {
        let b = r8(a);
        if b == c as u8 {
            return a;
        }
        if b == 0 {
            return 0;
        }
        a += 1;
    }
}
extern "C" fn dev_driver_string(_dev: u64) -> u64 {
    state().driver_name
}

// ---- Time: delayed work ------------------------------------------------------------------------

extern "C" fn init_timer_key(timer: u64, function: u64, flags: u32, _name: u64, _key: u64) {
    w64(timer + timer_list::FUNCTION as u64, function);
    w32(timer + timer_list::FLAGS as u64, flags);
}
extern "C" fn queue_delayed_work(_cpu: i32, _wq: u64, dwork: u64, delay: u64) -> bool {
    let works = &mut state().works;
    if works.iter().any(|&(w, _)| w == dwork) {
        return false;
    }
    works.push((dwork, jiffies() + delay));
    true
}
extern "C" fn cancel_delayed_work_sync(dwork: u64) -> bool {
    let works = &mut state().works;
    let was = works.iter().any(|&(w, _)| w == dwork);
    works.retain(|&(w, _)| w != dwork);
    was
}
extern "C" fn delayed_work_timer_fn(timer: u64) {
    let dwork = timer - delayed_work::TIMER as u64;
    state().works.push((dwork, 0));
}
/// The works that are due, run (main.rs's loop): work_struct's func(work).
pub fn run_works() -> bool {
    let now = jiffies();
    let due: Vec<u64> = state().works.iter().filter(|&&(_, at)| at <= now).map(|&(w, _)| w).collect();
    state().works.retain(|&(_, at)| at > now);
    for dwork in &due {
        let work = dwork + delayed_work::WORK as u64;
        let func: extern "C" fn(u64) = unsafe { core::mem::transmute(r64(work + work_struct::FUNC as u64)) };
        func(work);
    }
    !due.is_empty()
}

// ---- The MII (drivers/net/mii.c) ---------------------------------------------------------------

const MII_BMCR: i32 = 0;
const MII_BMSR: i32 = 1;
const MII_ADVERTISE: i32 = 4;
const MII_LPA: i32 = 5;

fn mdio_read(mii: u64, reg: i32) -> i32 {
    let read: extern "C" fn(u64, i32, i32) -> i32 = unsafe { core::mem::transmute(r64(mii + 32)) };
    read(r64(mii + 24), r32(mii) as i32, reg)
}
fn mdio_write(mii: u64, reg: i32, value: i32) {
    let write: extern "C" fn(u64, i32, i32, i32) = unsafe { core::mem::transmute(r64(mii + 40)) };
    write(r64(mii + 24), r32(mii) as i32, reg, value)
}
extern "C" fn mii_link_ok(mii: u64) -> i32 {
    mdio_read(mii, MII_BMSR); // the link bit latches low: read twice
    (mdio_read(mii, MII_BMSR) & 0x0004 != 0) as i32
}
extern "C" fn mii_check_media(mii: u64, ok_to_print: u32, init_media: u32) -> u32 {
    // struct mii_if_info: phy_id 0, advertising 4, full_duplex bit 0 and force_media bit 1 at 16,
    // dev 24, mdio_read 32, mdio_write 40 (layout.rs).
    let flags = r32(mii + 16);
    if flags & 2 != 0 {
        return 0;
    }
    let dev = r64(mii + 24);
    let up = mii_link_ok(mii) != 0;
    let was = carrier(dev);
    if init_media == 0 && up == was {
        return 0;
    }
    set_bit(dev + net_device::STATE as u64, LINK_NOCARRIER, !up);
    if !up {
        if ok_to_print != 0 {
            sys::say("linux: eth0: link down");
        }
        return 0;
    }
    let advertise = mdio_read(mii, MII_ADVERTISE);
    let lpa = mdio_read(mii, MII_LPA);
    let common = advertise & lpa;
    let full = common & 0x0100 != 0 || (common & 0x0180 == 0 && common & 0x0040 != 0);
    let speed = if common & 0x0180 != 0 { 100 } else { 10 };
    if ok_to_print != 0 {
        sys::say(&format!(
            "linux: eth0: link up, {speed}Mbps, {}-duplex, lpa {lpa:#06x}",
            if full { "full" } else { "half" }
        ));
    }
    let changed = (flags & 1 != 0) != full;
    w32(mii + 16, (flags & !1) | full as u32);
    (changed || init_media != 0) as u32
}
extern "C" fn mii_nway_restart(mii: u64) -> i32 {
    let bmcr = mdio_read(mii, MII_BMCR);
    if bmcr & 0x1000 == 0 {
        return -22; // -EINVAL: autonegotiation is off
    }
    mdio_write(mii, MII_BMCR, bmcr | 0x0200);
    0
}
extern "C" fn not_supported() -> i32 {
    -95 // -EOPNOTSUPP: ethtool and ioctls of the MII, which nobody here asks for
}

// ---- The table ---------------------------------------------------------------------------------

/// The address of what the driver asks for by `name`, if linuxkpi gives it.
pub fn symbol(name: &str) -> Option<u64> {
    let f = |p: u64| Some(p);
    match name {
        "_printk" => f(printk as *const () as u64),
        "_dev_err" | "_dev_info" => f(dev_message as *const () as u64),
        "netdev_err" | "netdev_info" | "netdev_warn" => f(netdev_message as *const () as u64),
        "__warn_printk" => f(warn_printk as *const () as u64),
        "__dynamic_pr_debug" | "__dynamic_dev_dbg" | "__dynamic_netdev_dbg" => f(quiet as *const () as u64),
        "__fentry__" | "__x86_return_thunk" => f(just_return as *const () as u64),
        "__stack_chk_fail" => f(stack_chk_fail as *const () as u64),
        "fortify_panic" => f(fortify_panic as *const () as u64),
        "__ubsan_handle_load_invalid_value" | "__ubsan_handle_out_of_bounds" | "__ubsan_handle_shift_out_of_bounds" => {
            f(ubsan as *const () as u64)
        }
        "memcpy" => f(memcpy_ as *const () as u64),
        "memcpy_fromio" => f(memcpy_fromio as *const () as u64),
        "strnlen" => f(strnlen as *const () as u64),
        "strscpy" => f(strscpy as *const () as u64),
        "crc32_le" => f(crc32_le as *const () as u64),
        "byte_rev_table" => f(BYTE_REV.at()),
        "jiffies" => f(JIFFIES.at()),
        "param_ops_bool" => f(PARAM_OPS_BOOL.at()),
        "param_ops_int" => f(PARAM_OPS_INT.at()),
        "param_array_ops" => f(PARAM_ARRAY_OPS.at()),
        "system_percpu_wq" => {
            w64(SYSTEM_WQ.at(), WORKQUEUE.at());
            f(SYSTEM_WQ.at())
        }
        "__const_udelay" => f(udelay as *const () as u64),
        "_raw_spin_lock"
        | "_raw_spin_lock_bh"
        | "_raw_spin_lock_irq"
        | "_raw_spin_unlock"
        | "_raw_spin_unlock_bh"
        | "_raw_spin_unlock_irq"
        | "_raw_spin_unlock_irqrestore"
        | "rtnl_lock"
        | "rtnl_unlock"
        | "synchronize_rcu"
        | "pci_disable_device"
        | "pci_release_regions"
        | "pci_set_master"
        | "pci_unregister_driver"
        | "pci_iounmap"
        | "dma_free_attrs"
        | "dma_unmap_page_attrs"
        | "iounmap"
        | "pci_clear_mwi" => f(nothing as *const () as u64),
        "pci_set_mwi"
        | "pci_enable_wake"
        | "pci_set_power_state"
        | "device_set_wakeup_enable"
        | "dma_set_mask"
        | "dma_set_coherent_mask" => f(zero_ok as *const () as u64),
        "_raw_spin_lock_irqsave" => f(lock_irqsave as *const () as u64),
        "__pci_register_driver" => f(pci_register_driver as *const () as u64),
        "pci_enable_device" | "pci_request_regions" => f(zero_ok as *const () as u64),
        "pci_iomap" => f(pci_iomap as *const () as u64),
        "ioremap" => f(ioremap as *const () as u64),
        "dma_map_page_attrs" => f(dma_map_page as *const () as u64),
        "is_vmalloc_addr" => f(no_vmalloc as *const () as u64),
        "page_offset_base" => f(PAGE_OFFSET_BASE.at()),
        "phys_base" => f(PHYS_BASE.at()),
        "vmemmap_base" => f(VMEMMAP_BASE.at()),
        "__netdev_alloc_skb" => f(netdev_alloc_skb as *const () as u64),
        "napi_gro_receive" => f(napi_gro_receive as *const () as u64),
        "__pskb_pull_tail" => f(pskb_pull_tail as *const () as u64),
        "netif_carrier_off" => f(netif_carrier_off as *const () as u64),
        "ethtool_op_get_link" => f(ethtool_get_link as *const () as u64),
        "netif_schedule_queue" => f(netif_schedule_queue as *const () as u64),
        "dql_reset" => f(dql_reset as *const () as u64),
        "dql_completed" => f(dql_completed as *const () as u64),
        "schedule_timeout_uninterruptible" => f(schedule_timeout as *const () as u64),
        "strchr" => f(strchr as *const () as u64),
        "dev_driver_string" => f(dev_driver_string as *const () as u64),
        "pci_read_config_word" => f(pci_read_config_word as *const () as u64),
        "pci_write_config_word" => f(pci_write_config_word as *const () as u64),
        "ioread8" => f(ioread8 as *const () as u64),
        "ioread16" => f(ioread16 as *const () as u64),
        "ioread32" => f(ioread32 as *const () as u64),
        "iowrite8" => f(iowrite8 as *const () as u64),
        "iowrite16" => f(iowrite16 as *const () as u64),
        "iowrite32" => f(iowrite32 as *const () as u64),
        "dma_alloc_attrs" => f(dma_alloc as *const () as u64),
        "alloc_etherdev_mqs" => f(alloc_etherdev as *const () as u64),
        "dev_addr_mod" => f(dev_addr_mod as *const () as u64),
        "eth_validate_addr" => f(eth_validate_addr as *const () as u64),
        "register_netdev" => f(register_netdev as *const () as u64),
        "unregister_netdev" => f(unregister_netdev as *const () as u64),
        "free_netdev" => f(free_netdev as *const () as u64),
        "netif_tx_wake_queue" => f(netif_tx_wake_queue as *const () as u64),
        "netif_device_attach" => f(netif_device_attach as *const () as u64),
        "netif_device_detach" => f(netif_device_detach as *const () as u64),
        "netdev_stats_to_stats64" => f(stats_to_stats64 as *const () as u64),
        "request_threaded_irq" => f(request_irq as *const () as u64),
        "free_irq" => f(free_irq as *const () as u64),
        "disable_irq_nosync" | "disable_irq" => f(disable_irq as *const () as u64),
        "enable_irq" => f(enable_irq as *const () as u64),
        "netif_napi_add_weight" => f(napi_add as *const () as u64),
        "napi_enable" => f(napi_enable as *const () as u64),
        "napi_disable" => f(napi_disable as *const () as u64),
        "napi_schedule_prep" => f(napi_schedule_prep as *const () as u64),
        "__napi_schedule" | "__napi_schedule_irqoff" => f(napi_schedule as *const () as u64),
        "napi_complete_done" => f(napi_complete_done as *const () as u64),
        "__napi_alloc_skb" => f(napi_alloc_skb as *const () as u64),
        "skb_put" => f(skb_put as *const () as u64),
        "dev_kfree_skb_any_reason" | "dev_kfree_skb_irq_reason" | "kfree_skb_reason" => {
            f(kfree_skb_reason as *const () as u64)
        }
        "eth_type_trans" => f(eth_type_trans as *const () as u64),
        "netif_receive_skb" => f(netif_receive_skb as *const () as u64),
        "skb_copy_and_csum_dev" => f(skb_copy_and_csum_dev as *const () as u64),
        "init_timer_key" => f(init_timer_key as *const () as u64),
        "queue_delayed_work_on" => f(queue_delayed_work as *const () as u64),
        "cancel_delayed_work_sync" => f(cancel_delayed_work_sync as *const () as u64),
        "delayed_work_timer_fn" => f(delayed_work_timer_fn as *const () as u64),
        "mii_link_ok" => f(mii_link_ok as *const () as u64),
        "mii_check_media" => f(mii_check_media as *const () as u64),
        "mii_nway_restart" => f(mii_nway_restart as *const () as u64),
        "generic_mii_ioctl" | "mii_ethtool_get_link_ksettings" | "mii_ethtool_set_link_ksettings" => {
            f(not_supported as *const () as u64)
        }
        _ => None,
    }
}
