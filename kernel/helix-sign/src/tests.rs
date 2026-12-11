//! Against openssl: testdata/ has what LibreSSL 3.3.6 made on 2026-12-11 (only the public parts;
//! the private keys were thrown away): a self-signed certificate of 3072 bits, as os/keys.sh makes
//! db's (db.crt), a public key of 3072 bits, as it makes update.pem (update.pem), one of 2048
//! bits (other.pem), and each one's signature over message.txt (`openssl dgst -sha256 -sign`).

use std::vec::Vec;

use crate::{der, efi, kernel, pem, rsa};

#[path = "../../helix-user/src/sha256.rs"]
#[allow(dead_code)]
mod sha256;

const DB_CRT: &[u8] = include_bytes!("../testdata/db.crt");
const UPDATE_PEM: &[u8] = include_bytes!("../testdata/update.pem");
const OTHER_PEM: &[u8] = include_bytes!("../testdata/other.pem");
const MESSAGE: &[u8] = include_bytes!("../testdata/message.txt");
const DB_SIG: &[u8] = include_bytes!("../testdata/message.db.sig");
const UPDATE_SIG: &[u8] = include_bytes!("../testdata/message.update.sig");
const OTHER_SIG: &[u8] = include_bytes!("../testdata/message.other.sig");

fn der_of(text: &[u8], label: &[u8]) -> Vec<u8> {
    let mut out = [0u8; 4096];
    pem::decode(text, label, &mut out).expect("a PEM block").to_vec()
}

fn public(text: &[u8]) -> rsa::PublicKey {
    der::key_from_spki(&der_of(text, b"PUBLIC KEY")).expect("an RSA public key")
}

fn certificate() -> Vec<u8> {
    der_of(DB_CRT, b"CERTIFICATE")
}

#[test]
fn the_keys_are_read() {
    assert_eq!(public(UPDATE_PEM).bits(), 3072);
    assert_eq!(public(OTHER_PEM).bits(), 2048);
    let db = der::key_from_certificate(&certificate()).expect("the certificate's key");
    assert_eq!((db.bits(), db.bytes()), (3072, 384));
    assert_eq!(der::common_name(&certificate()), Some(&b"Helix test: a db key, nobody's"[..]));
    // A PEM without that label, or with something that is not base64, is nothing.
    assert!(pem::decode(UPDATE_PEM, b"CERTIFICATE", &mut [0u8; 4096]).is_none());
    assert!(pem::decode(b"-----BEGIN X-----\nQUJD*\n-----END X-----\n", b"X", &mut [0u8; 16]).is_none());
    assert_eq!(
        pem::decode(b"-----BEGIN X-----\nQUJD\nRA==\n-----END X-----\n", b"X", &mut [0u8; 16]),
        Some(&b"ABCD"[..])
    );
}

#[test]
fn openssl_signatures_are_checked() {
    let digest = sha256::hash(MESSAGE);
    let db = der::key_from_certificate(&certificate()).unwrap();
    assert!(db.verify(&digest, DB_SIG));
    assert!(public(UPDATE_PEM).verify(&digest, UPDATE_SIG));
    assert!(public(OTHER_PEM).verify(&digest, OTHER_SIG));
    // Each signature is its key's only.
    assert!(!db.verify(&digest, UPDATE_SIG));
    assert!(!public(UPDATE_PEM).verify(&digest, DB_SIG));
    assert!(!db.verify(&digest, OTHER_SIG));
}

#[test]
fn a_changed_byte_is_not_signed() {
    let key = public(UPDATE_PEM);
    let digest = sha256::hash(MESSAGE);
    let mut message = MESSAGE.to_vec();
    message[3] ^= 1;
    assert!(!key.verify(&sha256::hash(&message), UPDATE_SIG));
    for at in [0, 1, 191, 383] {
        let mut signature = UPDATE_SIG.to_vec();
        signature[at] ^= 0x40;
        assert!(!key.verify(&digest, &signature), "byte {at}");
    }
    assert!(!key.verify(&digest, &UPDATE_SIG[1..]));
    assert!(!key.verify(&digest, &[0xff; 384]), "a signature not below the modulus");
}

