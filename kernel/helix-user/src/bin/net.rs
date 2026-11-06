//! PLACEHOLDER for hito N15's network stack `net` (to be replaced at the merge with the real
//! one from the n15-net worktree). The kernel's net.rs starts a program named "net", so
//! programs.rs needs an ELF to embed; this one only exits, so the kernel builds and links
//! before the real stack lands. It is never meant to run: a boot that starts it finds a stack
//! that answers nothing, so no CONFIG ever comes and the network stays down.
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    helix_user::exit(0)
}
