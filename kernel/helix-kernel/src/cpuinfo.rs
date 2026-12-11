//! /proc/cpuinfo of the Linux personality (docs/ampliacion.md, S2): what «Acerca de» and programs
//! read of the processor, from CPUID, in proc(5)'s form: a block for each CPU the kernel started
//! (mejora 13, smp::online_mask: the same as /sys/devices/system/cpu/online), each with its number;
//! they are all the same processor, so CPUID is read once, on the CPU that asks.
//!
//! - vendor_id: leaf 0 (EBX, EDX, ECX);
//! - cpu family, model and stepping: leaf 1's EAX, with the extended family added when the family
//!   is 0xf and the extended model when it is 6 or more, as Linux computes them;
//! - model name: the brand string of leaves 0x80000002 to 0x80000004, without the spaces around it;
//! - flags: the features of leaf 1 (EDX and ECX) and leaf 7 (EBX) the processor has, by the names
//!   Linux gives them (Intel's SDM, volume 2, CPUID; "pni" is SSE3).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::arch::cpuid;

/// Leaf 1's EDX, bit by bit (None: a bit Linux shows no name for).
const LEAF1_EDX: [Option<&'static str>; 32] = [
    Some("fpu"),
    Some("vme"),
    Some("de"),
    Some("pse"),
    Some("tsc"),
    Some("msr"),
    Some("pae"),
    Some("mce"),
    Some("cx8"),
    Some("apic"),
    None,
    Some("sep"),
    Some("mtrr"),
    Some("pge"),
    Some("mca"),
    Some("cmov"),
    Some("pat"),
    Some("pse36"),
    Some("pn"),
    Some("clflush"),
    None,
    Some("dts"),
    Some("acpi"),
    Some("mmx"),
    Some("fxsr"),
    Some("sse"),
    Some("sse2"),
    Some("ss"),
    Some("ht"),
    Some("tm"),
    Some("ia64"),
    Some("pbe"),
];
/// Leaf 1's ECX.
const LEAF1_ECX: [Option<&'static str>; 32] = [
    Some("pni"),
    Some("pclmulqdq"),
    Some("dtes64"),
    Some("monitor"),
    Some("ds_cpl"),
    Some("vmx"),
    Some("smx"),
    Some("est"),
    Some("tm2"),
    Some("ssse3"),
    Some("cid"),
    Some("sdbg"),
    Some("fma"),
    Some("cx16"),
    Some("xtpr"),
    Some("pdcm"),
    None,
    Some("pcid"),
    Some("dca"),
    Some("sse4_1"),
    Some("sse4_2"),
    Some("x2apic"),
    Some("movbe"),
    Some("popcnt"),
    Some("tsc_deadline_timer"),
    Some("aes"),
    Some("xsave"),
    None,
    Some("avx"),
    Some("f16c"),
    Some("rdrand"),
    Some("hypervisor"),
];
/// Leaf 7's EBX (subleaf 0).
const LEAF7_EBX: [Option<&'static str>; 32] = [
    Some("fsgsbase"),
    None,
    Some("sgx"),
    Some("bmi1"),
    Some("hle"),
    Some("avx2"),
    None,
    Some("smep"),
    Some("bmi2"),
    Some("erms"),
    Some("invpcid"),
    Some("rtm"),
    None,
    None,
    Some("mpx"),
    Some("rdt_a"),
    Some("avx512f"),
    Some("avx512dq"),
    Some("rdseed"),
    Some("adx"),
    Some("smap"),
    Some("avx512ifma"),
    None,
    Some("clflushopt"),
    Some("clwb"),
    None,
    Some("avx512pf"),
    Some("avx512er"),
    Some("avx512cd"),
    Some("sha_ni"),
    Some("avx512bw"),
    Some("avx512vl"),
];

fn bytes_of(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The names of the bits of `bits` that are set, as `names` says them.
fn named(bits: u32, names: &[Option<&'static str>; 32], out: &mut Vec<&'static str>) {
    for (i, name) in names.iter().enumerate() {
        if bits & 1 << i != 0
            && let Some(n) = name
        {
            out.push(n);
        }
    }
}

/// The processor's brand string, or None if it has none.
fn brand() -> Option<String> {
    if cpuid(0x8000_0000)[0] < 0x8000_0004 {
        return None;
    }
    let mut raw = Vec::new();
    for leaf in 0x8000_0002..=0x8000_0004u32 {
        raw.extend(bytes_of(&cpuid(leaf)));
    }
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let text = String::from_utf8_lossy(&raw[..end]).trim().into();
    Some(text)
}

/// /proc/cpuinfo.
pub fn text() -> Vec<u8> {
    let leaf0 = cpuid(0);
    let vendor = String::from_utf8_lossy(&bytes_of(&[leaf0[1], leaf0[3], leaf0[2]])).into_owned();
    let leaf1 = cpuid(1);
    let eax = leaf1[0];
    let stepping = eax & 0xf;
    let mut family = (eax >> 8) & 0xf;
    if family == 0xf {
        family += (eax >> 20) & 0xff;
    }
    let mut model = (eax >> 4) & 0xf;
    if family >= 6 {
        model += ((eax >> 16) & 0xf) << 4;
    }
    let mut flags = Vec::new();
    named(leaf1[3], &LEAF1_EDX, &mut flags);
    named(leaf1[2], &LEAF1_ECX, &mut flags);
    if leaf0[0] >= 7 {
        named(cpuid(7)[1], &LEAF7_EBX, &mut flags);
    }
    let name = brand().unwrap_or_else(|| format!("{vendor} family {family} model {model}"));
    let flags = flags.join(" ");
    let online = crate::smp::online_mask().max(1);
    let cores = online.count_ones();
    let mut out = String::new();
    for cpu in (0..64).filter(|i| online & 1 << i != 0) {
        out += &format!(
            "processor\t: {cpu}\nvendor_id\t: {vendor}\ncpu family\t: {family}\nmodel\t\t: {model}\nmodel name\t: {name}\nstepping\t: {stepping}\ncpu cores\t: {cores}\nflags\t\t: {flags}\n\n"
        );
    }
    out.into_bytes()
}
