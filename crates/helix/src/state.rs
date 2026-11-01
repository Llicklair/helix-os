//! What the immune system knows about a machine, on disk: self (profile), the
//! calibrated thresholds and immune memory. One JSON file, written atomically.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use helix_immune::{Memory, Profile, Settings, Thresholds};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Learned {
    pub train_traces: usize,
    pub held_out_traces: usize,
    /// Per program: (traces, syscalls) learned.
    pub programs: BTreeMap<String, (u64, u64)>,
    pub lineages: Vec<(String, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub settings: Settings,
    pub profile: Profile,
    pub thresholds: Thresholds,
    #[serde(default)]
    pub memory: Memory,
    #[serde(default)]
    pub learned: Learned,
}

impl State {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut s: State = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        s.memory.reindex();
        Ok(s)
    }

    /// Writes to a temporary file and renames it, so a crash never leaves half a state.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension("tmp");
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}