#[test]
fn the_tests_key_signs_as_openssl_checks() {
    let digest = sha256::hash(MESSAGE);
    let signature = rsa::testing::sign(&digest);
    assert!(rsa::testing::key().verify(&digest, &signature));
    // PKCS #1 v1.5 is deterministic: the key of the tests is other.pem's, and so is its signature.
    assert_eq!(rsa::testing::key(), public(OTHER_PEM));
    assert_eq!(&signature[..], OTHER_SIG);
}

/// A db as the firmware keeps it: a list of a SHA-256 (passed over), one of the certificate, and
/// one of a bare RSA-2048 key.
fn database() -> Vec<u8> {
    let list = |kind: &[u8; 16], entries: &[&[u8]]| {
        let size = 16 + entries[0].len();
        let mut out = kind.to_vec();
        out.extend_from_slice(&((28 + size * entries.len()) as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(size as u32).to_le_bytes());
        for entry in entries {
            out.extend_from_slice(&[0x77; 16]); // its owner
            out.extend_from_slice(entry);
        }
        out
    };
    let sha256_kind = [0x26, 0x16, 0xc4, 0xc1, 0x4c, 0x50, 0x92, 0x40, 0xac, 0xa9, 0x41, 0xf9, 0x36, 0x93, 0x43, 0x28];
    let mut other = [0u8; rsa::MAX_BYTES];
    let n = public(OTHER_PEM).modulus(&mut other);
    let mut db = list(&sha256_kind, &[&[0x11; 32], &[0x22; 32]]);
    db.extend(list(&efi::CERT_X509, &[&certificate()]));
    db.extend(list(&efi::CERT_RSA2048, &[&other[..n]]));
    db
}

#[test]
fn the_firmware_db_says_whose() {
    let db = database();
    let mut names = Vec::new();
    efi::keys(&db, &mut |key, name| names.push((key.bits(), name.to_vec())));
    assert_eq!(names, [(3072, b"Helix test: a db key, nobody's".to_vec()), (2048, Vec::new())]);
    let digest = sha256::hash(MESSAGE);
    assert_eq!(efi::signed_by(&db, &digest, DB_SIG), Some((&b"Helix test: a db key, nobody's"[..], 0)));
    assert_eq!(efi::signed_by(&db, &digest, OTHER_SIG), Some((&b""[..], 1)));
    assert_eq!(efi::signed_by(&db, &digest, UPDATE_SIG), None);
    // A list cut short reads up to it.
    assert_eq!(efi::signed_by(&db[..db.len() - 1], &digest, OTHER_SIG), None);
    assert_eq!(efi::signed_by(&db[..db.len() - 1], &digest, DB_SIG).map(|(_, i)| i), Some(0));
}

#[test]
fn a_signed_kernel_splits() {
    let elf = b"\x7fELF and the rest of a kernel".to_vec();
    let mut file = elf.clone();
    file.extend_from_slice(DB_SIG);
    file.extend_from_slice(&kernel::footer(elf.len(), DB_SIG.len()));
    assert_eq!(kernel::split(&file), Some((&elf[..], DB_SIG)));
    let db = der::key_from_certificate(&certificate()).unwrap();
    let (body, signature) = kernel::split(&file).unwrap();
    assert!(!db.verify(&sha256::hash(body), signature), "signed over message.txt, not this ELF");
    // An ELF without the footer, or with lengths that do not add up, is not a signed kernel.
    assert_eq!(kernel::split(&elf), None);
    assert_eq!(kernel::split(&file[1..]), None);
    let mut wrong = file.clone();
    let at = wrong.len() - 4;
    wrong[at] ^= 1;
    assert_eq!(kernel::split(&wrong), None);
}
