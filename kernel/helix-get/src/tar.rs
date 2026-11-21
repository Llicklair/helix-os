//! `tar` archives (POSIX ustar, with GNU's long names and links and pax's extended headers), as
//! dpkg-deb makes a package's `control.tar` and `data.tar`: 512-byte headers, each followed by its
//! content in 512-byte blocks; two blocks of zeros at the end.

use crate::Fail;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Folder,
    Symlink,
    /// A hard link to another entry (its `link`).
    Hardlink,
}

#[derive(Clone, Debug)]
pub struct Entry<'a> {
    /// The path, without `./` at its start or `/` at its end.
    pub path: String,
    pub kind: Kind,
    pub mode: u32,
    pub link: String,
    pub data: &'a [u8],
}

/// An octal (or GNU base-256) number of a header.
fn number(field: &[u8]) -> Result<u64, Fail> {
    if field.first().is_some_and(|&c| c & 0x80 != 0) {
        let mut n: u64 = (field[0] & 0x3f) as u64;
        for &b in &field[1..] {
            n = n.checked_mul(256).and_then(|n| n.checked_add(b as u64)).ok_or("a number too big")?;
        }
        return Ok(n);
    }
    let text = String::from_utf8_lossy(field);
    let text = text.trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| format!("not an octal number: {text:?}"))
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&c| c == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

/// A path of the archive, as helix-get takes it: relative, with no `..`, `./` dropped.
pub fn clean(path: &str) -> Result<String, Fail> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(format!("{path:?}: a path with `..`")),
            p => parts.push(p),
        }
    }
    Ok(parts.join("/"))
}

/// Every entry of a tar archive. The archive's own paths are kept as they are, cleaned
/// (`clean`); an entry of another kind (a device, a FIFO) is an error.
pub fn entries(bytes: &[u8]) -> Result<Vec<Entry<'_>>, Fail> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    let mut pax: Vec<(String, String)> = Vec::new();
    while at + 512 <= bytes.len() {
        let h = &bytes[at..at + 512];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let sum: u64 = h.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { 32 } else { b as u64 }).sum();
        if number(&h[148..156])? != sum {
            return Err(format!("a header at byte {at} whose checksum is wrong"));
        }
        let size = number(&h[124..136])? as usize;
        let start = at + 512;
        let end = start
            .checked_add(size)
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| format!("an entry at byte {at} cut short"))?;
        let data = &bytes[start..end];
        at = start + size.div_ceil(512) * 512;
        let flag = h[156];
        match flag {
            b'L' => {
                long_name = Some(text(data));
                continue;
            }
            b'K' => {
                long_link = Some(text(data));
                continue;
            }
            b'x' => {
                pax = pax_records(data)?;
                continue;
            }
            b'g' => continue,
            _ => {}
        }
        let mut name = text(&h[..100]);
        if &h[257..262] == b"ustar" {
            let prefix = text(&h[345..500]);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        let mut link = text(&h[157..257]);
        if let Some(n) = long_name.take() {
            name = n;
        }
        if let Some(l) = long_link.take() {
            link = l;
        }
        for (key, value) in pax.drain(..) {
            match key.as_str() {
                "path" => name = value,
                "linkpath" => link = value,
                _ => {}
            }
        }
        let kind = match flag {
            b'0' | 0 | b'7' => Kind::File,
            b'5' => Kind::Folder,
            b'2' => Kind::Symlink,
            b'1' => Kind::Hardlink,
            other => {
                return Err(format!("{name}: an entry of a kind helix-get does not install ({:?})", other as char));
            }
        };
        let path = clean(&name)?;
        if path.is_empty() && kind != Kind::Folder {
            return Err(format!("{name:?}: an entry with no name"));
        }
        let link = if kind == Kind::Hardlink { clean(&link)? } else { link };
        let mode = number(&h[100..108])? as u32 & 0o7777;
        out.push(Entry { path, kind, mode, link, data: if kind == Kind::File { data } else { &[] } });
    }
    Ok(out)
}

