//! Recorded datasets for the offline gates, with the fixed dev/test splits of
//! docs/fase1.md: ADFA-LD (Creech and Hu, UNSW 2013; gate 1a) and PLAID as encoded by
//! DongTing (gate 1a').

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use helix_immune::Abi;

/// Program name every trace is learned and judged under: these datasets do not record
/// which program produced each trace, so one general model judges them all.
pub const PROGRAM: &str = "dataset";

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

    /// Even positions are dev, odd ones test.
    fn of(i: usize) -> Self {
        if i % 2 == 0 { Half::Dev } else { Half::Test }
    }
}

pub struct Attack {
    /// Attack type, e.g. "Web_Shell".
    pub kind: String,
    /// Run folder, e.g. "Web_Shell_3" (or one trace, where runs are not recorded).
    pub run: String,
    pub half: Half,
    pub traces: Vec<Vec<u16>>,
}

pub struct Dataset {
    pub name: &'static str,
    pub abi: Abi,
    pub training: Vec<Vec<u16>>,
    /// Normal traces set aside for calibration only (empty for ADFA-LD, which
    /// calibrates on its validation dev half or by cross-validation).
    pub calibration: Vec<Vec<u16>>,
    /// Normal test traces with their half.
    pub validation: Vec<(Half, Vec<u16>)>,
    pub attacks: Vec<Attack>,
}

fn parse_trace(text: &str, what: &dyn Fn() -> String) -> io::Result<Vec<u16>> {
    text.split_whitespace()
        .map(|t| t.parse::<u16>().map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", what()))))
        .collect()
}

fn read_trace(path: &Path) -> io::Result<Vec<u16>> {
    parse_trace(&fs::read_to_string(path)?, &|| path.display().to_string())
}

fn sorted_entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)?.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?;
    v.sort();
    Ok(v)
}

fn read_dir_traces(dir: &Path) -> io::Result<Vec<Vec<u16>>> {
    sorted_entries(dir)?.iter().filter(|p| p.is_file()).map(|p| read_trace(p)).collect()
}

/// One trace per line.
fn read_lines(path: &Path) -> io::Result<Vec<Vec<u16>>> {
    let text = fs::read_to_string(path).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| parse_trace(l, &|| format!("{} line {}", path.display(), i + 1)))
        .collect()
}

/// Loads ADFA-LD from the folder that holds `Training_Data_Master`,
/// `Validation_Data_Master` and `Attack_Data_Master`.
pub fn adfa(root: &Path) -> io::Result<Dataset> {
    let training = read_dir_traces(&root.join("Training_Data_Master"))?;
    let validation = read_dir_traces(&root.join("Validation_Data_Master"))?
        .into_iter()
        .enumerate()
        .map(|(i, t)| (Half::of(i), t))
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
    Ok(Dataset { name: "ADFA-LD", abi: Abi::I386, training, calibration: Vec::new(), validation, attacks })
}

/// Loads PLAID as exported by lab/plaid.sh: train.txt, calibration.txt, normal.txt and
/// attack.txt. PLAID does not group attacks into runs: each attack trace is its own.
pub fn plaid(dir: &Path) -> io::Result<Dataset> {
    let training = read_lines(&dir.join("train.txt"))?;
    let calibration = read_lines(&dir.join("calibration.txt"))?;
    let validation =
        read_lines(&dir.join("normal.txt"))?.into_iter().enumerate().map(|(i, t)| (Half::of(i), t)).collect();
    let attacks = read_lines(&dir.join("attack.txt"))?
        .into_iter()
        .enumerate()
        .map(|(i, t)| Attack { kind: "PLAID".into(), run: format!("attack-{i}"), half: Half::of(i), traces: vec![t] })
        .collect();
    Ok(Dataset { name: "PLAID", abi: Abi::X86_64, training, calibration, validation, attacks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaid_splits_by_position_and_each_attack_is_its_own_run() {
        let dir = std::env::temp_dir().join(format!("helix-plaid-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("train.txt"), "1 2 3\n4 5\n").unwrap();
        fs::write(dir.join("calibration.txt"), "1 2\n").unwrap();
        fs::write(dir.join("normal.txt"), "1\n2\n3\n").unwrap();
        fs::write(dir.join("attack.txt"), "9 9\n8 8\n").unwrap();
        let d = plaid(&dir).unwrap();
        assert_eq!(d.training.len(), 2);
        assert_eq!(d.calibration, vec![vec![1, 2]]);
        let halves: Vec<Half> = d.validation.iter().map(|(h, _)| *h).collect();
        assert_eq!(halves, vec![Half::Dev, Half::Test, Half::Dev]);
        assert_eq!(d.attacks.len(), 2);
        assert_eq!((d.attacks[1].half, d.attacks[1].traces.len()), (Half::Test, 1));
        fs::remove_dir_all(&dir).unwrap();
    }
}
