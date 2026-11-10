//! The PS/2 keyboard's driver (docs/ampliacion.md, D7): the PC's i8042 controller, ports 0x60
//! (data) and 0x64 (status and commands), as a task in ring 3. The kernel gives it those two
//! ports and nothing more (port_in, port_out); it does not wait for interrupts: it looks at the
//! status every few ticks and sleeps in between.
//!
//! It leaves the controller as Linux's i8042 and atkbd do: translating to set 1, the keyboard
//! reset into set 2. What the keyboard says goes to the kernel as a device of input-protocol.rs,
//! as Linux's atkbd says it: "AT Translated Set 2 keyboard", bus 0x11, 0001:0001, version 0xab41,
//! and each key with MSC_SCAN first (the set 1 code, 0x80 added after an E0), and a key that comes
//! again while down as a repeat (2).
//!
//! Slot 0: what the keyboard says, to the kernel. Slot 1: the controller's two ports.
#![no_std]
#![no_main]

use helix_user::input::{self, Identity, KEY_BITS, start};
use helix_user::{exit, port_in, port_out, send, sleep_until, time, write, yield_now};

const EVENTS: u64 = 0;
const DEVICE: u64 = 1;
const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
/// Status: a byte to read (output full), a byte not taken yet (input full), and from the
/// auxiliary port (the mouse's, which D7 leaves alone).
const OUTPUT_FULL: u8 = 1;
const INPUT_FULL: u8 = 2;
const AUX: u8 = 0x20;
const ACK: u8 = 0xfa;
const LOOK_EVERY: u64 = 8;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_MSC: u16 = 4;
const EV_LED: u16 = 0x11;
const EV_REP: u16 = 0x14;
const MSC_SCAN: u16 = 4;
const BUS_I8042: u16 = 0x11;
const NAME: &[u8] = b"AT Translated Set 2 keyboard";
const KEY_LEFTSHIFT: u16 = 42;

/// The key of each scan code: set 1's, and 0x80 more after an E0. From 0x01 to 0x53 a key's
/// number is its scan code; F11, F12, the 102nd key, and the E0 keys are listed.
fn key(scan: u16) -> u16 {
    match scan {
        0x01..=0x53 => scan,
        0x56 => 86,
        0x57 => 87,
        0x58 => 88,
        0x9c => 96,  // KEY_KPENTER
        0x9d => 97,  // KEY_RIGHTCTRL
        0xb5 => 98,  // KEY_KPSLASH
        0xb7 => 99,  // KEY_SYSRQ
        0xb8 => 100, // KEY_RIGHTALT
        0xc5 => 119, // KEY_PAUSE (E1 1D 45)
        0xc7 => 102, // KEY_HOME
        0xc8 => 103, // KEY_UP
        0xc9 => 104, // KEY_PAGEUP
        0xcb => 105, // KEY_LEFT
        0xcd => 106, // KEY_RIGHT
        0xcf => 107, // KEY_END
        0xd0 => 108, // KEY_DOWN
        0xd1 => 109, // KEY_PAGEDOWN
        0xd2 => 110, // KEY_INSERT
        0xd3 => 111, // KEY_DELETE
        0xdb => 125, // KEY_LEFTMETA
        0xdc => 126, // KEY_RIGHTMETA
        0xdd => 127, // KEY_COMPOSE
        _ => 0,
    }
}

fn status() -> u8 {
    port_in(DEVICE, STATUS) as u8
}

/// Waits for the controller to take a byte.
fn ready_to_write() {
    for _ in 0..100_000 {
        if status() & INPUT_FULL == 0 {
            return;
        }
        yield_now();
    }
}

/// The next byte the controller has, waiting up to about a second.
fn next_byte() -> Option<u8> {
    for _ in 0..2_000 {
        if status() & OUTPUT_FULL != 0 {
            return Some(port_in(DEVICE, DATA) as u8);
        }
        sleep_until(time() + 1);
    }
    None
}

fn controller(command: u8) {
    ready_to_write();
    port_out(DEVICE, STATUS, command);
}

fn to_data(byte: u8) {
    ready_to_write();
    port_out(DEVICE, DATA, byte);
}

/// A byte to the keyboard, answered with ACK.
fn keyboard(byte: u8) -> bool {
    to_data(byte);
    next_byte() == Some(ACK)
}

fn say(text: &str) {
    write(text);
}

/// Prints `n` in hexadecimal into `out` (no formatting machinery here).
fn hex(out: &mut [u8], n: u64) -> usize {
    let digits = b"0123456789abcdef";
    let mut len = 0;
    let mut started = false;
    for shift in (0..16).rev() {
        let d = (n >> (shift * 4)) & 0xf;
        if d != 0 || started || shift == 0 {
            started = true;
            out[len] = digits[d as usize];
            len += 1;
        }
    }
    len
}

struct Keyboard {
    down: [u8; KEY_BITS],
    /// Bytes still to come of an E0 (1) or E1 (2) sequence, as atkbd's `emul`.
    emul: u8,
}