/// pax's records: `<length> <key>=<value>\n`, each.
fn pax_records(data: &[u8]) -> Result<Vec<(String, String)>, Fail> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let space = data[at..].iter().position(|&c| c == b' ').ok_or("a pax record with no length")? + at;
        let length: usize = String::from_utf8_lossy(&data[at..space]).parse().map_err(|_| "a pax record's length")?;
        let end = at.checked_add(length).filter(|&e| e <= data.len() && e > space).ok_or("a pax record cut short")?;
        let record = String::from_utf8_lossy(&data[space + 1..end]);
        let record = record.strip_suffix('\n').unwrap_or(&record);
        if let Some((k, v)) = record.split_once('=') {
            out.push((k.to_string(), v.to_string()));
        }
        at = end;
    }
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A header for the tests (ustar).
    pub fn header(name: &str, flag: u8, size: usize, mode: u32, link: &str) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..108].copy_from_slice(format!("{mode:07o}\0").as_bytes());
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[156] = flag;
        h[157..157 + link.len()].copy_from_slice(link.as_bytes());
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h
    }

    pub fn with(mut out: Vec<u8>, name: &str, flag: u8, data: &[u8], mode: u32, link: &str) -> Vec<u8> {
        out.extend(header(name, flag, data.len(), mode, link));
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
        out
    }

    #[test]
    fn a_data_tar() {
        let long = format!("./usr/share/{}/x.txt", "d".repeat(120));
        let mut t = Vec::new();
        t = with(t, "./", b'5', b"", 0o755, "");
        t = with(t, "./usr/bin/", b'5', b"", 0o755, "");
        t = with(t, "./usr/bin/hello", b'0', b"\x7fELF...", 0o4755, "");
        t = with(t, "./usr/bin/hi", b'2', b"", 0o777, "hello");
        t = with(t, "././@LongLink", b'L', long.as_bytes(), 0o644, "");
        t = with(t, "./usr/share/ddd", b'0', b"long", 0o644, "");
        t = with(t, "./usr/bin/hello2", b'1', b"", 0o755, "./usr/bin/hello");
        t.extend(vec![0u8; 1024]);
        let e = entries(&t).unwrap();
        assert_eq!(e.len(), 6);
        assert_eq!(e[0].path, "");
        assert_eq!(e[2].path, "usr/bin/hello");
        assert_eq!(e[2].mode, 0o4755);
        assert_eq!(e[2].data, b"\x7fELF...");
        assert_eq!((e[3].kind, e[3].link.as_str()), (Kind::Symlink, "hello"));
        assert_eq!(e[4].path, long.trim_start_matches("./"));
        assert_eq!(e[4].data, b"long");
        assert_eq!((e[5].kind, e[5].link.as_str()), (Kind::Hardlink, "usr/bin/hello"));
        // A path out of the tree.
        let bad = with(Vec::new(), "./usr/../../etc/passwd", b'0', b"x", 0o644, "");
        assert!(entries(&bad).is_err());
        // A changed byte: the checksum says it.
        let mut changed = t.clone();
        changed[600] ^= 1;
        assert!(entries(&changed).is_err());
    }

    #[test]
    fn pax() {
        let rec = |k: &str, v: &str| {
            // The length counts its own digits.
            let body = format!(" {k}={v}\n");
            let mut n = body.len() + 1;
            while body.len() + n.to_string().len() != n {
                n = body.len() + n.to_string().len();
            }
            format!("{n}{body}")
        };
        let records = format!("{}{}", rec("path", "usr/share/ñandú.txt"), rec("mtime", "1"));
        let mut t = with(Vec::new(), "PaxHeader", b'x', records.as_bytes(), 0o644, "");
        t = with(t, "short", b'0', b"pax", 0o644, "");
        let e = entries(&t).unwrap();
        assert_eq!(e[0].path, "usr/share/ñandú.txt");
    }
}
