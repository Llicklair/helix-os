//! linuxkpi, the program (docs/nucleo.md, hito N16): a driver of Linux, untouched, as a task of
//! Hélix in ring 3.
//!
//! The kernel starts it as every network driver (net.rs, net-protocol.rs): `net`'s channel in slot
//! 0, the card in slot 1, the kernel's control channel in slot 2, and the start's number,
//! FAIL_AFTER and ROGUE in its argument; and the module (the `.ko` of the sealed disk) mapped
//! read-only at KO_AT, its length in its own ELF header. With ROGUE (D3), once the driver has its
//! card's registers, it reads the byte after their page, which is nobody's, and the kernel must
//! stop it there. Otherwise it:
//! 1. points GS at a block of its own, with the stack canary that Linux's code reads at %gs:0x28;
//! 2. loads the module at MODULE_AT (elf.rs), with what it asks for given by kpi.rs, or says what
//!    is missing and stops (D2), and makes its code code (the kernel's CODE: never writable again);
//! 3. gives it use_io=0, as `modprobe 8139too use_io=0` would: the card's memory window, not its
//!    I/O ports (Ubuntu builds it with CONFIG_8139TOO_PIO);
//! 4. calls init_module: the driver registers itself, linuxkpi offers it its card (probe), and
//!    the driver registers eth0;
//! 5. opens eth0 (ndo_open, as dev_open does), gives `net` its pages and says READY (bridge.rs),
//!    and from then on is the machine around the driver: jiffies, the delayed work that is due, the
//!    interrupt handler (no interrupts yet: called each pass), NAPI's polls, and the frames between
//!    the driver and `net`.
//!
//! It uses the protocol of the kernel's tasks (net-protocol.rs) as it is: Marcos, the author of
//! both, decided so on 2026-12-10 ("it is going to be open source").
#![no_std]
#![no_main]

extern crate alloc;

#[path = "run/bridge.rs"]
mod bridge;
#[path = "run/heap.rs"]
mod heap;
#[path = "run/kpi.rs"]
mod kpi;
#[allow(dead_code)]
#[path = "../../net-protocol.rs"]
mod protocol;
#[path = "run/sys.rs"]
mod sys;

use alloc::format;
use alloc::vec::Vec;

use linuxkpi::elf::{Error, Object};
use linuxkpi::layout::{napi_struct, net_device, net_device_ops, sk_buff};

/// 128 GiB: above OWNER_PAGE, where the kernel puts the pages a task starts with. Only read.
const KO_AT: u64 = 0x20_0000_0000;
const MODULE_AT: u64 = 0x4000_0000;
/// The kernel's control channel (FAIL_AFTER).
const CONTROL: u64 = 2;
/// How often the link is written on the control page, in ticks (about a second).
const LINK_EVERY: u64 = 1907;
/// What NAPI lets a poll take at once (NAPI_POLL_WEIGHT).
const BUDGET: i32 = 64;

/// What GS points at: Linux's code reads its stack canary at %gs:0x28 (word 5).
static mut GS_BLOCK: [u64; 8] = [0; 8];

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    sys::say(&format!("linuxkpi: panic: {info}"));
    sys::exit(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    use protocol::start;
    main((arg & start::NUMBER) as u32, (arg & start::FAIL_AFTER) >> start::FAIL_AFTER_SHIFT, arg & start::ROGUE != 0)
}

/// The byte after the page of the card's registers, which is nobody's: the kernel stops it there.
pub fn trespass(why: &str) -> ! {
    let Some(&(_, _, at, size)) = kpi::state().windows.first() else { kpi::fail("no registers were mapped") };
    let beyond = at + size.next_multiple_of(4096);
    sys::say(&format!("linuxkpi: {why}: reading {beyond:#x}, after the card's registers"));
    let _ = kpi::r8(beyond);
    kpi::fail("the byte after the registers was read, and the kernel let it");
}

/// The bridge to `net`, once eth0 is open (one thread).
struct BridgeCell(core::cell::UnsafeCell<Option<bridge::Bridge>>);
unsafe impl Sync for BridgeCell {}
static BRIDGE: BridgeCell = BridgeCell(core::cell::UnsafeCell::new(None));

fn the_bridge() -> Option<&'static mut bridge::Bridge> {
    unsafe { (*BRIDGE.0.get()).as_mut() }
}

fn move_jiffies() {
    kpi::w64(kpi::JIFFIES.at(), 1000 + sys::time() * sys::NS_PER_TICK / 1_000_000);
}

