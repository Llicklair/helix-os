//! helix-get (docs/ampliacion.md, A3): what it reads, with Hélix's own code and nothing from
//! outside. The program (main.rs) talks to Hélix and to the archive; this library only reads and
//! makes bytes, so it builds and is tested on the host too:
//! - `version`: Debian's version numbers, compared as dpkg compares them;
//! - `control`: the archive's texts (Release, Packages, a package's control), deb822 paragraphs;
//! - `resolve`: a package's dependencies, against the system, what is installed and the index;
//! - `ar`, `tar`: a `.deb` and its two archives;
//! - `inflate`: gzip (RFC 1951 and 1952), for the indexes and some packages;
//! - `zstd`: Zstandard (RFC 8878), what Ubuntu 24.04's packages use;
//! - `xz`: xz with LZMA2, what the packages not built again since 21.10 use;
//! - `sources`: apt's one-line sources, and where each file of a source is;
//! - `proposals`: what the kernel says of the person's proposals (P1).

#[path = "../../helix-user/src/sha256.rs"]
pub mod sha256;

pub mod ar;
pub mod control;
pub mod inflate;
pub mod proposals;
pub mod resolve;
pub mod sources;
pub mod tar;
pub mod version;
pub mod xz;
pub mod zstd;

/// What a failure says, for a person.
pub type Fail = String;

/// `bytes` as lower-case hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(b"0123456789abcdef"[(b >> 4) as usize]));
        s.push(char::from(b"0123456789abcdef"[(b & 15) as usize]));
    }
    s
}

/// A compressed member, by its magic: its content, or why not.
pub fn decompress(name: &str, data: &[u8]) -> Result<Vec<u8>, Fail> {
    if data.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        zstd::decompress(data).map_err(|e| format!("{name}: zstd: {e}"))
    } else if data.starts_with(&[0x1f, 0x8b]) {
        inflate::gunzip(data).map_err(|e| format!("{name}: gzip: {e}"))
    } else if data.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        xz::decompress(data).map_err(|e| format!("{name}: xz: {e}"))
    } else if data.starts_with(b"BZh") {
        Err(format!("{name}: bzip2, which helix-get does not read yet"))
    } else if name.ends_with(".tar") {
        Ok(data.to_vec())
    } else {
        Err(format!("{name}: not a compression helix-get knows"))
    }
}