impl Keyboard {
    /// One byte from the keyboard: the events it makes, as atkbd_receive_byte.
    fn byte(&mut self, b: u8, out: &mut [(u16, u16, i32); 4]) -> usize {
        if self.emul == 0 && b == 0xe0 {
            self.emul = 1;
            return 0;
        }
        if self.emul == 0 && b == 0xe1 {
            self.emul = 2;
            return 0;
        }
        let release = b & 0x80 != 0;
        let code = (b & 0x7f) as u16;
        // 0xAA is the left Shift let go only if it is down: otherwise the keyboard's self test.
        if self.emul == 0 && b == 0xaa && !self.is_down(KEY_LEFTSHIFT) {
            return 0;
        }
        let scan = code | if self.emul == 1 { 0x80 } else { 0 };
        if self.emul > 0 {
            self.emul -= 1;
            if self.emul > 0 {
                return 0;
            }
        }
        let k = key(scan);
        if k == 0 {
            return 0;
        }
        let value = if release {
            0
        } else if self.is_down(k) {
            2
        } else {
            1
        };
        let (byte, bit) = (k as usize / 8, 1 << (k % 8));
        if value == 0 {
            self.down[byte] &= !bit;
        } else {
            self.down[byte] |= bit;
        }
        out[0] = (EV_MSC, MSC_SCAN, scan as i32);
        out[1] = (EV_KEY, k, value);
        out[2] = (EV_SYN, 0, 0);
        3
    }

    fn is_down(&self, k: u16) -> bool {
        self.down[k as usize / 8] & 1 << (k % 8) != 0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    if arg & start::ROGUE != 0 {
        // A port of its own, but by the instruction: ring 3 may not, and it is stopped here.
        unsafe { core::arch::asm!("in al, dx", in("dx") 0x60u16, out("al") _) };
        exit(0);
    }
    // A port that is not its own: the kernel says no.
    let other = port_in(DEVICE, 0x70);
    // As Linux leaves it: both ports off, what is waiting read, the configuration with no
    // interrupts and the translation on, then the keyboard's port on.
    controller(0xad);
    controller(0xa7);
    while status() & OUTPUT_FULL != 0 {
        port_in(DEVICE, DATA);
    }
    controller(0x20);
    let config = next_byte().unwrap_or(0x45);
    controller(0x60);
    to_data((config & !0x13) | 0x40);
    controller(0xae);
    // The keyboard: reset, set 2, scanning on.
    let reset = keyboard(0xff) && next_byte() == Some(0xaa);
    let set2 = keyboard(0xf0) && keyboard(0x02);
    let enabled = keyboard(0xf4);
    let mut line = [0u8; 160];
    let mut n = 0;
    for part in [
        &b"i8042: ready: the keyboard reset "[..],
        if reset { b"yes" } else { b"no" },
        b", set 2 ",
        if set2 { b"yes" } else { b"no" },
        b", scanning ",
        if enabled { b"yes" } else { b"no" },
        b"; the configuration 0x",
    ] {
        line[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    n += hex(&mut line[n..], config as u64);
    for part in
        [&b"; port 0x70 asked: "[..], if other == helix_user::error::NO_RIGHT { b"NO_RIGHT" } else { b"given" }, b"\n"]
    {
        line[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    say(core::str::from_utf8(&line[..n]).unwrap_or("i8042: ready\n"));

    // What it is, as atkbd says it.
    let mut keys = [0u8; KEY_BITS];
    for scan in 0..0x100u16 {
        let k = key(scan);
        if k != 0 {
            keys[k as usize / 8] |= 1 << (k % 8);
        }
    }
    let identity = Identity {
        bus: BUS_I8042,
        vendor: 1,
        product: 1,
        version: 0xab41,
        events: 1 << EV_SYN | 1 << EV_KEY | 1 << EV_MSC | 1 << EV_LED | 1 << EV_REP,
        msc: 1 << MSC_SCAN,
        ..Identity::default()
    };
    let (m, len) = input::name(0, NAME);
    send(EVENTS, &m[..len]);
    send(EVENTS, &input::keys(0, 0, &keys));
    send(EVENTS, &input::keys(0, 1, &keys));
    send(EVENTS, &input::hello(0, &identity));

    let mut kb = Keyboard { down: [0; KEY_BITS], emul: 0 };
    let mut events = [(0u16, 0u16, 0i32); 4];
    loop {
        let s = status();
        if s & OUTPUT_FULL == 0 {
            sleep_until(time() + LOOK_EVERY);
            continue;
        }
        let b = port_in(DEVICE, DATA) as u8;
        if s & AUX != 0 {
            continue;
        }
        let count = kb.byte(b, &mut events);
        if count == 0 {
            continue;
        }
        let mut m = [0u8; 64];
        input::events_header(&mut m, 0, count);
        for (i, (kind, code, value)) in events[..count].iter().enumerate() {
            let at = input::HEADER + i * input::EVENT;
            m[at..at + 2].copy_from_slice(&kind.to_le_bytes());
            m[at + 2..at + 4].copy_from_slice(&code.to_le_bytes());
            m[at + 4..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        send(EVENTS, &m[..input::HEADER + count * input::EVENT]);
    }
}
