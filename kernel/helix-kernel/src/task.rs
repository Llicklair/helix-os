//! Tasks: a program (an ELF executable for the lower half) loaded into an address space of
//! its own, with a stack, and started in ring 3. Its code is mapped read-only and its
//! data not executable, as the ELF says; nothing else of the machine is in its half.
//!
//! A program that came as a boot file (files.rs) is not copied where it does not have to
//! be: its read-only pages are the file's own frames, borrowed (memory::BORROWED), shared by
//! every task that runs it. Only what it may write is its own copy.
//!
//! A Linux program can also come from the disk (hito N6, `spawn_from_disk`), read through
//! the file server, and be dynamic: then the kernel loads its interpreter too (Ubuntu's
//! `ld-linux-x86-64.so.2`, from the disk) and starts there; the interpreter loads the rest.
//! Hito N7: the same image is what execve gives a process (`load_from_disk`).

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::arch::Global;
use crate::ipc::Cap;
use crate::linux::{self, Task};
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::sched::{self, Personality};
use crate::{arch, immune, profiles, seal, storage};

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
/// Where a Linux program's interpreter goes: above where mmap gives out addresses (linux.rs,
/// MMAP_TOP), below the stack.
const INTERP_BASE: u64 = 0x7f00_0000_0000;
const INTERP_END: u64 = 0x7f00_4000_0000;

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

/// A program loaded: its address space, and its image.
struct Loaded<'a> {
    root: u64,
    image: Image<'a>,
}

/// An ELF image loaded into an address space: where it starts, what a Linux C library asks
/// the kernel about it (where its program headers are, and where it ends), and the
/// interpreter it asks for (PT_INTERP), if any.
struct Image<'a> {
    entry: u64,
    phdr: u64,
    phnum: u64,
    phent: u64,
    end: u64,
    interp: Option<&'a [u8]>,
}

/// Loads `elf` into a new address space, below `limit`; see `load_into`.
fn load(elf: &[u8], pie_base: u64, limit: u64, file: Option<u64>) -> Result<Loaded<'_>, &'static str> {
    let root = memory::new_address_space().ok_or("out of memory")?;
    match load_into(root, elf, pie_base, limit, file) {
        Ok(image) => Ok(Loaded { root, image }),
        Err(why) => {
            memory::destroy_address_space(root);
            Err(why)
        }
    }
}

