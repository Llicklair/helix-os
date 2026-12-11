//! RSA signatures, PKCS #1 v1.5 with SHA-256 (RFC 8017, 8.2.2 and 9.2), checked. The private
//! operation is openssl's, on the machine that builds Hélix, with the person's keys
//! (kernel/sign.sh); here only the public one, s^e mod n, in Montgomery form (CIOS, Koç 1996).
//! Moduli of 2048 to 4096 bits, an odd public exponent up to 2³². Nothing here is secret, so
//! nothing needs to be constant-time.

/// The longest modulus taken, in bytes (4096 bits), and the shortest (2048).
pub const MAX_BYTES: usize = 512;
pub const MIN_BYTES: usize = 256;
const LIMBS: usize = MAX_BYTES / 8;

/// DigestInfo for SHA-256, up to the digest (RFC 8017, 9.2, note 1).
const SHA256_INFO: [u8; 19] =
    [0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20];

/// A number below 2^4096, 64 bits a limb, the lowest first.
type Limbs = [u64; LIMBS];

/// An RSA public key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PublicKey {
    n: Limbs,
    /// The limbs the modulus takes, and its length in bytes (a signature's).
    limbs: usize,
    bytes: usize,
    e: u32,
}

impl PublicKey {
    /// The key of this modulus and public exponent, big-endian as DER's INTEGERs have them (with a
    /// leading zero or not); None if it is not one taken here.
    pub fn new(modulus: &[u8], exponent: &[u8]) -> Option<PublicKey> {
        let (modulus, exponent) = (strip(modulus), strip(exponent));
        let bytes = modulus.len();
        if !(MIN_BYTES..=MAX_BYTES).contains(&bytes) || modulus[bytes - 1] & 1 == 0 || exponent.len() > 4 {
            return None;
        }
        let e = exponent.iter().fold(0u32, |e, &b| (e << 8) | b as u32);
        if e < 3 || e & 1 == 0 {
            return None;
        }
        Some(PublicKey { n: from_be(modulus), limbs: bytes.div_ceil(8), bytes, e })
    }

    /// The modulus's length in bytes: a signature's.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The modulus's length in bits.
    pub fn bits(&self) -> usize {
        self.limbs * 64 - self.n[self.limbs - 1].leading_zeros() as usize
    }

    /// The modulus, big-endian, into `out`: its `bytes()` first bytes.
    pub fn modulus(&self, out: &mut [u8; MAX_BYTES]) -> usize {
        to_be(&self.n, &mut out[..self.bytes]);
        self.bytes
    }

    /// Whether `signature` is this key's over a message whose SHA-256 is `digest` (RSASSA-PKCS1-v1_5).
    pub fn verify(&self, digest: &[u8; 32], signature: &[u8]) -> bool {
        if signature.len() != self.bytes {
            return false;
        }
        let s = from_be(signature);
        if !less(&s, &self.n, self.limbs) {
            return false;
        }
        let m = self.power(&s, &self.e.to_be_bytes());
        let mut got = [0u8; MAX_BYTES];
        to_be(&m, &mut got[..self.bytes]);
        got[..self.bytes] == encoded(digest, self.bytes)[..self.bytes]
    }

    /// `base`^`exponent` mod n, the exponent big-endian.
    fn power(&self, base: &Limbs, exponent: &[u8]) -> Limbs {
        let m = Montgomery::new(&self.n, self.limbs);
        let r2 = m.r_squared();
        let mut one = [0u64; LIMBS];
        one[0] = 1;
        let b = m.mul(base, &r2); // base·R
        let mut acc = m.mul(&one, &r2); // R: 1, in Montgomery form
        for &byte in exponent {
            for bit in (0..8).rev() {
                acc = m.mul(&acc, &acc);
                if (byte >> bit) & 1 == 1 {
                    acc = m.mul(&acc, &b);
                }
            }
        }
        m.mul(&acc, &one)
    }
}

