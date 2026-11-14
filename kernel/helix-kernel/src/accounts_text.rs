//! U2 (docs/ampliacion.md): the text of the accounts, with nothing of the kernel in it, so that the
//! host can test it (kernel/accounts-test.rs, `rustc --test`). The sealed system has /etc/passwd,
//! /etc/group and /etc/shadow (U1); the data volume adds /home/.helix/passwd, group and shadow,
//! in the same forms. Joined, the sealed lines come first:
//!
//! - in passwd and group, a line of the data volume whose name or number is taken already is left
//!   out: the sealed accounts cannot be covered or renumbered;
//! - in shadow, the data volume's line for a name stands for the sealed one;
//! - a new account's number is one more than the greatest uid or gid from 1000 to 59999 of them
//!   all (its gid is the same): accounts are never removed, so none comes twice.

use alloc::vec::Vec;

/// The first and last numbers of the people's accounts.
pub const FIRST_PERSON: u32 = 1000;
pub const LAST_PERSON: u32 = 59_999;

/// The lines of `file` that say something (no empty ones), each split at ':'.
pub fn records(file: &[u8]) -> impl Iterator<Item = Vec<&[u8]>> {
    file.split(|&c| c == b'\n').filter(|l| !l.is_empty()).map(|l| l.split(|&c| c == b':').collect::<Vec<_>>())
}

/// The fields of the line of `file` whose first field is `name`.
pub fn line_of<'a>(file: &'a [u8], name: &[u8]) -> Option<Vec<&'a [u8]>> {
    records(file).find(|f| f[0] == name)
}

pub fn number(field: &[u8]) -> Option<u32> {
    core::str::from_utf8(field).ok()?.parse().ok()
}

/// passwd or group: the sealed lines, then each of `data` whose name and number (the third
/// field) nobody has yet.
pub fn merge_named(sealed: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sealed.len() + data.len() + 1);
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut numbers: Vec<u32> = Vec::new();
    for (from_data, file) in [(false, sealed), (true, data)] {
        for line in file.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
            let f: Vec<&[u8]> = line.split(|&c| c == b':').collect();
            let n = f.get(2).and_then(|n| number(n));
            if from_data
                && (f.len() < 4 || n.is_none() || names.iter().any(|m| m == f[0]) || numbers.contains(&n.unwrap()))
            {
                continue;
            }
            names.push(f[0].to_vec());
            if let Some(n) = n {
                numbers.push(n);
            }
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
    out
}

/// shadow: each sealed line, unless the data volume has one for that name (then that one, where
/// the sealed one was), then the data volume's for names the sealed one does not have. Of two
/// data lines for one name, the last.
pub fn merge_shadow(sealed: &[u8], data: &[u8]) -> Vec<u8> {
    let data_lines: Vec<&[u8]> = data.split(|&c| c == b'\n').filter(|l| !l.is_empty()).collect();
    let name = |line: &[u8]| -> Vec<u8> { line.split(|&c| c == b':').next().unwrap_or(&[]).to_vec() };
    let last_for = |n: &[u8]| data_lines.iter().rev().find(|l| name(l) == n).copied();
    let mut out = Vec::new();
    let mut done: Vec<Vec<u8>> = Vec::new();
    for line in sealed.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
        let n = name(line);
        out.extend_from_slice(last_for(&n).unwrap_or(line));
        out.push(b'\n');
        done.push(n);
    }
    for line in &data_lines {
        let n = name(line);
        if done.contains(&n) {
            continue;
        }
        out.extend_from_slice(last_for(&n).unwrap_or(line));
        out.push(b'\n');
        done.push(n);
    }
    out
}

/// The number of a new account: one more than the greatest uid or gid of a person (1000 to
/// 59999) in any of `files` (passwd's third and fourth fields, group's third), or 1000.
pub fn next_id(passwds: &[&[u8]], groups: &[&[u8]]) -> u32 {
    let person = |n: u32| (FIRST_PERSON..=LAST_PERSON).contains(&n);
    let mut most = FIRST_PERSON - 1;
    for file in passwds {
        for f in records(file) {
            for i in [2, 3] {
                if let Some(n) = f.get(i).and_then(|n| number(n)).filter(|&n| person(n)) {
                    most = most.max(n);
                }
            }
        }
    }
    for file in groups {
        for f in records(file) {
            if let Some(n) = f.get(2).and_then(|n| number(n)).filter(|&n| person(n)) {
                most = most.max(n);
            }
        }
    }
    most + 1
}