/// Loads `elf` into the address space `root`, below `limit`. A position-independent one (a
/// static PIE, as Rust makes for Linux, or a dynamic program or its interpreter) goes at
/// `pie_base`. With `file`, the physical address `elf` lies at (a boot file, page aligned),
/// read-only pages are borrowed from it. On an error, what it mapped stays: the caller
/// destroys the address space.
fn load_into<'a>(
    root: u64,
    elf: &'a [u8],
    pie_base: u64,
    limit: u64,
    file: Option<u64>,
) -> Result<Image<'a>, &'static str> {
    if elf.len() < 64 || elf[0..4] != *b"\x7fELF" || elf[4] != 2 || u16_at(elf, 18) != 0x3e {
        return Err("not an x86_64 ELF64 executable");
    }
    let (phoff, phentsize, phnum) = (u64_at(elf, 32) as usize, u16_at(elf, 54) as usize, u16_at(elf, 56) as usize);
    if phentsize < 56 || phoff + phnum * phentsize > elf.len() {
        return Err("its program headers are not in it");
    }
    let header = |i: usize| &elf[phoff + i * phentsize..phoff + (i + 1) * phentsize];
    let mut interp = None;
    for i in 0..phnum {
        let ph = header(i);
        if u32_at(ph, 0) == 3 {
            let (offset, size) = (u64_at(ph, 8) as usize, u64_at(ph, 32) as usize);
            let path = elf.get(offset..offset.saturating_add(size)).ok_or("its interpreter's path is not in it")?;
            interp = Some(path.strip_suffix(&[0]).unwrap_or(path));
        }
    }
    let base = match u16_at(elf, 16) {
        2 => 0,
        3 => pie_base,
        _ => return Err("not an executable"),
    };
    let fail = |why| Err(why);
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
    Ok(Image { entry, phdr: phdr.unwrap_or(0), phnum: phnum as u64, phent: phentsize as u64, end: last_end, interp })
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
    let Loaded { root, image } = load(elf, 0, OWNER_PAGE, None)?;
    let entry = image.entry;
    if image.interp.is_some() {
        memory::destroy_address_space(root);
        return Err("a Hélix program has no interpreter");
    }
    for &(virt, frame, flags) in pages {
        // Hito N17: the page Windows shares with its drivers, for ndiskpi (memory.rs).
        if virt == memory::WINDOWS_SHARED_PAGE {
            memory::map_windows_page(root, frame, flags);
            continue;
        }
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

/// A Linux program loaded and ready to start (hito N7): its address space, where it starts
/// and with which stack pointer, where it ends (its break starts there), the lowest page of
/// its stack, and its name.
pub struct Program {
    pub root: u64,
    pub start: u64,
    pub sp: u64,
    pub end: u64,
    pub stack_low: u64,
    pub name: &'static str,
    /// The program file that runs, for /proc/self/exe (a script's interpreter, hito N10).
    pub exe: Vec<u8>,
    /// Hito N13: its arguments, each with its ending 0 (/proc/<pid>/cmdline).
    pub cmdline: Vec<u8>,
    /// Mejora 10: the files that run, their links followed (a script, and its interpreter),
    /// and the confinement of the process that runs them (its profiles, and theirs).
    pub runs: Vec<Vec<u8>>,
    pub confinement: Option<Rc<profiles::Confinement>>,
}

/// Starts a Linux program as a task named `name`, with the arguments `argv`, the
/// environment `envp` and `stdin` as all of its standard input. The boot file it came from,
/// if it did, is `file` (its physical address). A dynamic one needs `interp`, the
/// interpreter it asks for (hito N6): it is loaded at INTERP_BASE, and the task starts
/// there.
pub fn spawn_linux(
    name: &'static str,
    elf: &[u8],
    file: Option<u64>,
    interp: Option<&[u8]>,
    argv: &[&[u8]],
    envp: &[&[u8]],
    stdin: Vec<u8>,
) -> Result<u64, &'static str> {
    let execfn = argv.first().copied().unwrap_or(name.as_bytes());
    let image = build_linux(name, elf, file, interp, argv, envp, execfn)?;
    let task = Box::new(Task::new(stdin, image.end, image.stack_low, image.root));
    let id = sched::spawn_user(name, image.root, image.start, image.sp, 0, &[], Personality::Linux, Some(task))
        .ok_or("no free thread slot or kernel stack")?;
    immune::appears(id, name, Personality::Linux);
    Ok(id)
}

/// A Linux program's image, as `spawn_linux` says, in an address space of its own. The stack
/// is what the System V ABI says a process starts with: the argument count, the arguments,
/// the environment and the auxiliary vector, with the strings they point to above them
/// (AT_EXECFN is `execfn`).
fn build_linux(
    name: &'static str,
    elf: &[u8],
    file: Option<u64>,
    interp: Option<&[u8]>,
    argv: &[&[u8]],
    envp: &[&[u8]],
    execfn: &[u8],
) -> Result<Program, &'static str> {
    let Loaded { root, image: loaded } = load(elf, LINUX_PIE_BASE, LINUX_PROGRAM_END, file)?;
    // Where it starts: its own entry, or its interpreter's, which finds the program by the
    // auxiliary vector (AT_PHDR, AT_ENTRY) and itself by AT_BASE.
    let (start, interp_base) = match (loaded.interp, interp) {
        (None, _) => (loaded.entry, 0),
        (Some(_), None) => {
            memory::destroy_address_space(root);
            return Err("it needs its interpreter (a dynamic program: start it from the disk)");
        }
        (Some(_), Some(interp)) => match load_into(root, interp, INTERP_BASE, INTERP_END, None) {
            Ok(i) if u16_at(interp, 16) == 3 && i.interp.is_none() => (i.entry, INTERP_BASE),
            Ok(_) => {
                memory::destroy_address_space(root);
                return Err("its interpreter is not a position-independent program of its own");
            }
            Err(why) => {
                memory::destroy_address_space(root);
                return Err(why);
            }
        },
    };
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
        (at::BASE, interp_base), (at::FLAGS, 0), (at::ENTRY, loaded.entry),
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
    Ok(Program {
        root,
        start,
        sp,
        end: loaded.end,
        stack_low,
        name,
        exe: Vec::new(),
        cmdline: argv.iter().flat_map(|a| a.iter().copied().chain([0])).collect(),
        runs: Vec::new(),
        confinement: None,
    })
}