/// EMSA-PKCS1-v1_5 of a SHA-256 for a modulus of `k` bytes: 00 01 FF.. 00 DigestInfo digest.
fn encoded(digest: &[u8; 32], k: usize) -> [u8; MAX_BYTES] {
    let mut em = [0u8; MAX_BYTES];
    em[1] = 1;
    em[2..k - 52].fill(0xff);
    em[k - 51..k - 32].copy_from_slice(&SHA256_INFO);
    em[k - 32..k].copy_from_slice(digest);
    em
}

/// Arithmetic modulo an odd n of `k` limbs, in Montgomery form (R = 2^(64k)).
struct Montgomery<'a> {
    n: &'a Limbs,
    k: usize,
    /// -n⁻¹ mod 2⁶⁴.
    inv: u64,
}

impl<'a> Montgomery<'a> {
    fn new(n: &'a Limbs, k: usize) -> Montgomery<'a> {
        // Newton's iteration doubles the bits right each time: 1, 2, 4, ..., 64 (n is odd).
        let mut x: u64 = 1;
        for _ in 0..6 {
            x = x.wrapping_mul(2u64.wrapping_sub(n[0].wrapping_mul(x)));
        }
        Montgomery { n, k, inv: x.wrapping_neg() }
    }

    /// R² mod n: 1 doubled 2·64k times, modulo n each time.
    fn r_squared(&self) -> Limbs {
        let mut x = [0u64; LIMBS];
        x[0] = 1;
        for _ in 0..128 * self.k {
            let carry = shl1(&mut x, self.k);
            if carry || !less(&x, self.n, self.k) {
                sub(&mut x, self.n, self.k);
            }
        }
        x
    }

    /// a·b·R⁻¹ mod n, for a and b below n (Coarsely Integrated Operand Scanning).
    fn mul(&self, a: &Limbs, b: &Limbs) -> Limbs {
        let (n, k) = (self.n, self.k);
        let mut t = [0u64; LIMBS + 2];
        for &bi in &b[..k] {
            let mut c = 0u64;
            for j in 0..k {
                let x = t[j] as u128 + a[j] as u128 * bi as u128 + c as u128;
                t[j] = x as u64;
                c = (x >> 64) as u64;
            }
            let x = t[k] as u128 + c as u128;
            t[k] = x as u64;
            t[k + 1] = (x >> 64) as u64;
            let m = t[0].wrapping_mul(self.inv);
            let x = t[0] as u128 + m as u128 * n[0] as u128;
            let mut c = (x >> 64) as u64;
            for j in 1..k {
                let x = t[j] as u128 + m as u128 * n[j] as u128 + c as u128;
                t[j - 1] = x as u64;
                c = (x >> 64) as u64;
            }
            let x = t[k] as u128 + c as u128;
            t[k - 1] = x as u64;
            t[k] = t[k + 1] + (x >> 64) as u64;
        }
        let mut r = [0u64; LIMBS];
        r[..k].copy_from_slice(&t[..k]);
        if t[k] != 0 || !less(&r, n, k) {
            sub(&mut r, n, k);
        }
        r
    }
}

fn strip(b: &[u8]) -> &[u8] {
    let zeros = b.iter().take_while(|&&x| x == 0).count();
    &b[zeros..]
}

/// A big-endian number of at most MAX_BYTES bytes.
fn from_be(b: &[u8]) -> Limbs {
    let mut x = [0u64; LIMBS];
    for (i, &byte) in b.iter().rev().enumerate() {
        x[i / 8] |= (byte as u64) << (8 * (i % 8));
    }
    x
}

/// `x`, big-endian, filling `out`.
fn to_be(x: &Limbs, out: &mut [u8]) {
    for (i, byte) in out.iter_mut().rev().enumerate() {
        *byte = (x[i / 8] >> (8 * (i % 8))) as u8;
    }
}

/// a < b, over their first k limbs.
fn less(a: &Limbs, b: &Limbs, k: usize) -> bool {
    for i in (0..k).rev() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
    }
    false
}

