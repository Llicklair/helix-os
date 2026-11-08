//! The keyboard (docs/ampliacion.md, K1): evdev's key codes (linux/input-event-codes.h), as the
//! keys of a keyboard of the United States, into what a VT100 sends: letters with Shift and Caps
//! Lock, Ctrl (^C, ^Z...), Alt (an ESC first), and the arrows, Home, End, Delete and the pages as
//! their sequences.

/// The letters of the keys from code 2 to 53, and with Shift.
const PLAIN: &[u8; 52] = b"1234567890-=\x7f\tqwertyuiop[]\r\0asdfghjkl;'`\0\\zxcvbnm,./";
const SHIFTED: &[u8; 52] = b"!@#$%^&*()_+\x7f\tQWERTYUIOP{}\r\0ASDFGHJKL:\"~\0|ZXCVBNM<>?";

pub const LEFT_SHIFT: u16 = 42;
pub const RIGHT_SHIFT: u16 = 54;
pub const LEFT_CTRL: u16 = 29;
pub const RIGHT_CTRL: u16 = 97;
pub const LEFT_ALT: u16 = 56;
pub const RIGHT_ALT: u16 = 100;
pub const CAPS_LOCK: u16 = 58;

#[derive(Default)]
pub struct Keyboard {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps: bool,
}

impl Keyboard {
    /// Whether `code` is Shift, Ctrl, Alt or Caps Lock: it changes how the others go, and sends
    /// nothing.
    pub fn modifier(&mut self, code: u16, down: bool) -> bool {
        match code {
            LEFT_SHIFT | RIGHT_SHIFT => self.shift = down,
            LEFT_CTRL | RIGHT_CTRL => self.ctrl = down,
            LEFT_ALT | RIGHT_ALT => self.alt = down,
            CAPS_LOCK => {
                if down {
                    self.caps = !self.caps;
                }
            }
            _ => return false,
        }
        true
    }

    /// What key `code` sends, pressed (or repeated) now.
    pub fn bytes(&self, code: u16) -> Vec<u8> {
        let sequence: &[u8] = match code {
            1 => b"\x1b",
            57 => b" ",
            96 => b"\r",
            102 => b"\x1b[H",
            103 => b"\x1b[A",
            104 => b"\x1b[5~",
            105 => b"\x1b[D",
            106 => b"\x1b[C",
            107 => b"\x1b[F",
            108 => b"\x1b[B",
            109 => b"\x1b[6~",
            110 => b"\x1b[2~",
            111 => b"\x1b[3~",
            2..=53 => {
                let i = code as usize - 2;
                let letter = PLAIN[i].is_ascii_lowercase();
                // Caps Lock turns the letters only, and Shift turns them back.
                let shifted = if letter { self.shift ^ self.caps } else { self.shift };
                let mut c = if shifted { SHIFTED[i] } else { PLAIN[i] };
                if c == 0 {
                    return Vec::new();
                }
                if self.ctrl {
                    c = match c {
                        b'a'..=b'z' | b'A'..=b'Z' => c & 0x1f,
                        b'[' | b'{' => 0x1b,
                        b'\\' | b'|' => 0x1c,
                        b']' | b'}' => 0x1d,
                        b'2' | b'@' => 0,
                        b'6' | b'^' => 0x1e,
                        b'-' | b'_' | b'/' | b'?' => 0x1f,
                        _ => c,
                    };
                }
                let mut out = Vec::new();
                if self.alt {
                    out.push(0x1b);
                }
                out.push(c);
                return out;
            }
            _ => b"",
        };
        sequence.to_vec()
    }
}
