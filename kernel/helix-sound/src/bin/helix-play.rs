//! helix-play FILE.wav (docs/ampliacion.md, D4): plays a WAV (PCM, 16 bits, 48000 Hz, 1 or 2
//! channels) through helix-sound, and ends when the server has written all of it to the device.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

use helix_sound::{SOCKET, header, wav};

fn fail(why: String) -> ! {
    eprintln!("helix-play: {why}");
    std::process::exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(file) = args.get(1) else { fail("usage: helix-play FILE.wav".into()) };
    let bytes = std::fs::read(file).unwrap_or_else(|e| fail(format!("{file}: {e}")));
    let w = wav::read(&bytes).unwrap_or_else(|e| fail(format!("{file}: {e}")));
    let mut s = UnixStream::connect(SOCKET).unwrap_or_else(|e| fail(format!("no sound server at {SOCKET}: {e}")));
    s.write_all(&header(w.rate, w.channels, w.bits)).unwrap_or_else(|e| fail(format!("the server: {e}")));
    let mut answer = [0u8; 4];
    s.read_exact(&mut answer).unwrap_or_else(|e| fail(format!("the server did not answer: {e}")));
    let answer = i32::from_le_bytes(answer);
    if answer != 0 {
        fail(format!(
            "{file}: the server does not play {} Hz, {} bits, {} channels ({answer})",
            w.rate, w.bits, w.channels
        ));
    }
    s.write_all(&w.data).unwrap_or_else(|e| fail(format!("the server: {e}")));
    let _ = s.shutdown(Shutdown::Write);
    let mut taken = [0u8; 4];
    s.read_exact(&mut taken).unwrap_or_else(|e| fail(format!("the server did not say it played it: {e}")));
    println!("helix-play: {file}: {} frames played", u32::from_le_bytes(taken));
}
