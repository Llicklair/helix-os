//! ADFA-LD loader (Creech and Hu, UNSW 2013) and the fixed dev/test split of
//! docs/fase1.md.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Program name every ADFA-LD trace is learned and judged under (the dataset does
/// not record which program produced each trace).
pub const PROGRAM: &str = "adfa";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    Dev,
    Test,
}

impl Half {
    pub fn name(self) -> &'static str {
        match self {
            Half::Dev => "dev",
            Half::Test => "test",
        }
    }
}

pub struct Attack {
    /// Attack type, e.g. "Web_Shell".
    pub kind: String,
    /// Run folder, e.g. "Web_Shell_3".
    pub run: String,
    pub half: Half,
    pub traces: Vec<Vec<u16>>,
}

pub struct Adfa {
    pub training: Vec<Vec<u16>>,
    /// Normal validation traces with their half.
    pub validation: Vec<(Half, Vec<u16>)>,
    pub attacks: Vec<Attack>,
}

fn read_trace(path: &Path) -> io::Result<Vec<u16>> {
    let text = fs::read_to_string(path)?;
    text.split_whitespace()
        .map(|t| {
            t.parse::<u16>().map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display())))
        })
        .collect()
}

fn sorted_entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)?.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?;
    v.sort();
    Ok(v)
}

fn read_dir_traces(dir: &Path) -> io::Result<Vec<Vec<u16>>> {
    sorted_entries(dir)?.iter().filter(|p| p.is_file()).map(|p| read_trace(p)).collect()
}

/// Loads ADFA-LD from the folder that holds `Training_Data_Master`,
/// `Validation_Data_Master` and `Attack_Data_Master`.
pub fn load(root: &Path) -> io::Result<Adfa> {
    let training = read_dir_traces(&root.join("Training_Data_Master"))?;
    let validation = read_dir_traces(&root.join("Validation_Data_Master"))?
        .into_iter()
        .enumerate()
        .map(|(i, t)| (if i % 2 == 0 { Half::Dev } else { Half::Test }, t))
        .collect();
    let mut attacks = Vec::new();
    for dir in sorted_entries(&root.join("Attack_Data_Master"))? {
        if !dir.is_dir() {
            continue;
        }
        let run = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (kind, n) = run.rsplit_once('_').ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, run.clone()))?;
        let n: u32 = n.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, run.clone()))?;
        let half = if n % 2 == 1 { Half::Dev } else { Half::Test };
        attacks.push(Attack { kind: kind.to_string(), run: run.clone(), half, traces: read_dir_traces(&dir)? });
    }
    if training.is_empty() || attacks.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no ADFA-LD under {}", root.display())));
    }
    Ok(Adfa { training, validation, attacks })
}
