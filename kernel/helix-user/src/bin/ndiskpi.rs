//! ndiskpi (docs/nucleo.md, hito N17): a driver of Windows, untouched, as a task of Hélix in ring 3.
//!
//! The kernel starts it as every network driver (net.rs, net-protocol.rs): `net`'s channel in slot
//! 0, the card in slot 1, the kernel's control channel in slot 2, and the start's number,
//! FAIL_AFTER and ROGUE in its argument; and the driver (the `.sys` of the sealed disk, as it
//! came) mapped read-only at SYS_AT. It:
//! 1. moves to a stack of its own, bigger than a task's (a driver of Windows has a kernel's);
//! 2. loads the driver at its own base (the PE loader of the ndiskpi crate): its sections, its
//!    relocations, each of its imports given by ndiskpi or the load refused naming what is missing
//!    (W2), its security cookie set; and makes its code code (the kernel's CODE);
//! 3. calls its DriverEntry, which registers a miniport with NDIS (ndis.rs), and is the NDIS that
//!    starts it on the card: MiniportInitializeEx with the card's registers and interrupt as
//!    resources, MiniportRestart, and the OIDs a protocol would send;
//! 4. from then on is the machine around the driver: the interrupt handler and its DPC called each
//!    pass (no interrupts: as N15 and N16), the DPCs and work items it queued, and the frames
//!    between the driver and `net` (bridge.rs).
#![no_std]
#![no_main]

extern crate alloc;

/// A function that gives each of `names` the address of its function (by Windows's ABI), or None.
macro_rules! table {
    ($vis:vis fn $fn:ident { $($name:literal => $f:expr),* $(,)? }) => {
        $vis fn $fn(name: &str) -> Option<u64> {
            match name {
                $($name => Some($f as *const () as u64),)*
                _ => None,
            }
        }
    };
}

#[path = "ndiskpi/bridge.rs"]
mod bridge;
#[path = "ndiskpi/ndis.rs"]
mod ndis;
#[path = "ndiskpi/ntos.rs"]
mod ntos;
#[path = "ndiskpi/util.rs"]
mod util;
#[path = "ndiskpi/world.rs"]
mod world;

use alloc::format;
use alloc::string::String;

use helix_user::heap::Heap;
use helix_user::net::start;
use ndiskpi::pe::{Error, Image};

use world::{fail, say};

#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);

/// Where the kernel maps the driver's file (net.rs): above OWNER_PAGE, read-only.
const SYS_AT: u64 = 0x20_0000_0000;
/// ndiskpi's own stack: 1 MiB, with an unmapped page under it.
const STACK_AT: u64 = 0x3000_0000;
const STACK_PAGES: u64 = 256;

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    if helix_user::memory(STACK_AT, STACK_PAGES) != 0 {
        helix_user::write("ndiskpi: no memory for its stack");
        helix_user::exit(1);
    }
    let top = STACK_AT + STACK_PAGES * world::PAGE;
    unsafe {
        core::arch::asm!("mov rsp, {top}", "call {main}", "ud2", top = in(reg) top, main = sym main, in("rdi") arg,
                         options(noreturn));
    }
}

/// The TSC's rate, measured at the start against the kernel's ticks (KeStallExecutionProcessor).
static mut CYCLES_PER_US: u64 = 1000;

pub fn cycles_per_microsecond() -> u64 {
    unsafe { CYCLES_PER_US }
}

fn measure_tsc() {
    let t0 = helix_user::time() + 1;
    helix_user::sleep_until(t0);
    let c0 = helix_user::cycles();
    helix_user::sleep_until(t0 + 8);
    let cycles = helix_user::cycles() - c0;
    // Eight ticks of 524 288 ns.
    unsafe { CYCLES_PER_US = (cycles * 1000 / (8 * 524_288)).max(1) };
}

