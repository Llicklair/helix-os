//! helix-get's zstd, xz and gzip readers against what the reference tools made (make-vectors.sh):
//! every vector of data/vectors.txt, its content's SHA-256 and size.

use helix_get::{hex, inflate, sha256, xz, zstd};

fn decode(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    if name.ends_with(".zst") {
        zstd::decompress(data)
    } else if name.ends_with(".xz") {
        xz::decompress(data)
    } else {
        inflate::gunzip(data)
    }
}

#[test]
fn every_vector() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    let list = std::fs::read_to_string(format!("{dir}/vectors.txt")).unwrap();
    let mut n = 0;
    for line in list.lines() {
        let mut words = line.split_whitespace();
        let (name, sha, size) = (words.next().unwrap(), words.next().unwrap(), words.next().unwrap());
        let data = std::fs::read(format!("{dir}/{name}")).unwrap();
        let out = decode(name, &data);
        let out = out.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(out.len().to_string(), size, "{name}: its size");
        assert_eq!(hex(&sha256::hash(&out)), sha, "{name}: its SHA-256");
        // A byte changed in the middle: never the same content without saying so.
        if data.len() > 64 {
            let mut bad = data.clone();
            let at = data.len() / 2;
            bad[at] ^= 0x55;
            let again = decode(name, &bad);
            if let Ok(o) = again {
                assert_ne!(hex(&sha256::hash(&o)), sha, "{name}: a changed byte went unseen");
            }
        }
        n += 1;
    }
    assert!(n >= 24);
}
