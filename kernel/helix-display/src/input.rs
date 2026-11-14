//! Keyboard and mouse: the evdev devices (/dev/input/event*), as Linux gives them. Each read is
//! whole `struct input_event`s (24 bytes on x86_64: the time, then type, code and value).

use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};

use crate::sys;

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;
pub const EV_ABS: u16 = 3;
pub const SYN_REPORT: u16 = 0;
pub const ABS_X: u16 = 0;
pub const ABS_Y: u16 = 1;
pub const REL_X: u16 = 0;
pub const REL_Y: u16 = 1;
/// Codes from here on are buttons (BTN_MISC), not keys.
pub const BUTTONS: u16 = 0x100;

const EVIOCGABS_X: u64 = 0x8018_4540;

pub struct Device {
    file: File,
    /// The largest absolute coordinate, plus one, on each axis.
    pub abs_range: (i32, i32),
}

pub struct Event {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

impl Device {
    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// What is waiting, without blocking.
    pub fn events(&self) -> Vec<Event> {
        let mut buf = [0u8; 24 * 64];
        let n = sys::read(self.fd(), &mut buf);
        if n <= 0 {
            return Vec::new();
        }
        buf[..n as usize - n as usize % 24]
            .chunks_exact(24)
            .map(|e| Event {
                kind: u16::from_le_bytes([e[16], e[17]]),
                code: u16::from_le_bytes([e[18], e[19]]),
                value: i32::from_le_bytes(e[20..24].try_into().unwrap()),
            })
            .collect()
    }
}

/// The range of absolute axis `axis` (EVIOCGABS), or virtio's (0 to 32767) if it does not say.
fn range(fd: RawFd, axis: u64) -> i32 {
    let mut info = [0i32; 6];
    if sys::ioctl(fd, EVIOCGABS_X + axis, info.as_mut_ptr() as *mut u8) < 0 || info[2] <= info[1] {
        return 32768;
    }
    info[2] - info[1] + 1
}

/// Every device of /dev/input/event0 to event31 that opens, without blocking (O_NONBLOCK). And,
/// to try the server where there are none (C1, in a container), the paths of
/// HELIX_DISPLAY_INPUT, separated by «:»: FIFOs with the same events, opened to read and to
/// write, so that they never hang up. Whoever starts the server sets it, not a program of the
/// session.
pub fn open() -> Vec<Device> {
    use std::os::unix::fs::OpenOptionsExt;
    let extra = std::env::var("HELIX_DISPLAY_INPUT").unwrap_or_default();
    (0..32)
        .filter_map(|n| {
            std::fs::OpenOptions::new().read(true).custom_flags(0x800).open(format!("/dev/input/event{n}")).ok()
        })
        .chain(
            extra
                .split(':')
                .filter(|p| !p.is_empty())
                .filter_map(|p| std::fs::OpenOptions::new().read(true).write(true).custom_flags(0x800).open(p).ok()),
        )
        .map(|file| {
            let fd = file.as_raw_fd();
            Device { abs_range: (range(fd, 0), range(fd, 1)), file }
        })
        .collect()
}