/// The driver's file: as long as its headers say (its sections, and its signature after them).
fn the_file() -> &'static [u8] {
    let head = unsafe { core::slice::from_raw_parts(SYS_AT as *const u8, 4096) };
    let pe = u32::from_le_bytes(head[0x3c..0x40].try_into().unwrap()) as usize;
    let sections = u16::from_le_bytes([head[pe + 6], head[pe + 7]]) as usize;
    let optional = u16::from_le_bytes([head[pe + 20], head[pe + 21]]) as usize;
    let table = pe + 24 + optional;
    let mut end = 4096;
    for i in 0..sections {
        let h = table + i * 40;
        let raw_size = u32::from_le_bytes(head[h + 16..h + 20].try_into().unwrap()) as usize;
        let raw = u32::from_le_bytes(head[h + 20..h + 24].try_into().unwrap()) as usize;
        end = end.max(raw + raw_size);
    }
    // The security directory (4): a file offset, not an address of the image.
    let opt = pe + 24;
    let (at, size) = (
        u32::from_le_bytes(head[opt + 112 + 32..opt + 116 + 32].try_into().unwrap()) as usize,
        u32::from_le_bytes(head[opt + 116 + 32..opt + 120 + 32].try_into().unwrap()) as usize,
    );
    end = end.max(at + size);
    unsafe { core::slice::from_raw_parts(SYS_AT as *const u8, end) }
}

/// Where the driver is: its base, for the code that points into it.
static mut DRIVER_BASE: u64 = 0;

extern "C" fn main(arg: u64) -> ! {
    let number = (arg & start::NUMBER) as u32;
    let fail_after = (arg & start::FAIL_AFTER) >> start::FAIL_AFTER_SHIFT;
    let rogue = arg & start::ROGUE != 0;
    measure_tsc();
    if helix_user::device_config(world::DEVICE, &mut world::state().config) < 0 {
        fail("no card");
    }
    let file = the_file();
    let image = Image::read(file).unwrap_or_else(|e| fail(&format!("not a driver of Windows: {e:?}")));
    let wants = image.wants().unwrap_or_else(|e| fail(&format!("its imports: {e:?}")));
    say(&format!("the driver ({} bytes) asks for {} functions of Windows", file.len(), wants.len()));
    let base = image.image_base;
    let cookie = helix_user::cycles().wrapping_mul(0x9e37_79b9_7f4a_7c15) & 0x0000_ffff_ffff_ffff | 1;
    let loaded = match image.load(base, cookie, give) {
        Ok(loaded) => loaded,
        Err(Error::Missing(names)) => {
            fail(&format!("the driver asks for what ndiskpi does not give: {}", names.join(", ")))
        }
        Err(e) => fail(&format!("the driver does not load: {e:?}")),
    };
    let pages = (loaded.len() as u64).div_ceil(world::PAGE);
    if helix_user::memory(base, pages) != 0 {
        fail("no memory for the driver");
    }
    unsafe { core::ptr::copy_nonoverlapping(loaded.as_ptr(), base as *mut u8, loaded.len()) };
    drop(loaded);
    for (start, end) in image.code_ranges() {
        if helix_user::code(base + start, (end - start) / world::PAGE) != 0 {
            fail("the kernel did not make the driver's code code");
        }
    }
    unsafe { DRIVER_BASE = base };
    say(&format!("loaded at {base:#x}: {pages} pages, its code {:?}", image.code_ranges()));
    let entry: extern "win64" fn(u64, u64) -> i32 = unsafe { core::mem::transmute(base + image.entry as u64) };
    let status = ndis::driver_entry(entry);
    say(&format!("DriverEntry gave {status:#x}"));
    if status != 0 {
        fail("the driver did not start");
    }
    ndis::start_the_card(number, fail_after, rogue);
}

