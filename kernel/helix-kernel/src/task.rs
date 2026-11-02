//! Tasks: a program (an ELF executable for the lower half) loaded into an address space of
//! its own, with a stack, and started in ring 3. Its code is mapped read-only and its
//! data not executable, as the ELF says; nothing else of the machine is in its half.

use crate::ipc::Cap;
use crate::memory::{self, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::{immune, sched};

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

/// Loads `elf` into a new address space; gives back the space and the entry point.
fn load(elf: &[u8]) -> Result<(u64, u64), &'static str> {
    if elf.len() < 64 || elf[0..4] != *b"\x7fELF" || elf[4] != 2 || u16_at(elf, 16) != 2 || u16_at(elf, 18) != 0x3e {
        return Err("not an x86_64 ELF64 executable");
    }
    let entry = u64_at(elf, 24);
    let (phoff, phentsize, phnum) = (u64_at(elf, 32) as usize, u16_at(elf, 54) as usize, u16_at(elf, 56) as usize);
    let root = memory::new_address_space().ok_or("out of memory")?;
    let mut last_end = 0;
    for i in 0..phnum {
        let ph = &elf[phoff + i * phentsize..phoff + (i + 1) * phentsize];
        if u32_at(ph, 0) != 1 {
            continue; // not PT_LOAD
        }
        let (flags, offset, vaddr, filesz, memsz) =
            (u32_at(ph, 4), u64_at(ph, 8) as usize, u64_at(ph, 16), u64_at(ph, 32) as usize, u64_at(ph, 40));
        let start = vaddr & !(PAGE - 1);
        let end = (vaddr + memsz).div_ceil(PAGE) * PAGE;
        if start < last_end || start < PAGE || end > OWNER_PAGE || offset + filesz > elf.len() {
            memory::destroy_address_space(root);
            return Err("a segment overlaps another, or is out of the program's place");
        }
        last_end = end;
        let rights = USER | if flags & 2 != 0 { WRITABLE } else { 0 } | if flags & 1 != 0 { 0 } else { NO_EXECUTE };
        for page in (start..end).step_by(PAGE as usize) {
            let Some(frame) = fresh_page(root, page, rights) else {
                memory::destroy_address_space(root);
                return Err("out of memory");
            };
            // The part of the file that lands on this page.
            let from = page.max(vaddr);
            let to = (page + PAGE).min(vaddr + filesz as u64);
            if from < to {
                let src = &elf[offset + (from - vaddr) as usize..offset + (to - vaddr) as usize];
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
    if entry >= USER_END || memory::user_page(root, entry, false).is_none() {
        memory::destroy_address_space(root);
        return Err("its entry point is not in its code");
    }
    Ok((root, entry))
}

/// Starts `elf` as a task named `name` with `arg` in its first register and `caps` in the
/// first slots of its capability table. With `owner`, it also gets OWNER_PAGE, filled with
/// the pattern `owner` checks.
pub fn spawn(name: &'static str, elf: &[u8], arg: u64, owner: bool, caps: &[Cap]) -> Result<u64, &'static str> {
    let (root, entry) = load(elf)?;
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
    let id =
        sched::spawn_user(name, root, entry, STACK_TOP - 8, arg, caps).ok_or("no free thread slot or kernel stack")?;
    immune::appears(id, name);
    Ok(id)
}
