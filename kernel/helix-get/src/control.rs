//! The archive's texts, in Debian's control format (deb822, Debian Policy 5.1): paragraphs of
//! `Field: value` lines, a line that starts with a space or a tab going on with the field above, and
//! a blank line between paragraphs. `Release` (its `SHA256` list: what each index weighs and its
//! SHA-256), `Packages` (one paragraph a package) and a package's own `control`.

use crate::Fail;

/// One paragraph: its fields in order, as they were written (a continued field keeps its new
/// lines).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paragraph {
    pub fields: Vec<(String, String)>,
}

impl Paragraph {
    /// A field's value, its name in any case.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// A field's value, or "".
    pub fn field(&self, name: &str) -> &str {
        self.get(name).unwrap_or("")
    }

    /// The paragraph as text again (ending in a new line).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (name, value) in &self.fields {
            out.push_str(name);
            out.push(':');
            if !value.starts_with('\n') && !value.is_empty() {
                out.push(' ');
            }
            out.push_str(value);
            out.push('\n');
        }
        out
    }
}

/// Every paragraph of `text`. PGP armor lines and comments (`#`) are not fields.
pub fn paragraphs(text: &str) -> Result<Vec<Paragraph>, Fail> {
    let mut out = Vec::new();
    let mut now = Paragraph::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            if !now.fields.is_empty() {
                out.push(core::mem::take(&mut now));
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            let Some((_, value)) = now.fields.last_mut() else {
                return Err(format!("line {}: a continuation with no field above it", n + 1));
            };
            value.push('\n');
            value.push_str(line.trim_end());
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("line {}: not a field: {line:?}", n + 1));
        };
        if name.is_empty() || name.contains(' ') {
            return Err(format!("line {}: not a field name: {name:?}", n + 1));
        }
        now.fields.push((name.to_string(), value.trim().to_string()));
    }
    if !now.fields.is_empty() {
        out.push(now);
    }
    Ok(out)
}

/// One file a `Release` lists: its path under `dists/<suite>/`, size and SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// A suite's `Release`, as gpgv let it through.
#[derive(Clone, Debug, Default)]
pub struct Release {
    pub fields: Paragraph,
    pub files: Vec<Listed>,
}

impl Release {
    pub fn parse(text: &str) -> Result<Release, Fail> {
        let mut all = paragraphs(text)?;
        if all.len() != 1 {
            return Err(format!("Release: {} paragraphs, not one", all.len()));
        }
        let fields = all.remove(0);
        let mut files = Vec::new();
        for line in fields.field("SHA256").lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut words = line.split_whitespace();
            let (Some(sha), Some(size), Some(path), None) = (words.next(), words.next(), words.next(), words.next())
            else {
                return Err(format!("Release: not a line of SHA256: {line:?}"));
            };
            let size = size.parse().map_err(|_| format!("Release: not a size: {size:?}"))?;
            if sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!("Release: not a SHA-256: {sha:?}"));
            }
            files.push(Listed { path: path.to_string(), size, sha256: sha.to_ascii_lowercase() });
        }
        if files.is_empty() {
            return Err("Release: it lists no file with its SHA-256".to_string());
        }
        Ok(Release { fields, files })
    }

    pub fn find(&self, path: &str) -> Option<&Listed> {
        self.files.iter().find(|f| f.path == path)
    }
}

/// A package of an index (`Packages`), with what helix-get needs of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub architecture: String,
    pub multi_arch: String,
    pub depends: String,
    pub pre_depends: String,
    pub provides: String,
    pub essential: bool,
    /// Where it is, under the source's URL; its size and SHA-256 (from the index).
    pub filename: String,
    pub size: u64,
    pub sha256: String,
    /// The first line of its description.
    pub summary: String,
    /// Which source it came from (sources.rs: its place in the list).
    pub source: usize,
}

impl Package {
    pub fn of(p: &Paragraph, source: usize) -> Result<Package, Fail> {
        let name = p.field("Package").to_string();
        if name.is_empty() {
            return Err("a package with no name".to_string());
        }
        Ok(Package {
            version: p.field("Version").to_string(),
            architecture: p.field("Architecture").to_string(),
            multi_arch: p.field("Multi-Arch").to_string(),
            depends: p.field("Depends").to_string(),
            pre_depends: p.field("Pre-Depends").to_string(),
            provides: p.field("Provides").to_string(),
            essential: p.field("Essential") == "yes",
            filename: p.field("Filename").to_string(),
            size: p.field("Size").parse().unwrap_or(0),
            sha256: p.field("SHA256").to_ascii_lowercase(),
            summary: p.field("Description").lines().next().unwrap_or("").to_string(),
            source,
            name,
        })
    }

    /// Whether it is of this machine (amd64) or of any (all).
    pub fn ours(&self) -> bool {
        self.architecture == "amd64" || self.architecture == "all"
    }
}

