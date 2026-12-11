//! helix-boot: the UEFI application that starts the Hélix kernel (docs/nucleo.md).
//!
//! It carries the kernel ELF inside, loads its segments into fresh pages, builds page
//! tables (physical memory mapped twice: at its own address, so this code keeps running,
//! and at PHYSICAL_OFFSET for the kernel; the kernel at KERNEL_BASE), records the memory
//! map, leaves the firmware (ExitBootServices) and jumps to the kernel. On the way it reads
//! the files of `\HELIX\PROGRAMS` on its own partition into memory, for the kernel to run
//! (there is no disk driver yet). It also passes on where ACPI's tables are, and a page below
//! 1 MiB for the other CPUs to start in (mejora 13). Only the few firmware calls it needs are
//! declared here, from the UEFI specification: no crates from outside.
//!
//! Hito N20: with Secure Boot on, the firmware started this loader only because a key of its db
//! signed it, and the loader starts a slot's kernel only if one of those keys signed it too
//! (helix-sign: the signature after the ELF). One that is not is refused, and the loader goes to
//! the good slot, as when a version uses up its tries.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr;

use helix_bootinfo::{self as bi, BootInfo, File, Framebuffer, MemoryDescriptor, Segment};
use helix_sign::{efi, kernel as signed};

static KERNEL: &[u8] = include_bytes!(env!("HELIX_KERNEL_ELF"));

/// Hito N19: the two slots of an installed disk (kernel/slots-protocol.rs, the kernel's and the
/// installer's too).
#[allow(dead_code)]
mod slots {
    include!("../../slots-protocol.rs");
}

/// Hito N20: the kernel's SHA-256, for its signature (the one ring 3 and the kernel use).
#[allow(dead_code)]
#[path = "../../helix-user/src/sha256.rs"]
mod sha256;

