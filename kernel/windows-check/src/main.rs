//! A Windows program like any other (hito N10, docs/nucleo.md): Rust's standard library for
//! x86_64-pc-windows-gnu, nothing of Hélix or of Wine in it. It says what it was given and what
//! it did, one line each, with no paths, process numbers or times, so that Windows 10, Wine on
//! Linux and Wine on the Hélix kernel say the same; and exits with 3.
//!
//! `windows-check child` is the child it runs (CreateProcess, through std::process::Command).
//! `windows-check window` is a window of Win32 (docs/ampliacion.md, W2: window.rs).

mod window;

use std::io::{Read, Write};
use std::process::{Command, Stdio};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("child") {
        print!("hola del hijo");
        std::process::exit(5);
    }
    if args.first().map(String::as_str) == Some("window") {
        window::run();
    }
    println!("args: {args:?}");
    println!("env HELIX_CASO={}", std::env::var("HELIX_CASO").unwrap_or_else(|_| "(none)".into()));

    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    println!("stdin: {} words, {} lines", input.split_whitespace().count(), input.lines().count());

    let threads: Vec<_> =
        (0..4u64).map(|k| std::thread::spawn(move || (1..=1_000_000u64).filter(|n| n % 4 == k).sum::<u64>())).collect();
    let sum: u64 = threads.into_iter().map(|t| t.join().unwrap_or(0)).sum();
    println!("threads: 4 threads summed 1..=1000000 to {sum}");

    println!("float: sqrt2 {:.10}, pi/7 {:.10}, e^2 {:.10}", 2f64.sqrt(), std::f64::consts::PI / 7.0, 2f64.exp());

    let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let wrote = std::fs::write("a.txt", &data).is_ok();
    let same = std::fs::read("a.txt").is_ok_and(|back| back == data);
    let renamed = std::fs::rename("a.txt", "b.txt").is_ok();
    let removed = std::fs::remove_file("b.txt").is_ok();
    let gone = std::fs::metadata("a.txt").err().map(|e| e.kind());
    println!(
        "files: wrote {} bytes ({wrote}), read them back the same ({same}), renamed ({renamed}), removed ({removed}); a.txt {gone:?}",
        data.len()
    );

    let made = std::fs::create_dir("d").is_ok()
        && ["z", "x", "y"].iter().all(|name| std::fs::write(format!("d\\{name}"), name.as_bytes()).is_ok());
    let mut names: Vec<String> = std::fs::read_dir("d")
        .map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    let cleaned = std::fs::remove_dir_all("d").is_ok();
    println!("folder: made ({made}), listed {names:?}, removed ({cleaned})");

    let missing = std::fs::File::open("C:\\no\\such\\file").err().map(|e| e.kind());
    println!("missing: {missing:?}");

    let child = std::env::current_exe()
        .ok()
        .and_then(|me| Command::new(me).arg("child").stdin(Stdio::null()).stdout(Stdio::piped()).output().ok());
    match child {
        Some(out) => println!("child: exit {:?}, said {:?}", out.status.code(), String::from_utf8_lossy(&out.stdout)),
        None => println!("child: could not run"),
    }
    let _ = std::io::stdout().flush();
    std::process::exit(3)
}
