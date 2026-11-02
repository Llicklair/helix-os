//! Tasks: a program (an ELF executable for the lower half) loaded into an address space of
//! its own, with a stack, and started in ring 3. Its code is mapped read-only and its
//! data not executable, as the ELF says; nothing else of the machine is in its half.
//!
//! A program that came as a boot file (files.rs) is not copied where it does not have to
//! be: its read-only pages are the file's own frames, borrowed (memory::BORROWED), shared by
//! every task that runs it. Only what it may write is its own copy.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::ipc::Cap;
use crate::linux::{self, Process};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::sched::{self, Personality};
use crate::{arch, immune};

/// The task's stack: `STACK_PAGES` pages below `STACK_TOP`. The page below them is never
/// mapped, so running out of stack is a fault there (sched.rs calls it an overflow).
pub const STACK_TOP: u64 = 0x0000_7fff_ffff_0000;
const STACK_PAGES: u64 = 8;
pub const STACK_BOTTOM: u64 = STACK_TOP - STACK_PAGES * PAGE;
pub const STACK_GUARD: u64 = STACK_BOTTOM - PAGE;

/// The page only `owner` gets (helix-user's OWNER_PAGE), and the pattern it checks.
pub const OWNER_PAGE: u64 = 0x10_0000_0000;
pub fn owner_word(i: u64) -> u64 {
    0x4845_4c49_5800_0000 + i
}

/// Where a Linux program that can be put anywhere (position independent) goes, as Linux
/// itself puts one when nothing moves it; and below which every Linux program has to fit.
const LINUX_PIE_BASE: u64 = 0x5555_5555_4000;
const LINUX_PROGRAM_END: u64 = 0x7000_0000_0000;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// A zeroed frame mapped at `virt` in `root` with `flags`.
fn fresh_page(root: u64, virt: u64, flags: u64) -> Option<u64> {
    let frame = memory::alloc_frame()?;
    unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
    memory::map(root, virt, frame, flags);
    Some(frame)
}

/// A program loaded: its address space, where it starts, and what a Linux C library asks
/// the kernel about it (where its program headers are, and where it ends).
struct Loaded {
    root: u64,
    entry: u64,
    phdr: u64,
    phnum: u64,
    phent: u64,
    end: u64,
}

/// Loads `elf` into a new address space, below `limit`. A position-independent one (a
/// static PIE, as Rust makes for Linux) goes at `pie_base`. With `file`, the physical
/// address `elf` lies at (a boot file, page aligned), read-only pages are borrowed from it.
fn load(elf: &[u8], pie_base: u64, limit: u64, file: Option<u64>) -> Result<Loaded, &'static str> {
    if elf.len() < 64 || elf[0..4] != *b"\x7fELF" || elf[4] != 2 || u16_at(elf, 18) != 0x3e {
        return Err("not an x86_64 ELF64 executable");
    }
    let (phoff, phentsize, phnum) = (u64_at(elf, 32) as usize, u16_at(elf, 54) as usize, u16_at(elf, 56) as usize);
    if phentsize < 56 || phoff + phnum * phentsize > elf.len() {
        return Err("its program headers are not in it");
    }
    let header = |i: usize| &elf[phoff + i * phentsize..phoff + (i + 1) * phentsize];
    if (0..phnum).any(|i| u32_at(header(i), 0) == 3) {
        return Err("it needs a dynamic loader (not yet: hito N5)");
    }
    let base = match u16_at(elf, 16) {
        2 => 0,
        3 => pie_base,
        _ => return Err("not an executable"),
    };
    let root = memory::new_address_space().ok_or("out of memory")?;
    let fail = |why| {
        memory::destroy_address_space(root);
        Err(why)
    };
    let (mut last_end, mut phdr) = (0, None);
    for i in 0..phnum {
        let ph = header(i);
        let (kind, flags, offset, vaddr, filesz, memsz) =
            (u32_at(ph, 0), u32_at(ph, 4), u64_at(ph, 8), u64_at(ph, 16) + base, u64_at(ph, 32), u64_at(ph, 40));
        if kind == 6 {
            phdr = Some(vaddr); // PT_PHDR
        }
        if kind != 1 {
            continue; // not PT_LOAD
        }
        if phdr.is_none() && (offset..offset + filesz).contains(&(phoff as u64)) {
            phdr = Some(vaddr + phoff as u64 - offset);
        }
        let start = vaddr & !(PAGE - 1);
        let end = (vaddr + memsz).div_ceil(PAGE) * PAGE;
        if start < last_end || start < PAGE || end > limit || offset as usize + filesz as usize > elf.len() {
            return fail("a segment overlaps another, or is out of the program's place");
        }
        if flags & 3 == 3 {
            return fail("a segment is both writable and executable (W^X)");
        }
        last_end = end;
        let rights = USER | if flags & 2 != 0 { WRITABLE } else { 0 } | if flags & 1 != 0 { 0 } else { NO_EXECUTE };
        for page in (start..end).step_by(PAGE as usize) {
            // A read-only page that is all file, from a boot file at the same place in its
            // page: the file's own frame.
            let file_at = (offset + page).wrapping_sub(vaddr);
            if let Some(phys) = file
                && flags & 2 == 0
                && offset % PAGE == vaddr % PAGE
                && page + PAGE <= (vaddr + filesz).div_ceil(PAGE) * PAGE
                && (memsz == filesz || page + PAGE <= vaddr + filesz)
                && file_at + PAGE <= (elf.len() as u64).div_ceil(PAGE) * PAGE
            {
                memory::map(root, page, phys + file_at, rights | BORROWED);
                continue;
            }
            let Some(frame) = fresh_page(root, page, rights) else {
                return fail("out of memory");
            };
            // The part of the file that lands on this page.
            let from = page.max(vaddr);
            let to = (page + PAGE).min(vaddr + filesz);
            if from < to {
                let src = &elf[(offset + from - vaddr) as usize..(offset + to - vaddr) as usize];
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        src.as_ptr(),
                        memory::virt(frame).add((from - page) as usize),
                        src.len(),
                    )
                };
            }
        }
    }
    let entry = u64_at(elf, 24) + base;
    if entry >= USER_END || memory::user_page(root, entry, false).is_none() {
        return fail("its entry point is not in its code");
    }
    Ok(Loaded { root, entry, phdr: phdr.unwrap_or(0), phnum: phnum as u64, phent: phentsize as u64, end: last_end })
}

