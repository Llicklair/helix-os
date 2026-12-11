//! helix-term (docs/ampliacion.md, K1): a terminal on the screen. It opens /dev/fb0 and the
//! keyboards of /dev/input, makes a pseudo-terminal (Y1), and runs on its slave, as the leader of
//! a session of its own, its login (U1, login.rs: `helix-term --login`), which becomes the user's
//! shell; when that ends, it starts another. The screen is a grid
//! of the kernel's letters (helix-kernel/src/font.txt), 12 by 18 pixels from the top left
//! corner; what the shell writes goes through grid.rs, and the keys through keys.rs. A key held
//! repeats after 500 ms, every 33 ms. With no screen, it waits and does nothing.

mod grid;
mod keys;
mod login;
mod sys;

use std::os::fd::RawFd;

use grid::Grid;
use keys::Keyboard;

const FONT: &str = include_str!("../../helix-kernel/src/font.txt");
const SCALE: usize = 2;
const CELL_W: usize = 6 * SCALE;
const CELL_H: usize = 9 * SCALE;
const REPEAT_AFTER: u64 = 500;
const REPEAT_EVERY: u64 = 33;

const FBIOGET_VSCREENINFO: u64 = 0x4600;
const FBIOGET_FSCREENINFO: u64 = 0x4602;
const TIOCGPTN: u64 = 0x8004_5430;
const TIOCSPTLCK: u64 = 0x4004_5431;
const TIOCSWINSZ: u64 = 0x5414;
const EV_KEY: u16 = 1;
/// ampliacion.md, B1: the kernel's consoles (helix-kernel/src/consoles.rs): this is console 2,
/// behind the desktop in the system boot; and where helix-launch says why the desktop could not
/// start.
const CONSOLE_CLAIM: u64 = 0x48c0;
const CONSOLE_STATE: u64 = 0x48c1;
const POLLPRI: i16 = 2;
const DESKTOP_FAILED: &str = "/tmp/helix/desktop.failed";

/// The palette: Hélix's ground and the eight colors, then their bright ones (0x00RRGGBB).
const PALETTE: [u32; 16] = [
    0x04070c, 0xff5f7e, 0x3df5c4, 0xf5d76e, 0x5f9fff, 0xd17fff, 0x5fe7ff, 0xd0d6e0, 0x4a5568, 0xff8fa3, 0x8cffe0,
    0xffe9a0, 0x9fc4ff, 0xe5b0ff, 0xa0f2ff, 0xffffff,
];

/// The letters: each a row of 5 dots a byte, 7 rows, and how many dots it drops below the line.
fn glyphs() -> Vec<([u8; 7], usize)> {
    let mut out = vec![([0u8; 7], 0); 95];
    for line in FONT.lines().filter(|l| !l.starts_with("//") && l.len() >= 2) {
        let c = line.as_bytes()[0];
        if !(b' '..=b'~').contains(&c) {
            continue;
        }
        let glyph = &mut out[(c - b' ') as usize];
        let mut rows = line[2..].split_whitespace().peekable();
        if let Some(drop) = rows.peek().and_then(|r| r.strip_prefix('+')).and_then(|d| d.parse().ok()) {
            glyph.1 = drop;
            rows.next();
        }
        for (row, dots) in rows.take(7).enumerate() {
            glyph.0[row] = dots.bytes().fold(0, |m, d| m << 1 | (d == b'#') as u8);
        }
    }
    out
}

struct Screen {
    pixels: *mut u32,
    width: usize,
    height: usize,
    /// Pixels a line, in u32s.
    stride: usize,
    /// Red at bit 0 (a framebuffer of format 0): the palette's bytes swapped.
    swap: bool,
    font: Vec<([u8; 7], usize)>,
    fd: RawFd,
}

