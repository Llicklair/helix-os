//! The firmware's framebuffer, as the kernel leaves it: the Hélix ground and one bar per
//! check of the boot test, which turns green when it passes and red when it fails. Text
//! on screen comes later; the serial port says the details.

use helix_bootinfo::{BootInfo, Framebuffer};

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

pub fn passed(check: u32) {
    bar(check, ACCENT);
}

pub fn failed(check: u32) {
    bar(check, FAILED);
}

fn bar(check: u32, color: u32) {
    let fb = unsafe { *FB.get() };
    if fb.base == 0 || fb.format > 1 {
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
