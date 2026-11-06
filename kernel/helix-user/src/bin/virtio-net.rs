//! PLACEHOLDER for hito N15's virtio-net driver (to be replaced at the merge with the real
//! one from the n15-net worktree). The kernel's net.rs starts a program named "virtio-net",
//! so programs.rs needs an ELF to embed; this one only exits, so the kernel builds and links
//! before the real driver lands. It is never meant to run: a boot that starts it finds a
//! driver that does nothing and ends at once (the keeper then restarts this same placeholder).
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    helix_user::exit(0)
}