type Handle = *mut c_void;
type Status = usize;
const SUCCESS: Status = 0;
const BUFFER_TOO_SMALL: Status = (1 << 63) | 5;
const ALLOCATE_ANY_PAGES: u32 = 0;
const ALLOCATE_MAX_ADDRESS: u32 = 1;
const LOADER_DATA: u32 = 2;
const PAGE: u64 = 4096;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const GRAPHICS_OUTPUT: Guid = Guid(0x9042_a9de, 0x23dc, 0x4a38, [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a]);
const LOADED_IMAGE: Guid = Guid(0x5b1b_31a1, 0x9562, 0x11d2, [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const SIMPLE_FILE_SYSTEM: Guid = Guid(0x964e_5b22, 0x6459, 0x11d2, [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
// Hito N19: the partition helix-boot came from, sector by sector (the slots' state, in sector 2).
const BLOCK_IO: Guid = Guid(0x964e_5b21, 0x6459, 0x11d2, [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
// ampliacion.md, E1: ACPI's tables, 2.0 and later, and 1.0 (mejora 13 reads the MADT in them).
const ACPI_20: Guid = Guid(0x8868_e871, 0xe4f1, 0x11d3, [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81]);
const ACPI_10: Guid = Guid(0xeb9d_2d30, 0x2d88, 0x11d3, [0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d]);
// Hito N20: the firmware's variables: SecureBoot (EFI_GLOBAL_VARIABLE), and the keys it trusts, db.
const GLOBAL_VARIABLE: Guid = Guid(0x8be4_df61, 0x93ca, 0x11d2, [0xaa, 0x0d, 0x00, 0xe0, 0x98, 0x03, 0x2b, 0x8c]);
const SECURITY_DATABASE: Guid = {
    let (a, b, c, d) = efi::SECURITY_DATABASE;
    Guid(a, b, c, d)
};

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct SystemTable {
    hdr: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: Handle,
    con_in: *mut c_void,
    console_out_handle: Handle,
    con_out: *mut c_void,
    standard_error_handle: Handle,
    std_err: *mut c_void,
    runtime_services: *mut c_void,
    boot_services: *const BootServices,
    /// The configuration table: its entries (a GUID and a pointer each).
    table_entries: usize,
    configuration_table: *const ConfigurationEntry,
}

#[repr(C)]
struct ConfigurationEntry {
    guid: Guid,
    table: *const c_void,
}

/// Where the ACPI tables start (their RSDP), as the configuration table says: 2.0's if it has
/// them, 1.0's otherwise; 0 for none.
fn acpi(system: *const SystemTable) -> u64 {
    let (count, entries) = unsafe { ((*system).table_entries, (*system).configuration_table) };
    let same = |a: &Guid, b: &Guid| a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 == b.3;
    let find = |wanted: &Guid| {
        (0..count).map(|i| unsafe { &*entries.add(i) }).find(|e| same(&e.guid, wanted)).map(|e| e.table as u64)
    };
    if entries.is_null() {
        return 0;
    }
    find(&ACPI_20).or_else(|| find(&ACPI_10)).unwrap_or(0)
}

/// EFI_RUNTIME_SERVICES, up to GetVariable: GetTime (hito N13) and GetVariable (hito N20).
#[repr(C)]
struct RuntimeServices {
    hdr: TableHeader,
    get_time: unsafe extern "efiapi" fn(*mut Time, *mut c_void) -> Status,
    _set_time: usize,
    _wakeup_time: [usize; 2],
    _virtual_memory: [usize; 2],
    get_variable: unsafe extern "efiapi" fn(*const u16, *const Guid, *mut u32, *mut usize, *mut u8) -> Status,
}

/// EFI_TIME.
#[repr(C)]
#[derive(Default)]
struct Time {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    _pad1: u8,
    nanosecond: u32,
    time_zone: i16,
    daylight: u8,
    _pad2: u8,
}

/// The firmware's clock, in seconds since 1970 (UTC), or 0 if it has none. A time zone of
/// 2047 is "unspecified": the clock is taken as UTC, as QEMU's is.
fn firmware_time(system: *const SystemTable) -> u64 {
    let rt = unsafe { (*system).runtime_services } as *const RuntimeServices;
    if rt.is_null() {
        return 0;
    }
    let mut t = Time::default();
    if unsafe { ((*rt).get_time)(&mut t, ptr::null_mut()) } != SUCCESS || t.month == 0 || t.day == 0 {
        return 0;
    }
    // Days since 1970-01-01 of a date of the Gregorian calendar (Howard Hinnant's days_from_civil).
    let (y, m, d) = (t.year as i64 - (t.month <= 2) as i64, t.month as i64, t.day as i64);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut seconds = days * 86_400 + t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64;
    if t.time_zone != 2047 {
        seconds += t.time_zone as i64 * 60; // UTC = local time + TimeZone, in minutes
    }
    seconds.max(0) as u64
}

/// EFI_BOOT_SERVICES, in the specification's order. The entries helix-boot does not call
/// are placeholders of the right size.
#[repr(C)]
struct BootServices {
    hdr: TableHeader,
    _tpl: [usize; 2],
    allocate_pages: unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status,
    _free_pages: usize,
    get_memory_map: unsafe extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> Status,
    allocate_pool: unsafe extern "efiapi" fn(u32, usize, *mut *mut u8) -> Status,
    _free_pool: usize,
    _events: [usize; 6],
    _install_protocols: [usize; 3],
    handle_protocol: unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status,
    _more_protocols: [usize; 5],
    _images: [usize; 4],
    exit_boot_services: unsafe extern "efiapi" fn(Handle, usize) -> Status,
    _monotonic_count: usize,
    _stall: usize,
    set_watchdog_timer: unsafe extern "efiapi" fn(usize, u64, usize, *const u16) -> Status,
    _drivers: [usize; 2],
    _open_protocol: [usize; 3],
    _library: [usize; 2],
    locate_protocol: unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> Status,
}

#[repr(C)]
struct GraphicsOutput {
    _query_mode: usize,
    _set_mode: usize,
    _blt: usize,
    mode: *const GraphicsMode,
}

#[repr(C)]
struct GraphicsMode {
    max_mode: u32,
    mode: u32,
    info: *const GraphicsModeInfo,
    size_of_info: usize,
    frame_buffer_base: u64,
    frame_buffer_size: usize,
}

#[repr(C)]
struct GraphicsModeInfo {
    version: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    _pixel_masks: [u32; 4],
    stride: u32,
}

/// The start of EFI_LOADED_IMAGE_PROTOCOL: the device it was loaded from.
#[repr(C)]
struct LoadedImage {
    _revision: u32,
    _parent: Handle,
    _system: *const SystemTable,
    device: Handle,
}

/// EFI_BLOCK_IO_PROTOCOL (UEFI 2.10, 13.9), and the start of its media.
#[repr(C)]
struct BlockIo {
    _revision: u64,
    media: *const BlockIoMedia,
    _reset: usize,
    read_blocks: unsafe extern "efiapi" fn(*mut BlockIo, u32, u64, usize, *mut u8) -> Status,
    write_blocks: unsafe extern "efiapi" fn(*mut BlockIo, u32, u64, usize, *const u8) -> Status,
    flush_blocks: unsafe extern "efiapi" fn(*mut BlockIo) -> Status,
}

#[repr(C)]
struct BlockIoMedia {
    media_id: u32,
    _removable: u8,
    _present: u8,
    _logical_partition: u8,
    read_only: u8,
    _write_caching: u8,
    block_size: u32,
}

#[repr(C)]
struct FileSystem {
    _revision: u64,
    open_volume: unsafe extern "efiapi" fn(*mut FileSystem, *mut *mut FileHandle) -> Status,
}

/// EFI_FILE_PROTOCOL, up to what helix-boot calls.
#[repr(C)]
struct FileHandle {
    _revision: u64,
    open: unsafe extern "efiapi" fn(*mut FileHandle, *mut *mut FileHandle, *const u16, u64, u64) -> Status,
    close: unsafe extern "efiapi" fn(*mut FileHandle) -> Status,
    _delete: usize,
    read: unsafe extern "efiapi" fn(*mut FileHandle, *mut usize, *mut u8) -> Status,
}
const READ_ONLY: u64 = 1;
const DIRECTORY: u64 = 0x10;

// --- The serial port, written directly: the test reads it, and it works after the firmware leaves.
fn outb(port: u16, value: u8) {
    unsafe { core::arch::asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) }
}
fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe { core::arch::asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags)) }
    value
}
struct Serial;
impl Write for Serial {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                self.write_str("\r")?;
            }
            while inb(0x3f8 + 5) & 0x20 == 0 {}
            outb(0x3f8, b);
        }
        Ok(())
    }
}
macro_rules! say {
    ($($t:tt)*) => { let _ = writeln!(Serial, "HELIX-BOOT: {}", format_args!($($t)*)); };
}

