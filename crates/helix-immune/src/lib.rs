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
//! Its two outside dependencies are features, on by default: `serde` (saving and loading
//! state) and `libm` (`log2`). Without them, as the kernel builds it, it keeps no state on
//! disk and uses its own `log2` (math.rs).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod codec;
pub mod engine;
pub mod explain;
mod math;
pub mod memory;
pub mod profile;
pub mod recorder;
pub mod response;
mod syscall_table;
pub mod syscalls;
pub mod training;

pub use engine::{Engine, Event, HumanAuthorization, Scorer};
pub use memory::{Memory, Signature};
pub use profile::{Model, Profile};
pub use recorder::Recorder;
pub use response::{Escalation, Level, Reason, Thresholds};
pub use syscalls::Abi;
pub use training::{Calibration, Settings, calibrate_held_out, train_and_calibrate};
