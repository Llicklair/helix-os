//! The firmware's framebuffer, as the kernel leaves it: the Hélix ground and one bar per
//! check of the boot test, which turns green when it passes and red when it fails. Text
//! on screen comes later; the serial port says the details.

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