/// The byte after the page of the card's first BAR, which is nobody's: the kernel stops it there
/// (W3, and FAIL_AFTER: R1 of N15).
pub fn trespass(why: &str) -> ! {
    let Some((at, size)) = ndis::first_bar() else { fail("no registers were mapped") };
    let beyond = at + size.next_multiple_of(world::PAGE);
    say(&format!("{why}: reading {beyond:#x}, after the card's registers"));
    let _ = world::r8(beyond);
    fail("the byte after the registers was read, and the kernel let it");
}

/// One pass of what ndiskpi does around the driver (the card's interrupt, the DPCs, the work
/// items, the frames): whether anything was done. A wait (ntos.rs) runs it too.
pub fn pump() -> bool {
    ndis::pass()
}

/// What ndiskpi gives a driver: each function by its DLL (any case) and name.
fn give(dll: &str, name: &str) -> Option<u64> {
    match dll.to_ascii_lowercase().as_str() {
        "ntoskrnl.exe" => ntoskrnl(name),
        "hal.dll" => hal(name),
        "ndis.sys" => ndis::table(name),
        _ => None,
    }
}

table! { fn ntoskrnl {
    "KeQueryActiveProcessorCountEx" => ntos::ke_query_active_processor_count_ex,
    "KeGetCurrentProcessorNumberEx" => ntos::ke_get_current_processor_number_ex,
    "KeGetProcessorNumberFromIndex" => ntos::ke_get_processor_number_from_index,
    "KeGetProcessorIndexFromNumber" => ntos::ke_get_processor_index_from_number,
    "KfRaiseIrql" => ntos::kf_raise_irql,
    "KeLowerIrql" => ntos::ke_lower_irql,
    "KeInitializeSpinLock" => ntos::ke_initialize_spin_lock,
    "KeAcquireSpinLockRaiseToDpc" => ntos::ke_acquire_spin_lock_raise_to_dpc,
    "KeReleaseSpinLock" => ntos::ke_release_spin_lock,
    "KeAcquireSpinLockAtDpcLevel" => ntos::ke_acquire_spin_lock_at_dpc_level,
    "KeReleaseSpinLockFromDpcLevel" => ntos::ke_release_spin_lock_from_dpc_level,
    "ExInterlockedInsertTailList" => ntos::ex_interlocked_insert_tail_list,
    "ExInterlockedRemoveHeadList" => ntos::ex_interlocked_remove_head_list,
    "KeInitializeDpc" => ntos::ke_initialize_dpc,
    "KeInsertQueueDpc" => ntos::ke_insert_queue_dpc,
    "KeInitializeMutex" => ntos::ke_initialize_mutex,
    "KeReleaseMutex" => ntos::ke_release_mutex,
    "KeWaitForSingleObject" => ntos::ke_wait_for_single_object,
    "MmMapLockedPagesSpecifyCache" => ntos::mm_map_locked_pages_specify_cache,
    "RtlInitUnicodeString" => ntos::rtl_init_unicode_string,
    "RtlInitializeBitMap" => ntos::rtl_initialize_bit_map,
    "_vsnprintf" => ntos::vsnprintf,
    "_vsnprintf_s" => ntos::vsnprintf_s,
    "MmGetSystemRoutineAddress" => ntos::mm_get_system_routine_address,
    "IoWMIRegistrationControl" => ntos::io_wmi_registration_control,
    "IoGetDeviceProperty" => ntos::io_get_device_property,
    "IofCompleteRequest" => ntos::iof_complete_request,
    "PsCreateSystemThread" => ntos::ps_create_system_thread,
    "_purecall" => ntos::purecall,
    "KeBugCheck" => ntos::ke_bug_check,
} }

table! { fn hal {
    "KeStallExecutionProcessor" => ntos::ke_stall_execution_processor,
} }

/// A name for an address in the driver, for what ndiskpi says.
pub fn in_driver(at: u64) -> String {
    let base = unsafe { DRIVER_BASE };
    if at >= base && at < base + 0x100_0000 { format!("netkvm+{:#x}", at - base) } else { format!("{at:#x}") }
}
