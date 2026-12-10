//! The NDIS functions a driver uses as a library, the same for every miniport: memory, events,
//! read-write locks, work items, memory descriptors, strings and processors. One thread: a lock is
//! never contended, and a wait runs ndiskpi's loop (ntos.rs).

use alloc::format;

use ndiskpi::layout::{mdl, unicode_string as us};

use super::ntos::{self, MDL_MAPPED_TO_SYSTEM_VA, MDL_SOURCE_IS_NONPAGED_POOL};
use super::world::{self, Work, r8, say, state, w8, w16, w32, w64};

pub const NDIS_STATUS_SUCCESS: i32 = 0;
pub const NDIS_STATUS_PENDING: i32 = 0x103;
pub const NDIS_STATUS_FAILURE: i32 = 0xc000_0001_u32 as i32;
pub const NDIS_STATUS_RESOURCES: i32 = 0xc000_009a_u32 as i32;
pub const NDIS_STATUS_NOT_SUPPORTED: i32 = 0xc000_00bb_u32 as i32;
const DISPATCH_LEVEL: u8 = 2;

// ---- Memory.

pub extern "win64" fn ndis_allocate_memory_with_tag_priority(_handle: u64, len: u32, _tag: u32, _priority: u32) -> u64 {
    world::allocate(len as u64, 16)
}

pub extern "win64" fn ndis_free_memory_with_tag_priority(_handle: u64, at: u64, _tag: u32) {
    world::free(at);
}

pub extern "win64" fn ndis_free_memory(at: u64, _len: u32, _flags: u32) {
    world::free(at);
}

// ---- Events: an NDIS_EVENT is a KEVENT that stays set (a notification event).

pub extern "win64" fn ndis_initialize_event(event: u64) {
    ntos::init_event(event, 0, false);
}

pub extern "win64" fn ndis_set_event(event: u64) {
    ntos::set_event(event);
}

pub extern "win64" fn ndis_reset_event(event: u64) {
    ntos::reset_event(event);
}

/// Whether it was set before `ms` milliseconds passed (0: no limit).
pub extern "win64" fn ndis_wait_event(event: u64, ms: u32) -> u8 {
    let timeout = (ms != 0).then(|| -(ms as i64) * 10_000);
    (ntos::wait(event, timeout) == ntos::STATUS_SUCCESS) as u8
}

pub extern "win64" fn ndis_m_sleep(microseconds: u32) {
    let ticks = (microseconds as u64 * 1000).div_ceil(524_288);
    if ticks > 0 {
        helix_user::sleep_until(helix_user::time() + ticks);
    }
}

// ---- Read-write locks: one thread, so never contended; the IRQL raised and given back as NDIS
// does (LOCK_STATE_EX keeps the old one in its first byte).

/// NDIS_RWL_AT_DISPATCH_LEVEL: the caller is at DISPATCH_LEVEL already.
const RWL_AT_DISPATCH_LEVEL: u32 = 1;

pub extern "win64" fn ndis_allocate_rw_lock(_handle: u64) -> u64 {
    world::allocate(64, 16)
}

pub extern "win64" fn ndis_free_rw_lock(lock: u64) {
    world::free(lock);
}

pub extern "win64" fn ndis_acquire_rw_lock_read(_lock: u64, state_ex: u64, flags: u32) {
    let old = state().irql;
    if flags & RWL_AT_DISPATCH_LEVEL == 0 {
        state().irql = DISPATCH_LEVEL;
    }
    w8(state_ex, old);
    w8(state_ex + 1, 1); // read
}

pub extern "win64" fn ndis_acquire_rw_lock_write(lock: u64, state_ex: u64, flags: u32) {
    ndis_acquire_rw_lock_read(lock, state_ex, flags);
    w8(state_ex + 1, 2); // write
}

pub extern "win64" fn ndis_release_rw_lock(_lock: u64, state_ex: u64) {
    state().irql = r8(state_ex);
}

// ---- Work items: run in ndiskpi's loop, after the DPCs.

pub extern "win64" fn ndis_allocate_io_work_item(_handle: u64) -> u64 {
    world::allocate(16, 16)
}

