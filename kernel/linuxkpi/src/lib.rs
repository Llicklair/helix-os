//! `linuxkpi` (docs/nucleo.md, hito N16): a driver of Linux, untouched, as a task of Hélix in ring
//! 3. Like the LinuxKPI with which FreeBSD runs drivers of Linux, but out of the kernel.
//!
//! - [`elf`]: Linux's module is an ELF relocatable object (`.ko`). It is placed at a fixed base in
//!   the lower 2 GiB of the task's space (the kernel's code model takes addresses as signed 32-bit
//!   numbers), its code apart from its data, and relocated against what this program gives it.
//!   Nothing of it is changed but its relocations, as Linux's own loader does.
//!
//! What the module asks for and is not given, it is told by name, and it does not load (D2).
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod elf;