/// a -= b over k limbs, the borrow out of the top dropped.
fn sub(a: &mut Limbs, b: &Limbs, k: usize) {
    let mut borrow = false;
    for i in 0..k {
        let (d, o1) = a[i].overflowing_sub(b[i]);
        let (d, o2) = d.overflowing_sub(borrow as u64);
        a[i] = d;
        borrow = o1 || o2;
    }
}

/// a <<= 1 over k limbs; whether a bit went out of the top.
fn shl1(a: &mut Limbs, k: usize) -> bool {
    let mut carry = 0u64;
    for limb in &mut a[..k] {
        let out = *limb >> 63;
        *limb = (*limb << 1) | carry;
        carry = out;
    }
    carry == 1
}

/// Signing, for the tests only (helix-update's, with the feature `test-signing`): a key of the
/// tests, 2048 bits, made with openssl for them and nobody's. Not constant-time, and never in a
/// program: the person's keys sign with openssl (kernel/sign.sh).
#[cfg(any(test, feature = "test-signing"))]
pub mod testing {
    use super::{LIMBS, PublicKey, encoded, from_be, to_be};

    const N: [&str; 6] = [
        "a68e3536ff75aae708c378dd93f766b48121ca2697d6298cab64e6c00b9ea8c430518d286975d459d81866e4b654c6c5",
        "680fd71447aa2e424627af72779e58e40fcfcac465a9b992382c75bc75c271f38fac0be171bd854a4382cd74b250d82f",
        "3b194a628b1588c1f2c6f5d2847648f50584bb4cd29b0c9b9ada0edd1f4b0c406916da76e85e92e768a1e289e4a62c2f",
        "af59e6b14e880541e9cce05415dbcab8dd22b02c64051a0b5ca7dfcdcaf3a77fd7c34627fec8dbb08f9c23f5ee1b9c53",
        "4c398c16015b0dd86af75db5ce12c5b8b09d81c03a185b865783250d35896ff95e0ba057443c5c24e32e878b5621e478",
        "2a6d81aeab575ef581a40fe2c37905dd",
    ];
    const D: [&str; 6] = [
        "bf5b63886cb8a4420caf888e0b1293cd8f0f635233e0ba9c03cf49ce1b8b8e1ad9e8d86535c54ad46e929aa4eb573b88",
        "52a6e0554c8119e4caf58d7dd630f7b00efa8ddc577148e3d5e63edee7ed1f3ed632b4f3afda2ee9c3e6e466cef85368",
        "f05d7e38f9d323ecb122260c58640e2e74c8aae8f88f6b4cdbfcec56e13d38346e071ca1c2a518072a4062f737df1ede",
        "9d00eb7235e517805f95549af8d93b4fdf33c8e512feaff3d1a6c0ccadfe2935380feb26cfdccdfe6644c71c608bf5a7",
        "c82e5aa8538ecdf1ccb042f4a903d7188b2b6276c532e833f57bb56f70d1f9f250d745c1affb955a99d5c33d4d811dfc",
        "aa54b2097e4ee01cc472fe08dbb3781",
    ];

    /// The hexadecimal digits of `parts`, one number, into 256 bytes, big-endian.
    fn number(parts: &[&str]) -> [u8; 256] {
        let mut digits = [0u8; 512];
        let mut n = 0;
        for c in parts.iter().flat_map(|p| p.bytes()) {
            digits[n] = (c as char).to_digit(16).unwrap() as u8;
            n += 1;
        }
        let mut out = [0u8; 256];
        for i in 0..n {
            let digit = digits[n - 1 - i];
            out[255 - i / 2] |= digit << (4 * (i % 2));
        }
        out
    }

    /// The key of the tests.
    pub fn key() -> PublicKey {
        PublicKey::new(&number(&N), &[1, 0, 1]).unwrap()
    }

    /// The tests' key's signature over a message whose SHA-256 is `digest`.
    pub fn sign(digest: &[u8; 32]) -> [u8; 256] {
        let key = key();
        let em: [u64; LIMBS] = from_be(&encoded(digest, 256)[..256]);
        let s = key.power(&em, &number(&D));
        let mut out = [0u8; 256];
        to_be(&s, &mut out);
        out
    }
}