/// Where the kernel sees the files it loads from the disk, whole: two windows (a program and
/// its interpreter) in its own half, read-only.
const FILE_WINDOWS: u64 = 0xffff_d800_0000_0000;
const FILE_WINDOW: u64 = 64 << 20;

/// The frames of a file, mapped one after another in window `n`: its bytes.
fn window(n: u64, frames: &[u64], size: u64) -> Result<&'static [u8], &'static str> {
    if size > FILE_WINDOW {
        return Err("the file is too big to load");
    }
    let at = FILE_WINDOWS + n * FILE_WINDOW;
    for (i, &frame) in frames.iter().enumerate() {
        memory::map(memory::root(), at + i as u64 * PAGE, frame, NO_EXECUTE);
    }
    Ok(unsafe { core::slice::from_raw_parts(at as *const u8, size as usize) })
}

fn close_window(n: u64, pages: usize) {
    for i in 0..pages as u64 {
        memory::unmap(memory::root(), FILE_WINDOWS + n * FILE_WINDOW + i * PAGE);
    }
}

/// Each program name a task has had, kept for good: tasks are named with a `&'static str`.
static NAMES: Global<Vec<&'static str>> = Global::new(Vec::new());

fn program_name(path: &[u8]) -> &'static str {
    let base = path.rsplit(|&c| c == b'/').next().unwrap_or(path);
    let base = core::str::from_utf8(base).unwrap_or("?");
    let names = unsafe { &mut *NAMES.get() };
    if let Some(&name) = names.iter().find(|&&n| n == base) {
        return name;
    }
    let name: &'static str = Box::leak(Box::from(base));
    names.push(name);
    name
}

/// Starts the Linux program at `path` on the disk (hito N6), read through the file server,
/// with its interpreter from the disk too if it is dynamic. From a kernel thread: it waits
/// for the server. The task is named after the file.
pub fn spawn_from_disk(path: &[u8], argv: &[&[u8]], envp: &[&[u8]], stdin: Vec<u8>) -> Result<u64, &'static str> {
    spawn_from_disk_in(b"/", path, argv, envp, stdin)
}

/// The same, with `dir` (absolute) as its working directory (hito N9).
pub fn spawn_from_disk_in(
    dir: &[u8],
    path: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
    stdin: Vec<u8>,
) -> Result<u64, &'static str> {
    // A process the kernel starts is helix (U1).
    spawn_as(dir, path, argv, envp, stdin, &Default::default())
}

/// ampliacion.md, B1: the same, at /, as the user `creds` says: the system boot's manager, of
/// the system's account.
pub fn spawn_from_disk_as(
    path: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
    stdin: Vec<u8>,
    creds: &crate::users::Credentials,
) -> Result<u64, &'static str> {
    spawn_as(b"/", path, argv, envp, stdin, creds)
}

fn spawn_as(
    dir: &[u8],
    path: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
    stdin: Vec<u8>,
    creds: &crate::users::Credentials,
) -> Result<u64, &'static str> {
    let image = load_from_disk(path, argv, envp, None, creds).map_err(|(_, why)| why)?;
    let mut task = Box::new(Task::new(stdin, image.end, image.stack_low, image.root));
    task.creds = *creds;
    task.cwd = dir.to_vec();
    task.exe = image.exe.clone(); // /proc/self/exe (hito N9)
    task.cmdline = image.cmdline.clone(); // /proc/self/cmdline (hito N13)
    task.confinement = image.confinement.clone(); // its profile (mejora 10)
    let id = sched::spawn_user(image.name, image.root, image.start, image.sp, 0, &[], Personality::Linux, Some(task))
        .ok_or("no free thread slot or kernel stack")?;
    immune::appears(id, image.name, Personality::Linux);
    Ok(id)
}

