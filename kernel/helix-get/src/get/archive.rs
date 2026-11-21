//! The archive: each source's `InRelease`, checked by Ubuntu's own `gpgv` with the source's
//! keyring, and its indexes, checked by the SHA-256 the signed `Release` says. Kept in the person's
//! folder of /tmp (the layer in memory, no disk), so that an index that did not change is not
//! fetched again; what is kept is checked again every time.

use std::path::{Path, PathBuf};
use std::process::Command;

use helix_get::control::{Package, Release, packages};
use helix_get::sources::Source;
use helix_get::{Fail, hex, inflate, sha256};

use crate::net;

/// Ubuntu's gpgv, from the sealed disk (ampliacion.md, A3: kernel/apps/a3.txt).
const GPGV: &str = "/usr/bin/gpgv";

/// A source's checked `Release`, and who signed it.
pub struct Signed {
    #[allow(dead_code)]
    pub release: Release,
    /// The signing key's fingerprint, as gpgv said it.
    pub key: String,
}

/// gpgv on `in_release` with `keyring`: the text it checked, and the key, or why not.
pub fn check_signature(cache: &Path, in_release: &Path, keyring: &str) -> Result<(String, String), Fail> {
    let home = cache.join("gnupg");
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    set_mode(&home, 0o700);
    let out = PathBuf::from(format!("{}.checked", in_release.display()));
    let _ = std::fs::remove_file(&out);
    if !Path::new(keyring).is_file() {
        return Err(format!("its keyring {keyring} is not there"));
    }
    let run = Command::new(GPGV)
        .arg("--homedir")
        .arg(&home)
        .args(["--keyring", keyring, "--status-fd", "1", "--ignore-time-conflict", "--output"])
        .arg(&out)
        .arg(in_release)
        .output()
        .map_err(|e| format!("{GPGV}: {e}"))?;
    let status = String::from_utf8_lossy(&run.stdout);
    let said = String::from_utf8_lossy(&run.stderr).trim().replace('\n', "; ");
    let valid = status
        .lines()
        .find_map(|l| l.strip_prefix("[GNUPG:] VALIDSIG "))
        .map(|r| r.split_whitespace().next().unwrap_or("").to_string());
    match (run.status.success(), valid) {
        (true, Some(key)) => {
            let text = std::fs::read_to_string(&out).map_err(|e| format!("what gpgv checked: {e}"))?;
            let _ = std::fs::remove_file(&out);
            Ok((text, key))
        }
        _ => {
            let _ = std::fs::remove_file(&out);
            let bad = status
                .lines()
                .filter(|l| l.contains("BADSIG") || l.contains("ERRSIG") || l.contains("NO_PUBKEY"))
                .collect::<Vec<_>>()
                .join("; ");
            Err(format!(
                "its signature is not good: gpgv says: {said}{}",
                if bad.is_empty() { String::new() } else { format!(" ({bad})") }
            ))
        }
    }
}

pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

/// The SHA-256 of `bytes`, in hexadecimal.
pub fn sha(bytes: &[u8]) -> String {
    hex(&sha256::hash(bytes))
}

/// Fetches and checks source `n`'s `InRelease` and the indexes of its components: the signed
/// `Release`, and every package of its indexes.
pub fn update(cache: &Path, n: usize, source: &Source) -> Result<(Signed, Vec<Package>), Fail> {
    let base = cache.join(source.cache_name());
    let in_release = PathBuf::from(format!("{}.InRelease", base.display()));
    println!("helix-get: {}: fetching InRelease", source.name());
    let bytes = net::get(&source.in_release()).map_err(|e| format!("{}: {e}", source.name()))?;
    std::fs::write(&in_release, &bytes).map_err(|e| format!("{}: {e}", in_release.display()))?;
    let (text, key) = check_signature(cache, &in_release, &source.keyring)
        .map_err(|e| format!("{}: InRelease: {e}", source.name()))?;
    let release = Release::parse(&text).map_err(|e| format!("{}: {e}", source.name()))?;
    let suite = release.fields.field("Suite");
    let codename = release.fields.field("Codename");
    if suite != source.suite && codename != source.suite {
        return Err(format!(
            "{}: its signed Release is of {suite} ({codename}), not of {}",
            source.name(),
            source.suite
        ));
    }
    println!("helix-get: {}: signed by {key} (gpgv: good)", source.name());
    let mut all = Vec::new();
    for component in &source.components {
        let path = Source::index_path(component);
        let listed =
            release.find(&path).ok_or_else(|| format!("{}: its Release does not list {path}", source.name()))?;
        let kept: PathBuf = PathBuf::from(format!("{}.{component}.Packages.gz", base.display()));
        let gz = match std::fs::read(&kept) {
            Ok(b) if b.len() as u64 == listed.size && sha(&b) == listed.sha256 => b,
            _ => {
                println!("helix-get: {}: fetching {path} ({} bytes)", source.name(), listed.size);
                let b = net::get(&source.index_url(component)).map_err(|e| format!("{}: {e}", source.name()))?;
                if b.len() as u64 != listed.size || sha(&b) != listed.sha256 {
                    return Err(format!(
                        "{}: {path}: {} bytes with SHA-256 {}, and the signed Release says {} bytes with {}",
                        source.name(),
                        b.len(),
                        sha(&b),
                        listed.size,
                        listed.sha256
                    ));
                }
                std::fs::write(&kept, &b).map_err(|e| format!("{}: {e}", kept.display()))?;
                b
            }
        };
        let plain = inflate::gunzip(&gz).map_err(|e| format!("{}: {path}: {e}", source.name()))?;
        if let Some(p) = release.find(&format!("{component}/binary-amd64/Packages")) {
            if plain.len() as u64 != p.size || sha(&plain) != p.sha256 {
                return Err(format!(
                    "{}: {path}: what it holds is not the Packages the signed Release says",
                    source.name()
                ));
            }
        }
        let text = String::from_utf8(plain).map_err(|_| format!("{}: {path}: not text", source.name()))?;
        all.extend(packages(&text, n).map_err(|e| format!("{}: {path}: {e}", source.name()))?);
    }
    Ok((Signed { release, key }, all))
}
