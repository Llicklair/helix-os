//! D8 (docs/ampliacion.md), on Hélix: `memoria <file>`, a program that uses a USB stick while it
//! is pulled out (D8.4). It reads the file from start to end again and again; it says "D8 memoria
//! reading" after the first time, and when a read fails, its errno: EIO (5) on Hélix, as on Linux.
//! It gives up after three minutes without an error.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

/// `lee <file>` (D8.5): reads the file whole, 1 MiB at a time, and says how long it took and at
/// how many MiB/s, the same program on Hélix and on Linux.
pub fn lee(path: &str) {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            println!("read {path}: errno {}", e.raw_os_error().unwrap_or(0));
            std::process::exit(1);
        }
    };
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    let start = Instant::now();
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => total += n as u64,
            Err(e) => {
                println!("read {path}: errno {} after {total} bytes", e.raw_os_error().unwrap_or(0));
                std::process::exit(1);
            }
        }
    }
    let s = start.elapsed().as_secs_f64();
    let mib = total as f64 / (1u64 << 20) as f64;
    println!("read {mib:.0} MiB in {s:.3} s: {:.1} MiB/s", mib / s.max(1e-9));
}

pub fn memoria(path: &str) {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            println!("D8 memoria: open {path}: errno {}", e.raw_os_error().unwrap_or(0));
            std::process::exit(1);
        }
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut rounds = 0u64;
    let start = Instant::now();
    loop {
        match f.read(&mut buf) {
            Ok(0) => {
                rounds += 1;
                if rounds == 1 {
                    println!("D8 memoria reading");
                }
                if f.seek(SeekFrom::Start(0)).is_err() {
                    println!("D8 memoria: seek failed");
                    std::process::exit(1);
                }
            }
            Ok(_) => {}
            Err(e) => {
                println!("D8 memoria: read: errno {} after {rounds} whole reads", e.raw_os_error().unwrap_or(0));
                std::process::exit(0);
            }
        }
        if start.elapsed() > Duration::from_secs(180) {
            println!("D8 memoria: no error in three minutes");
            std::process::exit(1);
        }
    }
}
