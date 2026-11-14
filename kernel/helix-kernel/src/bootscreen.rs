//! B1 (docs/ampliacion.md): the boot screen of the system boot. From the moment the kernel has
//! UEFI's screen until helix-display takes it: Hélix's ground, «Hélix» in the middle with the
//! kernel's own letters (font.txt, each dot `height / 90` pixels; the é's accent drawn apart), and
//! below it a bar a third of the screen wide that fills in four steps: the disk, the input, the
//! system and the screen. No debugging text, unless something fails: then it says what, in red,
//! under the bar. The serial port says the same. It draws only while no console is in front
//! (consoles.rs).

use alloc::string::String;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::{consoles, screen};

pub const STEPS: u32 = 4;
const GROUND: u32 = 0x04070c;
const ACCENT: u32 = 0x3df5c4;
const TRACK: u32 = 0x1c2533;
const TITLE: u32 = 0xe8eef7;
const FAILED: u32 = 0xff5f7e;

static DONE: AtomicU32 = AtomicU32::new(0);

/// Where things go on this screen: the dot of the title, its top left, and the bar.
struct Layout {
    dot: u32,
    title_x: u32,
    title_y: u32,
    bar_x: u32,
    bar_y: u32,
    bar_w: u32,
    bar_h: u32,
}

fn layout(width: u32, height: u32) -> Layout {
    let dot = (height / 90).max(2);
    let title_w = 5 * 6 * dot - dot;
    let title_h = 7 * dot;
    let title_x = width.saturating_sub(title_w) / 2;
    let title_y = (height / 2).saturating_sub(title_h);
    let bar_w = width / 3;
    let bar_h = (height / 120).max(4);
    Layout { dot, title_x, title_y, bar_x: (width - bar_w) / 2, bar_y: height / 2 + 3 * dot, bar_w, bar_h }
}

fn drawing() -> bool {
    consoles::front() == 0 && screen::framebuffer().is_some()
}

/// The boot screen, empty: the ground, the title and the bar with nothing done.
pub fn show() {
    let Some(fb) = screen::framebuffer() else { return };
    if !drawing() {
        return;
    }
    let l = layout(fb.width, fb.height);
    screen::fill_rect(0, 0, fb.width, fb.height, GROUND);
    let font = screen::glyphs();
    for (i, c) in "Helix".bytes().enumerate() {
        let left = l.title_x + i as u32 * 6 * l.dot;
        let (rows, drop) = &font[(c - b' ') as usize];
        for (dy, bits) in rows.iter().enumerate() {
            for dx in 0..5 {
                if bits >> (4 - dx) & 1 != 0 {
                    screen::fill_rect(left + dx * l.dot, l.title_y + (dy as u32 + drop) * l.dot, l.dot, l.dot, TITLE);
                }
            }
        }
        // The é: its accent, two dots rising to the right above the e's top.
        if c == b'e' {
            screen::fill_rect(left + 3 * l.dot, l.title_y, l.dot, l.dot, TITLE);
            screen::fill_rect(left + 2 * l.dot, l.title_y + l.dot, l.dot, l.dot, TITLE);
        }
    }
    screen::fill_rect(l.bar_x, l.bar_y, l.bar_w, l.bar_h, TRACK);
    let done = DONE.load(Ordering::SeqCst);
    if done > 0 {
        screen::fill_rect(l.bar_x, l.bar_y, l.bar_w * done.min(STEPS) / STEPS, l.bar_h, ACCENT);
    }
}

/// Step `n` of four is done (`what` it was): the bar goes on, and the serial port says it.
pub fn step(n: u32, what: &str) {
    DONE.fetch_max(n, Ordering::SeqCst);
    kprintln!("HELIX-BOOT: step {n} of {STEPS}: {what}");
    let Some(fb) = screen::framebuffer() else { return };
    if !drawing() {
        return;
    }
    let l = layout(fb.width, fb.height);
    screen::fill_rect(l.bar_x, l.bar_y, l.bar_w * n.min(STEPS) / STEPS, l.bar_h, ACCENT);
}

/// Something of the kernel failed: it says what under the bar, in red, and on the serial port.
pub fn failed(why: &str) {
    kprintln!("HELIX-BOOT: FAILED: {why}");
    let Some(fb) = screen::framebuffer() else { return };
    if !drawing() {
        return;
    }
    let l = layout(fb.width, fb.height);
    let text: String = why.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect();
    let (scale, cell) = (2, 12);
    let most = (fb.width / cell).saturating_sub(2) as usize;
    let font = screen::glyphs();
    for (row, piece) in text.as_bytes().chunks(most.max(1)).enumerate() {
        let y = l.bar_y + l.bar_h + 4 * l.dot + row as u32 * 9 * scale;
        let x = fb.width.saturating_sub(piece.len() as u32 * cell) / 2;
        for (i, &c) in piece.iter().enumerate() {
            let (rows, drop) = &font[(c - b' ') as usize];
            for (dy, bits) in rows.iter().enumerate() {
                for dx in 0..5 {
                    if bits >> (4 - dx) & 1 != 0 {
                        let (px, py) = (x + i as u32 * cell + dx * scale, y + (dy as u32 + drop) * scale);
                        screen::fill_rect(px, py, scale, scale, FAILED);
                    }
                }
            }
        }
    }
}
