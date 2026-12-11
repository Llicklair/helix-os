//! The keys of an EFI signature database (UEFI 2.10, 32.4.1), as the firmware keeps `db`: a run
//! of EFI_SIGNATURE_LISTs, each of one type of entry. Here, its RSA keys: those of its X.509
//! certificates (what os/keys.sh enrolls) and its bare RSA-2048 keys. Hashes of images, the
//! other kind of entry, say nothing of a kernel that is not a PE image, and are passed over.

use crate::der;
use crate::rsa::PublicKey;

/// EFI_GUID as the firmware has it in memory: the first three fields little-endian.
pub const CERT_X509: [u8; 16] =
    [0xa1, 0x59, 0xc0, 0xa5, 0xe4, 0x94, 0xa7, 0x4a, 0x87, 0xb5, 0xab, 0x15, 0x5c, 0x2b, 0xf0, 0x72];
pub const CERT_RSA2048: [u8; 16] =
    [0xe8, 0x66, 0x57, 0x3c, 0x9c, 0x26, 0x34, 0x4e, 0xaa, 0x14, 0xed, 0x77, 0x6e, 0x85, 0xb3, 0xb6];
/// EFI_IMAGE_SECURITY_DATABASE_GUID, whose variable `db` is: d719b2cb-3d3a-4596-a3bc-dad00e67656f.
pub const SECURITY_DATABASE: (u32, u16, u16, [u8; 8]) =
    (0xd719_b2cb, 0x3d3a, 0x4596, [0xa3, 0xbc, 0xda, 0xd0, 0x0e, 0x67, 0x65, 0x6f]);

/// Each RSA key in `db`, in its order, with the common name of its certificate (empty for a bare
/// key or a certificate without one). A list that is not whole ends the reading there.
pub fn keys<'a>(db: &'a [u8], each: &mut dyn FnMut(&PublicKey, &'a [u8])) {
    let word = |at: usize| u32::from_le_bytes([db[at], db[at + 1], db[at + 2], db[at + 3]]) as usize;
    let mut at = 0;
    while at + 28 <= db.len() {
        let (list, header, size) = (word(at + 16), word(at + 20), word(at + 24));
        if list < 28 || list > db.len() - at || size <= 16 {
            return;
        }
        let kind = &db[at..at + 16];
        let mut entry = at + 28 + header;
        while entry + size <= at + list {
            // Each entry: who put it there (a GUID), and the entry itself.
            let data = &db[entry + 16..entry + size];
            if kind == CERT_X509
                && let Some(key) = der::key_from_certificate(data)
            {
                each(&key, der::common_name(data).unwrap_or(b""));
            } else if kind == CERT_RSA2048
                && data.len() == 256
                && let Some(key) = PublicKey::new(data, &[1, 0, 1])
            {
                each(&key, b"");
            }
            entry += size;
        }
        at += list;
    }
}

/// The first key of `db` whose signature `signature` is over a message whose SHA-256 is `digest`:
/// its common name (see `keys`) and its place among them. None if none.
pub fn signed_by<'a>(db: &'a [u8], digest: &[u8; 32], signature: &[u8]) -> Option<(&'a [u8], usize)> {
    let (mut found, mut i) = (None, 0);
    keys(db, &mut |key, name| {
        if found.is_none() && key.verify(digest, signature) {
            found = Some((name, i));
        }
        i += 1;
    });
    found
}
