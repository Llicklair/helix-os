//! helix-volume (docs/ampliacion.md, S2): the sound server's volume, from a terminal.
//!
//! ```text
//! helix-volume            says it: "volume 50 muted no"
//! helix-volume 50         sets it, 0 to 100 (linear: 50 is half of every sample)
//! helix-volume mute       silences it, and `unmute` brings it back, at the volume it had
//! ```
//!
//! It ends with 0, or 1 if the server said no, or 2 if there is no server to ask.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use helix_sound::SOCKET;
use helix_sound::volume::{self, ASK, SET, Volume};

fn ask(order: u32, v: Volume) -> Result<(i32, Volume), String> {
    let mut s = UnixStream::connect(SOCKET).map_err(|e| format!("no sound server at {SOCKET}: {e}"))?;
    s.write_all(&volume::request(order, v)).map_err(|e| format!("the server: {e}"))?;
    let mut a = [0u8; volume::ANSWER];
    s.read_exact(&mut a).map_err(|e| format!("the server did not answer: {e}"))?;
    volume::read_answer(&a).ok_or_else(|| String::from("the server's answer is not one"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let now = match ask(ASK, Volume::default()) {
        Ok((0, v)) => v,
        Ok((e, _)) => {
            eprintln!("helix-volume: the server said {e}");
            std::process::exit(1);
        }
        Err(why) => {
            eprintln!("helix-volume: {why}");
            std::process::exit(2);
        }
    };
    let wanted = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => None,
        ["mute"] => Some(Volume { muted: true, ..now }),
        ["unmute"] => Some(Volume { muted: false, ..now }),
        [n] if n.parse::<u16>().is_ok_and(|n| n <= volume::FULL) => Some(Volume { level: n.parse().unwrap(), ..now }),
        _ => {
            eprintln!("helix-volume: no argument (say it), 0 to 100, mute or unmute");
            std::process::exit(2);
        }
    };
    let v = match wanted {
        None => now,
        Some(v) => match ask(SET, v) {
            Ok((0, v)) => v,
            Ok((e, _)) => {
                eprintln!("helix-volume: the server said {e}");
                std::process::exit(1);
            }
            Err(why) => {
                eprintln!("helix-volume: {why}");
                std::process::exit(2);
            }
        },
    };
    println!("volume {} muted {}", v.level, if v.muted { "yes" } else { "no" });
}
