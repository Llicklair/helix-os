//! V1 (docs/ampliacion.md), on Hélix and on kernel/v1.sh's Linux: `casa <n>`, the n-th of three
//! boots with /home on a volume of its own (Hélix's data volume; Linux's, a second disk in ext4).
//! It says what /home/ana has when it starts, changes it, keeps that, and says what it has at the
//! end: each boot has to start with what the one before ended with. And what two volumes are on
//! Linux: a rename from one to the other is EXDEV, and their files have different devices.
//!
//!   boot 1: makes /home/ana, writes `nota`, and keeps it with fsync of the file;
//!   boot 2: adds a line to `nota`, makes `b`, and keeps both with sync(2);
//!   boot 3: removes `b`, adds a line to `nota`, and keeps that with sync(2).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;

use crate::syscall;

const SYNC: u64 = 162;
const ANA: &str = "/home/ana";

/// What /home/ana has: each file, sorted, with its size and its text (its new lines as "|").
fn listing(when: &str) {
    let mut names: Vec<String> = match fs::read_dir(ANA) {
        Ok(entries) => entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(e) => {
            println!("V1 {when}: no {ANA} (errno {})", e.raw_os_error().unwrap_or(0));
            return;
        }
    };
    names.sort();
    println!("V1 {when}: {ANA} has {} file(s)", names.len());
    for name in names {
        let path = format!("{ANA}/{name}");
        let size = fs::metadata(&path).map_or(0, |m| m.len());
        let text = match fs::read(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).replace('\n', "|"),
            Err(e) => format!("(errno {})", e.raw_os_error().unwrap_or(0)),
        };
        println!("V1 {when}: {name}, {size} bytes: {text}");
    }
}

fn add(name: &str, text: &str) -> io::Result<File> {
    let mut file = OpenOptions::new().create(true).append(true).open(format!("{ANA}/{name}"))?;
    file.write_all(text.as_bytes())?;
    Ok(file)
}

fn sync() {
    unsafe { syscall(SYNC, 0, 0, 0, 0, 0, 0) };
}

fn said(r: io::Result<()>) -> String {
    match r {
        Ok(()) => "done".into(),
        Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
    }
}

pub fn casa(boot: u32) -> ! {
    println!("V1 boot {boot}");
    listing("start");
    let changed = match boot {
        1 => fs::create_dir_all(ANA).and_then(|_| add("nota", "hola 1\n")).and_then(|file| file.sync_all()),
        2 => add("nota", "hola 2\n").and_then(|_| add("b", "b de 2\n")).map(|_| sync()),
        _ => fs::remove_file(format!("{ANA}/b")).and_then(|_| add("nota", "hola 3\n")).map(|_| sync()),
    };
    println!("V1 the changes of boot {boot}, kept: {}", said(changed));
    // From one volume to the other.
    let across = fs::rename(format!("{ANA}/nota"), "/tmp/nota");
    println!("V1 rename of {ANA}/nota to /tmp/nota: {}", said(across));
    let device = |path: &str| fs::metadata(path).map(|m| m.dev()).ok();
    let (root, home) = (device("/"), device("/home"));
    let apart = root.is_some() && home.is_some() && root != home;
    println!("V1 / and /home on different devices: {}", if apart { "yes" } else { "no" });
    listing("end");
    std::process::exit(0)
}