/// Starts `elf` as a task named `name` with `arg` in its first register and `caps` in the
/// first slots of its capability table. With `owner`, it also gets OWNER_PAGE, filled with
/// the pattern `owner` checks.
pub fn spawn(name: &'static str, elf: &[u8], arg: u64, owner: bool, caps: &[Cap]) -> Result<u64, &'static str> {
    spawn_with(name, elf, arg, owner, caps, &[])
}

/// As `spawn`, with `pages` (virtual address, frame, flags) mapped in its address space
/// besides, before it starts.
pub fn spawn_with(
    name: &'static str,
    elf: &[u8],
    arg: u64,
    owner: bool,
    caps: &[Cap],
    pages: &[(u64, u64, u64)],
) -> Result<u64, &'static str> {
    let Loaded { root, entry, .. } = load(elf, 0, OWNER_PAGE, None)?;
    for &(virt, frame, flags) in pages {
        if virt < OWNER_PAGE || virt >= STACK_GUARD || memory::page(root, virt).is_some() {
            memory::destroy_address_space(root);
            return Err("a page given to it is out of its place");
        }
        memory::map(root, virt, frame, flags);
    }
    let stack_flags = USER | WRITABLE | NO_EXECUTE;
    for page in (STACK_BOTTOM..STACK_TOP).step_by(PAGE as usize) {
        if fresh_page(root, page, stack_flags).is_none() {
            memory::destroy_address_space(root);
            return Err("out of memory");
        }
    }
    if owner {
        let Some(frame) = fresh_page(root, OWNER_PAGE, stack_flags) else {
            memory::destroy_address_space(root);
            return Err("out of memory");
        };
        for i in 0..512 {
            unsafe { (memory::virt(frame) as *mut u64).add(i as usize).write(owner_word(i)) };
        }
    }
    // As if called: 8 bytes off a 16-byte boundary.
    let id = sched::spawn_user(name, root, entry, STACK_TOP - 8, arg, caps, Personality::Helix, None)
        .ok_or("no free thread slot or kernel stack")?;
    immune::appears(id, name, Personality::Helix);
    Ok(id)
}

/// Copies `data` into the address space `root` at `at`, which has to be mapped writable.
fn write_into(root: u64, at: u64, data: &[u8]) {
    let mut done = 0;
    while done < data.len() {
        let virt = at + done as u64;
        let phys = memory::user_page(root, virt & !(PAGE - 1), true).expect("the new task's stack is mapped");
        let n = ((PAGE - (virt & (PAGE - 1))) as usize).min(data.len() - done);
        unsafe {
            core::ptr::copy_nonoverlapping(
                data[done..].as_ptr(),
                memory::virt(phys).add((virt & (PAGE - 1)) as usize),
                n,
            )
        };
        done += n;
    }
}

