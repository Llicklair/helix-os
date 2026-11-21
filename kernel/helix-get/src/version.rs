//! Debian's version numbers (Debian Policy, 5.6.12), compared as dpkg compares them
//! (`dpkg --compare-versions`): `[epoch:]upstream[-revision]`, the epoch as a number, the other
//! two by `verrevcmp`: runs of non-digits by character (letters before other signs, `~` before
//! anything, even the end), then runs of digits as numbers.

use std::cmp::Ordering;

/// The three parts of a version: epoch, upstream version and Debian revision.
fn parts(v: &str) -> (u64, &str, &str) {
    let v = v.trim();
    let (epoch, rest) = match v.split_once(':') {
        Some((e, rest)) if !e.is_empty() && e.bytes().all(|c| c.is_ascii_digit()) => (e.parse().unwrap_or(0), rest),
        _ => (0, v),
    };
    match rest.rsplit_once('-') {
        Some((upstream, revision)) => (epoch, upstream, revision),
        None => (epoch, rest, ""),
    }
}

/// dpkg's order of one character of a non-digit run (0 for the end, or a digit).
fn order(c: Option<u8>) -> i32 {
    match c {
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => c as i32,
        Some(b'~') => -1,
        Some(c) => c as i32 + 256,
    }
}

/// dpkg's `verrevcmp`.
fn verrevcmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let mut first_diff: i32 = 0;
        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let ac = order(a.get(i).copied());
            let bc = order(b.get(j).copied());
            if ac != bc {
                return ac.cmp(&bc);
            }
            i += 1;
            j += 1;
        }
        while i < a.len() && a[i] == b'0' {
            i += 1;
        }
        while j < b.len() && b[j] == b'0' {
            j += 1;
        }
        while i < a.len() && a[i].is_ascii_digit() && j < b.len() && b[j].is_ascii_digit() {
            if first_diff == 0 {
                first_diff = a[i] as i32 - b[j] as i32;
            }
            i += 1;
            j += 1;
        }
        if i < a.len() && a[i].is_ascii_digit() {
            return Ordering::Greater;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            return Ordering::Less;
        }
        if first_diff != 0 {
            return first_diff.cmp(&0);
        }
    }
    Ordering::Equal
}

/// How version `a` compares with version `b`.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (ea, ua, ra) = parts(a);
    let (eb, ub, rb) = parts(b);
    ea.cmp(&eb).then_with(|| verrevcmp(ua, ub)).then_with(|| verrevcmp(ra, rb))
}

/// A relation of a dependency: `<<`, `<=`, `=`, `>=` or `>>` (and the old `<` and `>`, which
/// mean `<=` and `>=`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Relation {
    Less,
    LessEqual,
    Equal,
    GreaterEqual,
    Greater,
}

impl Relation {
    pub fn parse(s: &str) -> Option<Relation> {
        Some(match s {
            "<<" => Relation::Less,
            "<=" | "<" => Relation::LessEqual,
            "=" => Relation::Equal,
            ">=" | ">" => Relation::GreaterEqual,
            ">>" => Relation::Greater,
            _ => return None,
        })
    }

    pub fn text(self) -> &'static str {
        match self {
            Relation::Less => "<<",
            Relation::LessEqual => "<=",
            Relation::Equal => "=",
            Relation::GreaterEqual => ">=",
            Relation::Greater => ">>",
        }
    }

    /// Whether `have` stands in this relation to `wanted`.
    pub fn holds(self, have: &str, wanted: &str) -> bool {
        let o = compare(have, wanted);
        match self {
            Relation::Less => o == Ordering::Less,
            Relation::LessEqual => o != Ordering::Greater,
            Relation::Equal => o == Ordering::Equal,
            Relation::GreaterEqual => o != Ordering::Less,
            Relation::Greater => o == Ordering::Greater,
        }
    }
}

/// Whether `s` is a version dpkg would take: it starts with a digit (after the epoch), and has
/// only the characters Debian allows.
pub fn valid(s: &str) -> bool {
    let (_, upstream, revision) = parts(s);
    !s.is_empty()
        && upstream.as_bytes().first().is_some_and(|c| c.is_ascii_digit())
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-~:".contains(&c))
        && revision.bytes().all(|c| c.is_ascii_alphanumeric() || b".+~".contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    #[test]
    fn as_dpkg_says() {
        // Each from dpkg's own test of dpkg_version_compare (lib/dpkg/t/t-version.c), and from
        // Debian Policy's examples.
        let cases = [
            ("1.0", "1.0", Equal),
            ("1.0", "1.1", Less),
            ("1:0", "2.0", Greater),
            ("0:1.0", "1.0", Equal),
            ("1.0-1", "1.0-2", Less),
            ("1.0~rc1", "1.0", Less),
            ("1.0~rc1", "1.0~rc2", Less),
            ("1.0~~", "1.0~", Less),
            ("1.0~", "1.0", Less),
            ("1.0", "1.0+1", Less),
            ("1.0a", "1.0", Greater),
            ("1.0.1", "1.0a", Greater),
            ("2.10-3build1", "2.10-3", Greater),
            ("2.10-3build1", "2.10-3build2", Less),
            ("2.39-0ubuntu8.9", "2.38", Greater),
            ("1:1.3.dfsg-3.1ubuntu2.3", "1:1.1.4", Greater),
            ("1:1.3.dfsg-3.1ubuntu2.3", "1.3", Greater),
            ("5.6.1+really5.4.5-1ubuntu0.4", "5.6.1", Greater),
            ("010", "10", Equal),
            ("1.010", "1.9", Greater),
            ("1.0-1ubuntu1", "1.0-1", Greater),
            ("7.6p2-4", "7.6-0", Greater),
            ("1.0.3-3", "1.0-1", Greater),
            ("1.3", "1.2.2-2", Greater),
            ("1.3", "1.2.2", Greater),
            ("0-pre", "0-pre", Equal),
            ("0-pre", "0-pree", Less),
            ("1.1.6r2-2", "1.1.6r-1", Greater),
            ("2.6b2-1", "2.6b-2", Greater),
            ("98.1p5-1", "98.1-pre2-b6-2", Less),
            ("0.4a6-2", "0.4-1", Greater),
            ("1:3.0.5-2", "1:3.0.5.1", Less),
            ("10.3", "10.2.1", Greater),
            ("1.1.2-3", "1.1.2", Greater),
        ];
        for (a, b, want) in cases {
            assert_eq!(compare(a, b), want, "{a} against {b}");
            assert_eq!(compare(b, a), want.reverse(), "{b} against {a}");
        }
    }

    #[test]
    fn relations() {
        assert!(Relation::GreaterEqual.holds("2.39-0ubuntu8.9", "2.38"));
        assert!(!Relation::Less.holds("2.39", "2.38"));
        assert!(Relation::Equal.holds("0:1.0", "1.0"));
        assert!(Relation::Greater.holds("1.0", "1.0~"));
        assert_eq!(Relation::parse(">="), Some(Relation::GreaterEqual));
        assert_eq!(Relation::parse(">"), Some(Relation::GreaterEqual));
        assert_eq!(Relation::parse("!"), None);
        assert!(valid("2.10-3build1") && valid("1:1.3.dfsg-3.1ubuntu2.3") && !valid("x1.0") && !valid("1.0 2"));
    }
}