fn fail(why: &str) -> ! {
    say!("FAIL: {why}");
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    say!("FAIL: panic: {info}");
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

struct Loader {
    bs: &'static BootServices,
}

impl Loader {
    /// `pages` zeroed pages of memory type `kind`, at their physical address (the firmware
    /// maps memory one to one).
    fn pages(&self, pages: u64, kind: u32) -> u64 {
        let mut at = 0u64;
        if unsafe { (self.bs.allocate_pages)(ALLOCATE_ANY_PAGES, kind, pages as usize, &mut at) } != SUCCESS {
            fail("out of memory");
        }
        unsafe { ptr::write_bytes(at as *mut u8, 0, (pages * PAGE) as usize) };
        at
    }

    /// The table that `table[index]` points to, made if it is not there yet.
    fn next(&self, table: u64, index: u64) -> u64 {
        let entry = unsafe { &mut *(table as *mut u64).add(index as usize) };
        if *entry & PRESENT == 0 {
            *entry = self.pages(1, bi::MEMORY_BOOT) | PRESENT | WRITABLE;
        }
        *entry & ADDRESS
    }

    fn map_4k(&self, root: u64, virt: u64, phys: u64) {
        let pdpt = self.next(root, (virt >> 39) & 511);
        let pd = self.next(pdpt, (virt >> 30) & 511);
        let pt = self.next(pd, (virt >> 21) & 511);
        unsafe { *(pt as *mut u64).add(((virt >> 12) & 511) as usize) = phys | PRESENT | WRITABLE };
    }

    fn map_2m(&self, root: u64, virt: u64, phys: u64, flags: u64) {
        let pdpt = self.next(root, (virt >> 39) & 511);
        let pd = self.next(pdpt, (virt >> 30) & 511);
        unsafe { *(pd as *mut u64).add(((virt >> 21) & 511) as usize) = phys | PRESENT | WRITABLE | HUGE | flags };
    }
}

/// "\HELIX\PROGRAMS", as UEFI names files (UTF-16, ended by 0).
const PROGRAMS: [u16; 16] = {
    let ascii = b"\\HELIX\\PROGRAMS\0";
    let mut name = [0u16; 16];
    let mut i = 0;
    while i < ascii.len() {
        name[i] = ascii[i] as u16;
        i += 1;
    }
    name
};

/// A path as UEFI names files (UTF-16, ended by 0), from ASCII.
const fn utf16<const N: usize>(ascii: &[u8]) -> [u16; N] {
    let mut name = [0u16; N];
    let mut i = 0;
    while i < ascii.len() && i < N - 1 {
        name[i] = ascii[i] as u16;
        i += 1;
    }
    name
}

/// Hito N19: each slot's kernel, on the boot partition.
const SLOT_KERNELS: [[u16; 16]; 2] = [utf16(b"\\HELIX\\A\\KERNEL"), utf16(b"\\HELIX\\B\\KERNEL")];

/// Hito N20: a variable of the firmware's, whole, in pages of the loader's; None if it has none.
fn variable(boot: &Loader, system: *const SystemTable, name: &[u16], vendor: &Guid) -> Option<&'static [u8]> {
    let rt = unsafe { (*system).runtime_services } as *const RuntimeServices;
    if rt.is_null() {
        return None;
    }
    let get = unsafe { (*rt).get_variable };
    let mut size = 0usize;
    if unsafe { get(name.as_ptr(), vendor, ptr::null_mut(), &mut size, ptr::null_mut()) } != BUFFER_TOO_SMALL
        || size == 0
    {
        return None;
    }
    let at = boot.pages((size as u64).div_ceil(PAGE), LOADER_DATA);
    if unsafe { get(name.as_ptr(), vendor, ptr::null_mut(), &mut size, at as *mut u8) } != SUCCESS {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(at as *const u8, size) })
}

