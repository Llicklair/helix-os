//! HID (Device Class Definition for HID 1.11): a report descriptor read, and each input report
//! turned into evdev events, as Linux turns them (drivers/hid/hid-core.c, hid-input.c and its
//! input core, Linux 6.8): the same fields, the same codes, in the same order, and nothing of
//! what did not change. Only input reports; the keyboard's LEDs and feature reports are not read.

use alloc::vec;
use alloc::vec::Vec;

use helix_user::input::{Identity, KEY_BITS, RANGES};

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;
pub const EV_ABS: u16 = 3;
pub const EV_MSC: u16 = 4;
pub const MSC_SCAN: u16 = 4;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_HI_RES: u16 = 11;
const REL_HWHEEL_HI_RES: u16 = 12;
const BTN_MISC: u16 = 0x100;
const BTN_MOUSE: u16 = 0x110;
const BTN_JOYSTICK: u16 = 0x120;
const BTN_GAMEPAD: u16 = 0x130;
const BUS_USB: u16 = 3;

// Usage pages and usages, as page << 16 | usage.
const PAGE_DESKTOP: u32 = 0x01;
const PAGE_KEYBOARD: u32 = 0x07;
const PAGE_BUTTON: u32 = 0x09;
const PAGE_CONSUMER: u32 = 0x0c;
const GD_POINTER: u32 = 0x1_0001;
const GD_MOUSE: u32 = 0x1_0002;
const GD_JOYSTICK: u32 = 0x1_0004;
const GD_GAMEPAD: u32 = 0x1_0005;
const ERROR_ROLL_OVER: u32 = 0x7_0001;

// An Input item's bits.
const CONSTANT: u32 = 1;
const VARIABLE: u32 = 1 << 1;
const RELATIVE: u32 = 1 << 2;
const NULL_STATE: u32 = 1 << 6;

const COLLECTION_PHYSICAL: u8 = 0;
const COLLECTION_APPLICATION: u8 = 1;
/// The most usages one field may have, as Linux (HID_MAX_USAGES).
const MOST_USAGES: usize = 12288;

/// Linux's hid_keyboard: the keyboard page's usages (0 to 255) as key codes, 0 for none.
#[rustfmt::skip]
const KEYBOARD: [u8; 256] = [
      0,  0,  0,  0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38,
     50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44,  2,  3,
      4,  5,  6,  7,  8,  9, 10, 11, 28,  1, 14, 15, 57, 12, 13, 26,
     27, 43, 43, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64,
     65, 66, 67, 68, 87, 88, 99, 70,119,110,102,104,111,107,109,106,
    105,108,103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71,
     72, 73, 82, 83, 86,127,116,117,183,184,185,186,187,188,189,190,
    191,192,193,194,134,138,130,132,128,129,131,137,133,135,136,113,
    115,114,  0,  0,  0,121,  0, 89, 93,124, 92, 94, 95,  0,  0,  0,
    122,123, 90, 91, 85,  0,  0,  0,  0,  0,  0,  0,111,  0,  0,  0,
      0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,
      0,  0,  0,  0,  0,  0,179,180,  0,  0,  0,  0,  0,  0,  0,  0,
      0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,  0,
      0,  0,  0,  0,  0,  0,  0,  0,111,  0,  0,  0,  0,  0,  0,  0,
     29, 42, 56,125, 97, 54,100,126,164,166,165,163,161,115,114,113,
    150,158,159,128,136,177,178,176,142,152,173,140,  0,  0,  0,  0,
];

/// The consumer page's usages taken (Linux maps many more: these are the common media keys).
const CONSUMER: [(u32, u16); 9] = [
    (0xcd, 164),  // play/pause
    (0xb5, 163),  // next song
    (0xb6, 165),  // previous song
    (0xb7, 166),  // stop
    (0xe2, 113),  // mute
    (0xe9, 115),  // volume up
    (0xea, 114),  // volume down
    (0x183, 226), // media
    (0x192, 140), // calculator
];

#[derive(Clone, Copy, Default)]
struct Global {
    page: u32,
    min: i32,
    max: i32,
    size: u32,
    count: u32,
    id: u8,
}

