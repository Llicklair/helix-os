//! The firmware's framebuffer, as the kernel leaves it: the Hélix ground and one bar per
//! check of the boot test, which turns green when it passes and red when it fails. And the
//! person's console (docs/ampliacion.md, P1): a box of text the kernel draws over whatever is on
//! the screen, in its own letters (font.txt), and puts back what it covered when it closes.

use alloc::string::String;
use alloc::vec::Vec;
use helix_bootinfo::{BootInfo, Framebuffer};

use core::sync::atomic::{AtomicBool, Ordering};

use crate::arch::Global;
use crate::memory;

static FB: Global<Framebuffer> =
    Global::new(Framebuffer { base: 0, size: 0, width: 0, height: 0, stride: 0, format: 9 });

const GROUND: u32 = 0x04070c;
const ACCENT: u32 = 0x3df5c4;
const PENDING: u32 = 0x1c2533;
const FAILED: u32 = 0xff5f7e;

pub fn init(info: &BootInfo) {
    unsafe { *FB.get() = info.framebuffer };
    let fb = info.framebuffer;
    if fb.base == 0 || fb.format > 1 {
        return; // no screen, or a pixel format this does not know
    }
    fill(0, 0, fb.width, fb.height, GROUND);
    fill(0, 0, fb.width, 6, ACCENT);
    for i in 0..CHECKS {
        bar(i, PENDING);
    }
}

pub const CHECKS: u32 = 70; // N1.1-N1.6 to N6.1-N6.6, mejora 6, N7.1-N7.6 to N10.1-N10.5, N11.1-N11.6

/// Once a program has the screen (hito N12: it opened /dev/fb0), the kernel draws on it no more.
static GIVEN: AtomicBool = AtomicBool::new(false);

pub fn give_away() {
    GIVEN.store(true, Ordering::Relaxed);
}

/// The framebuffer, if there is one of a kind this knows (32 bits a pixel, RGB or BGR).
pub fn framebuffer() -> Option<Framebuffer> {
    let fb = unsafe { *FB.get() };
    (fb.base != 0 && fb.format <= 1 && fb.width > 0 && fb.height > 0).then_some(fb)
}

/// Linux's `struct fb_var_screeninfo` for it (160 bytes): its size and where each color is.
pub fn variable_info() -> [u8; 160] {
    let mut v = [0u8; 160];
    let Some(fb) = framebuffer() else { return v };
    let mut put = |at: usize, x: u32| v[at..at + 4].copy_from_slice(&x.to_le_bytes());
    put(0, fb.width);
    put(4, fb.height);
    put(8, fb.width);
    put(12, fb.height);
    put(24, 32);
    // Format 1 (blue, green, red in memory) has red at bit 16; format 0 has it at bit 0.
    let (red, blue) = if fb.format == 1 { (16, 0) } else { (0, 16) };
    put(32, red);
    put(36, 8);
    put(44, 8);
    put(48, 8);
    put(56, blue);
    put(60, 8);
    put(68, 24);
    v
}

/// Linux's `struct fb_fix_screeninfo` for it (80 bytes): where it is, and a line's bytes.
pub fn fixed_info() -> [u8; 80] {
    let mut f = [0u8; 80];
    let Some(fb) = framebuffer() else { return f };
    f[..7].copy_from_slice(b"helixfb");
    f[16..24].copy_from_slice(&fb.base.to_le_bytes());
    f[24..28].copy_from_slice(&((fb.stride * fb.height * 4) as u32).to_le_bytes());
    f[36..40].copy_from_slice(&2u32.to_le_bytes()); // FB_VISUAL_TRUECOLOR
    f[48..52].copy_from_slice(&(fb.stride * 4).to_le_bytes());
    f
}

pub fn passed(check: u32) {
    bar(check, ACCENT);
}

pub fn failed(check: u32) {
    bar(check, FAILED);
}

fn bar(check: u32, color: u32) {
    let fb = unsafe { *FB.get() };
    if fb.base == 0 || fb.format > 1 || GIVEN.load(Ordering::Relaxed) {
        return;
    }
    let width = fb.width / 2;
    let x = fb.width / 4;
    let y = fb.height / 8 + check * fb.height * 3 / 4 / CHECKS;
    fill(x, y, width, fb.height * 3 / 8 / CHECKS, color);
}

/// B1: a rectangle of one color (0x00RRGGBB), for the boot screen (bootscreen.rs).
pub(crate) fn fill_rect(x: u32, y: u32, w: u32, h: u32, rgb: u32) {
    if framebuffer().is_some() {
        fill(x, y, w, h, rgb);
    }
}