/// The windows are one pair: one kernel thread loads at a time (the boot test, or the Linux
/// personality's keeper, processes.rs).
static LOADING: AtomicBool = AtomicBool::new(false);

const EIO: i64 = 5;
const ENOEXEC: i64 = 8;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;

/// A program file of the disk to load, read whole: with a seal (hito N11), one whose content
/// does not match is told (EIO), and one not on the sealed disk (of the writable layer) is not
/// loaded (EACCES), unless it is a script.
fn program_file(
    path: &[u8],
    script_ok: bool,
) -> Result<(Vec<u64>, storage::protocol::Attributes, Vec<u8>), storage::FileError> {
    let (frames, attributes, resolved) = storage::read_file(path).inspect_err(|&(n, _)| {
        if n == EIO && seal::sealed() && storage::serving() && storage::volume_of(path) == storage::SYSTEM {
            seal::broken(path);
        }
    })?;
    if seal::sealed() && !attributes.on_system_disk() && !script_ok && !approved(&frames, &attributes) {
        storage::drop_file(frames);
        seal::refused("the program", path);
        return Err((EACCES, "it is not on the sealed disk"));
    }
    Ok((frames, attributes, resolved))
}

/// A1: whether the person approved this content (its SHA-256), for a program not on the sealed
/// disk.
fn approved(frames: &[u64], attributes: &storage::protocol::Attributes) -> bool {
    crate::approvals::approved(&crate::approvals::hash_frames(frames, attributes.size))
}
const E2BIG: i64 = 7;

/// Linux's error number for why a program could not be loaded.
fn errno(why: &'static str) -> storage::FileError {
    let n = match why {
        "out of memory" | "no free thread slot or kernel stack" => ENOMEM,
        "its arguments and environment do not fit in its first stack pages" => E2BIG,
        _ => ENOEXEC,
    };
    (n, why)
}

/// The image of the Linux program at `path` on the disk, with its interpreter if it is
/// dynamic, to start with `argv` and `envp` (hito N7: execve), in a process under confinement
/// `now` (mejora 10: none for a new one). From a kernel thread. The error is Linux's number, as
/// execve gives it, and why.
pub fn load_from_disk(
    path: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
    now: Option<&Rc<profiles::Confinement>>,
    creds: &crate::users::Credentials,
) -> Result<Program, storage::FileError> {
    while LOADING.swap(true, Ordering::Acquire) {
        sched::sleep(1);
    }
    let result = load_locked(path, argv, envp, creds);
    LOADING.store(false, Ordering::Release);
    // Mejora 10: whether its profiles let it run that, and with what profiles it goes on.
    let mut program = result?;
    match profiles::on_exec(now, &program.runs) {
        Ok(confinement) => {
            program.confinement = confinement;
            Ok(program)
        }
        Err(why) => {
            memory::destroy_address_space(program.root);
            Err((EACCES, why))
        }
    }
}

/// The longest first line of a script that is read (Linux's BINPRM_BUF_SIZE).
const SCRIPT_LINE: usize = 256;

