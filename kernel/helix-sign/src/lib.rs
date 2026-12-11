//! helix-sign (docs/nucleo.md, hito N20): the person's signatures, checked with Hélix's own code.
//! The loader checks the kernel of a slot with it, against the keys of the firmware's `db`, and
//! helix-update checks an update before writing a byte of it.
//! - `rsa`: RSA signatures, PKCS #1 v1.5 with SHA-256, only checked: signing is openssl's, on the
//!   machine that builds Hélix, with the person's private keys (kernel/sign.sh);
//! - `der` and `pem`: the keys as openssl writes them (a certificate, a public key);
//! - `efi`: the keys of an EFI signature database, as the firmware keeps `db`;
//! - `kernel`: a kernel with its signature after it.
//!
//! The digest is the caller's (each has its SHA-256: kernel/helix-user/src/sha256.rs).
#![no_std]

#[cfg(test)]
extern crate std;

pub mod der;
pub mod efi;
pub mod kernel;
pub mod pem;
pub mod rsa;

pub use rsa::PublicKey;

#[cfg(test)]
mod tests;
