//! Mejora 14, P4 (docs/nucleo.md), on Hélix: `frase [seconds]`, what is typed on a USB keyboard
//! (/dev/input, as evdev gives it, D5) until Enter, as text: the letters a to z and the space,
//! with Backspace taking the last one back; any other key is left out. It says "M14 frase: TEXT".
//! Only letters and the space: they are in the same places on a Spanish keyboard and an
//! English one, and evdev's codes are the places.

use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::syscall;

const POLL: u64 = 7;
const POLLIN: i16 = 1;
const EV_KEY: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_ENTER: u16 = 28;
const KEY_KPENTER: u16 = 96;
const KEY_SPACE: u16 = 57;

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

/// The letter of evdev's key `code` (linux/input-event-codes.h: KEY_Q is 16, KEY_A 30, KEY_Z
/// 44, each row in order), or the space.
fn letter(code: u16) -> Option<char> {
    if code == KEY_SPACE {
        return Some(' ');
    }
    [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")]
        .iter()
        .find_map(|(first, row)| code.checked_sub(*first).and_then(|i| row.as_bytes().get(i as usize)))
        .map(|&b| b as char)
}

pub fn frase(seconds: u64) -> ! {
    let start = Instant::now();
    let limit = Duration::from_secs(seconds);
    let mut files = Vec::new();
    while files.is_empty() {
        files = (0..32).filter_map(|n| crate::d5::usb(n).map(|(file, _, _)| file)).collect();
        if start.elapsed() > limit {
            println!("M14 frase: (no USB keyboard in {seconds} s)");
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut text = String::new();
    let mut buf = [0u8; 24 * 64];
    loop {
        if start.elapsed() > limit {
            println!("M14 frase: (no Enter in {seconds} s; typed so far {text:?})");
            std::process::exit(1);
        }
        let mut fds: Vec<PollFd> =
            files.iter().map(|f| PollFd { fd: f.as_raw_fd(), events: POLLIN, revents: 0 }).collect();
        unsafe { syscall(POLL, fds.as_mut_ptr() as u64, fds.len() as u64, 200, 0, 0, 0) };
        for (file, fd) in files.iter_mut().zip(&fds) {
            if fd.revents == 0 {
                continue;
            }
            loop {
                match file.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        for e in buf[..n - n % 24].as_chunks::<24>().0 {
                            let kind = u16::from_le_bytes([e[16], e[17]]);
                            let code = u16::from_le_bytes([e[18], e[19]]);
                            let value = i32::from_le_bytes([e[20], e[21], e[22], e[23]]);
                            if kind != EV_KEY || value != 1 {
                                continue;
                            }
                            match code {
                                KEY_ENTER | KEY_KPENTER => {
                                    println!("M14 frase: {text}");
                                    std::process::exit(0);
                                }
                                KEY_BACKSPACE => {
                                    text.pop();
                                }
                                _ => text.extend(letter(code)),
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    _ => break,
                }
            }
        }
    }
}