/// One field of an input report: where it is and what each of its usages becomes.
pub struct Field {
    id: u8,
    offset: u32,
    size: u32,
    count: u32,
    flags: u32,
    min: i32,
    max: i32,
    usages: Vec<u32>,
    application: u32,
    physical: u32,
    /// Each usage's evdev type and code (type 0: not mapped).
    maps: Vec<(u16, u16)>,
    /// What it said last time.
    values: Vec<i32>,
    /// What a wheel has turned and not yet said in whole clicks (Linux's wheel_accumulated).
    wheel: Vec<i32>,
}

/// A HID interface, as one evdev device.
pub struct Device {
    fields: Vec<Field>,
    /// Its reports start with a report ID.
    numbered: bool,
    pub keys: [u8; KEY_BITS],
    rel: u16,
    abs: u64,
    ranges: Vec<(u16, i32, i32)>,
    /// What the input core keeps: the keys down and the last absolute values.
    down: [u8; KEY_BITS],
    last_abs: [i32; 64],
}

fn bit(bits: &[u8], n: u16) -> bool {
    bits[n as usize / 8] & 1 << (n % 8) != 0
}

fn set(bits: &mut [u8], n: u16, on: bool) {
    if on {
        bits[n as usize / 8] |= 1 << (n % 8);
    } else {
        bits[n as usize / 8] &= !(1 << (n % 8));
    }
}

/// An item's data, unsigned and signed.
fn udata(d: &[u8]) -> u32 {
    d.iter().rev().fold(0, |v, b| v << 8 | *b as u32)
}
fn sdata(d: &[u8]) -> i32 {
    match d.len() {
        1 => d[0] as i8 as i32,
        2 => i16::from_le_bytes([d[0], d[1]]) as i32,
        4 => i32::from_le_bytes([d[0], d[1], d[2], d[3]]),
        _ => 0,
    }
}

/// What Linux's hidinput_configure_usage makes of a usage: (type, code), (0, 0) for nothing.
fn map(usage: u32, f: &Field) -> (u16, u16) {
    let (page, id) = (usage >> 16, usage & 0xffff);
    let relative = f.flags & RELATIVE != 0;
    if f.flags & CONSTANT != 0 {
        return (0, 0);
    }
    match page {
        PAGE_KEYBOARD if id < 256 && KEYBOARD[id as usize] != 0 => (EV_KEY, KEYBOARD[id as usize] as u16),
        PAGE_BUTTON if id > 0 => {
            let code = (id - 1) as u16;
            let base = match f.application {
                GD_MOUSE | GD_POINTER => BTN_MOUSE,
                GD_JOYSTICK if code <= 0xf => BTN_JOYSTICK,
                GD_GAMEPAD if code <= 0xf => BTN_GAMEPAD,
                GD_JOYSTICK | GD_GAMEPAD => return (0, 0),
                _ => match f.physical {
                    GD_MOUSE | GD_POINTER => BTN_MOUSE,
                    GD_JOYSTICK => BTN_JOYSTICK,
                    GD_GAMEPAD => BTN_GAMEPAD,
                    _ => BTN_MISC,
                },
            };
            if code > 0x2ff - base { (0, 0) } else { (EV_KEY, base + code) }
        }
        PAGE_DESKTOP => match id {
            0x30..=0x35 => (if relative { EV_REL } else { EV_ABS }, (id & 0xf) as u16),
            0x38 if relative => (EV_REL, REL_WHEEL_HI_RES),
            0x38 => (EV_ABS, 8),
            _ => (0, 0),
        },
        PAGE_CONSUMER if id == 0x238 && relative => (EV_REL, REL_HWHEEL_HI_RES),
        PAGE_CONSUMER => CONSUMER.iter().find(|c| c.0 == id).map_or((0, 0), |c| (EV_KEY, c.1)),
        _ => (0, 0),
    }
}

