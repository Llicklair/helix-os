//! D5 (docs/ampliacion.md), on Hélix and on kernel/d5.sh's Linux: `teclas <n> [bus]`, every event of
//! the USB input devices of /dev/input, as evdev gives them, one line each, without its time.
//! The same program on both, and kernel/d5.sh compares what they say.
//!
//! It waits for `n` USB devices (EVIOCGID's bus), names them a, b, c... in the order of their
//! names, says "D5 ready", and then writes each event as "D5 <letter>: <type> <code> <value>". A
//! device that appears later gets the next letter ("D5 device"), and one that goes says so ("D5
//! gone"). F12 let go of ends it ("D5 end").

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use crate::syscall;

const IOCTL: u64 = 16;
const POLL: u64 = 7;
const EVIOCGID: u64 = 0x8008_4502;
const NAME_ROOM: u64 = 256;
const EVIOCGNAME: u64 = 0x8000_4506 | NAME_ROOM << 16;
const BUS_USB: u16 = 3;
/// D7: a keyboard of the PC's i8042 controller.
pub const BUS_I8042: u16 = 0x11;
const EV_KEY: u16 = 1;
const KEY_F12: u16 = 88;
const O_NONBLOCK: i32 = 0x800;
const POLLIN: i16 = 1;

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

struct Device {
    letter: char,
    number: u32,
    file: File,
}

/// /dev/input/event`n`, if it is a USB device: it, its name and its four numbers.
pub(crate) fn usb(n: u32) -> Option<(File, String, [u16; 4])> {
    let file =
        std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(format!("/dev/input/event{n}")).ok()?;
    let fd = file.as_raw_fd() as u64;
    let mut id = [0u16; 4];
    let bus = BUS.load(std::sync::atomic::Ordering::Relaxed);
    if unsafe { syscall(IOCTL, fd, EVIOCGID, id.as_mut_ptr() as u64, 0, 0, 0) } != 0 || id[0] != bus {
        return None;
    }
    let mut name = [0u8; NAME_ROOM as usize];
    let k = unsafe { syscall(IOCTL, fd, EVIOCGNAME, name.as_mut_ptr() as u64, 0, 0, 0) };
    let name = if k > 0 {
        String::from_utf8_lossy(&name[..k as usize]).trim_end_matches('\0').to_string()
    } else {
        String::from("?")
    };
    Some((file, name, id))
}

fn said(letter: char, name: &str, id: [u16; 4]) {
    println!("{} device {letter}: {name} {:04x}:{:04x}:{:04x}:{:04x}", prefix(), id[0], id[1], id[2], id[3]);
}

/// The bus of the devices it reads (BUS_USB, D5; BUS_I8042, D7), and the prefix of its lines.
static BUS: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(BUS_USB);

fn prefix() -> &'static str {
    if BUS.load(std::sync::atomic::Ordering::Relaxed) == BUS_I8042 { "D7" } else { "D5" }
}

pub fn teclas(expected: usize, bus: u16) -> ! {
    BUS.store(bus, std::sync::atomic::Ordering::Relaxed);
    let start = Instant::now();
    let mut open: Vec<Device> = Vec::new();
    let mut next = 'a';
    loop {
        let mut found: Vec<(u32, File, String, [u16; 4])> =
            (0..32).filter_map(|n| usb(n).map(|(f, name, id)| (n, f, name, id))).collect();
        if found.len() >= expected || start.elapsed() > Duration::from_secs(60) {
            found.sort_by(|a, b| a.2.cmp(&b.2));
            for (number, file, name, id) in found {
                said(next, &name, id);
                open.push(Device { letter: next, number, file });
                next = (next as u8 + 1) as char;
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("{} ready", prefix());
    let mut buf = [0u8; 24 * 64];
    loop {
        if start.elapsed() > Duration::from_secs(600) {
            println!("{} timeout", prefix());
            std::process::exit(1);
        }
        let mut fds: Vec<PollFd> =
            open.iter().map(|d| PollFd { fd: d.file.as_raw_fd(), events: POLLIN, revents: 0 }).collect();
        unsafe { syscall(POLL, fds.as_mut_ptr() as u64, fds.len() as u64, 200, 0, 0, 0) };
        let mut gone = Vec::new();
        for (d, fd) in open.iter_mut().zip(&fds) {
            if fd.revents == 0 {
                continue;
            }
            loop {
                match d.file.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        for e in buf[..n - n % 24].as_chunks::<24>().0 {
                            let kind = u16::from_le_bytes([e[16], e[17]]);
                            let code = u16::from_le_bytes([e[18], e[19]]);
                            let value = i32::from_le_bytes([e[20], e[21], e[22], e[23]]);
                            println!("{} {}: {kind} {code} {value}", prefix(), d.letter);
                            if kind == EV_KEY && code == KEY_F12 && value == 0 {
                                println!("{} end", prefix());
                                std::process::exit(0);
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        println!("{} gone {}", prefix(), d.letter);
                        gone.push(d.number);
                        break;
                    }
                    Ok(_) => break,
                }
            }
        }
        open.retain(|d| !gone.contains(&d.number));
        for n in 0..32 {
            if open.iter().any(|d| d.number == n) {
                continue;
            }
            if let Some((file, name, id)) = usb(n) {
                said(next, &name, id);
                open.push(Device { letter: next, number: n, file });
                next = (next as u8 + 1) as char;
            }
        }
    }
}
