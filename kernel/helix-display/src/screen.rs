//! The screen: the framebuffer (/dev/fb0, as Linux gives it), a canvas the windows are put
//! together on, and the cursor, drawn last. Everything is the same on every system, pixel for
//! pixel: no clock and no text on it.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;

use crate::sys::{self, Mapped};

const FBIOGET_VSCREENINFO: u64 = 0x4600;
const FBIOGET_FSCREENINFO: u64 = 0x4602;
/// Hélix's ground (kernel/helix-kernel/src/screen.rs).
const GROUND: u32 = 0x0004_070c;

/// The arrow: `#` its outline, `.` its inside, its point at the top left.
const CURSOR: [&str; 19] = [
    "#",
    "##",
    "#.#",
    "#..#",
    "#...#",
    "#....#",
    "#.....#",
    "#......#",
    "#.......#",
    "#........#",
    "#.....#####",
    "#..#..#",
    "#.# #..#",
    "##  #..#",
    "#    #..#",
    "     #..#",
    "      #..#",
    "      #..#",
    "       ##",
];

pub struct Screen {
    _file: File,
    fb: Mapped,
    pub width: usize,
    pub height: usize,
    /// Bytes from one line of the framebuffer to the next.
    stride: usize,
    /// Red in the low byte (BGR): every pixel is turned round on its way out.
    swap: bool,
    canvas: Vec<u32>,
}

/// A window to put on the screen: where, its size, and its pixels (XRGB8888, a line after the
/// other).
pub struct Window<'a> {
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [u32],
}

fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

impl Screen {
    /// A plain file as the screen, `PATH:WIDTHxHEIGHT` (HELIX_DISPLAY_FB_FILE): only to try the
    /// server where there is no framebuffer, as in a container.
    fn plain(spec: &str) -> Result<Screen, String> {
        let bad = || format!("HELIX_DISPLAY_FB_FILE={spec}: not PATH:WIDTHxHEIGHT");
        let (path, size) = spec.rsplit_once(':').ok_or_else(bad)?;
        let (w, h) = size.split_once('x').ok_or_else(bad)?;
        let (width, height): (usize, usize) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|e| format!("{path}: {e}"))?;
        file.set_len((width * height * 4) as u64).map_err(|e| format!("{path}: {e}"))?;
        let fb =
            Mapped::new(file.as_raw_fd(), width * height * 4, true).map_err(|e| format!("{path}: mmap: error {e}"))?;
        Ok(Screen {
            _file: file,
            fb,
            width,
            height,
            stride: width * 4,
            swap: false,
            canvas: vec![GROUND; width * height],
        })
    }

    pub fn open() -> Result<Screen, String> {
        if let Ok(spec) = std::env::var("HELIX_DISPLAY_FB_FILE") {
            return Screen::plain(&spec);
        }
        let file = OpenOptions::new().read(true).write(true).open("/dev/fb0").map_err(|e| format!("/dev/fb0: {e}"))?;
        let mut var = [0u8; 160];
        let mut fix = [0u8; 80];
        let fd = file.as_raw_fd();
        if sys::ioctl(fd, FBIOGET_VSCREENINFO, var.as_mut_ptr()) < 0
            || sys::ioctl(fd, FBIOGET_FSCREENINFO, fix.as_mut_ptr()) < 0
        {
            return Err("/dev/fb0: it does not say its form".into());
        }
        let (width, height, bits, red) = (u32_at(&var, 0), u32_at(&var, 4), u32_at(&var, 24), u32_at(&var, 32));
        let (stride, len) = (u32_at(&fix, 48), u32_at(&fix, 24));
        if bits != 32 || width == 0 || height == 0 || stride < width * 4 || len < stride * height {
            return Err(format!(
                "/dev/fb0: {width}x{height}, {bits} bits a pixel, {stride} bytes a line: not one this knows"
            ));
        }
        let fb = Mapped::new(fd, stride * height, true).map_err(|e| format!("/dev/fb0: mmap: error {e}"))?;
        Ok(Screen { _file: file, fb, width, height, stride, swap: red == 0, canvas: vec![GROUND; width * height] })
    }

    /// The framebuffer's descriptor (ampliacion.md, B1: the kernel's consoles are asked on it).
    pub fn fd(&self) -> std::os::fd::RawFd {
        self._file.as_raw_fd()
    }

    /// Puts the ground, `windows` from the bottom up and the cursor at `cursor` on the canvas.
    pub fn compose(&mut self, windows: &[Window], cursor: (i32, i32)) {
        self.canvas.fill(GROUND);
        for w in windows {
            let x0 = w.x.max(0) as usize;
            let x1 = ((w.x + w.width as i32).max(0) as usize).min(self.width);
            for row in 0..w.height {
                let y = w.y + row as i32;
                if y < 0 || y as usize >= self.height || x0 >= x1 {
                    continue;
                }
                let from = row * w.width + (x0 as i32 - w.x) as usize;
                let to = y as usize * self.width + x0;
                self.canvas[to..to + (x1 - x0)].copy_from_slice(&w.pixels[from..from + (x1 - x0)]);
            }
        }
        for (dy, line) in CURSOR.iter().enumerate() {
            for (dx, c) in line.bytes().enumerate() {
                let (x, y) = (cursor.0 + dx as i32, cursor.1 + dy as i32);
                if c == b' ' || x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
                    continue;
                }
                self.canvas[y as usize * self.width + x as usize] = if c == b'#' { 0 } else { 0x00ff_ffff };
            }
        }
    }

    /// Copies the whole canvas to the framebuffer.
    pub fn show(&mut self) {
        for y in 0..self.height {
            let line = &self.canvas[y * self.width..(y + 1) * self.width];
            let to =
                unsafe { std::slice::from_raw_parts_mut(self.fb.ptr.add(y * self.stride) as *mut u32, self.width) };
            if self.swap {
                for (d, &p) in to.iter_mut().zip(line) {
                    *d = (p & 0xff00) | (p >> 16 & 0xff) | (p & 0xff) << 16;
                }
            } else {
                to.copy_from_slice(line);
            }
        }
    }
}