pub extern "win64" fn ndis_free_io_work_item(item: u64) {
    world::free(item);
}

pub extern "win64" fn ndis_queue_io_work_item(item: u64, routine: u64, context: u64) {
    state().works.push_back(Work { item, routine, context });
}

/// Runs the work items queued, at PASSIVE_LEVEL; whether there was any.
pub fn run_works() -> bool {
    let mut any = false;
    while let Some(w) = state().works.pop_front() {
        any = true;
        let routine: extern "win64" fn(u64, u64) = unsafe { core::mem::transmute(w.routine) };
        routine(w.context, w.item);
    }
    any
}

// ---- Memory descriptors: ndiskpi's memory is all mapped, so every MDL says so.

/// Fills `m` (an MDL, and room for its page list) as describing `len` bytes at `at`.
pub fn describe(m: u64, at: u64, len: u32) {
    world::zero(m, mdl::SIZE as u64);
    let pages = ((at & 0xfff) + len as u64).div_ceil(4096);
    w16(m + mdl::SIZE_FIELD as u64, (mdl::SIZE as u64 + pages * 8) as u16);
    w16(m + mdl::MDL_FLAGS as u64, MDL_SOURCE_IS_NONPAGED_POOL | MDL_MAPPED_TO_SYSTEM_VA);
    w64(m + mdl::MAPPED_SYSTEM_VA as u64, at);
    w64(m + mdl::START_VA as u64, at & !0xfff);
    w32(m + mdl::BYTE_COUNT as u64, len);
    w32(m + mdl::BYTE_OFFSET as u64, (at & 0xfff) as u32);
    // Its page list (the frames): the physical page of each, where ndiskpi knows it.
    for i in 0..pages {
        let page = (at & !0xfff) + i * 4096;
        w64(m + mdl::SIZE as u64 + i * 8, world::physical(page).map_or(0, |p| p >> 12));
    }
}

pub extern "win64" fn ndis_allocate_mdl(_handle: u64, at: u64, len: u32) -> u64 {
    let pages = ((at & 0xfff) + len as u64).div_ceil(4096);
    let m = world::allocate(mdl::SIZE as u64 + pages * 8, 16);
    if m != 0 {
        describe(m, at, len);
    }
    m
}

pub extern "win64" fn ndis_free_mdl(m: u64) {
    world::free(m);
}

// ---- Strings.

/// NdisInitializeString: `dest` (an NDIS_STRING) made from the ASCII string at `source`, in memory
/// of its own.
pub extern "win64" fn ndis_initialize_string(dest: u64, source: u64) {
    let mut len = 0u64;
    while source != 0 && r8(source + len) != 0 {
        len += 1;
    }
    let buffer = world::allocate((len + 1) * 2, 16);
    for i in 0..len {
        w16(buffer + i * 2, r8(source + i) as u16);
    }
    w16(dest + us::LENGTH as u64, (len * 2) as u16);
    w16(dest + us::MAXIMUM_LENGTH as u64, (len * 2 + 2) as u16);
    w64(dest + us::BUFFER as u64, buffer);
}

// ---- Processors: one.

pub extern "win64" fn ndis_group_active_processor_count(_group: u16) -> u32 {
    1
}

pub extern "win64" fn ndis_processor_number_to_index(number: u32) -> u32 {
    // A PROCESSOR_NUMBER passed by value: group in the low 16 bits, then the number.
    if number & 0x00ff_ffff == 0 { 0 } else { u32::MAX }
}

// ---- What is said and nothing more.

pub extern "win64" fn ndis_write_error_log_entry(_handle: u64, code: u32, count: u32, first: u64) {
    say(&format!(
        "the driver logs an error: {code:#x}{}",
        if count > 0 { format!(" ({first:#x}, ...)") } else { alloc::string::String::new() }
    ));
}

/// What NdisGetVersion gives: NDIS 6.82, Windows 10's since 1903 (the w10 build's own target).
pub extern "win64" fn ndis_get_version() -> u32 {
    0x0006_0052
}