impl Screen {
    fn open() -> Result<Screen, String> {
        let fd = sys::open("/dev/fb0", sys::O_RDWR | sys::O_CLOEXEC);
        if fd < 0 {
            return Err(format!("/dev/fb0: error {}", -fd));
        }
        let fd = fd as RawFd;
        let (mut var, mut fix) = ([0u8; 160], [0u8; 80]);
        if sys::ioctl(fd, FBIOGET_VSCREENINFO, var.as_mut_ptr()) < 0
            || sys::ioctl(fd, FBIOGET_FSCREENINFO, fix.as_mut_ptr()) < 0
        {
            return Err("/dev/fb0 does not say its form".into());
        }
        let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let (width, height, bits, red, stride) =
            (u32_at(&var, 0), u32_at(&var, 4), u32_at(&var, 24), u32_at(&var, 32), u32_at(&fix, 48));
        if bits != 32 || width == 0 || height == 0 || stride < width * 4 {
            return Err(format!("/dev/fb0: {width}x{height}, {bits} bits: not one this knows"));
        }
        let pixels = sys::map(fd, stride * height).map_err(|e| format!("/dev/fb0: mmap: error {e}"))? as *mut u32;
        let screen = Screen { pixels, width, height, stride: stride / 4, swap: red == 0, font: glyphs(), fd };
        screen.clear();
        Ok(screen)
    }

    /// The whole screen, past the grid's last column and row too: nothing of what was there.
    fn clear(&self) {
        let ground = self.color(grid::BG);
        for y in 0..self.height {
            for x in 0..self.width {
                unsafe { self.pixels.add(y * self.stride + x).write_volatile(ground) };
            }
        }
    }

    fn color(&self, index: u8) -> u32 {
        let p = PALETTE[index as usize & 15];
        if self.swap { (p & 0xff00) | (p >> 16 & 0xff) | (p & 0xff) << 16 } else { p }
    }

