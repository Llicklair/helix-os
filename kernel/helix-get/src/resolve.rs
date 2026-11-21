//! A package's dependencies, with dpkg's rules (Debian Policy 7.1): `Pre-Depends` and `Depends`,
//! each a list of groups separated by commas, each group alternatives separated by `|`, each one a
//! name with an optional architecture (`:any`) and an optional relation to a version. A group holds
//! if one of its alternatives does: a package of that name and a version in that relation, or one
//! that provides that name (with a version, if the relation asks for one, as dpkg 1.17 does).
//!
//! What can satisfy them: what the sealed disk has (`have`, the system's list), what the person
//! installed (`have` too), what is chosen in this run, and, from the index, the highest version
//! that fits. What only maintainer scripts need is taken as there (`ASSUMED`): those scripts never
//! run on Hélix.

use crate::Fail;
use crate::control::Package;
use crate::version::{self, Relation};

/// Packages only maintainer scripts need (debconf asks questions in `postinst`, dpkg and
/// init-system-helpers run triggers and services, adduser makes accounts...): helix-get runs no
/// maintainer script, so a dependency on them holds, and helix-get says so.
pub const ASSUMED: &[&str] = &[
    "adduser",
    "debconf",
    "debconf-2.0",
    "dpkg",
    "init-system-helpers",
    "install-info",
    "lsb-base",
    "sensible-utils",
    "sysvinit-utils",
    "ucf",
];

/// One alternative of a dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    pub relation: Option<(Relation, String)>,
}

impl Wanted {
    pub fn text(&self) -> String {
        match &self.relation {
            Some((r, v)) => format!("{} ({} {v})", self.name, r.text()),
            None => self.name.clone(),
        }
    }

    /// Whether a package `name` at `version` that provides `provides` satisfies it.
    pub fn met_by(&self, name: &str, version: &str, provides: &str) -> bool {
        if name == self.name {
            return self.relation.as_ref().is_none_or(|(r, v)| r.holds(version, v));
        }
        // Provides: `name`, or `name (= version)`.
        groups(provides).into_iter().flatten().any(|p| {
            p.name == self.name
                && match (&self.relation, &p.relation) {
                    (None, _) => true,
                    (Some((r, v)), Some((Relation::Equal, pv))) => r.holds(pv, v),
                    (Some(_), _) => false,
                }
        })
    }
}

/// A dependency field, parsed: its groups, each its alternatives. Architecture qualifiers
/// (`:any`, `:native`, `:amd64`), architecture lists (`[amd64]`) and build profiles (`<!nocheck>`)
/// are dropped: helix-get only installs for this machine.
pub fn groups(field: &str) -> Vec<Vec<Wanted>> {
    let mut out = Vec::new();
    for group in field.split(',') {
        let mut alternatives = Vec::new();
        for alt in group.split('|') {
            let mut s = alt.trim().to_string();
            for (open, close) in [('[', ']'), ('<', '>')] {
                // `<` is also part of `<<` and `<=`: only a profile is `<` followed by a letter or `!`.
                while let Some(start) = s.char_indices().find(|&(i, c)| {
                    c == open && (open == '[' || s[i + 1..].starts_with(|n: char| n.is_ascii_alphabetic() || n == '!'))
                }) {
                    let start = start.0;
                    let end = s[start..].find(close).map_or(s.len(), |e| start + e + 1);
                    s.replace_range(start..end, "");
                }
            }
            let s = s.trim();
            if s.is_empty() {
                continue;
            }
            let (head, relation) = match s.split_once('(') {
                Some((head, rest)) => {
                    let inside = rest.trim_end().trim_end_matches(')').trim();
                    let split = inside.find(|c: char| !"<>=".contains(c)).unwrap_or(inside.len());
                    let (op, v) = inside.split_at(split);
                    (head.trim(), Relation::parse(op.trim()).map(|r| (r, v.trim().to_string())))
                }
                None => (s, None),
            };
            let name = head.split(':').next().unwrap_or("").trim().to_string();
            if !name.is_empty() {
                alternatives.push(Wanted { name, relation });
            }
        }
        if !alternatives.is_empty() {
            out.push(alternatives);
        }
    }
    out
}

