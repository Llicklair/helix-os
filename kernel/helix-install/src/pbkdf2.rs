//! The password's entry (docs/ampliacion.md, U1 and I1): PBKDF2 (RFC 8018, 5.2) with HMAC-SHA256
//! (RFC 2104) as its pseudo-random function, written from those RFCs, with helix-user's SHA-256.
//! The form is Hélix's own, the one kernel/accounts.py writes and the kernel's login.rs reads:
//! `$helix-pbkdf2-sha256$<rounds>$<salt, 16 bytes in hex>$<key, 32 bytes in hex>`.

use crate::sha256::Sha256;

/// What accounts.py uses: 100 000 rounds, a salt of 16 bytes, a key of 32.
pub const ROUNDS: u32 = 100_000;
pub const SALT: usize = 16;

/// HMAC-SHA256 with one key, its inner and outer states made once (the key padded to the block,
/// XORed with 0x36 and with 0x5c): each message costs two SHA-256s of its own.
#[derive(Clone)]
pub struct Hmac {
    inner: Sha256,
    outer: Sha256,
}

impl Hmac {
    pub fn new(key: &[u8]) -> Hmac {
        let mut block = [0u8; 64];
        if key.len() > 64 {
            block[..32].copy_from_slice(&crate::sha256::hash(key));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let (mut inner, mut outer) = (Sha256::new(), Sha256::new());
        inner.update(&block.map(|b| b ^ 0x36));
        outer.update(&block.map(|b| b ^ 0x5c));
        block.fill(0);
        Hmac { inner, outer }
    }

    pub fn mac(&self, message: &[u8]) -> [u8; 32] {
        let mut inner = self.inner.clone();
        inner.update(message);
        let mut outer = self.outer.clone();
        outer.update(&inner.finish());
        outer.finish()
    }
}

/// PBKDF2-HMAC-SHA256 of `password` and `salt`, `rounds` rounds, a key of 32 bytes (one block:
/// T1 = U1 ^ U2 ^ ... ^ Uc, U1 = PRF(P, S || INT(1)), Uj = PRF(P, Uj-1)).
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let prf = Hmac::new(password);
    let mut first = Vec::with_capacity(salt.len() + 4);
    first.extend_from_slice(salt);
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = prf.mac(&first);
    let mut t = u;
    for _ in 1..rounds {
        u = prf.mac(&u);
        for (t, u) in t.iter_mut().zip(u.iter()) {
            *t ^= u;
        }
    }
    t
}

/// The entry of `password` with `salt`, in Hélix's form.
pub fn entry(password: &[u8], salt: &[u8; SALT]) -> String {
    let key = pbkdf2_sha256(password, salt, ROUNDS);
    format!("$helix-pbkdf2-sha256${ROUNDS}${}${}", crate::hex(salt), crate::hex(&key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// RFC 4231, test case 2: HMAC-SHA256 with the key "Jefe".
    #[test]
    fn hmac_rfc4231() {
        let mac = Hmac::new(b"Jefe").mac(b"what do ya want for nothing?");
        assert_eq!(crate::hex(&mac), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    /// RFC 4231, test case 6: a key longer than the block (131 bytes of 0xaa) is hashed first.
    #[test]
    fn hmac_long_key() {
        let mac = Hmac::new(&[0xaa; 131]).mac(b"Test Using Larger Than Block-Size Key - Hash Key First");
        assert_eq!(crate::hex(&mac), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    /// PBKDF2-HMAC-SHA256 of "password" and "salt" (the vectors of RFC 7914, 11, and of every
    /// library that checks it): 1 and 4096 rounds.
    #[test]
    fn pbkdf2_vectors() {
        assert_eq!(
            crate::hex(&pbkdf2_sha256(b"password", b"salt", 1)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            crate::hex(&pbkdf2_sha256(b"password", b"salt", 4096)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    /// The same entry kernel/accounts.py makes for ana (its salt from her name, as there); the key
    /// is what Python's hashlib.pbkdf2_hmac gives, worked out on the host on 2026-11-14.
    #[test]
    fn as_accounts_py() {
        let salt: [u8; 16] = crate::sha256::hash(b"helix accounts salt: ana")[..16].try_into().unwrap();
        let made = entry(b"puerta-ana", &salt);
        let (_, key) = made.rsplit_once('$').unwrap();
        assert!(made.starts_with(&format!("$helix-pbkdf2-sha256$100000${}$", crate::hex(&salt))));
        assert_eq!(unhex(key).len(), 32);
        assert_eq!(key, "087734fd815d242bf3942ea47f3ca054fb8037f5b246795c170f002f3b4d9d1c");
    }
}