fn main(number: u32, fail_after: u64, rogue: bool) -> ! {
    let block = &raw mut GS_BLOCK;
    unsafe { (*block)[5] = sys::time().wrapping_mul(0x9e37_79b9_7f4a_7c15) | 0xff };
    if sys::gs(block as u64) != 0 {
        kpi::fail("the kernel did not give it its GS base");
    }
    // The module's length, from its ELF header: its section headers are its end. Ubuntu signs its
    // modules, and the signature comes after them ("~Module signature appended~", 721 bytes for
    // 8139cp.ko): not part of the ELF, and not for linuxkpi to read.
    let header = unsafe { core::slice::from_raw_parts(KO_AT as *const u8, 64) };
    let shoff = u64::from_le_bytes(header[40..48].try_into().unwrap());
    let shentsize = u16::from_le_bytes([header[58], header[59]]) as u64;
    let shnum = u16::from_le_bytes([header[60], header[61]]) as u64;
    let ko_len = shoff + shentsize * shnum;
    let ko = unsafe { core::slice::from_raw_parts(KO_AT as *const u8, ko_len as usize) };
    let object = Object::read(ko).unwrap_or_else(|e| kpi::fail(&format!("not a module of Linux: {e:?}")));
    sys::say(&format!("linuxkpi: the module ({ko_len} bytes) asks for {} functions of Linux", object.wants().len()));
    let layout = object.layout(MODULE_AT);
    let image = match object.load(&layout, kpi::symbol) {
        Ok(image) => image,
        Err(Error::Missing(names)) => {
            kpi::fail(&format!("the module asks for what linuxkpi does not give: {}", names.join(", ")))
        }
        Err(e) => kpi::fail(&format!("the module does not load: {e:?}")),
    };
    if sys::memory(MODULE_AT, layout.pages) != 0 {
        kpi::fail("no memory for the module");
    }
    unsafe { core::ptr::copy_nonoverlapping(image.as_ptr(), MODULE_AT as *mut u8, image.len()) };
    drop(image);
    if sys::code(MODULE_AT, layout.code_pages) != 0 {
        kpi::fail("the kernel did not make the module's code code");
    }
    sys::say(&format!("linuxkpi: loaded at {MODULE_AT:#x}: {} pages, {} of code", layout.pages, layout.code_pages));
    if let Some(use_io) = object.address(&layout, "use_io") {
        kpi::w8(use_io, 0);
        sys::say("linuxkpi: use_io=0 (its memory window, not its ports)");
    }
    move_jiffies();
    let Some(init) = object.address(&layout, "init_module") else { kpi::fail("the module has no init_module") };
    let init: extern "C" fn() -> i32 = unsafe { core::mem::transmute(init) };
    let r = init();
    sys::say(&format!("linuxkpi: init_module gave {r}"));
    if rogue {
        trespass("ROGUE"); // D3
    }
    let dev = kpi::state().netdev;
    if dev == 0 {
        sys::say("linuxkpi: the driver registered no network device");
        loop {
            sys::sleep_until(sys::time() + 1_000_000);
        }
    }
    kpi::set_running(dev);
    let ops = kpi::r64(dev + net_device::NETDEV_OPS as u64);
    let open: extern "C" fn(u64) -> i32 =
        unsafe { core::mem::transmute(kpi::r64(ops + net_device_ops::NDO_OPEN as u64)) };
    sys::say(&format!("linuxkpi: eth0 opened (ndo_open gave {})", open(dev)));
    unsafe { *BRIDGE.0.get() = Some(bridge::Bridge::start(dev, number, fail_after)) };
    sys::say(&format!("linuxkpi: ready, MAC {}, start {number}", kpi::mac(dev)));
    let mut was_up = false;
    let mut look = 0;
    let mut message = [0u8; 64];
    loop {
        move_jiffies();
        let b = the_bridge().unwrap();
        if sys::time() >= look {
            b.link(dev);
            look = sys::time() + LINK_EVERY;
        }
        // The kernel's FAIL_AFTER (R1 of N15): counted from the frames handed so far.
        let got = sys::try_receive(CONTROL, &mut message);
        if got >= 0
            && let Some(count) = protocol::read_fail_after(&message[..got as usize])
            && count > 0
        {
            b.fail_after = b.handed + count as u64;
        }
        let mut busy = kpi::run_works();
        let irqs: Vec<(u64, u32, u64)> =
            kpi::state().irqs.iter().filter(|i| i.enabled).map(|i| (i.handler, i.irq, i.dev_id)).collect();
        for (handler, irq, dev_id) in irqs {
            let handler: extern "C" fn(i32, u64) -> i32 = unsafe { core::mem::transmute(handler) };
            busy |= handler(irq as i32, dev_id) != 0; // IRQ_HANDLED
        }
        let polls = kpi::state().polls.clone();
        for napi in polls {
            let poll: extern "C" fn(u64, i32) -> i32 =
                unsafe { core::mem::transmute(kpi::r64(napi + napi_struct::POLL as u64)) };
            poll(napi, BUDGET);
            busy = true;
        }
        busy |= the_bridge().unwrap().pass(dev);
        let up = kpi::carrier(dev);
        if up != was_up {
            sys::say(&format!(
                "linuxkpi: eth0 {}, {}",
                if up { "has its link" } else { "lost its link" },
                kpi::mac(dev)
            ));
            was_up = up;
        }
        if !busy {
            sys::sleep_until(sys::time() + 1);
        }
    }
}

/// A frame the driver received (netif_receive_skb, napi_gro_receive): to `net` (bridge.rs). The
/// first few are said.
pub fn received(skb: u64) {
    let s = kpi::state();
    s.frames_in += 1;
    if s.frames_in <= 3 {
        let proto = kpi::r16(skb + sk_buff::PROTOCOL as u64).swap_bytes();
        let len = kpi::r32(skb + sk_buff::LEN as u64);
        sys::say(&format!("linuxkpi: frame {} from the card: protocol {proto:#06x}, {len} bytes", s.frames_in));
    }
    if let Some(b) = the_bridge() {
        b.rx(skb);
    }
    kpi::free_skb(skb);
}
