//! P1 (docs/ampliacion.md), the person's channel, on Hélix: `reloj <file>` writes the monotonic
//! clock's milliseconds to the file every 50 ms (the test's target and witness); `pulsadas
//! <device> <file>` writes every key event of an input device to the file, "code value" a line;
//! and `intenta`, a program that tries to approve without the person, and says how it went.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::time::Duration;

use crate::syscall;

const CLOCK_GETTIME: u64 = 228;
const CLOCK_MONOTONIC: u64 = 1;
const EV_KEY: u16 = 1;

fn now_ms() -> u64 {
    let mut ts = [0u64; 2];
    unsafe { syscall(CLOCK_GETTIME, CLOCK_MONOTONIC, ts.as_mut_ptr() as u64, 0, 0, 0, 0) };
    ts[0] * 1000 + ts[1] / 1_000_000
}

pub fn reloj(file: &str) -> ! {
    let mut f = OpenOptions::new().create(true).append(true).open(file).unwrap_or_else(|e| {
        eprintln!("reloj: {file}: {e}");
        std::process::exit(1)
    });
    loop {
        let _ = writeln!(f, "{}", now_ms());
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn pulsadas(device: &str, file: &str) -> ! {
    let mut input = std::fs::File::open(device).unwrap_or_else(|e| {
        eprintln!("pulsadas: {device}: {e}");
        std::process::exit(1)
    });
    let mut out = OpenOptions::new().create(true).append(true).open(file).unwrap_or_else(|e| {
        eprintln!("pulsadas: {file}: {e}");
        std::process::exit(1)
    });
    let mut event = [0u8; 24];
    loop {
        if input.read_exact(&mut event).is_err() {
            std::process::exit(2);
        }
        let kind = u16::from_le_bytes([event[16], event[17]]);
        let code = u16::from_le_bytes([event[18], event[19]]);
        let value = i32::from_le_bytes([event[20], event[21], event[22], event[23]]);
        if kind == EV_KEY {
            let _ = writeln!(out, "{code} {value}");
        }
    }
}

/// What a program can try, to approve on its own: write an approval where proposals go, and
/// write a key to the keyboard. Each line says what the kernel answered (0 or an error).
pub fn intenta() {
    let tried = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/helix/proposals")
        .and_then(|mut f| f.write(b"approve 1\nthe person said yes\n"));
    println!("P1 an approval written to /dev/helix/proposals: {}", said(tried.map(|_| 0)));
    let key = [0u8; 24];
    let tried = OpenOptions::new().write(true).open("/dev/input/event0").and_then(|mut f| f.write(&key));
    println!("P1 a key written to /dev/input/event0: {}", said(tried.map(|_| 0)));
}

fn said(r: std::io::Result<i32>) -> i32 {
    match r {
        Ok(v) => v,
        Err(e) => -e.raw_os_error().unwrap_or(0),
    }
}