/// Hito N20: what the loader trusts a kernel by. With Secure Boot on, the keys of the firmware's db
/// (none, if it could not read them: then no slot's kernel starts); with it off, nothing is checked,
/// as the firmware checked nothing.
struct Trust {
    db: Option<&'static [u8]>,
}

/// Whose key signed the kernel (the common name of its certificate), for BootInfo.
#[derive(Clone, Copy)]
struct Signer {
    name: [u8; bi::SIGNER],
    len: usize,
}

impl Signer {
    const NOBODY: Signer = Signer { name: [0; bi::SIGNER], len: 0 };

    fn of(name: &[u8]) -> Signer {
        let mut s = Signer::NOBODY;
        s.len = name.len().min(bi::SIGNER);
        s.name[..s.len].copy_from_slice(&name[..s.len]);
        s
    }

    fn text(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len]).unwrap_or("?")
    }
}

impl Trust {
    fn new(boot: &Loader, system: *const SystemTable) -> Trust {
        const SECURE_BOOT: [u16; 11] = utf16(b"SecureBoot");
        const DB: [u16; 3] = utf16(b"db");
        let on = variable(boot, system, &SECURE_BOOT, &GLOBAL_VARIABLE).is_some_and(|v| v == [1]);
        if !on {
            say!("helix-boot: secure boot: off: no kernel is checked");
            return Trust { db: None };
        }
        let db = variable(boot, system, &DB, &SECURITY_DATABASE).unwrap_or(&[]);
        let mut keys = 0;
        efi::keys(db, &mut |key, name| {
            keys += 1;
            say!(
                "helix-boot: secure boot: on: db key {keys}, RSA {} bits, {}",
                key.bits(),
                core::str::from_utf8(name).unwrap_or("?")
            );
        });
        if keys == 0 {
            say!("helix-boot: secure boot: on, but no RSA key in db: no slot's kernel can start");
        }
        Trust { db: Some(db) }
    }

    fn secure(&self) -> bool {
        self.db.is_some()
    }

    /// The ELF of the kernel `file` and whose key signed it, if this loader may start it.
    fn check<'a>(&self, file: &'a [u8]) -> Result<(&'a [u8], Signer), &'static str> {
        let Some(db) = self.db else {
            return Ok((signed::split(file).map_or(file, |(elf, _)| elf), Signer::NOBODY));
        };
        let (elf, signature) = signed::split(file).ok_or("it carries no signature")?;
        let (name, _) =
            efi::signed_by(db, &sha256::hash(elf), signature).ok_or("no key of the firmware's db signed it")?;
        Ok((elf, Signer::of(name)))
    }
}

/// The partition helix-boot came from, as blocks (the slots' state) and as files (their kernels).
struct Partition {
    device: Handle,
    block: *mut BlockIo,
    media_id: u32,
    read_only: bool,
    /// A page for the state's sector.
    page: *mut u8,
}

impl Partition {
    fn new(boot: &Loader, image: Handle) -> Option<Partition> {
        let bs = boot.bs;
        let mut loaded: *mut c_void = ptr::null_mut();
        let mut block: *mut c_void = ptr::null_mut();
        let device = unsafe {
            if (bs.handle_protocol)(image, &LOADED_IMAGE, &mut loaded) != SUCCESS {
                return None;
            }
            (*(loaded as *const LoadedImage)).device
        };
        if unsafe { (bs.handle_protocol)(device, &BLOCK_IO, &mut block) } != SUCCESS {
            return None;
        }
        let block = block as *mut BlockIo;
        let (media_id, block_size, read_only) = unsafe {
            let media = &*(*block).media;
            (media.media_id, media.block_size, media.read_only != 0)
        };
        if block_size as usize != slots::STATE_BYTES {
            return None;
        }
        let page = boot.pages(1, LOADER_DATA) as *mut u8;
        Some(Partition { device, block, media_id, read_only, page })
    }