/// Values of the auxiliary vector a Linux program finds above its environment.
mod at {
    pub const NULL: u64 = 0;
    pub const PHDR: u64 = 3;
    pub const PHENT: u64 = 4;
    pub const PHNUM: u64 = 5;
    pub const PAGESZ: u64 = 6;
    pub const BASE: u64 = 7;
    pub const FLAGS: u64 = 8;
    pub const ENTRY: u64 = 9;
    pub const UID: u64 = 11;
    pub const EUID: u64 = 12;
    pub const GID: u64 = 13;
    pub const EGID: u64 = 14;
    pub const PLATFORM: u64 = 15;
    pub const HWCAP: u64 = 16;
    pub const CLKTCK: u64 = 17;
    pub const SECURE: u64 = 23;
    pub const RANDOM: u64 = 25;
    pub const HWCAP2: u64 = 26;
    pub const EXECFN: u64 = 31;
}

/// Starts a static Linux program (hito N4) as a task named `name`, with the arguments
/// `argv`, the environment `envp` and `stdin` as all of its standard input. The boot file it
/// came from, if it did, is `file` (its physical address). Its stack is what the System V
/// ABI says a process starts with: the argument count, the arguments, the environment and
/// the auxiliary vector, with the strings they point to above them.
pub fn spawn_linux(
    name: &'static str,
    elf: &[u8],
    file: Option<u64>,
    argv: &[&[u8]],
    envp: &[&[u8]],
    stdin: Vec<u8>,
) -> Result<u64, &'static str> {
    let loaded = load(elf, LINUX_PIE_BASE, LINUX_PROGRAM_END, file)?;
    let root = loaded.root;
    let stack_flags = USER | WRITABLE | NO_EXECUTE;
    let stack_low = STACK_TOP - STACK_PAGES * PAGE;
    for page in (stack_low..STACK_TOP).step_by(PAGE as usize) {
        if fresh_page(root, page, stack_flags).is_none() {
            memory::destroy_address_space(root);
            return Err("out of memory");
        }
    }
    // The strings, at the top: 16 random bytes, the platform, the program's own name, then
    // the arguments and the environment.
    let mut strings: Vec<u8> = Vec::new();
    for _ in 0..2 {
        strings.extend_from_slice(&arch::random().to_le_bytes());
    }
    strings.extend_from_slice(b"x86_64\0");
    let execfn = argv.first().copied().unwrap_or(name.as_bytes());
    strings.extend_from_slice(execfn);
    strings.push(0);
    let mut offsets = Vec::new();
    for s in argv.iter().chain(envp) {
        offsets.push(strings.len() as u64);
        strings.extend_from_slice(s);
        strings.push(0);
    }
    let strings_at = (STACK_TOP - strings.len() as u64) & !15;
    let (random_at, platform_at, execfn_at) = (strings_at, strings_at + 16, strings_at + 23);
    let mut words: Vec<u64> = Vec::new();
    words.push(argv.len() as u64);
    words.extend(offsets[..argv.len()].iter().map(|o| strings_at + o));
    words.push(0);
    words.extend(offsets[argv.len()..].iter().map(|o| strings_at + o));
    words.push(0);
    let hwcap = arch::cpuid(1)[3] as u64;
    #[rustfmt::skip]
    let aux = [
        (at::PHDR, loaded.phdr), (at::PHENT, loaded.phent), (at::PHNUM, loaded.phnum), (at::PAGESZ, PAGE),
        (at::BASE, 0), (at::FLAGS, 0), (at::ENTRY, loaded.entry),
        (at::UID, linux::UID), (at::EUID, linux::UID), (at::GID, linux::UID), (at::EGID, linux::UID),
        (at::PLATFORM, platform_at), (at::HWCAP, hwcap), (at::CLKTCK, 100), (at::SECURE, 0),
        (at::RANDOM, random_at), (at::HWCAP2, 0), (at::EXECFN, execfn_at), (at::NULL, 0),
    ];
    for (key, value) in aux {
        words.extend([key, value]);
    }
    // The process starts with its stack pointer at the argument count, 16-byte aligned.
    let sp = (strings_at - words.len() as u64 * 8) & !15;
    if sp < stack_low + PAGE {
        memory::destroy_address_space(root);
        return Err("its arguments and environment do not fit in its first stack pages");
    }
    write_into(root, strings_at, &strings);
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    write_into(root, sp, &bytes);
    let process = Box::new(Process::new(stdin, loaded.end, stack_low));
    let id = sched::spawn_user(name, root, loaded.entry, sp, 0, &[], Personality::Linux, Some(process))
        .ok_or("no free thread slot or kernel stack")?;
    immune::appears(id, name, Personality::Linux);
    Ok(id)
}
