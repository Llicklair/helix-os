//! What a driver asks of ntoskrnl.exe and of HAL.dll (31 of NetKVM's 100 imports), for one thread
//! and no interrupts: a spin lock is never contended, the IRQL is a number the driver is told
//! back, a DPC runs in ndiskpi's loop, and a wait runs that loop until what it waits for happens.
//! Each function has Windows's calling convention for x86-64 (`extern "win64"`).

use ndiskpi::layout::{
    dispatcher_header as dh, kdpc, list_entry as le, mdl, processor_number, rtl_bitmap, unicode_string as us,
};
use ndiskpi::printf;

use super::world::{fail, r8, r16, r32, r64, say, state, w8, w16, w32, w64};

pub const STATUS_SUCCESS: i32 = 0;
pub const STATUS_TIMEOUT: i32 = 0x102;
pub const STATUS_UNSUCCESSFUL: i32 = 0xc000_0001_u32 as i32;
pub const STATUS_NOT_SUPPORTED: i32 = 0xc000_00bb_u32 as i32;
pub const STATUS_INVALID_PARAMETER: i32 = 0xc000_000d_u32 as i32;
const DISPATCH_LEVEL: u8 = 2;
/// DISPATCHER_HEADER's Type: an event that stays set, one that wakes one waiter, a mutex.
const NOTIFICATION_EVENT: u8 = 0;
const SYNCHRONIZATION_EVENT: u8 = 1;
const MUTANT: u8 = 2;
/// MDL's flags: its pages are mapped in system space, at MappedSystemVa.
pub const MDL_MAPPED_TO_SYSTEM_VA: u16 = 0x0001;
pub const MDL_SOURCE_IS_NONPAGED_POOL: u16 = 0x0004;

// ---- Processors: one.

pub extern "win64" fn ke_query_active_processor_count_ex(_group: u16) -> u32 {
    1
}

pub extern "win64" fn ke_get_current_processor_number_ex(number: u64) -> u32 {
    if number != 0 {
        w32(number, 0); // group 0, number 0
    }
    0
}

pub extern "win64" fn ke_get_processor_number_from_index(index: u32, number: u64) -> i32 {
    if index != 0 {
        return STATUS_INVALID_PARAMETER;
    }
    w16(number + processor_number::GROUP as u64, 0);
    w8(number + processor_number::NUMBER as u64, 0);
    w8(number + processor_number::RESERVED as u64, 0);
    STATUS_SUCCESS
}

pub extern "win64" fn ke_get_processor_index_from_number(number: u64) -> u32 {
    let (group, n) = (r16(number + processor_number::GROUP as u64), r8(number + processor_number::NUMBER as u64));
    if group == 0 && n == 0 { 0 } else { u32::MAX } // INVALID_PROCESSOR_INDEX
}

// ---- IRQL and spin locks: never contended.

pub extern "win64" fn kf_raise_irql(new: u8) -> u8 {
    let s = state();
    let old = s.irql;
    s.irql = new;
    old
}

pub extern "win64" fn ke_lower_irql(new: u8) {
    state().irql = new;
}

pub extern "win64" fn ke_initialize_spin_lock(lock: u64) {
    w64(lock, 0);
}

pub extern "win64" fn ke_acquire_spin_lock_raise_to_dpc(_lock: u64) -> u8 {
    kf_raise_irql(DISPATCH_LEVEL)
}

pub extern "win64" fn ke_release_spin_lock(_lock: u64, old: u8) {
    state().irql = old;
}

pub extern "win64" fn ke_acquire_spin_lock_at_dpc_level(_lock: u64) {}

pub extern "win64" fn ke_release_spin_lock_from_dpc_level(_lock: u64) {}

// ---- Lists, under a lock that is never contended.

pub extern "win64" fn ex_interlocked_insert_tail_list(head: u64, entry: u64, _lock: u64) -> u64 {
    let last = r64(head + le::BLINK as u64);
    w64(entry + le::FLINK as u64, head);
    w64(entry + le::BLINK as u64, last);
    w64(last + le::FLINK as u64, entry);
    w64(head + le::BLINK as u64, entry);
    if last == head { 0 } else { last }
}

pub extern "win64" fn ex_interlocked_remove_head_list(head: u64, _lock: u64) -> u64 {
    let first = r64(head + le::FLINK as u64);
    if first == head {
        return 0;
    }
    let next = r64(first + le::FLINK as u64);
    w64(head + le::FLINK as u64, next);
    w64(next + le::BLINK as u64, head);
    first
}

// ---- DPCs: run in ndiskpi's loop, in the order they were queued.

