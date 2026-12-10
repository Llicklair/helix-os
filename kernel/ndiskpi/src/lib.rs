//! `ndiskpi` (docs/nucleo.md, hito N17): a driver of Windows, untouched, as a task of Hélix in ring
//! 3, as ndiswrapper ran them in Linux's kernel, but out of the kernel.
//!
//! - [`pe`]: a Windows driver is a PE32+ image (`.sys`). It is placed at a base, its code apart from
//!   its data (the kernel's CODE: never writable and runnable at once), relocated, its imports
//!   given by name from what this program gives a driver, and its security cookie set, as
//!   Windows's own loader does. What it asks for and is not given, it is told by name (W2).
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod pe;
