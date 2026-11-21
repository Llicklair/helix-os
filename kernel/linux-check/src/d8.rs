//! D8 (docs/ampliacion.md), on Hélix: `memoria <file>`, a program that uses a USB stick while it
//! is pulled out (D8.4). It reads the file from start to end again and again; it says "D8 memoria
//! reading" after the first time, and when a read fails, its errno: EIO (5) on Hélix, as on Linux.
//! It gives up after three minutes without an error.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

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
