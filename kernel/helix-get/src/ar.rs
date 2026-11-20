//! The `ar` archive a `.deb` is (deb(5)): `!<arch>\n`, then members, each a 60-byte header (name,
//! date, owner, group, mode, size in decimal, and `` `\n``) and its bytes, padded to an even length.
//! A `.deb` has `debian-binary` (`2.0`), `control.tar.*` and `data.tar.*`, in that order.

use crate::Fail;

pub struct Member<'a> {
    pub name: String,
    pub data: &'a [u8],
}

/// The members of an `ar` archive.
pub fn members(bytes: &[u8]) -> Result<Vec<Member<'_>>, Fail> {
    if !bytes.starts_with(b"!<arch>\n") {
        return Err("not an ar archive".to_string());
    }
    let mut out = Vec::new();
    let mut at = 8;
    while at < bytes.len() {
        if bytes.len() - at < 60 {
            return Err(format!("a member's header cut short at byte {at}"));
        }
        let header = &bytes[at..at + 60];
        if &header[58..60] != b"`\n" {
            return Err(format!("not a member's header at byte {at}"));
        }
        let name = String::from_utf8_lossy(&header[..16]).trim_end().trim_end_matches('/').to_string();
        let size: usize = String::from_utf8_lossy(&header[48..58])
            .trim()
            .parse()
            .map_err(|_| format!("{name}: not a size"))?;
        let start = at + 60;
        let end = start.checked_add(size).filter(|&e| e <= bytes.len()).ok_or_else(|| format!("{name}: cut short"))?;
        out.push(Member { name, data: &bytes[start..end] });
        at = end + (size & 1);
    }
    Ok(out)
}

/// A `.deb`'s two archives, still compressed: (control's name and bytes, data's name and bytes).
pub fn deb(bytes: &[u8]) -> Result<((String, &[u8]), (String, &[u8])), Fail> {
    let all = members(bytes)?;
    match all.first() {
        Some(m) if m.name == "debian-binary" && m.data.starts_with(b"2.") => {}
        _ => return Err("not a Debian package (no debian-binary 2.x first)".to_string()),
    }
    let find = |prefix: &str| {
        all.iter()
            .find(|m| m.name.starts_with(prefix))
            .map(|m| (m.name.clone(), m.data))
            .ok_or_else(|| format!("no {prefix}* member"))
    };
    Ok((find("control.tar")?, find("data.tar")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(name: &str, data: &[u8]) -> Vec<u8> {
        let mut h = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, data.len()).into_bytes();
        h.extend_from_slice(data);
        if data.len() % 2 == 1 {
            h.push(b'\n');
        }
        h
    }

    #[test]
    fn a_deb() {
        let mut d = b"!<arch>\n".to_vec();
        d.extend(member("debian-binary", b"2.0\n"));
        d.extend(member("control.tar.zst", b"abc"));
        d.extend(member("data.tar.gz", b"defg"));
        let ((cn, c), (dn, data)) = deb(&d).unwrap();
        assert_eq!((cn.as_str(), c), ("control.tar.zst", &b"abc"[..]));
        assert_eq!((dn.as_str(), data), ("data.tar.gz", &b"defg"[..]));
        assert!(deb(b"!<arch>\n").is_err());
        assert!(members(b"nothing").is_err());
        let mut cut = d.clone();
        cut.truncate(d.len() - 2);
        assert!(members(&cut).is_err());
    }
}