/// An account's name: 1 to 31 of a-z, 0-9, '-' and '_', starting with a letter.
pub fn valid_name(name: &[u8]) -> bool {
    (1..=31).contains(&name.len())
        && name[0].is_ascii_lowercase()
        && name.iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}

/// A full name (passwd's fifth field): 1 to 64 characters of UTF-8, none of them ':', ',', a
/// control character, and not only spaces.
pub fn valid_full_name(full: &[u8]) -> bool {
    let Ok(text) = core::str::from_utf8(full) else { return false };
    let n = text.chars().count();
    (1..=64).contains(&n) && !text.trim().is_empty() && !text.chars().any(|c| c == ':' || c == ',' || c.is_control())
}

/// A new password: 4 to 128 bytes, no new line and no 0.
pub fn valid_password(password: &[u8]) -> bool {
    (4..=128).contains(&password.len()) && !password.iter().any(|&c| c == b'\n' || c == 0)
}

/// The data volume's shadow with `name`'s line being `name:HASH:::::::` (in its place, or at the
/// end if it had none).
pub fn with_shadow(data: &[u8], name: &[u8], hash: &[u8]) -> Vec<u8> {
    let mut new_line = name.to_vec();
    new_line.push(b':');
    new_line.extend_from_slice(hash);
    new_line.extend_from_slice(b":::::::");
    let mut out = Vec::new();
    let mut put = false;
    for line in data.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
        if line.split(|&c| c == b':').next() == Some(name) {
            if !put {
                out.extend_from_slice(&new_line);
                out.push(b'\n');
                put = true;
            }
            continue;
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    if !put {
        out.extend_from_slice(&new_line);
        out.push(b'\n');
    }
    out
}

/// `file` with `line` (no new line in it) added at its end.
pub fn with_line(file: &[u8], line: &[u8]) -> Vec<u8> {
    let mut out = file.to_vec();
    if !out.is_empty() && out.last() != Some(&b'\n') {
        out.push(b'\n');
    }
    out.extend_from_slice(line);
    out.push(b'\n');
    out
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn hex(bytes: &[u8], out: &mut Vec<u8>) {
    for b in bytes {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 15) as usize]);
    }
}

/// A password's form in shadow (U1): `$helix-pbkdf2-sha256$ROUNDS$SALT$KEY`, both in hex.
pub fn hash_text(rounds: u32, salt: &[u8], key: &[u8]) -> Vec<u8> {
    let mut out = b"$helix-pbkdf2-sha256$".to_vec();
    let mut n = Vec::new();
    let mut r = rounds;
    loop {
        n.push(b'0' + (r % 10) as u8);
        r /= 10;
        if r == 0 {
            break;
        }
    }
    n.reverse();
    out.extend_from_slice(&n);
    out.push(b'$');
    hex(salt, &mut out);
    out.push(b'$');
    hex(key, &mut out);
    out
}