    /// Draws the grid's rows that changed, the cursor as the inverse of its cell.
    fn draw(&self, g: &mut Grid) {
        for row in 0..g.rows {
            if !g.dirty[row] {
                continue;
            }
            g.dirty[row] = false;
            for col in 0..g.cols {
                let cell = g.cells[row * g.cols + col];
                let cursor = g.cursor_shown && row == g.y && col == g.x;
                let (mut fg, mut bg) = (cell.fg, cell.bg);
                if cell.inverse ^ cursor {
                    (fg, bg) = (bg, fg);
                }
                let (fg, bg) = (self.color(fg), self.color(bg));
                let (left, top) = (col * CELL_W, row * CELL_H);
                for y in 0..CELL_H {
                    let line = unsafe { self.pixels.add((top + y) * self.stride + left) };
                    for x in 0..CELL_W {
                        unsafe { line.add(x).write_volatile(bg) };
                    }
                }
                let c = if (b' '..=b'~').contains(&cell.c) { cell.c } else { b'?' };
                let (rows, drop) = &self.font[(c - b' ') as usize];
                for (dy, bits) in rows.iter().enumerate() {
                    for dx in 0..5 {
                        if bits >> (4 - dx) & 1 == 0 {
                            continue;
                        }
                        for sy in 0..SCALE {
                            let y = top + (dy + drop) * SCALE + sy;
                            let line = unsafe { self.pixels.add(y * self.stride + left + dx * SCALE) };
                            for sx in 0..SCALE {
                                unsafe { line.add(sx).write_volatile(fg) };
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A new pseudo-terminal, its slave unlocked: (the master, the slave's path).
fn pair() -> Result<(RawFd, String), String> {
    let m = sys::open("/dev/ptmx", sys::O_RDWR | sys::O_NOCTTY | sys::O_NONBLOCK | sys::O_CLOEXEC);
    if m < 0 {
        return Err(format!("/dev/ptmx: error {}", -m));
    }
    let m = m as RawFd;
    let (mut n, zero) = (0u32, 0i32);
    sys::ioctl(m, TIOCGPTN, &mut n as *mut u32 as *mut u8);
    sys::ioctl(m, TIOCSPTLCK, &zero as *const i32 as *mut u8);
    Ok((m, format!("/dev/pts/{n}")))
}

/// Every device of /dev/input that opens, not blocking.
fn keyboards() -> Vec<RawFd> {
    (0..32)
        .map(|n| sys::open(&format!("/dev/input/event{n}"), sys::O_NONBLOCK | sys::O_CLOEXEC))
        .filter(|&fd| fd >= 0)
        .map(|fd| fd as RawFd)
        .collect()
}

fn shell(slave: &str) -> i64 {
    // U1: its login first, which becomes the shell.
    sys::spawn_shell(slave, "/usr/bin/helix-term", &["helix-term", "--login"], &["TERM=vt100", "PATH=/usr/bin:/bin"])
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--login") {
        login::run();
    }
    let screen = match Screen::open() {
        Ok(s) => s,
        Err(why) => {
            eprintln!("helix-term: no screen ({why}): it waits");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    };
    let (master, slave) = match pair() {
        Ok(p) => p,
        Err(why) => {
            eprintln!("helix-term: {why}");
            std::process::exit(1);
        }
    };
    let (cols, rows) = (screen.width / CELL_W, screen.height / CELL_H);
    let mut grid = Grid::new(cols, rows);
    let size = [rows as u16, cols as u16, screen.width as u16, screen.height as u16];
    sys::ioctl(master, TIOCSWINSZ, size.as_ptr() as *mut u8);
    let inputs = keyboards();
    // B1: console 2 of the kernel's; on Linux, or in a boot with no consoles, always in front.
    let consoles = sys::ioctl(screen.fd, CONSOLE_CLAIM, 2 as *mut u8) == 0;
    let mut in_front = !consoles || sys::ioctl(screen.fd, CONSOLE_STATE, std::ptr::null_mut()) != 0;
    let mut told_why = false;
    let mut sh = shell(&slave);
    eprintln!(
        "helix-term: ready, {cols}x{rows} on a screen of {}x{}, {} input device(s), the shell is process {sh}",
        screen.width,
        screen.height,
        inputs.len()
    );
    screen.draw(&mut grid);
    let mut keyboard = Keyboard::default();
    // The key held now, and when it next repeats.
    let mut held: Option<(u16, u64)> = None;
    let mut buf = [0u8; 4096];
    let mut events = [0u8; 24 * 64];
    loop {
        let now = sys::now_ms();
        let timeout = held.map_or(1000, |(_, at)| at.saturating_sub(now) as i32);
        let mut fds = vec![(master, sys::POLLIN)];
        fds.extend(inputs.iter().map(|&fd| (fd, sys::POLLIN)));
        if consoles {
            fds.push((screen.fd, POLLPRI));
        }
        let ready = sys::poll(&fds, timeout.max(1));
        // B1: in front now, or behind: in front, everything drawn again, with no key held from
        // before; and, the first time, why the desktop could not start, if it could not.
        if consoles && ready.last().is_some_and(|&r| r & POLLPRI != 0) {
            let now = sys::ioctl(screen.fd, CONSOLE_STATE, std::ptr::null_mut()) == 1;
            if now != in_front {
                in_front = now;
                held = None;
                keyboard = Keyboard::default();
                if now {
                    screen.clear();
                    grid.dirty.iter_mut().for_each(|d| *d = true);
                    if !told_why && let Ok(why) = std::fs::read_to_string(DESKTOP_FAILED) {
                        told_why = true;
                        let text = why.replace('\n', "\r\n");
                        grid.feed(format!("\r\n\x1b[33m{text}\x1b[0m\r\nlogin: ").as_bytes());
                    }
                }
                eprintln!("helix-term: its console is {}", if now { "in front" } else { "behind" });
            }
        }
        if ready.first().is_some_and(|&r| r & sys::POLLIN != 0) {
            loop {
                let n = sys::read(master, &mut buf);
                if n <= 0 {
                    break;
                }
                grid.feed(&buf[..n as usize]);
            }
            if !grid.replies.is_empty() {
                let replies = std::mem::take(&mut grid.replies);
                sys::write(master, &replies);
            }
        }
        for &fd in &inputs {
            let n = sys::read(fd, &mut events);
            if n <= 0 {
                continue;
            }
            for e in events[..n as usize - n as usize % 24].as_chunks::<24>().0 {
                let (kind, code) = (u16::from_le_bytes([e[16], e[17]]), u16::from_le_bytes([e[18], e[19]]));
                let value = i32::from_le_bytes(e[20..24].try_into().unwrap());
                if kind != EV_KEY || value == 2 {
                    continue;
                }
                let down = value == 1;
                if keyboard.modifier(code, down) {
                    continue;
                }
                if down {
                    sys::write(master, &keyboard.bytes(code));
                    held = Some((code, sys::now_ms() + REPEAT_AFTER));
                } else if held.is_some_and(|(c, _)| c == code) {
                    held = None;
                }
            }
        }
        if let Some((code, at)) = held
            && sys::now_ms() >= at
        {
            sys::write(master, &keyboard.bytes(code));
            held = Some((code, sys::now_ms() + REPEAT_EVERY));
        }
        // The shell ended: another one.
        if sys::ended(sh) {
            sh = shell(&slave);
            eprintln!("helix-term: the shell ended; the new one is process {sh}");
        }
        if in_front {
            screen.draw(&mut grid);
        }
    }
}