/// Reads a report descriptor: its input fields, mapped. Its errors are the descriptor's.
pub fn parse(bytes: &[u8]) -> Result<Device, &'static str> {
    let mut g = Global::default();
    let mut stack: Vec<Global> = Vec::new();
    // Local: usages (with the size of their item), a pending Usage Minimum.
    let mut usages: Vec<(u32, usize)> = Vec::new();
    let mut usage_min: u32 = 0;
    let mut collections: Vec<(u8, u32)> = Vec::new();
    // Each report's size so far, in bits, by its ID.
    let mut sizes = [0u32; 256];
    let mut fields: Vec<Field> = Vec::new();
    let mut numbered = false;
    let mut at = 0;
    while at < bytes.len() {
        let prefix = bytes[at];
        if prefix == 0xfe {
            // A long item: skipped.
            let n = *bytes.get(at + 1).ok_or("a long item cut short")? as usize;
            at += 3 + n;
            continue;
        }
        let n = [0, 1, 2, 4][(prefix & 3) as usize];
        let d = bytes.get(at + 1..at + 1 + n).ok_or("an item cut short")?;
        at += 1 + n;
        let (kind, tag) = ((prefix >> 2) & 3, prefix >> 4);
        match kind {
            // Main items. First, a usage of 16 bits or less takes the last usage page, if it
            // came after the usage (Linux's hid_concatenate_last_usage_page).
            0 => {
                for (u, size) in usages.iter_mut().rev() {
                    if *size > 2 {
                        continue;
                    }
                    if *u >> 16 == g.page {
                        break;
                    }
                    *u = g.page << 16 | (*u & 0xffff);
                }
                match tag {
                    0xa => collections.push((d.first().copied().unwrap_or(0), usages.first().map_or(0, |u| u.0))),
                    0xc => {
                        collections.pop().ok_or("an end of a collection that is not open")?;
                    }
                    0x8 => {
                        if (g.min < 0 && g.max < g.min) || (g.min >= 0 && (g.max as u32) < g.min as u32) {
                            return Err("a field's logical range is wrong");
                        }
                        if g.size > 32 {
                            return Err("a field of more than 32 bits a value");
                        }
                        let offset = sizes[g.id as usize];
                        sizes[g.id as usize] += g.size * g.count;
                        // Padding (a field without usages) only takes its room.
                        if !usages.is_empty() {
                            let find = |kind: u8| collections.iter().rev().find(|c| c.0 == kind).map_or(0, |c| c.1);
                            let count = usages.len().max(g.count as usize).min(MOST_USAGES);
                            let list: Vec<u32> = (0..count).map(|i| usages[i.min(usages.len() - 1)].0).collect();
                            let flags = udata(d);
                            let mut f = Field {
                                id: g.id,
                                offset,
                                size: g.size,
                                count: g.count,
                                flags,
                                min: g.min,
                                max: g.max,
                                usages: list,
                                application: find(COLLECTION_APPLICATION),
                                physical: find(COLLECTION_PHYSICAL),
                                maps: Vec::new(),
                                values: vec![0; g.count as usize],
                                wheel: vec![0; count],
                            };
                            let maps = f.usages.iter().map(|&u| map(u, &f)).collect();
                            f.maps = maps;
                            fields.push(f);
                        }
                    }
                    _ => {} // output and feature items: not read
                }
                usages.clear();
                usage_min = 0;
            }
            // Global items.
            1 => match tag {
                0 => g.page = udata(d) & 0xffff,
                1 => g.min = sdata(d),
                2 => g.max = if g.min < 0 { sdata(d) } else { udata(d) as i32 },
                7 => g.size = udata(d),
                8 => {
                    g.id = udata(d) as u8;
                    if g.id == 0 {
                        return Err("report ID 0");
                    }
                    numbered = true;
                }
                9 => g.count = udata(d),
                10 => {
                    if stack.len() == 8 {
                        return Err("too many pushes");
                    }
                    stack.push(g);
                }
                11 => g = stack.pop().ok_or("a pop without a push")?,
                _ => {}
            },
            // Local items.
            2 => {
                let usage = |v: u32| if n <= 2 { g.page << 16 | (v & 0xffff) } else { v };
                match tag {
                    0 => usages.push((usage(udata(d)), n)),
                    1 => usage_min = udata(d),
                    2 => {
                        let max = udata(d);
                        let mut u = usage_min;
                        while u <= max && usages.len() < MOST_USAGES {
                            usages.push((usage(u), n));
                            u += 1;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let mut dev = Device {
        fields,
        numbered,
        keys: [0; KEY_BITS],
        rel: 0,
        abs: 0,
        ranges: Vec::new(),
        down: [0; KEY_BITS],
        last_abs: [0; 64],
    };
    for f in &dev.fields {
        for &(kind, code) in &f.maps {
            match kind {
                EV_KEY => set(&mut dev.keys, code, true),
                EV_REL => {
                    dev.rel |= 1 << code;
                    if code == REL_WHEEL_HI_RES {
                        dev.rel |= 1 << REL_WHEEL;
                    }
                    if code == REL_HWHEEL_HI_RES {
                        dev.rel |= 1 << REL_HWHEEL;
                    }
                }
                EV_ABS => {
                    if dev.abs & 1 << code == 0 {
                        dev.ranges.push((code, f.min, f.max));
                    }
                    dev.abs |= 1 << code;
                }
                _ => {}
            }
        }
    }
    dev.ranges.sort_by_key(|r| r.0);
    Ok(dev)
}

/// The bits of a field's value `n` in the report.
fn extract(data: &[u8], offset: u32, size: u32) -> u32 {
    let mut v: u64 = 0;
    for b in 0..size {
        let at = offset + b;
        let byte = data.get(at as usize / 8).copied().unwrap_or(0);
        v |= ((byte >> (at % 8)) as u64 & 1) << b;
    }
    v as u32
}

fn signed(v: u32, size: u32) -> i32 {
    if size == 0 || size >= 32 { v as i32 } else { ((v << (32 - size)) as i32) >> (32 - size) }
}

impl Device {
    /// What evdev says this device is.
    pub fn identity(&self, vendor: u16, product: u16, version: u16) -> Identity {
        let has_keys = self.keys.iter().any(|b| *b != 0);
        let mut events = 1 << EV_SYN;
        if has_keys {
            events |= 1 << EV_KEY | 1 << EV_MSC;
        }
        if self.rel != 0 {
            events |= 1 << EV_REL;
        }
        if self.abs != 0 {
            events |= 1 << EV_ABS;
        }
        let mut ranges = [(0, 0); RANGES];
        for (r, (_, lo, hi)) in ranges.iter_mut().zip(&self.ranges) {
            *r = (*lo, *hi);
        }
        Identity {
            bus: BUS_USB,
            vendor,
            product,
            version,
            events,
            rel: self.rel,
            msc: if has_keys { 1 << MSC_SCAN } else { 0 },
            abs: self.abs,
            ranges,
        }
    }

    /// Whether it gives anything at all.
    pub fn useful(&self) -> bool {
        self.rel != 0 || self.abs != 0 || self.keys.iter().any(|b| *b != 0)
    }

    /// The input core's filter (input_get_disposition): a key that does not change, a relative
    /// move of 0 and an absolute value that is the last one are not passed on.
    fn emit(&mut self, out: &mut Vec<(u16, u16, i32)>, kind: u16, code: u16, value: i32) {
        match kind {
            EV_KEY => {
                if bit(&self.down, code) == (value != 0) {
                    return;
                }
                set(&mut self.down, code, value != 0);
            }
            EV_REL if value == 0 => return,
            EV_ABS => {
                if code < 64 && self.last_abs[code as usize] == value {
                    return;
                }
                if code < 64 {
                    self.last_abs[code as usize] = value;
                }
            }
            _ => {}
        }
        out.push((kind, code, value));
    }

    /// hid-input's hidinput_hid_event, for usage `i` of field `fi`.
    fn event(&mut self, out: &mut Vec<(u16, u16, i32)>, fi: usize, i: usize, value: i32) {
        let f = &self.fields[fi];
        let (kind, code) = f.maps[i];
        if kind == 0 {
            return;
        }
        let (flags, min, max, usage) = (f.flags, f.min, f.max, f.usages[i]);
        let old = f.values.get(i).copied();
        let relative = flags & RELATIVE != 0;
        if relative && kind == EV_REL && (code == REL_WHEEL_HI_RES || code == REL_HWHEEL_HI_RES) {
            // hidinput_handle_scroll: one click is 120.
            if value == 0 {
                return;
            }
            let low = if code == REL_WHEEL_HI_RES { REL_WHEEL } else { REL_HWHEEL };
            let high = value * 120;
            let f = &mut self.fields[fi];
            f.wheel[i] += high;
            let clicks = f.wheel[i] / 120;
            f.wheel[i] -= clicks * 120;
            self.emit(out, EV_REL, low, clicks);
            self.emit(out, EV_REL, code, high);
            return;
        }
        let mut value = value;
        if flags & VARIABLE != 0 && min < max {
            if flags & NULL_STATE != 0 && (value < min || value > max) {
                return;
            }
            value = value.clamp(min, max);
        }
        // Absolute data that did not change says nothing.
        if !relative && flags & VARIABLE != 0 && old == Some(value) {
            return;
        }
        if kind == EV_KEY && (!bit(&self.down, code)) as i32 == value {
            self.emit(out, EV_MSC, MSC_SCAN, usage as i32);
        }
        self.emit(out, kind, code, value);
        if relative && kind == EV_KEY && value != 0 {
            out.push((EV_SYN, 0, 0));
            self.emit(out, kind, code, 0);
        }
    }

    /// One input report (with its ID first, if the device numbers them): its events, the last a
    /// SYN_REPORT, or none if it said nothing new.
    pub fn report(&mut self, data: &[u8]) -> Vec<(u16, u16, i32)> {
        let mut out = Vec::new();
        let (id, data) = if self.numbered {
            match data.split_first() {
                Some((id, rest)) => (*id, rest),
                None => return out,
            }
        } else {
            (0, data)
        };
        // Every field's new values first (hid_input_fetch_field); an array that says
        // ErrorRollOver is left as it was.
        let mut new: Vec<Option<Vec<i32>>> = Vec::with_capacity(self.fields.len());
        for f in &self.fields {
            if f.id != id {
                new.push(None);
                continue;
            }
            let mut values = Vec::with_capacity(f.count as usize);
            let mut ignored = false;
            for n in 0..f.count {
                let raw = extract(data, f.offset + n * f.size, f.size);
                let v = if f.min < 0 { signed(raw, f.size) } else { raw as i32 };
                if f.flags & VARIABLE == 0 && valid(f, v) && f.usages[(v - f.min) as usize] == ERROR_ROLL_OVER {
                    ignored = true;
                    break;
                }
                values.push(v);
            }
            new.push((!ignored).then_some(values));
        }
        // The variable fields' usages, in order, then the arrays (hid_report_process_ordering).
        for fi in 0..self.fields.len() {
            let Some(values) = new[fi].as_ref() else { continue };
            if self.fields[fi].flags & VARIABLE == 0 {
                continue;
            }
            let values = values.clone();
            for (i, v) in values.iter().enumerate() {
                self.event(&mut out, fi, i, *v);
            }
            self.fields[fi].values = values;
        }
        for fi in 0..self.fields.len() {
            let Some(values) = new[fi].take() else { continue };
            if self.fields[fi].flags & VARIABLE != 0 {
                continue;
            }
            // hid_input_array_field: what went, then what came, value by value.
            let old = core::mem::take(&mut self.fields[fi].values);
            let min = self.fields[fi].min;
            for n in 0..values.len() {
                if n < old.len() && valid(&self.fields[fi], old[n]) && !values.contains(&old[n]) {
                    self.event(&mut out, fi, (old[n] - min) as usize, 0);
                }
                if valid(&self.fields[fi], values[n]) && !old.contains(&values[n]) {
                    self.event(&mut out, fi, (values[n] - min) as usize, 1);
                }
            }
            self.fields[fi].values = values;
        }
        if !out.is_empty() {
            out.push((EV_SYN, 0, 0));
        }
        out
    }
}

/// hid_array_value_is_valid.
fn valid(f: &Field, v: i32) -> bool {
    v >= f.min && v <= f.max && ((v as i64 - f.min as i64) as usize) < f.usages.len()
}