/// The account's lines of passwd and group: `name:x:ID:ID:FULL:/home/name:/bin/sh` and
/// `name:x:ID:`.
pub fn account_lines(name: &[u8], id: u32, full: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut digits = Vec::new();
    let mut r = id;
    loop {
        digits.push(b'0' + (r % 10) as u8);
        r /= 10;
        if r == 0 {
            break;
        }
    }
    digits.reverse();
    let mut passwd = name.to_vec();
    for part in [&b":x:"[..], &digits, b":", &digits, b":", full, b":/home/", name, b":/bin/sh"] {
        passwd.extend_from_slice(part);
    }
    let mut group = name.to_vec();
    for part in [&b":x:"[..], &digits, b":"] {
        group.extend_from_slice(part);
    }
    (passwd, group)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEALED_PASSWD: &[u8] = b"helix-system:x:999:999:H\xc3\xa9lix (sistema):/:/bin/sh\nhelix:x:1000:1000:H\xc3\xa9lix:/wine:/bin/sh\nana:x:1001:1001:Ana:/home/ana:/bin/sh\n";
    const SEALED_GROUP: &[u8] = b"helix-system:x:999:\nhelix:x:1000:\nana:x:1001:\n";
    const SEALED_SHADOW: &[u8] =
        b"helix-system:!:20400:0:99999:7:::\nhelix:$h$1:20400:0:99999:7:::\nana:$a$1:20400:0:99999:7:::\n";

    #[test]
    fn data_accounts_come_after_and_never_cover_the_sealed_ones() {
        let data = b"luis:x:1002:1002:Luis Garc\xc3\xada:/home/luis:/bin/sh\nana:x:1003:1003:Otra:/home/x:/bin/sh\nmal:x:1000:1000:X:/:/bin/sh\nroto\n";
        let merged = merge_named(SEALED_PASSWD, data);
        let text = core::str::from_utf8(&merged).unwrap();
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(text.ends_with("luis:x:1002:1002:Luis García:/home/luis:/bin/sh\n"));
        assert_eq!(line_of(&merged, b"ana").unwrap()[2], b"1001");
        assert!(line_of(&merged, b"mal").is_none());
    }

    #[test]
    fn a_data_password_stands_for_the_sealed_one() {
        let data = b"ana:$a$2:::::::\nluis:$l$1:::::::\nana:$a$3:::::::\n";
        let merged = merge_shadow(SEALED_SHADOW, data);
        assert_eq!(line_of(&merged, b"ana").unwrap()[1], b"$a$3");
        assert_eq!(line_of(&merged, b"helix").unwrap()[1], b"$h$1");
        assert_eq!(line_of(&merged, b"luis").unwrap()[1], b"$l$1");
        let names: Vec<Vec<u8>> = records(&merged).map(|f| f[0].to_vec()).collect();
        assert_eq!(names, [b"helix-system".to_vec(), b"helix".to_vec(), b"ana".to_vec(), b"luis".to_vec()]);
    }

    #[test]
    fn new_numbers_never_repeat() {
        assert_eq!(next_id(&[SEALED_PASSWD], &[SEALED_GROUP]), 1002);
        let data_passwd = b"luis:x:1002:1002:Luis:/home/luis:/bin/sh\n";
        let data_group = b"luis:x:1002:\nmucho:x:1500:\nnadie:x:65534:\n";
        assert_eq!(next_id(&[SEALED_PASSWD, data_passwd], &[SEALED_GROUP, data_group]), 1501);
        assert_eq!(next_id(&[b""], &[b""]), 1000);
    }

    #[test]
    fn names_and_full_names() {
        assert!(valid_name(b"luis") && valid_name(b"ana-2") && valid_name(b"a_b"));
        assert!(!valid_name(b"") && !valid_name(b"Luis") && !valid_name(b"2a") && !valid_name(b"a:b"));
        assert!(!valid_name(b"abcdefghijklmnopqrstuvwxyz012345"));
        assert!(valid_full_name("Luis García".as_bytes()));
        assert!(
            !valid_full_name(b"a:b")
                && !valid_full_name(b"a,b")
                && !valid_full_name(b"  ")
                && !valid_full_name(b"a\nb")
        );
        assert!(valid_password(b"1234") && !valid_password(b"123") && !valid_password(b"12\n34"));
    }

    #[test]
    fn shadow_lines_are_replaced_in_place() {
        let data = b"ana:$old:::::::\nluis:$l:::::::\n";
        assert_eq!(with_shadow(data, b"ana", b"$new"), b"ana:$new:::::::\nluis:$l:::::::\n");
        assert_eq!(with_shadow(b"", b"ana", b"$new"), b"ana:$new:::::::\n");
        assert_eq!(with_line(b"a", b"b"), b"a\nb\n");
    }

    #[test]
    fn the_forms_of_u1() {
        assert_eq!(hash_text(100_000, &[0xab, 0x01], &[0xff]), b"$helix-pbkdf2-sha256$100000$ab01$ff");
        let (p, g) = account_lines(b"luis", 1002, "Luis García".as_bytes());
        assert_eq!(p, "luis:x:1002:1002:Luis García:/home/luis:/bin/sh".as_bytes());
        assert_eq!(g, b"luis:x:1002:");
    }
}