pub extern "win64" fn ke_initialize_dpc(dpc: u64, routine: u64, context: u64) {
    super::world::zero(dpc, kdpc::SIZE as u64);
    w8(dpc + kdpc::TYPE as u64, 0x13); // DpcObject
    w64(dpc + kdpc::DEFERRED_ROUTINE as u64, routine);
    w64(dpc + kdpc::DEFERRED_CONTEXT as u64, context);
}

/// Whether it was queued now (not already queued). DpcData says it is queued, as in Windows.
pub extern "win64" fn ke_insert_queue_dpc(dpc: u64, a1: u64, a2: u64) -> u8 {
    if r64(dpc + kdpc::DPC_DATA as u64) != 0 {
        return 0;
    }
    w64(dpc + kdpc::DPC_DATA as u64, 1);
    w64(dpc + kdpc::SYSTEM_ARGUMENT1 as u64, a1);
    w64(dpc + kdpc::SYSTEM_ARGUMENT2 as u64, a2);
    state().dpcs.push_back(super::world::Dpc { kdpc: dpc });
    1
}

/// Runs the DPCs queued, at DISPATCH_LEVEL; whether there was any.
pub fn run_dpcs() -> bool {
    let mut any = false;
    while let Some(d) = state().dpcs.pop_front() {
        any = true;
        let dpc = d.kdpc;
        w64(dpc + kdpc::DPC_DATA as u64, 0);
        let routine: extern "win64" fn(u64, u64, u64, u64) =
            unsafe { core::mem::transmute(r64(dpc + kdpc::DEFERRED_ROUTINE as u64)) };
        let old = kf_raise_irql(DISPATCH_LEVEL);
        routine(
            dpc,
            r64(dpc + kdpc::DEFERRED_CONTEXT as u64),
            r64(dpc + kdpc::SYSTEM_ARGUMENT1 as u64),
            r64(dpc + kdpc::SYSTEM_ARGUMENT2 as u64),
        );
        state().irql = old;
    }
    any
}

// ---- Events and mutexes, and waiting for them.

pub fn init_event(event: u64, kind: u8, signaled: bool) {
    super::world::zero(event, dh::SIZE as u64);
    w8(event + dh::TYPE as u64, kind);
    w8(event + dh::SIZE_FIELD as u64, (dh::SIZE / 4) as u8);
    w32(event + dh::SIGNAL_STATE as u64, signaled as u32);
    let list = event + dh::WAIT_LIST_HEAD as u64;
    w64(list + le::FLINK as u64, list);
    w64(list + le::BLINK as u64, list);
}

pub fn set_event(event: u64) -> bool {
    let was = r32(event + dh::SIGNAL_STATE as u64) != 0;
    w32(event + dh::SIGNAL_STATE as u64, 1);
    was
}

pub fn reset_event(event: u64) {
    w32(event + dh::SIGNAL_STATE as u64, 0);
}

pub extern "win64" fn ke_initialize_mutex(mutex: u64, _level: u32) {
    init_event(mutex, MUTANT, true);
}

pub extern "win64" fn ke_release_mutex(mutex: u64, _wait: u8) -> i32 {
    let at = mutex + dh::SIGNAL_STATE as u64;
    let before = r32(at) as i32;
    w32(at, (before + 1) as u32);
    before
}

/// Waits for `object` (an event or a mutex): takes it if it is there; if not, runs ndiskpi's loop
/// (the card, the DPCs, the work items) until it is, or until `timeout` (100 ns units, negative:
/// from now; none: forever) passes. With nothing that could ever set it, it says so and stops.
pub fn wait(object: u64, timeout: Option<i64>) -> i32 {
    let ticks = timeout.map(|t| if t < 0 { (-t) as u64 / 5243 + 1 } else { 0 }); // a tick is 524 288 ns
    let until = ticks.map(|t| helix_user::time() + t);
    let mut idle = 0u64;
    loop {
        if take(object) {
            return STATUS_SUCCESS;
        }
        if until.is_some_and(|u| helix_user::time() >= u) {
            return STATUS_TIMEOUT;
        }
        if super::pump() {
            idle = 0;
        } else {
            idle += 1;
            helix_user::sleep_until(helix_user::time() + 1);
            if until.is_none() && idle > 20_000 {
                fail("the driver waits forever for something nothing will do");
            }
        }
    }
}

fn take(object: u64) -> bool {
    let kind = r8(object + dh::TYPE as u64);
    let at = object + dh::SIGNAL_STATE as u64;
    let signal = r32(at) as i32;
    if signal <= 0 {
        return false;
    }
    match kind {
        NOTIFICATION_EVENT => {}
        SYNCHRONIZATION_EVENT => w32(at, 0),
        MUTANT => w32(at, (signal - 1) as u32),
        _ => {}
    }
    true
}