    fn sector(&self) -> &'static mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.page, slots::STATE_BYTES) }
    }

    /// The slots' state, if the partition has one.
    fn read_state(&self) -> Option<slots::State> {
        let read = unsafe {
            ((*self.block).read_blocks)(self.block, self.media_id, slots::STATE_SECTOR, slots::STATE_BYTES, self.page)
        };
        if read != SUCCESS {
            return None;
        }
        slots::State::decode(self.sector())
    }

    fn write_state(&self, state: &slots::State) {
        self.sector().copy_from_slice(&state.encode());
        let (block, id) = (self.block, self.media_id);
        let written = !self.read_only
            && unsafe {
                ((*block).write_blocks)(block, id, slots::STATE_SECTOR, slots::STATE_BYTES, self.page) == SUCCESS
                    && ((*block).flush_blocks)(block) == SUCCESS
            };
        if !written {
            say!("helix-boot: slots: the state could not be written back");
        }
    }

    /// The kernel file of `slot`, the first `length` bytes (the installer made it in one run; its
    /// length is the state's).
    fn kernel(&self, boot: &Loader, slot: u8, length: u64) -> &'static [u8] {
        let bs = boot.bs;
        let mut fs: *mut c_void = ptr::null_mut();
        let mut volume: *mut FileHandle = ptr::null_mut();
        let mut file: *mut FileHandle = ptr::null_mut();
        unsafe {
            if (bs.handle_protocol)(self.device, &SIMPLE_FILE_SYSTEM, &mut fs) != SUCCESS
                || ((*(fs as *mut FileSystem)).open_volume)(fs as *mut FileSystem, &mut volume) != SUCCESS
                || ((*volume).open)(volume, &mut file, SLOT_KERNELS[slot as usize].as_ptr(), READ_ONLY, 0) != SUCCESS
            {
                fail("the slot's kernel is not on the boot partition");
            }
        }
        let at = boot.pages(length.div_ceil(PAGE).max(1), LOADER_DATA);
        let mut done = 0;
        while done < length {
            let mut n = (length - done) as usize;
            if unsafe { ((*file).read)(file, &mut n, (at + done) as *mut u8) } != SUCCESS || n == 0 {
                fail("the slot's kernel could not be read whole");
            }
            done += n as u64;
        }
        unsafe {
            ((*file).close)(file);
            ((*volume).close)(volume);
        }
        unsafe { core::slice::from_raw_parts(at as *const u8, length as usize) }
    }
}

