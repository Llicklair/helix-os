//! PEM (RFC 7468): the base64 between `-----BEGIN LABEL-----` and `-----END LABEL-----`, as
//! openssl writes keys and certificates (`update.pem`, `db.crt` of os/keys.sh).

/// The bytes of the first block labelled `label` in `text`, decoded into `out`. None if there is
/// none, it is not base64, or it does not fit.
pub fn decode<'o>(text: &[u8], label: &[u8], out: &'o mut [u8]) -> Option<&'o [u8]> {
    let body = &text[after_begin(text, label)?..];
    let end = find(body, b"-----END ")?;
    let (mut n, mut acc, mut bits) = (0usize, 0u32, 0u32);
    for &c in &body[..end] {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            *out.get_mut(n)? = (acc >> bits) as u8;
            n += 1;
            acc &= (1 << bits) - 1;
        }
    }
    Some(&out[..n])
}

/// Where the body of the block labelled `label` starts: right after its BEGIN line's marker.
fn after_begin(text: &[u8], label: &[u8]) -> Option<usize> {
    const BEGIN: &[u8] = b"-----BEGIN ";
    let mut at = 0;
    while let Some(i) = find(&text[at..], BEGIN) {
        let rest = &text[at + i + BEGIN.len()..];
        if rest.starts_with(label) && rest[label.len()..].starts_with(b"-----") {
            return Some(at + i + BEGIN.len() + label.len() + 5);
        }
        at += i + BEGIN.len();
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
