//! ACPI's tables, as far as mejora 13 needs them: from the RSDP the loader found, the XSDT (or
//! the RSDT) and in it the MADT, which lists the machine's CPUs by their local APIC ids. Every
//! table is read through the direct map and checked by its checksum; anything malformed is as if
//! it were not there.

use crate::memory;

/// The bytes of physical memory at `phys`, through the direct map.
fn bytes(phys: u64, len: usize) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(memory::virt(phys), len) }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// Every byte of an ACPI structure adds up to 0.
fn sums_to_zero(b: &[u8]) -> bool {
    b.iter().fold(0u8, |sum, &x| sum.wrapping_add(x)) == 0
}

/// The system description table at `phys` (a 36-byte header, its length at byte 4), whole, if
/// it has the signature and adds up.
fn table(phys: u64, signature: &[u8; 4]) -> Option<&'static [u8]> {
    if phys == 0 {
        return None;
    }
    let header = bytes(phys, 36);
    let len = u32_at(header, 4) as usize;
    if &header[..4] != signature || !(36..1 << 20).contains(&len) {
        return None;
    }
    let all = bytes(phys, len);
    sums_to_zero(all).then_some(all)
}

/// The tables the XSDT (8-byte addresses) or the RSDT (4-byte) lists.
fn tables(rsdp: u64) -> Option<impl Iterator<Item = u64>> {
    let r = bytes(rsdp, 20);
    if &r[..8] != b"RSD PTR " || !sums_to_zero(r) {
        return None;
    }
    // ACPI 2.0 and later: the XSDT, if the longer structure adds up too.
    let xsdt = if r[15] >= 2 {
        let full = bytes(rsdp, 36);
        if sums_to_zero(full) { table(u64_at(full, 24), b"XSDT") } else { None }
    } else {
        None
    };
    let (list, width) = match xsdt {
        Some(x) => (x, 8),
        None => (table(u32_at(r, 16) as u64, b"RSDT")?, 4),
    };
    Some(list[36..].chunks_exact(width).map(move |c| if width == 8 { u64_at(c, 0) } else { u32_at(c, 0) as u64 }))
}

/// The MADT's entries, each as (its type, its bytes), given to `each`. `None` if there is no MADT.
fn madt_entries(rsdp: u64, mut each: impl FnMut(u8, &[u8])) -> Option<()> {
    if rsdp == 0 {
        return None;
    }
    let madt = tables(rsdp)?.find_map(|phys| table(phys, b"APIC"))?;
    // After the header: the local APIC's address and flags, then entries of (type, length, ...).
    let mut at = 44;
    while at + 2 <= madt.len() {
        let (kind, len) = (madt[at], madt[at + 1] as usize);
        if len < 2 || at + len > madt.len() {
            break;
        }
        each(kind, &madt[at..at + len]);
        at += len;
    }
    Some(())
}

/// The local APIC ids of the CPUs the MADT lists as enabled, in its order, given to `each`; how
/// many it listed. `None` if there is no MADT. Its entries of type 0 (a processor's local APIC:
/// its ACPI processor id, an 8-bit APIC id, then flags, bit 0 enabled) and, for mejora 14's PC,
/// of type 9 (a processor's local x2APIC: a 32-bit id at byte 4, flags at byte 8), which a
/// firmware gives for every CPU or only for those whose id does not fit in 8 bits; a CPU listed
/// in both counts once. A CPU listed only as one that could be put in later (online capable, not
/// enabled) is not counted: mejora 13 does not put CPUs in or take them out while the machine
/// runs.
pub fn cpus(rsdp: u64, mut each: impl FnMut(u32)) -> Option<usize> {
    let mut seen = [0u32; 64];
    let mut count = 0;
    madt_entries(rsdp, |kind, e| {
        let id = match kind {
            0 if e.len() >= 8 && u32_at(e, 4) & 1 != 0 => e[3] as u32,
            9 if e.len() >= 16 && u32_at(e, 8) & 1 != 0 => u32_at(e, 4),
            _ => return,
        };
        if seen[..count.min(seen.len())].contains(&id) {
            return;
        }
        if count < seen.len() {
            seen[count] = id;
        }
        count += 1;
        each(id);
    })?;
    Some(count)
}

/// Mejora 14 (the boot line of what the firmware left): how many entries of each type the MADT
/// has, types 0 to 15, the last counting every type above it too. `None` if there is no MADT.
pub fn madt_kinds(rsdp: u64) -> Option<[u32; 16]> {
    let mut kinds = [0u32; 16];
    madt_entries(rsdp, |kind, _| kinds[(kind as usize).min(15)] += 1)?;
    Some(kinds)
}