/// Every package of an index, from source `source`: as quick as it can, since Ubuntu's universe
/// is some 60 000 of them. Only the fields `Package` needs are kept.
pub fn packages(text: &str, source: usize) -> Result<Vec<Package>, Fail> {
    let mut out = Vec::new();
    let mut now = Package { source, ..Package::default() };
    let mut field = "";
    let mut seen = false;
    let mut done = |now: &mut Package, seen: &mut bool| -> Result<(), Fail> {
        if *seen {
            if now.name.is_empty() {
                return Err("Packages: a package with no name".to_string());
            }
            out.push(core::mem::replace(now, Package { source, ..Package::default() }));
        }
        *seen = false;
        Ok(())
    };
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            done(&mut now, &mut seen)?;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            // Only Depends and its kind are ever folded, in the fields kept.
            let more = line.trim();
            match field {
                "Depends" => push_folded(&mut now.depends, more),
                "Pre-Depends" => push_folded(&mut now.pre_depends, more),
                "Provides" => push_folded(&mut now.provides, more),
                _ => {}
            }
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("Packages: not a field: {line:?}"));
        };
        seen = true;
        let value = value.trim();
        field = name;
        match name {
            "Package" => now.name = value.to_string(),
            "Version" => now.version = value.to_string(),
            "Architecture" => now.architecture = value.to_string(),
            "Multi-Arch" => now.multi_arch = value.to_string(),
            "Depends" => now.depends = value.to_string(),
            "Pre-Depends" => now.pre_depends = value.to_string(),
            "Provides" => now.provides = value.to_string(),
            "Essential" => now.essential = value == "yes",
            "Filename" => now.filename = value.to_string(),
            "Size" => now.size = value.parse().map_err(|_| format!("Packages: not a size: {value:?}"))?,
            "SHA256" => now.sha256 = value.to_ascii_lowercase(),
            "Description" => now.summary = value.to_string(),
            _ => field = "",
        }
    }
    done(&mut now, &mut seen)?;
    Ok(out)
}

fn push_folded(to: &mut String, more: &str) {
    if !to.is_empty() {
        to.push(' ');
    }
    to.push_str(more);
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = "Origin: Helix\nLabel: Helix A3\nSuite: noble\nCodename: noble\nDate: Sat, 21 Nov 2026 10:00:00 UTC\nArchitectures: amd64\nComponents: main\nSHA256:\n 0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8 120 main/binary-amd64/Packages\n e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 0 main/binary-amd64/Release\n";

    #[test]
    fn a_release() {
        let r = Release::parse(RELEASE).unwrap();
        assert_eq!(r.fields.field("Suite"), "noble");
        assert_eq!(r.files.len(), 2);
        let p = r.find("main/binary-amd64/Packages").unwrap();
        assert_eq!(p.size, 120);
        assert!(p.sha256.starts_with("0e5751c0"));
        assert!(r.find("main/binary-amd64/Packages.gz").is_none());
        assert!(Release::parse("Suite: x\n").is_err());
        assert!(Release::parse("Suite: x\nSHA256:\n abc 1 x\n").is_err());
    }

    #[test]
    fn some_packages() {
        let text = "Package: hello\nArchitecture: amd64\nVersion: 2.10-3build1\nDepends: libc6 (>= 2.38),\n libsaludo1\nFilename: pool/main/h/hello/hello_2.10-3build1_amd64.deb\nSize: 26006\nSHA256: E68CF4365B7AA9C4E2AF4AF6EEE1710D6F967059B7B4AF62786E8870D7366333\nDescription: example package based on GNU hello\n The GNU hello program produces a familiar, friendly greeting.\n\nPackage: libsaludo1\nVersion: 1.0-1\nArchitecture: amd64\nMulti-Arch: same\n\n\n";
        let all = packages(text, 3).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, "hello");
        assert_eq!(all[0].depends, "libc6 (>= 2.38), libsaludo1");
        assert_eq!(all[0].size, 26006);
        assert_eq!(all[0].sha256, "e68cf4365b7aa9c4e2af4af6eee1710d6f967059b7b4af62786e8870d7366333");
        assert_eq!(all[0].summary, "example package based on GNU hello");
        assert_eq!(all[0].source, 3);
        assert_eq!(all[1].multi_arch, "same");
        assert!(all[1].ours());
        // The same through the general reader.
        let ps = paragraphs(text).unwrap();
        assert_eq!(ps.len(), 2);
        assert_eq!(Package::of(&ps[0], 0).unwrap().depends, "libc6 (>= 2.38),\n libsaludo1");
        assert!(ps[0].text().starts_with("Package: hello\nArchitecture: amd64\n"));
        assert!(packages("Version: 1\n\n", 0).is_err());
    }
}