/// What the loader starts on a disk with two slots.
enum Start {
    /// A slot's kernel (its ELF), which slot, and whose key signed it.
    Slot(&'static [u8], u8, Signer),
    /// Hito N21: no slot had a try left or a kernel it could start: the kernel inside the loader,
    /// as the rescue; and what the loader found of each slot's kernel (BootInfo::slot_kernels).
    Rescue([u64; 2]),
}

/// Hito N19: on a disk with two slots, what the state in sector 2 of this partition says
/// (kernel/slots-protocol.rs), the state written back first (N21: every boot spends a try). None
/// with no state there: the kernel helix-boot carries (a medium, or a disk installed before N21).
/// N20: with Secure Boot on, a kernel `trust` refuses is not started: the slot has no try left,
/// and the loader goes to the other one. N21: with neither, the rescue.
fn slots_start(boot: &Loader, image: Handle, trust: &Trust) -> Option<Start> {
    let partition = Partition::new(boot, image)?;
    let mut state = partition.read_state()?;
    // What the loader did on this boot is said once: `last` stays in the state until it changes.
    let mut told = (state.last, state.from);
    let mut choice = state.choose();
    partition.write_state(&state);
    loop {
        if (state.last, state.from) != told {
            told = (state.last, state.from);
            match (state.last, choice) {
                (slots::last::ROLLED_BACK, Some(slot)) => {
                    say!(
                        "helix-boot: slots: slot {} (version {}) used up its {} tries: back to slot {} by itself",
                        slots::letter(state.from),
                        state.versions[state.from as usize],
                        slots::TRIES,
                        slots::letter(slot)
                    );
                }
                _ => {
                    if let Some((from, said)) = state.last_said() {
                        say!(
                            "helix-boot: slots: slot {} (version {}) {said}",
                            slots::letter(from),
                            state.versions[from as usize]
                        );
                    }
                }
            }
        }
        let Some(slot) = choice else {
            say!("helix-boot: slots: no slot has a try left or a kernel to start: the rescue");
            return Some(Start::Rescue(rescue_checks(boot, &partition, &state, trust)));
        };
        say!(
            "helix-boot: slots: booting slot {} (version {}){}, {} tries left after this one",
            slots::letter(slot),
            state.versions[slot as usize],
            if slot != state.good { ", on trial" } else { "" },
            state.tries[slot as usize]
        );
        match trust.check(partition.kernel(boot, slot, state.kernels[slot as usize].bytes)) {
            Ok((elf, signer)) => return Some(Start::Slot(elf, slot, signer)),
            Err(why) => {
                say!(
                    "helix-boot: secure boot: the kernel of slot {} (version {}) is refused: {why}",
                    slots::letter(slot),
                    state.versions[slot as usize]
                );
                choice = state.refused();
                partition.write_state(&state);
            }
        }
    }
}

/// Hito N21, for the rescue to say: each slot's kernel, checked as the loader would start it. 0: not
/// checked (Secure Boot off, or the slot has no kernel), 1: signed by a key of db, 2: not.
fn rescue_checks(boot: &Loader, partition: &Partition, state: &slots::State, trust: &Trust) -> [u64; 2] {
    let mut out = [0u64; 2];
    if !trust.secure() {
        return out;
    }
    for slot in 0..2u8 {
        let bytes = state.kernels[slot as usize].bytes;
        if state.versions[slot as usize] == 0 || bytes == 0 {
            continue;
        }
        out[slot as usize] = match trust.check(partition.kernel(boot, slot, bytes)) {
            Ok(_) => 1,
            Err(_) => 2,
        };
    }
    out
}

/// Reads every file of `\HELIX\PROGRAMS` on the partition helix-boot came from, whole, into
/// pages of its own; says how many. No such folder is no files.
fn read_programs(boot: &Loader, image: Handle, files: &mut [File; bi::MAX_FILES]) -> usize {
    let bs = boot.bs;
    let mut loaded: *mut c_void = ptr::null_mut();
    let mut fs: *mut c_void = ptr::null_mut();
    let mut volume: *mut FileHandle = ptr::null_mut();
    let mut dir: *mut FileHandle = ptr::null_mut();
    unsafe {
        if (bs.handle_protocol)(image, &LOADED_IMAGE, &mut loaded) != SUCCESS
            || (bs.handle_protocol)((*(loaded as *const LoadedImage)).device, &SIMPLE_FILE_SYSTEM, &mut fs) != SUCCESS
            || ((*(fs as *mut FileSystem)).open_volume)(fs as *mut FileSystem, &mut volume) != SUCCESS
            || ((*volume).open)(volume, &mut dir, PROGRAMS.as_ptr(), READ_ONLY, 0) != SUCCESS
        {
            return 0;
        }
    }
    let mut count = 0;
    // EFI_FILE_INFO: its size, the file's size, ..., its attributes at byte 72, its name at 80.
    let mut entry = [0u64; 128];
    while count < bi::MAX_FILES {
        let mut size = size_of_val(&entry);
        if unsafe { ((*dir).read)(dir, &mut size, entry.as_mut_ptr() as *mut u8) } != SUCCESS || size == 0 {
            break;
        }
        let bytes = entry.as_ptr() as *const u8;
        let (file_size, attributes) = (entry[1], entry[9]);
        let name = unsafe { bytes.add(80) as *const u16 };
        let mut file = File::default();
        let mut len = 0;
        while len < 33 && unsafe { *name.add(len) } != 0 {
            len += 1;
        }
        let ascii = (0..len).all(|i| unsafe { *name.add(i) } < 0x80);
        if attributes & DIRECTORY != 0 || len > 32 || !ascii {
            continue;
        }
        for i in 0..len {
            file.name[i] = unsafe { *name.add(i) } as u8;
        }
        file.name_len = len as u64;
        let mut handle: *mut FileHandle = ptr::null_mut();
        if unsafe { ((*dir).open)(dir, &mut handle, name, READ_ONLY, 0) } != SUCCESS {
            continue;
        }
        file.phys = boot.pages(file_size.div_ceil(PAGE).max(1), bi::MEMORY_FILES);
        file.size = file_size;
        let mut done = 0;
        while done < file_size {
            let mut n = (file_size - done) as usize;
            if unsafe { ((*handle).read)(handle, &mut n, (file.phys + done) as *mut u8) } != SUCCESS || n == 0 {
                fail("a program could not be read whole");
            }
            done += n as u64;
        }
        unsafe { ((*handle).close)(handle) };
        say!("helix-boot: program {} ({file_size} bytes)", core::str::from_utf8(file.name()).unwrap_or("?"));
        files[count] = file;
        count += 1;
    }
    unsafe {
        ((*dir).close)(dir);
        ((*volume).close)(volume);
    }
    count
}

const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const UNCACHED: u64 = (1 << 3) | (1 << 4); // write-through and cache-disable: device memory
const HUGE: u64 = 1 << 7;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const GIB: u64 = 1 << 30;

/// The end of the highest memory that is RAM (not device memory), rounded up to 1 GiB and
/// at least 4 GiB, so that the local APIC and the framebuffer are covered too.
fn memory_end(map: *const u8, count: usize, desc_size: usize) -> u64 {
    let mut end = 4 * GIB;
    for i in 0..count {
        let d = unsafe { &*(map.add(i * desc_size) as *const MemoryDescriptor) };
        // Loader, boot services and runtime code and data, free memory, and ACPI.
        if (1..=bi::MEMORY_CONVENTIONAL).contains(&d.kind) || d.kind == 9 || d.kind == 10 {
            end = end.max(d.phys_start + d.pages * PAGE);
        }
    }
    end.div_ceil(GIB) * GIB
}

#[unsafe(no_mangle)]
extern "efiapi" fn efi_main(image: Handle, system: *const SystemTable) -> Status {
    let bs = unsafe { &*(*system).boot_services };
    let boot = Loader { bs };
    // The firmware's watchdog resets the machine after 5 minutes in a boot application.
    unsafe { (bs.set_watchdog_timer)(0, 0, 0, ptr::null()) };
    say!("helix-boot: kernel of {} bytes inside", KERNEL.len());
    // Hito N20: Secure Boot, and the keys it trusts.
    let trust = Trust::new(&boot, system);
    // Hito N19: on a disk with two slots, the kernel of the slot the state chooses; N20: signed;
    // N21: or, with no slot to start, the kernel inside as the rescue.
    let (elf, slot, signer, rescue, slot_kernels) = match slots_start(&boot, image, &trust) {
        Some(Start::Slot(kernel, slot, signer)) => {
            say!("helix-boot: the slot's kernel, {} bytes", kernel.len());
            if trust.secure() {
                say!("helix-boot: secure boot: the slot's kernel is signed by {}", signer.text());
            }
            (kernel, slot as u64 + 1, signer, false, [0; 2])
        }
        // The kernel inside: the firmware checked it with the loader.
        Some(Start::Rescue(checks)) => (KERNEL, 0, Signer::NOBODY, true, checks),
        None => (KERNEL, 0, Signer::NOBODY, false, [0; 2]),
    };

    // --- The kernel's segments (an ELF64 executable for x86_64 at fixed addresses).
    if elf.len() < 64 || elf[0..4] != *b"\x7fELF" || elf[4] != 2 || u16_at(elf, 16) != 2 || u16_at(elf, 18) != 0x3e {
        fail("the kernel is not an x86_64 ELF64 executable");
    }
    let entry = u64_at(elf, 24);
    let (phoff, phentsize, phnum) = (u64_at(elf, 32) as usize, u16_at(elf, 54) as usize, u16_at(elf, 56) as usize);
    let root = boot.pages(1, bi::MEMORY_BOOT);
    let mut segments = [Segment::default(); bi::MAX_SEGMENTS];
    let mut count = 0;
    let mut last_end = 0u64;
    for i in 0..phnum {
        let ph = &elf[phoff + i * phentsize..phoff + (i + 1) * phentsize];
        if u32_at(ph, 0) != 1 {
            continue; // not PT_LOAD
        }
        let (offset, vaddr, filesz, memsz) = (u64_at(ph, 8), u64_at(ph, 16), u64_at(ph, 32), u64_at(ph, 40));
        let start = vaddr & !(PAGE - 1);
        let end = (vaddr + memsz).div_ceil(PAGE) * PAGE;
        if start < last_end || count == bi::MAX_SEGMENTS || start < bi::KERNEL_BASE {
            fail("kernel segments overlap a page, are too many or are not in the kernel's half");
        }
        last_end = end;
        let pages = (end - start) / PAGE;
        let phys = boot.pages(pages, bi::MEMORY_KERNEL);
        unsafe {
            ptr::copy_nonoverlapping(
                elf.as_ptr().add(offset as usize),
                (phys + vaddr - start) as *mut u8,
                filesz as usize,
            )
        };
        for p in 0..pages {
            boot.map_4k(root, start + p * PAGE, phys + p * PAGE);
        }
        segments[count] = Segment { virt: start, phys, pages, flags: u32_at(ph, 4) as u64 };
        count += 1;
    }
    say!("helix-boot: {count} kernel segments loaded, entry {entry:#x}");

    // --- The programs it brings along.
    let mut files = [File::default(); bi::MAX_FILES];
    let file_count = read_programs(&boot, image, &mut files);

    // --- The screen, if the firmware has one.
    let mut framebuffer = Framebuffer::default();
    let mut gop: *mut c_void = ptr::null_mut();
    if unsafe { (bs.locate_protocol)(&GRAPHICS_OUTPUT, ptr::null_mut(), &mut gop) } == SUCCESS {
        let mode = unsafe { &*(*(gop as *const GraphicsOutput)).mode };
        let info = unsafe { &*mode.info };
        framebuffer = Framebuffer {
            base: mode.frame_buffer_base,
            size: mode.frame_buffer_size as u64,
            width: info.width,
            height: info.height,
            stride: info.stride,
            format: info.pixel_format,
        };
    }

    // --- The wall clock, while the firmware can still say it (hito N13).
    let time = firmware_time(system);
    // ampliacion.md, E1: the ACPI tables, while the firmware's table is surely there.
    let acpi_at = acpi(system);
    say!("helix-boot: the ACPI tables at {acpi_at:#x}");
    say!("helix-boot: the firmware's clock says {time} s since 1970");

    // --- Mejora 13: a page for the other CPUs to start in (the MADT that lists them is in the
    // ACPI tables above): a start-up IPI starts a CPU in real mode at a page it names below 1 MiB
    // (and this one is below 0xa0000, where the VGA window starts). A type the kernel never hands
    // out keeps it. None (no low memory free) means one CPU.
    let mut trampoline = 0x9_ffffu64; // the highest address the page may end at
    if unsafe { (bs.allocate_pages)(ALLOCATE_MAX_ADDRESS, bi::MEMORY_TRAMPOLINE, 1, &mut trampoline) } != SUCCESS {
        trampoline = 0;
    }
    say!("helix-boot: the page the other CPUs start in at {trampoline:#x}");

    // --- The first kernel stack and the boot information, then the memory map.
    let stack_pages = 16;
    let stack = boot.pages(stack_pages, bi::MEMORY_BOOT);
    let info_phys = boot.pages(1, bi::MEMORY_BOOT);
    let (mut size, mut key, mut desc_size, mut version) = (0usize, 0usize, 0usize, 0u32);
    unsafe { (bs.get_memory_map)(&mut size, ptr::null_mut(), &mut key, &mut desc_size, &mut version) };
    // Room for the descriptors that allocating the map itself (and the page tables of the
    // direct map, made below) adds.
    let capacity = size + 64 * desc_size;
    let mut map: *mut u8 = ptr::null_mut();
    if unsafe { (bs.allocate_pool)(LOADER_DATA, capacity, &mut map) } != SUCCESS {
        fail("no memory for the memory map");
    }
    size = capacity;
    if unsafe { (bs.get_memory_map)(&mut size, map, &mut key, &mut desc_size, &mut version) } != SUCCESS {
        fail("cannot read the memory map");
    }
    // Physical memory twice: one to one (this code runs there until the jump) and at
    // PHYSICAL_OFFSET (the kernel's view). The top gigabyte below 4 GiB is devices.
    let end = memory_end(map, size / desc_size, desc_size);
    for phys in (0..end).step_by(2 << 20) {
        let flags = if (3 * GIB..4 * GIB).contains(&phys) { UNCACHED } else { 0 };
        boot.map_2m(root, phys, phys, flags);
        boot.map_2m(root, bi::PHYSICAL_OFFSET + phys, phys, flags);
    }
    say!("helix-boot: physical memory mapped up to {} GiB; leaving the firmware", end / GIB);

    // The page tables just made changed the map: read it again, then leave. If it changed
    // once more in between, the firmware refuses, and it is read again (and nothing is
    // allocated from here on).
    let mut left = false;
    for _ in 0..4 {
        size = capacity;
        let status = unsafe { (bs.get_memory_map)(&mut size, map, &mut key, &mut desc_size, &mut version) };
        if status == BUFFER_TOO_SMALL {
            fail("the memory map outgrew its buffer");
        }
        if status == SUCCESS && unsafe { (bs.exit_boot_services)(image, key) } == SUCCESS {
            left = true;
            break;
        }
    }
    if !left {
        fail("the firmware would not let go");
    }

    // --- No firmware from here: only the serial port, memory and the CPU.
    let info = unsafe { &mut *(info_phys as *mut BootInfo) };
    *info = BootInfo {
        magic: bi::MAGIC,
        memory_map: map as u64,
        memory_map_count: (size / desc_size) as u64,
        memory_desc_size: desc_size as u64,
        segments,
        segment_count: count as u64,
        framebuffer,
        files,
        file_count: file_count as u64,
        time,
        acpi: acpi_at,
        trampoline,
        slot,
        secure: trust.secure() as u64,
        signer: signer.name,
        signer_len: signer.len as u64,
        rescue: rescue as u64,
        slot_kernels,
    };
    // The kernel's view of the stack and of this information: through PHYSICAL_OFFSET. A
    // function expects its stack 8 bytes off a 16-byte boundary (a return address on it).
    let stack_top = bi::PHYSICAL_OFFSET + stack + stack_pages * PAGE - 8;
    let info_virt = bi::PHYSICAL_OFFSET + info_phys;
    unsafe {
        core::arch::asm!(
            "cli",
            "mov cr3, {root}",
            "mov rsp, {stack}",
            "xor ebp, ebp",
            "jmp {entry}",
            root = in(reg) root,
            stack = in(reg) stack_top,
            entry = in(reg) entry,
            in("rdi") info_virt,
            options(noreturn)
        )
    }
}