fn fill(x: u32, y: u32, w: u32, h: u32, rgb: u32) {
    let fb = unsafe { *FB.get() };
    // Format 1 is blue-green-red in memory: a little-endian 0x00RRGGBB. Format 0 swaps them.
    let pixel = if fb.format == 1 { rgb } else { (rgb & 0xff) << 16 | (rgb & 0xff00) | (rgb >> 16) };
    let base = memory::virt(fb.base) as *mut u32;
    for row in y..(y + h).min(fb.height) {
        for col in x..(x + w).min(fb.width) {
            unsafe { base.add((row * fb.stride + col) as usize).write_volatile(pixel) };
        }
    }
}

/// The kernel's letters, the printable ASCII from ' ' on: each a row of 5 dots a byte, 7 rows,
/// and how many dots it drops below the line, as font.txt draws them (read the first time they
/// are needed).
static GLYPHS: Global<Option<Vec<([u8; 7], u32)>>> = Global::new(None);
const FONT: &str = include_str!("font.txt");
/// Each dot is SCALE pixels square; a letter takes 6 dots across and 9 down, with its spaces.
const SCALE: u32 = 2;
const CELL_W: u32 = 6 * SCALE;
const CELL_H: u32 = 9 * SCALE;
const MARGIN: u32 = 12;
const MOST_COLUMNS: u32 = 96;
const TEXT: u32 = 0xe8eef7;
const BOX: u32 = 0x0b1220;

pub(crate) fn glyphs() -> &'static Vec<([u8; 7], u32)> {
    let g = unsafe { &mut *GLYPHS.get() };
    g.get_or_insert_with(|| {
        let mut out = alloc::vec![([0u8; 7], 0); 95];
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
    })
}

/// What the console covers: where, its size, and the pixels that were there.
struct Under {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    pixels: Vec<u32>,
}

static UNDER: Global<Option<Under>> = Global::new(None);

fn pixel(fb: &Framebuffer, x: u32, y: u32) -> *mut u32 {
    unsafe { (memory::virt(fb.base) as *mut u32).add((y * fb.stride + x) as usize) }
}

/// How many letters a line of the console holds.
pub fn console_columns() -> usize {
    framebuffer().map_or(0, |fb| ((fb.width.saturating_sub(4 * MARGIN) / CELL_W).min(MOST_COLUMNS)) as usize)
}

/// Draws the person's console with `lines` (each at most `console_columns` letters; anything
/// out of the printable ASCII is a '?'), over whatever is on the screen: what it covers is kept
/// the first time. False with no screen.
pub fn console(lines: &[String]) -> bool {
    let Some(fb) = framebuffer() else { return false };
    let columns = console_columns() as u32;
    let rows = (lines.len() as u32).min(fb.height.saturating_sub(4 * MARGIN) / CELL_H);
    let (w, h) = (columns * CELL_W + 2 * MARGIN, rows * CELL_H + 2 * MARGIN + 6);
    let (x, y) = ((fb.width - w) / 2, (fb.height - h) / 2);
    let under = unsafe { &mut *UNDER.get() };
    if under.as_ref().is_some_and(|u| (u.x, u.y, u.w, u.h) != (x, y, w, h)) {
        console_close();
    }
    if under.is_none() {
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for row in y..y + h {
            for col in x..x + w {
                pixels.push(unsafe { pixel(&fb, col, row).read_volatile() });
            }
        }
        *under = Some(Under { x, y, w, h, pixels });
    }
    fill(x, y, w, h, BOX);
    fill(x, y, w, 6, ACCENT);
    let font = glyphs();
    let color = if fb.format == 1 { TEXT } else { (TEXT & 0xff) << 16 | (TEXT & 0xff00) | (TEXT >> 16) };
    for (r, line) in lines.iter().take(rows as usize).enumerate() {
        let top = y + 6 + MARGIN + r as u32 * CELL_H;
        for (i, c) in line.chars().take(columns as usize).enumerate() {
            let c = if (' '..='~').contains(&c) { c as u8 } else { b'?' };
            let left = x + MARGIN + i as u32 * CELL_W;
            let (rows, drop) = &font[(c - b' ') as usize];
            for (dy, bits) in rows.iter().enumerate() {
                let dy = dy as u32 + drop;
                for dx in 0..5 {
                    if bits >> (4 - dx) & 1 == 0 {
                        continue;
                    }
                    for sy in 0..SCALE {
                        for sx in 0..SCALE {
                            let (px, py) = (left + dx * SCALE + sx, top + dy * SCALE + sy);
                            unsafe { pixel(&fb, px, py).write_volatile(color) };
                        }
                    }
                }
            }
        }
    }
    true
}

/// The console closes: what it covered is back as it was.
pub fn console_close() {
    let Some(fb) = framebuffer() else { return };
    let Some(u) = (unsafe { &mut *UNDER.get() }).take() else { return };
    let mut i = 0;
    for row in u.y..u.y + u.h {
        for col in u.x..u.x + u.w {
            unsafe { pixel(&fb, col, row).write_volatile(u.pixels[i]) };
            i += 1;
        }
    }
}