pub extern "win64" fn ke_wait_for_single_object(
    object: u64,
    _reason: u32,
    _mode: u8,
    _alertable: u8,
    timeout: u64,
) -> i32 {
    wait(object, (timeout != 0).then(|| r64(timeout) as i64))
}

// ---- Memory descriptors: all of ndiskpi's memory is mapped.

pub extern "win64" fn mm_map_locked_pages_specify_cache(
    m: u64,
    _mode: u8,
    _cache: u32,
    _requested: u64,
    _bugcheck: u32,
    _priority: u32,
) -> u64 {
    let flags = r16(m + mdl::MDL_FLAGS as u64);
    if flags & (MDL_MAPPED_TO_SYSTEM_VA | MDL_SOURCE_IS_NONPAGED_POOL) != 0 {
        return r64(m + mdl::MAPPED_SYSTEM_VA as u64);
    }
    r64(m + mdl::START_VA as u64) + r32(m + mdl::BYTE_OFFSET as u64) as u64
}

// ---- Strings, bitmaps, formatting.

pub extern "win64" fn rtl_init_unicode_string(dest: u64, source: u64) {
    let mut len = 0u64;
    if source != 0 {
        while r16(source + len * 2) != 0 {
            len += 1;
        }
    }
    w16(dest + us::LENGTH as u64, (len * 2) as u16);
    w16(dest + us::MAXIMUM_LENGTH as u64, if source == 0 { 0 } else { (len * 2 + 2) as u16 });
    w64(dest + us::BUFFER as u64, source);
}

pub extern "win64" fn rtl_initialize_bit_map(header: u64, buffer: u64, size: u32) {
    w32(header + rtl_bitmap::SIZE_OF_BIT_MAP as u64, size);
    w64(header + rtl_bitmap::BUFFER as u64, buffer);
}

pub extern "win64" fn vsnprintf(buffer: u64, count: u64, format: u64, args: u64) -> i32 {
    unsafe { printf::vsnprintf(buffer as *mut u8, count as usize, format as *const u8, args as *const u64) }
}

pub extern "win64" fn vsnprintf_s(buffer: u64, size: u64, count: u64, format: u64, args: u64) -> i32 {
    unsafe {
        printf::vsnprintf_s(buffer as *mut u8, size as usize, count as usize, format as *const u8, args as *const u64)
    }
}

// ---- What the driver may look up by name: WmiTraceMessage, which its tracing (WPP) calls without
// looking whether it was found, and does nothing here; nothing else (it does without, as on an
// older Windows).

pub extern "win64" fn mm_get_system_routine_address(name: u64) -> u64 {
    let name = super::world::unicode(name);
    if name == "WmiTraceMessage" {
        return wmi_trace_message as *const () as u64;
    }
    say(&alloc::format!("the driver looks for {name}: not given"));
    0
}

/// WmiTraceMessage(LoggerHandle, MessageFlags, MessageGuid, MessageNumber, ...): a trace nobody
/// collects.
extern "win64" fn wmi_trace_message() -> i32 {
    STATUS_SUCCESS
}

// ---- WMI and the device's properties: not here.

pub extern "win64" fn io_wmi_registration_control(_device: u64, _action: u32) -> i32 {
    STATUS_SUCCESS
}

pub extern "win64" fn io_get_device_property(
    _device: u64,
    _property: u32,
    _len: u32,
    _buffer: u64,
    result: u64,
) -> i32 {
    if result != 0 {
        w32(result, 0);
    }
    STATUS_NOT_SUPPORTED
}

pub extern "win64" fn iof_complete_request(_irp: u64, _boost: u8) {
    fail("the driver completes a request (an IRP) ndiskpi never sent it");
}

// ---- Threads: see main.rs (PsCreateSystemThread).

pub extern "win64" fn ps_create_system_thread(
    _handle: u64,
    _access: u32,
    _attributes: u64,
    _process: u64,
    _client: u64,
    _routine: u64,
    _context: u64,
) -> i32 {
    say("the driver asks for a thread of its own: not given");
    STATUS_UNSUCCESSFUL
}

// ---- The end.

pub extern "win64" fn purecall() -> i32 {
    fail("the driver called a pure virtual function (_purecall)");
}

pub extern "win64" fn ke_bug_check(code: u32) {
    fail(&alloc::format!("the driver stopped the machine: KeBugCheck({code:#x})"));
}

// ---- HAL.dll: a short wait, by the TSC.

pub extern "win64" fn ke_stall_execution_processor(microseconds: u32) {
    let end = helix_user::cycles() + microseconds as u64 * super::cycles_per_microsecond();
    while helix_user::cycles() < end {
        core::hint::spin_loop();
    }
}
