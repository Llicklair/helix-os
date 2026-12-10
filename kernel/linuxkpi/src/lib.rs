//! `linuxkpi` (docs/nucleo.md, hito N16): a driver of Linux, untouched, as a task of Hélix in ring
//! 3. Like the LinuxKPI with which FreeBSD runs drivers of Linux, but out of the kernel.
//!
//! - [`elf`]: Linux's module is an ELF relocatable object (`.ko`). It is placed at a fixed base in
//!   the lower 2 GiB of the task's space (the kernel's code model takes addresses as signed 32-bit
//!   numbers), its code apart from its data, and relocated against what this program gives it.
//!   Nothing of it is changed but its relocations, as Linux's own loader does.
//!
//! - [`layout`]: the structures the driver and linuxkpi share (`net_device`, `sk_buff`, `pci_dev`,
//!   `napi_struct`, …), each member where Ubuntu's kernel 6.8.0-155 has it: generated from that
//!   kernel's BTF by `layout.sh`, never written by hand. The driver reads fields its source never
//!   names, through Linux's inline helpers (`netdev_priv` is the end of `net_device`, the queues
//!   are behind `_tx`, `skb_reserve` moves `data` and `tail`), so each structure is whole.
//!
//! - [`printf`]: Linux's printk formats, for what the driver says (`%pM`, its MAC address).
//!
//! What the module asks for and is not given, it is told by name, and it does not load (D2).
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod elf;
pub mod layout;
pub mod printf;
