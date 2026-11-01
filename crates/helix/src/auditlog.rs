//! The audit log on disk: one JSON entry per line, each chained to the previous one
//! (helix-audit). Opening verifies the whole chain first and refuses to append to a
//! broken one: adding fresh entries on top would launder the tampering.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use helix_audit::{Chain, Entry, Sound, verify};

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn read(path: &Path) -> Result<Vec<Entry>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("{} line {}: {e}", path.display(), i + 1)))
        .collect()
}

pub fn check(path: &Path) -> Result<Sound, String> {
    let entries = read(path)?;
    verify(&entries).map_err(|b| format!("{}: chain broken at entry {}: {}", path.display(), b.at, b.why))
}

pub struct AuditLog {
    file: File,
    chain: Chain,
    path: PathBuf,
}

impl AuditLog {
    pub fn open(path: &Path) -> Result<Self, String> {
        let entries = read(path)?;
        verify(&entries).map_err(|b| {
            format!("{}: chain broken at entry {}: {}; refusing to append", path.display(), b.at, b.why)
        })?;
        let chain = entries.last().map_or_else(Chain::default, Chain::after);
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let file =
            OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { file, chain, path: path.to_path_buf() })
    }

    /// Appends and syncs: an entry that was reported is an entry that is on disk.
    pub fn write(&mut self, kind: &str, detail: &str) -> Result<Entry, String> {
        let e = self.chain.append(now_ms(), kind, detail);
        let line = serde_json::to_string(&e).map_err(|e| e.to_string())?;
        writeln!(self.file, "{line}")
            .and_then(|()| self.file.sync_data())
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(e)
    }

    pub fn head(&self) -> &str {
        self.chain.head()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_continues_and_tampering_blocks_appends() {
        let dir = std::env::temp_dir().join(format!("helix-audit-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("audit.jsonl");
        {
            let mut log = AuditLog::open(&path).unwrap();
            log.write("start", "first").unwrap();
            log.write("escalation", "pid 1 → watch").unwrap();
        }
        {
            let mut log = AuditLog::open(&path).unwrap();
            log.write("stop", "third").unwrap();
        }
        assert_eq!(check(&path).unwrap().entries, 3);

        let text = fs::read_to_string(&path).unwrap().replace("pid 1 → watch", "pid 1 → normal");
        fs::write(&path, text).unwrap();
        assert!(check(&path).is_err());
        assert!(AuditLog::open(&path).err().unwrap().contains("refusing to append"));
        let _ = fs::remove_dir_all(&dir);
    }
}
