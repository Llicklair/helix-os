//! The Hélix immune engine (whitepaper, "Sistema inmune de IA: la inmunidad adaptativa").
//!
//! It learns each program's "self" — its sequences of system calls — and responds to
//! "non-self" in graded steps: log, watch, limit, isolate.
//!
//! The golden rule lives in the types: the engine only emits [`Escalation`]s, and an
//! escalation always raises a process's level (see [`response`]). Lowering it takes a
//! [`HumanAuthorization`], which the engine never creates.
//!
//! It is `no_std` (with `alloc`) because phase 3 ports it unchanged to the Hélix kernel.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod engine;
pub mod explain;
pub mod memory;
pub mod profile;
pub mod response;
mod syscall_table;
pub mod syscalls;
pub mod training;

pub use engine::{Engine, Event, HumanAuthorization, Scorer};
pub use memory::{Memory, Signature};
pub use profile::{Model, Profile};
pub use response::{Escalation, Level, Reason, Thresholds};
pub use syscalls::Abi;
pub use training::{Calibration, Settings, calibrate_held_out, train_and_calibrate};
