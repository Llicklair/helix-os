// How an input driver and the kernel talk (hito N12; docs/ampliacion.md, D5): helix-user's
// `virtio-input` and `xhci`, and the kernel, which keeps what they say as /dev/input/eventN
// (input.rs). Both sides include this one file. A message is 64 bytes at most: a header of 8
// bytes, then what it carries.
//
// The header: byte 0, how many events follow; byte 1, what the message is (`kind`); byte 2,
// which of its driver's devices it is about; byte 3, a part (KEYS). virtio-input has one device
// and sends only events, with bytes 1 to 7 at 0, as it did in N12. `xhci` has several, and says
// what each is before its first event (NAME, KEYS, then HELLO) and when it goes (GONE).

pub const HEADER: usize = 8;
/// An event as a driver gives it: its type and code (u16 each) and its value (i32),
/// little-endian, as virtio-input gives them; the kernel adds the time.
pub const EVENT: usize = 8;
/// The most events in one message.
pub const MOST_EVENTS: usize = 7;
/// The most bytes of a name in one NAME message.
pub const NAME_MOST: usize = 64 - HEADER;
/// The bits of the keys and buttons a device has: KEY_MAX is 0x2ff, as Linux's.
pub const KEY_BITS: usize = 96;
/// The bits of the keys in one KEYS message: two make all of them.
pub const KEYS_PART: usize = KEY_BITS / 2;
/// The absolute axes whose range HELLO says: the first ones the device has, in order.
pub const RANGES: usize = 4;

pub mod kind {
    pub const EVENTS: u8 = 0;
    pub const NAME: u8 = 1;
    pub const KEYS: u8 = 2;
    pub const HELLO: u8 = 3;
    pub const GONE: u8 = 4;
}

/// What the driver is started with, as its argument.
pub mod start {
    /// Touch the first byte after its device's registers, which is nobody's: it must be
    /// stopped there (as N5.1).
    pub const ROGUE: u64 = 1 << 61;
}

/// What a device is, as evdev says it: EVIOCGID's four numbers, EVIOCGBIT's bits (the keys'
/// come in KEYS), and the range of its first absolute axes (EVIOCGABS).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Identity {
    pub bus: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
    /// EV_* bits.
    pub events: u32,
    /// REL_* bits (REL_MAX is 0x0f).
    pub rel: u16,
    /// MSC_* bits.
    pub msc: u8,
    /// ABS_* bits (ABS_MAX is 0x3f).
    pub abs: u64,
    /// The least and the most value of the first RANGES axes in `abs`, in order.
    pub ranges: [(i32, i32); RANGES],
}

impl Identity {
    /// The range of absolute axis `code`, if it has it among the first RANGES.
    pub fn range(&self, code: u16) -> Option<(i32, i32)> {
        if code >= 64 || self.abs & 1 << code == 0 {
            return None;
        }
        let k = (self.abs & ((1u64 << code) - 1)).count_ones() as usize;
        self.ranges.get(k).copied()
    }
}

fn header(kind: u8, device: u8, part: u8) -> [u8; 64] {
    let mut m = [0u8; 64];
    m[1] = kind;
    m[2] = device;
    m[3] = part;
    m
}

/// HELLO for `device`: 56 bytes.
pub fn hello(device: u8, id: &Identity) -> [u8; 64] {
    let mut m = header(kind::HELLO, device, 0);
    let d = &mut m[HEADER..];
    for (i, v) in [id.bus, id.vendor, id.product, id.version].iter().enumerate() {
        d[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
    }
    d[8..12].copy_from_slice(&id.events.to_le_bytes());
    d[12..14].copy_from_slice(&id.rel.to_le_bytes());
    d[14] = id.msc;
    d[16..24].copy_from_slice(&id.abs.to_le_bytes());
    for (k, (lo, hi)) in id.ranges.iter().enumerate() {
        d[24 + k * 8..28 + k * 8].copy_from_slice(&lo.to_le_bytes());
        d[28 + k * 8..32 + k * 8].copy_from_slice(&hi.to_le_bytes());
    }
    m
}

pub fn read_hello(m: &[u8]) -> Option<Identity> {
    if m.len() < 64 || m[1] != kind::HELLO {
        return None;
    }
    let d = &m[HEADER..];
    let u16_at = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
    let i32_at = |i: usize| i32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    let mut ranges = [(0, 0); RANGES];
    for (k, r) in ranges.iter_mut().enumerate() {
        *r = (i32_at(24 + k * 8), i32_at(28 + k * 8));
    }
    Some(Identity {
        bus: u16_at(0),
        vendor: u16_at(2),
        product: u16_at(4),
        version: u16_at(6),
        events: u32::from_le_bytes([d[8], d[9], d[10], d[11]]),
        rel: u16_at(12),
        msc: d[14],
        abs: u64::from_le_bytes(d[16..24].try_into().unwrap()),
        ranges,
    })
}

/// NAME for `device`: its first NAME_MOST bytes; the message's length says how many.
pub fn name(device: u8, name: &[u8]) -> ([u8; 64], usize) {
    let mut m = header(kind::NAME, device, 0);
    let n = name.len().min(NAME_MOST);
    m[HEADER..HEADER + n].copy_from_slice(&name[..n]);
    (m, HEADER + n)
}

/// KEYS for `device`: part `part` (0 or 1) of its KEY_BITS bytes.
pub fn keys(device: u8, part: u8, bits: &[u8; KEY_BITS]) -> [u8; 64] {
    let mut m = header(kind::KEYS, device, part);
    let at = part as usize * KEYS_PART;
    m[HEADER..HEADER + KEYS_PART].copy_from_slice(&bits[at..at + KEYS_PART]);
    m
}

pub fn gone(device: u8) -> [u8; 8] {
    let m = header(kind::GONE, device, 0);
    m[..8].try_into().unwrap()
}

/// EVENTS for `device`: `n` events (at most MOST_EVENTS) already in bytes HEADER on.
pub fn events_header(m: &mut [u8; 64], device: u8, n: usize) {
    m[0] = n as u8;
    m[1] = kind::EVENTS;
    m[2] = device;
}
