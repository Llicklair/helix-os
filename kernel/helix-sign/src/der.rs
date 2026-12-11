//! The little of DER (ITU-T X.690) that a key takes: an RSA key out of a SubjectPublicKeyInfo
//! (what `openssl pkey -pubout` writes as «PUBLIC KEY») or out of an X.509 certificate (RFC 5280:
//! what `os/keys.sh` makes for db, and what the firmware keeps in it), and a certificate's
//! common name, to say whose key it is. Nothing of a certificate is checked here but where its
//! key is: the firmware decides which certificates count, by having them in db.

use crate::rsa::PublicKey;

const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
/// A certificate's version, [0] EXPLICIT.
const VERSION: u8 = 0xa0;
/// rsaEncryption, 1.2.840.113549.1.1.1, and commonName, 2.5.4.3.
const RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];

/// The elements of a DER encoding, one after another.
pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(der: &'a [u8]) -> Reader<'a> {
        Reader(der)
    }

    /// The next element: its tag and its contents. None at the end, or if what is left is not DER
    /// read here (a tag of more than one byte, an indefinite length, a length past the end).
    pub fn element(&mut self) -> Option<(u8, &'a [u8])> {
        let b = self.0;
        if b.len() < 2 || b[0] & 0x1f == 0x1f {
            return None;
        }
        let (len, head) = match b[1] {
            l if l < 0x80 => (l as usize, 2),
            0x81..=0x84 => {
                let n = (b[1] & 0x7f) as usize;
                let len = b.get(2..2 + n)?.iter().fold(0usize, |l, &x| (l << 8) | x as usize);
                (len, 2 + n)
            }
            _ => return None,
        };
        let end = head.checked_add(len).filter(|&end| end <= b.len())?;
        self.0 = &b[end..];
        Some((b[0], &b[head..end]))
    }

    /// The contents of the next element, if it has this tag.
    pub fn expect(&mut self, tag: u8) -> Option<&'a [u8]> {
        self.element().filter(|&(t, _)| t == tag).map(|(_, contents)| contents)
    }
}

/// The RSA key of a SubjectPublicKeyInfo, the whole element.
pub fn key_from_spki(der: &[u8]) -> Option<PublicKey> {
    spki(Reader::new(der).expect(SEQUENCE)?)
}

/// The RSA key of a SubjectPublicKeyInfo's contents: rsaEncryption, and RSAPublicKey (RFC 8017,
/// A.1.1) in its BIT STRING.
fn spki(contents: &[u8]) -> Option<PublicKey> {
    let mut r = Reader::new(contents);
    if Reader::new(r.expect(SEQUENCE)?).expect(OID)? != RSA_ENCRYPTION {
        return None;
    }
    let (&unused, key) = r.expect(BIT_STRING)?.split_first()?;
    if unused != 0 {
        return None;
    }
    let mut key = Reader::new(Reader::new(key).expect(SEQUENCE)?);
    PublicKey::new(key.expect(INTEGER)?, key.expect(INTEGER)?)
}

/// A certificate's subject and SubjectPublicKeyInfo, the contents of each.
fn subject_and_key(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut certificate = Reader::new(Reader::new(der).expect(SEQUENCE)?);
    let mut tbs = Reader::new(certificate.expect(SEQUENCE)?);
    let mut field = tbs.element()?;
    if field.0 == VERSION {
        field = tbs.element()?;
    }
    if field.0 != INTEGER {
        return None; // the serial number
    }
    tbs.expect(SEQUENCE)?; // the signature's algorithm
    tbs.expect(SEQUENCE)?; // the issuer
    tbs.expect(SEQUENCE)?; // the validity
    let subject = tbs.expect(SEQUENCE)?;
    Some((subject, tbs.expect(SEQUENCE)?))
}

/// The RSA key of an X.509 certificate (DER).
pub fn key_from_certificate(der: &[u8]) -> Option<PublicKey> {
    spki(subject_and_key(der)?.1)
}

/// The common name of an X.509 certificate's subject (its bytes, as the certificate has them).
pub fn common_name(der: &[u8]) -> Option<&[u8]> {
    let mut names = Reader::new(subject_and_key(der)?.0);
    while let Some(set) = names.expect(SET) {
        let mut set = Reader::new(set);
        while let Some(pair) = set.expect(SEQUENCE) {
            let mut pair = Reader::new(pair);
            if pair.expect(OID) == Some(COMMON_NAME) {
                return pair.element().map(|(_, name)| name);
            }
        }
    }
    None
}
