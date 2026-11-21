//! The person's channel (ampliacion.md, P1): proposals to /dev/helix/proposals, and what the kernel
//! says of them (helix_get::proposals reads it). helix-get proposes a whole package (`package`),
//! and forgets one (`forget`); only the person approves, at the kernel's console (Ctrl+Alt+H), and
//! no program can.
//!
//! With the `dev` feature (never on the sealed disk), `HELIX_GET_PROPOSALS=<folder>` talks to a
//! stand-in of the kernel instead (kernel/helix-get/dev/kernel.py), to try helix-get on Linux.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::time::Duration;

use helix_get::Fail;
use helix_get::proposals::{Decided, state};

const DEVICE: &str = "/dev/helix/proposals";

/// A proposal, all of it in one write: what the kernel kept of it (its block, as reading the file
/// says it), or why not.
pub fn propose(text: &str) -> Result<String, Fail> {
    #[cfg(feature = "dev")]
    if let Ok(folder) = std::env::var("HELIX_GET_PROPOSALS") {
        return dev::propose(&folder, text);
    }
    let mut f = OpenOptions::new().read(true).write(true).open(DEVICE).map_err(|e| format!("{DEVICE}: {e}"))?;
    f.write_all(text.as_bytes()).map_err(|e| format!("{DEVICE}: the kernel did not take the proposal: {e}"))?;
    let mut kept = String::new();
    f.read_to_string(&mut kept).map_err(|e| format!("{DEVICE}: {e}"))?;
    Ok(kept)
}

/// Every proposal, as the kernel says them.
pub fn listing() -> Result<String, Fail> {
    #[cfg(feature = "dev")]
    if let Ok(folder) = std::env::var("HELIX_GET_PROPOSALS") {
        return std::fs::read_to_string(format!("{folder}/listing")).map_err(|e| e.to_string());
    }
    std::fs::read_to_string(DEVICE).map_err(|e| format!("{DEVICE}: {e}"))
}

/// Waits until the person decides on proposal `id`: how.
pub fn wait(id: u32) -> Result<Decided, Fail> {
    loop {
        match state(&listing()?, id) {
            Some(Decided::Pending) => std::thread::sleep(Duration::from_secs(1)),
            Some(d) => return Ok(d),
            None => return Err(format!("proposal {id} is not in {DEVICE}")),
        }
    }
}

#[cfg(feature = "dev")]
mod dev {
    use super::*;

    /// The stand-in takes `<folder>/in-<pid>`, and answers in `<folder>/out-<pid>`.
    pub fn propose(folder: &str, text: &str) -> Result<String, Fail> {
        let me = std::process::id();
        let answer = format!("{folder}/out-{me}");
        let _ = std::fs::remove_file(&answer);
        std::fs::write(format!("{folder}/in-{me}.tmp"), text).map_err(|e| e.to_string())?;
        std::fs::rename(format!("{folder}/in-{me}.tmp"), format!("{folder}/in-{me}")).map_err(|e| e.to_string())?;
        for _ in 0..600 {
            if let Ok(a) = std::fs::read_to_string(&answer) {
                let _ = std::fs::remove_file(&answer);
                return match a.strip_prefix("error ") {
                    Some(e) => Err(format!("the kernel did not take the proposal: {}", e.trim())),
                    None => Ok(a),
                };
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("the stand-in of the kernel did not answer".to_string())
    }
}