/// Something already there: on the sealed disk, or installed by the person.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Have {
    pub name: String,
    pub version: String,
    pub provides: String,
}

/// What installing a package takes: the packages to install from the index (by their place in it,
/// the one asked for first, then its dependencies in the order found), and the dependencies taken
/// as there because only maintainer scripts need them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub install: Vec<usize>,
    pub assumed: Vec<String>,
}

/// The best package of the index for `w`: of this machine, the highest version that satisfies it
/// by name; if none, the highest that provides it.
fn candidate(index: &[Package], w: &Wanted) -> Option<usize> {
    let highest = |by_name: bool| {
        index
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.ours()
                    && if by_name {
                        p.name == w.name && w.met_by(&p.name, &p.version, "")
                    } else {
                        p.name != w.name && w.met_by(&p.name, &p.version, &p.provides)
                    }
            })
            .max_by(|(_, a), (_, b)| version::compare(&a.version, &b.version))
            .map(|(i, _)| i)
    };
    highest(true).or_else(|| highest(false))
}

/// What installing `name` takes, or why it cannot be.
pub fn plan(name: &str, index: &[Package], have: &[Have]) -> Result<Plan, Fail> {
    let asked = Wanted { name: name.to_string(), relation: None };
    let Some(first) = index
        .iter()
        .enumerate()
        .filter(|(_, p)| p.ours() && p.name == name)
        .max_by(|(_, a), (_, b)| version::compare(&a.version, &b.version))
        .map(|(i, _)| i)
    else {
        return Err(format!("no package {name} in the sources' indexes"));
    };
    if let Some(h) = have.iter().find(|h| asked.met_by(&h.name, &h.version, "")) {
        return Err(format!("{name} {} is there already", h.version));
    }
    let mut plan = Plan { install: vec![first], assumed: Vec::new() };
    let mut at = 0;
    while at < plan.install.len() {
        let p = &index[plan.install[at]];
        at += 1;
        let fields = format!("{}, {}", p.pre_depends, p.depends);
        for group in groups(&fields) {
            let met = group.iter().any(|w| {
                have.iter().any(|h| w.met_by(&h.name, &h.version, &h.provides))
                    || plan.install.iter().any(|&i| w.met_by(&index[i].name, &index[i].version, &index[i].provides))
            });
            if met {
                continue;
            }
            if let Some(w) = group.iter().find(|w| ASSUMED.contains(&w.name.as_str())) {
                if !plan.assumed.contains(&w.name) {
                    plan.assumed.push(w.name.clone());
                }
                continue;
            }
            let mut found = None;
            for w in &group {
                if let Some(i) = candidate(index, w) {
                    found = Some(i);
                    break;
                }
            }
            let Some(i) = found else {
                let wanted: Vec<String> = group.iter().map(Wanted::text).collect();
                return Err(format!("{} {} needs {}, which nothing has", p.name, p.version, wanted.join(" | ")));
            };
            // Two versions of one package cannot be installed at once.
            if let Some(&j) = plan.install.iter().find(|&&j| index[j].name == index[i].name) {
                return Err(format!(
                    "{} {} needs {}, and {} {} is the one chosen",
                    p.name,
                    p.version,
                    group.iter().map(Wanted::text).collect::<Vec<_>>().join(" | "),
                    index[j].name,
                    index[j].version
                ));
            }
            if have.iter().any(|h| h.name == index[i].name) {
                return Err(format!(
                    "{} {} needs {}, and the version there is not it",
                    p.name,
                    p.version,
                    group.iter().map(Wanted::text).collect::<Vec<_>>().join(" | ")
                ));
            }
            plan.install.push(i);
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, version: &str, depends: &str, provides: &str) -> Package {
        Package {
            name: name.into(),
            version: version.into(),
            architecture: "amd64".into(),
            depends: depends.into(),
            provides: provides.into(),
            ..Package::default()
        }
    }

    fn have(name: &str, version: &str) -> Have {
        Have { name: name.into(), version: version.into(), provides: String::new() }
    }

    #[test]
    fn parse() {
        let g = groups(
            "libc6 (>= 2.38), libfoo1 | libbar1 (<< 2:1~), python3:any (>= 3.12~), perl:native, x [amd64] <!nocheck>, debconf (>= 0.5) | debconf-2.0",
        );
        assert_eq!(g.len(), 6);
        assert_eq!(
            g[0],
            vec![Wanted { name: "libc6".into(), relation: Some((Relation::GreaterEqual, "2.38".into())) }]
        );
        assert_eq!(g[1].len(), 2);
        assert_eq!(g[1][1].relation, Some((Relation::Less, "2:1~".into())));
        assert_eq!(g[2][0].name, "python3");
        assert_eq!(g[3][0].name, "perl");
        assert_eq!(g[4], vec![Wanted { name: "x".into(), relation: None }]);
        assert_eq!(g[5][1].name, "debconf-2.0");
        assert!(groups("").is_empty());
        assert_eq!(groups("a (>=1.0)")[0][0].relation, Some((Relation::GreaterEqual, "1.0".into())));
    }

    #[test]
    fn provides() {
        let w = Wanted { name: "mail-transport-agent".into(), relation: None };
        assert!(w.met_by("postfix", "3.8", "mail-transport-agent, default-mta"));
        let v = Wanted { name: "libfoo-abi".into(), relation: Some((Relation::GreaterEqual, "2".into())) };
        assert!(!v.met_by("libfoo2", "2.1", "libfoo-abi"));
        assert!(v.met_by("libfoo2", "2.1", "libfoo-abi (= 2.1)"));
        assert!(!v.met_by("libfoo2", "2.1", "libfoo-abi (= 1.9)"));
    }

    #[test]
    fn hello_and_its_library() {
        let index = vec![
            pkg("libsaludo1", "1.0-1", "libc6 (>= 2.34)", ""),
            pkg("hello", "2.10-3build1", "libc6 (>= 2.38), libsaludo1 (>= 1.0)", ""),
            pkg("hello", "2.9-1", "libc6", ""),
            pkg("debconf", "1.5.86", "perl-base", ""),
        ];
        let system = vec![have("libc6", "2.39-0ubuntu8.9")];
        let p = plan("hello", &index, &system).unwrap();
        assert_eq!(p.install, vec![1, 0]);
        assert!(p.assumed.is_empty());
        // Too old a libc6 on the system: nothing in the index can replace it.
        let old = vec![have("libc6", "2.35-0ubuntu3")];
        let e = plan("hello", &index, &old).unwrap_err();
        assert!(e.contains("libc6 (>= 2.38)"), "{e}");
        // The library installed already.
        let both = vec![have("libc6", "2.39"), have("libsaludo1", "1.0-1")];
        assert_eq!(plan("hello", &index, &both).unwrap().install, vec![1]);
        // Asked for something that is there.
        assert!(plan("hello", &index, &[have("libc6", "2.39"), have("hello", "2.10-3build1")]).is_err());
        assert!(plan("nothing", &index, &system).is_err());
    }

    #[test]
    fn alternatives_virtuals_and_scripts() {
        let index = vec![
            pkg("app", "1", "debconf (>= 0.5) | debconf-2.0, www-browser | lynx, libz1", ""),
            pkg("lynx", "2.9", "", "www-browser"),
            pkg("zlib-new", "3", "", "libz1 (= 3)"),
            pkg("w3m", "0.5", "", "www-browser"),
        ];
        let p = plan("app", &index, &[]).unwrap();
        assert_eq!(p.assumed, vec!["debconf".to_string()]);
        // www-browser is virtual: the highest version that provides it (lynx 2.9 above w3m 0.5).
        assert_eq!(p.install, vec![0, 1, 2]);
        // lynx satisfied by the choice already made: not chosen twice.
        assert_eq!(p.install.iter().filter(|&&i| i == 1).count(), 1);
    }
}