fn load_locked(
    path: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
    creds: &crate::users::Credentials,
) -> Result<Program, storage::FileError> {
    let (frames, attributes, resolved) = program_file(path, true)?;
    // U1: its x, for who runs it (its owner, its group or the others).
    let may_run = |a: &storage::protocol::Attributes| creds.may(a.uid, a.gid, a.mode, crate::users::RUN, false);
    if !may_run(&attributes) {
        storage::drop_file(frames);
        return Err((EACCES, "who runs it may not"));
    }
    // Hito N10: a script (#!) runs its interpreter, with the script and its arguments, as
    // Linux's binfmt_script: one level (the interpreter has to be a program, not a script). The
    // task is named after the script.
    let script = window(0, &frames, attributes.size).ok().filter(|b| b.starts_with(b"#!")).map(|b| {
        let line = &b[2..b.len().min(SCRIPT_LINE)];
        line[..line.iter().position(|&c| c == b'\n').unwrap_or(line.len())].to_vec()
    });
    close_window(0, frames.len());
    if let Some(line) = script {
        storage::drop_file(frames);
        let line = line.trim_ascii();
        let split = line.iter().position(|c| c.is_ascii_whitespace()).unwrap_or(line.len());
        let (interp, arg) = (&line[..split], line[split..].trim_ascii());
        if interp.is_empty() {
            return Err((ENOEXEC, "a script that names no interpreter"));
        }
        let mut args: Vec<&[u8]> = alloc::vec![interp];
        if !arg.is_empty() {
            args.push(arg);
        }
        args.push(path);
        args.extend(argv.iter().skip(1));
        let (frames, attributes, interp_resolved) = program_file(interp, false)?;
        if !may_run(&attributes) {
            storage::drop_file(frames);
            return Err((EACCES, "who runs it may not run its interpreter"));
        }
        return load_elf(interp, frames, attributes.size, &args, envp, program_name(path), path)
            .map(|program| Program { runs: alloc::vec![resolved, interp_resolved], ..program });
    }
    // Not a script: the program itself has to be on the sealed disk (hito N11), or approved by
    // the person (A1).
    if seal::sealed() && !attributes.on_system_disk() && !approved(&frames, &attributes) {
        storage::drop_file(frames);
        seal::refused("the program", path);
        return Err((EACCES, "it is not on the sealed disk"));
    }
    load_elf(path, frames, attributes.size, argv, envp, program_name(path), path)
        .map(|program| Program { runs: alloc::vec![resolved], ..program })
}

/// The ELF program at `path` (its kept frames, `size` bytes) as a new image, named `name`, with
/// AT_EXECFN `execfn`.
fn load_elf(
    path: &[u8],
    frames: Vec<u64>,
    size: u64,
    argv: &[&[u8]],
    envp: &[&[u8]],
    name: &'static str,
    execfn: &[u8],
) -> Result<Program, storage::FileError> {
    let loaded = window(0, &frames, size).map_err(errno).and_then(|elf| {
        let wanted = interpreter(elf).map_err(errno)?;
        let Some(interp_path) = wanted else {
            return build_linux(name, elf, None, None, argv, envp, execfn).map_err(errno);
        };
        let (interp_frames, interp_attributes, _) = program_file(interp_path, false)?;
        let result = window(1, &interp_frames, interp_attributes.size)
            .and_then(|interp| build_linux(name, elf, None, Some(interp), argv, envp, execfn))
            .map_err(errno);
        close_window(1, interp_frames.len());
        storage::drop_file(interp_frames);
        result
    });
    close_window(0, frames.len());
    storage::drop_file(frames);
    loaded.map(|program| Program { exe: path.to_vec(), ..program })
}

/// The interpreter an ELF asks for (PT_INTERP), if any.
fn interpreter(elf: &[u8]) -> Result<Option<&[u8]>, &'static str> {
    if elf.len() < 64 || elf[0..4] != *b"\x7fELF" {
        return Err("not an ELF executable");
    }
    let (phoff, phentsize, phnum) = (u64_at(elf, 32) as usize, u16_at(elf, 54) as usize, u16_at(elf, 56) as usize);
    for i in 0..phnum {
        let Some(ph) = elf.get(phoff + i * phentsize..phoff + (i + 1) * phentsize) else { break };
        if ph.len() >= 56 && u32_at(ph, 0) == 3 {
            let (offset, size) = (u64_at(ph, 8) as usize, u64_at(ph, 32) as usize);
            let path = elf.get(offset..offset.saturating_add(size)).ok_or("its interpreter's path is not in it")?;
            return Ok(Some(path.strip_suffix(&[0]).unwrap_or(path)));
        }
    }
    Ok(None)
}
