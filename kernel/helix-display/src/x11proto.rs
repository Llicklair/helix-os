//! The X11 protocol (docs/ampliacion.md, X1), as much of it as a window manager needs, written
//! here from the protocol's specification (X Window System Protocol, X Consortium Standard,
//! version 11, release 6.9): how the bytes go, little-endian ('l'), on the connection Xwayland
//! opens for its window manager (`-wm FD`). The connection setup and its answer; the requests
//! (CreateWindow, ChangeWindowAttributes, MapWindow, ConfigureWindow, InternAtom,
//! ChangeProperty, GetProperty, SetSelectionOwner, SendEvent, SetInputFocus,
//! KillClient); what comes back (replies, errors and events); and the properties of ICCCM and
//! EWMH it reads. No system calls: xwm.rs does those.

/// What every message from the server begins with: 0 an error, 1 a reply, else an event.
pub const ERROR: u8 = 0;
pub const REPLY: u8 = 1;

// Events (the code, without the 0x80 of one sent with SendEvent).
pub const FOCUS_IN: u8 = 9;
pub const FOCUS_OUT: u8 = 10;
pub const CREATE_NOTIFY: u8 = 16;
pub const DESTROY_NOTIFY: u8 = 17;
pub const UNMAP_NOTIFY: u8 = 18;
pub const MAP_NOTIFY: u8 = 19;
pub const MAP_REQUEST: u8 = 20;
pub const REPARENT_NOTIFY: u8 = 21;
pub const CONFIGURE_NOTIFY: u8 = 22;
pub const CONFIGURE_REQUEST: u8 = 23;
pub const PROPERTY_NOTIFY: u8 = 28;
pub const SELECTION_CLEAR: u8 = 29;
pub const CLIENT_MESSAGE: u8 = 33;
pub const GENERIC_EVENT: u8 = 35;

// Event masks.
pub const STRUCTURE_NOTIFY: u32 = 1 << 17;
pub const SUBSTRUCTURE_NOTIFY: u32 = 1 << 19;
pub const SUBSTRUCTURE_REDIRECT: u32 = 1 << 20;
pub const FOCUS_CHANGE: u32 = 1 << 21;
pub const PROPERTY_CHANGE: u32 = 1 << 22;

// Window attributes (CreateWindow, ChangeWindowAttributes): the bits of the value mask.
pub const CW_OVERRIDE_REDIRECT: u32 = 0x200;
pub const CW_EVENT_MASK: u32 = 0x800;

// ConfigureWindow's value mask.
pub const CONFIG_X: u16 = 0x1;
pub const CONFIG_Y: u16 = 0x2;
pub const CONFIG_WIDTH: u16 = 0x4;
pub const CONFIG_HEIGHT: u16 = 0x8;
pub const CONFIG_BORDER: u16 = 0x10;

/// The predefined atoms this uses (the protocol's appendix B).
pub const ATOM: u32 = 4;
pub const WINDOW: u32 = 33;
pub const WM_HINTS: u32 = 35;
pub const WM_NAME: u32 = 39;
pub const WM_NORMAL_HINTS: u32 = 40;
pub const WM_CLASS: u32 = 67;
pub const WM_TRANSIENT_FOR: u32 = 68;
pub const WM_COMMAND: u32 = 34;

/// InputOnly, for CreateWindow's class.
pub const INPUT_ONLY: u16 = 2;
/// SetInputFocus's revert-to: PointerRoot.
pub const REVERT_POINTER_ROOT: u8 = 1;
/// The window None.
pub const NONE: u32 = 0;

/// What the server said about itself when the connection was set up: what a window manager needs.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Setup {
    pub resource_base: u32,
    pub resource_mask: u32,
    pub root: u32,
    pub root_visual: u32,
    pub root_depth: u8,
    pub width: u16,
    pub height: u16,
    pub vendor: String,
}

fn pad(n: usize) -> usize {
    (4 - n % 4) % 4
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn i16_at(b: &[u8], at: usize) -> i16 {
    u16_at(b, at) as i16
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The connection setup: little-endian, protocol 11.0, no authorization (Xwayland's own
/// connection for its window manager needs none).
pub fn setup_request() -> Vec<u8> {
    let mut b = vec![b'l', 0];
    b.extend_from_slice(&11u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&[0; 6]);
    b
}

/// The answer to the setup, once all of it is in `b`: the setup and how many bytes it took; None
/// if more has to come; an error if the server refused.
pub fn parse_setup(b: &[u8]) -> Result<Option<(Setup, usize)>, String> {
    if b.len() < 8 {
        return Ok(None);
    }
    let total = 8 + u16_at(b, 6) as usize * 4;
    if b.len() < total {
        return Ok(None);
    }
    if b[0] != 1 {
        let n = (b[1] as usize).min(total - 8);
        return Err(format!("the server refused the connection: {}", String::from_utf8_lossy(&b[8..8 + n])));
    }
    let d = &b[8..total];
    if d.len() < 32 {
        return Err("a setup too short".into());
    }
    let vendor_len = u16_at(d, 16) as usize;
    let screens = d[20];
    let formats = d[21] as usize;
    let at = 32 + vendor_len + pad(vendor_len) + 8 * formats;
    if screens == 0 || d.len() < at + 40 {
        return Err("a setup with no screen".into());
    }
    let s = &d[at..];
    Ok(Some((
        Setup {
            resource_base: u32_at(d, 4),
            resource_mask: u32_at(d, 8),
            root: u32_at(s, 0),
            root_visual: u32_at(s, 32),
            root_depth: s[38],
            width: u16_at(s, 20),
            height: u16_at(s, 22),
            vendor: String::from_utf8_lossy(&d[32..32 + vendor_len]).into_owned(),
        },
        total,
    )))
}

/// How long the message at the start of `b` is, once its header is there: 32 bytes, and a reply's
/// or a generic event's more after them.
pub fn message_len(b: &[u8]) -> Option<usize> {
    if b.len() < 32 {
        return None;
    }
    let extra = if b[0] == REPLY || b[0] & 0x7f == GENERIC_EVENT { u32_at(b, 4) as usize * 4 } else { 0 };
    Some(32 + extra)
}

/// A request being written: its opcode, the byte after it, and its words.
pub struct Request {
    bytes: Vec<u8>,
}

impl Request {
    pub fn new(opcode: u8, data: u8) -> Request {
        Request { bytes: vec![opcode, data, 0, 0] }
    }
    pub fn u8(mut self, v: u8) -> Request {
        self.bytes.push(v);
        self
    }
    pub fn u16(mut self, v: u16) -> Request {
        self.bytes.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn i16(self, v: i16) -> Request {
        self.u16(v as u16)
    }
    pub fn u32(mut self, v: u32) -> Request {
        self.bytes.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn raw(mut self, data: &[u8]) -> Request {
        self.bytes.extend_from_slice(data);
        self
    }
    /// Pads to four bytes, and writes the length (in words) into the header.
    pub fn done(mut self) -> Vec<u8> {
        self.bytes.resize(self.bytes.len() + pad(self.bytes.len()), 0);
        let words = (self.bytes.len() / 4) as u16;
        self.bytes[2..4].copy_from_slice(&words.to_le_bytes());
        self.bytes
    }
}

/// A list of values with its mask: each value once, in the order of its bit.
fn values(mut list: Vec<(u32, u32)>) -> (u32, Vec<u8>) {
    list.sort_by_key(|&(bit, _)| bit);
    list.dedup_by_key(|&mut (bit, _)| bit);
    let mask = list.iter().fold(0, |m, &(bit, _)| m | bit);
    (mask, list.iter().flat_map(|&(_, v)| v.to_le_bytes()).collect())
}

pub fn create_window(
    window: u32,
    parent: u32,
    rect: (i16, i16, u16, u16),
    class: u16,
    attributes: Vec<(u32, u32)>,
) -> Vec<u8> {
    let (mask, v) = values(attributes);
    Request::new(1, 0)
        .u32(window)
        .u32(parent)
        .i16(rect.0)
        .i16(rect.1)
        .u16(rect.2)
        .u16(rect.3)
        .u16(0)
        .u16(class)
        .u32(0)
        .u32(mask)
        .raw(&v)
        .done()
}

pub fn change_window_attributes(window: u32, attributes: Vec<(u32, u32)>) -> Vec<u8> {
    let (mask, v) = values(attributes);
    Request::new(2, 0).u32(window).u32(mask).raw(&v).done()
}

pub fn map_window(window: u32) -> Vec<u8> {
    Request::new(8, 0).u32(window).done()
}

/// ConfigureWindow: `list` as (bit of the mask, value); x and y are signed, the rest not.
pub fn configure_window(window: u32, list: Vec<(u16, u32)>) -> Vec<u8> {
    let (mask, v) = values(list.into_iter().map(|(bit, v)| (bit as u32, v)).collect());
    Request::new(12, 0).u32(window).u16(mask as u16).u16(0).raw(&v).done()
}

pub fn intern_atom(name: &str, only_if_exists: bool) -> Vec<u8> {
    Request::new(16, only_if_exists as u8).u16(name.len() as u16).u16(0).raw(name.as_bytes()).done()
}

/// ChangeProperty, Replace, of `data` in units of `format` bits (8, 16 or 32).
pub fn change_property(window: u32, property: u32, kind: u32, format: u8, data: &[u8]) -> Vec<u8> {
    let units = data.len() / (format as usize / 8).max(1);
    Request::new(18, 0).u32(window).u32(property).u32(kind).u8(format).raw(&[0; 3]).u32(units as u32).raw(data).done()
}

/// ChangeProperty of 32-bit values.
pub fn change_property32(window: u32, property: u32, kind: u32, words: &[u32]) -> Vec<u8> {
    let data: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    change_property(window, property, kind, 32, &data)
}

/// GetProperty of any type, not deleting it, its first `words` 32-bit words.
pub fn get_property(window: u32, property: u32, words: u32) -> Vec<u8> {
    Request::new(20, 0).u32(window).u32(property).u32(0).u32(0).u32(words).done()
}

pub fn set_selection_owner(owner: u32, selection: u32, time: u32) -> Vec<u8> {
    Request::new(22, 0).u32(owner).u32(selection).u32(time).done()
}

/// SendEvent of `event` (32 bytes) to `destination`, to the clients selecting `mask` (0: to the
/// window's owner), without propagation.
pub fn send_event(destination: u32, mask: u32, event: &[u8; 32]) -> Vec<u8> {
    Request::new(25, 0).u32(destination).u32(mask).raw(event).done()
}

pub fn set_input_focus(focus: u32, revert: u8, time: u32) -> Vec<u8> {
    Request::new(42, revert).u32(focus).u32(time).done()
}

pub fn kill_client(resource: u32) -> Vec<u8> {
    Request::new(113, 0).u32(resource).done()
}

/// QueryExtension: whether the server has the extension `name`, and its major opcode.
pub fn query_extension(name: &str) -> Vec<u8> {
    Request::new(98, 0).u16(name.len() as u16).u16(0).raw(name.as_bytes()).done()
}

/// QueryExtension's reply: the extension's major opcode, if the server has it.
pub fn extension_of(reply: &[u8]) -> Option<u8> {
    (reply.len() >= 10 && reply[8] != 0).then_some(reply[9])
}

/// The Composite extension's QueryVersion (its minor opcode 0), saying 0.4.
pub fn composite_query_version(major: u8) -> Vec<u8> {
    Request::new(major, 0).u32(0).u32(4).done()
}

/// Composite's RedirectSubwindows (its minor opcode 2), Manual (1): Xwayland makes a wl_surface
/// only for the windows redirected so, as Weston's and wlroots' window managers ask.
pub fn composite_redirect_subwindows(major: u8, window: u32) -> Vec<u8> {
    Request::new(major, 2).u32(window).u8(1).raw(&[0; 3]).done()
}

/// A ClientMessage event of five 32-bit words, to send.
pub fn client_message(window: u32, kind: u32, data: [u32; 5]) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[0] = CLIENT_MESSAGE;
    e[1] = 32;
    e[4..8].copy_from_slice(&window.to_le_bytes());
    e[8..12].copy_from_slice(&kind.to_le_bytes());
    for (i, w) in data.iter().enumerate() {
        e[12 + 4 * i..16 + 4 * i].copy_from_slice(&w.to_le_bytes());
    }
    e
}

/// A ConfigureNotify event to send (the synthetic one of ICCCM 4.1.5): where the window is, in
/// the root's coordinates.
pub fn configure_notify(window: u32, rect: (i16, i16, u16, u16)) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[0] = CONFIGURE_NOTIFY;
    e[4..8].copy_from_slice(&window.to_le_bytes());
    e[8..12].copy_from_slice(&window.to_le_bytes());
    e[16..18].copy_from_slice(&rect.0.to_le_bytes());
    e[18..20].copy_from_slice(&rect.1.to_le_bytes());
    e[20..22].copy_from_slice(&rect.2.to_le_bytes());
    e[22..24].copy_from_slice(&rect.3.to_le_bytes());
    e
}

/// An event a window manager looks at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Create {
        parent: u32,
        window: u32,
        rect: (i16, i16, u16, u16),
        override_redirect: bool,
    },
    Destroy {
        window: u32,
    },
    Unmap {
        event: u32,
        window: u32,
    },
    Map {
        event: u32,
        window: u32,
        override_redirect: bool,
    },
    MapRequest {
        parent: u32,
        window: u32,
    },
    Reparent {
        window: u32,
        parent: u32,
        rect: (i16, i16),
        override_redirect: bool,
    },
    Configure {
        event: u32,
        window: u32,
        rect: (i16, i16, u16, u16),
        override_redirect: bool,
    },
    ConfigureRequest {
        parent: u32,
        window: u32,
        rect: (i16, i16, u16, u16),
        mask: u16,
    },
    Property {
        window: u32,
        atom: u32,
        deleted: bool,
    },
    SelectionClear {
        owner: u32,
        selection: u32,
    },
    ClientMessage {
        window: u32,
        kind: u32,
        format: u8,
        data: [u32; 5],
    },
    Focus {
        window: u32,
        inn: bool,
        mode: u8,
    },
    /// Any other, by its code.
    Other(u8),
}

/// What came from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// A reply: its sequence number and all its bytes (the 32 of the header and the rest).
    Reply {
        seq: u16,
        bytes: Vec<u8>,
    },
    Error {
        seq: u16,
        code: u8,
        value: u32,
        major: u8,
    },
    Event {
        seq: u16,
        sent: bool,
        event: Event,
    },
}

/// One whole message (as long as `message_len` says).
pub fn parse_message(b: &[u8]) -> Message {
    let seq = u16_at(b, 2);
    match b[0] {
        ERROR => Message::Error { seq, code: b[1], value: u32_at(b, 4), major: b[10] },
        REPLY => Message::Reply { seq, bytes: b.to_vec() },
        code => {
            let sent = code & 0x80 != 0;
            let rect = |at: usize| (i16_at(b, at), i16_at(b, at + 2), u16_at(b, at + 4), u16_at(b, at + 6));
            let event = match code & 0x7f {
                CREATE_NOTIFY => Event::Create {
                    parent: u32_at(b, 4),
                    window: u32_at(b, 8),
                    rect: rect(12),
                    override_redirect: b[22] != 0,
                },
                DESTROY_NOTIFY => Event::Destroy { window: u32_at(b, 8) },
                UNMAP_NOTIFY => Event::Unmap { event: u32_at(b, 4), window: u32_at(b, 8) },
                MAP_NOTIFY => Event::Map { event: u32_at(b, 4), window: u32_at(b, 8), override_redirect: b[12] != 0 },
                MAP_REQUEST => Event::MapRequest { parent: u32_at(b, 4), window: u32_at(b, 8) },
                REPARENT_NOTIFY => Event::Reparent {
                    window: u32_at(b, 8),
                    parent: u32_at(b, 12),
                    rect: (i16_at(b, 16), i16_at(b, 18)),
                    override_redirect: b[20] != 0,
                },
                CONFIGURE_NOTIFY => Event::Configure {
                    event: u32_at(b, 4),
                    window: u32_at(b, 8),
                    rect: rect(16),
                    override_redirect: b[26] != 0,
                },
                CONFIGURE_REQUEST => Event::ConfigureRequest {
                    parent: u32_at(b, 4),
                    window: u32_at(b, 8),
                    rect: rect(16),
                    mask: u16_at(b, 26),
                },
                PROPERTY_NOTIFY => Event::Property { window: u32_at(b, 4), atom: u32_at(b, 8), deleted: b[16] == 1 },
                SELECTION_CLEAR => Event::SelectionClear { owner: u32_at(b, 8), selection: u32_at(b, 12) },
                CLIENT_MESSAGE => {
                    let mut data = [0u32; 5];
                    for (i, w) in data.iter_mut().enumerate() {
                        *w = u32_at(b, 12 + 4 * i);
                    }
                    Event::ClientMessage { window: u32_at(b, 4), kind: u32_at(b, 8), format: b[1], data }
                }
                FOCUS_IN | FOCUS_OUT => Event::Focus { window: u32_at(b, 4), inn: code & 0x7f == FOCUS_IN, mode: b[8] },
                other => Event::Other(other),
            };
            Message::Event { seq, sent, event }
        }
    }
}

/// InternAtom's reply: the atom.
pub fn atom_of(reply: &[u8]) -> u32 {
    if reply.len() >= 12 { u32_at(reply, 8) } else { 0 }
}

/// A property, as GetProperty gives it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Property {
    /// Its type (0: there is no such property).
    pub kind: u32,
    pub format: u8,
    pub value: Vec<u8>,
}

impl Property {
    /// Its 32-bit values (a list of atoms, windows or cardinals).
    pub fn words(&self) -> Vec<u32> {
        if self.format != 32 {
            return Vec::new();
        }
        self.value.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }
}

/// GetProperty's reply.
pub fn property_of(reply: &[u8]) -> Property {
    if reply.len() < 32 {
        return Property::default();
    }
    let format = reply[1];
    let kind = u32_at(reply, 8);
    let units = u32_at(reply, 16) as usize;
    let bytes = units * (format as usize / 8);
    let value = reply.get(32..32 + bytes).unwrap_or(&[]).to_vec();
    Property { kind, format, value }
}

/// A text property: UTF-8 as it is; STRING (and COMPOUND_TEXT, as far as it is ASCII) is
/// Latin-1. Up to the first NUL.
pub fn text_of(p: &Property, utf8: bool) -> String {
    let v = p.value.split(|&b| b == 0).next().unwrap_or(&[]);
    if utf8 { String::from_utf8_lossy(v).into_owned() } else { v.iter().map(|&b| b as char).collect() }
}

/// WM_CLASS: its instance and its class (two strings, each ending with a NUL).
pub fn class_of(p: &Property) -> (String, String) {
    let mut parts = p.value.split(|&b| b == 0).map(|s| s.iter().map(|&b| b as char).collect::<String>());
    let instance = parts.next().unwrap_or_default();
    let class = parts.next().unwrap_or_default();
    (instance, class)
}

/// WM_HINTS: whether the window wants the keyboard (its input field, if its flags say it).
pub fn input_hint(p: &Property) -> Option<bool> {
    let w = p.words();
    if w.len() >= 2 && w[0] & 1 != 0 { Some(w[1] != 0) } else { None }
}

/// WM_NORMAL_HINTS: the smallest and largest size, if it says them (PMinSize, PMaxSize).
pub fn size_hints(p: &Property) -> (Option<(i32, i32)>, Option<(i32, i32)>) {
    let w = p.words();
    if w.len() < 9 {
        return (None, None);
    }
    let min = (w[0] & 16 != 0).then_some((w[5] as i32, w[6] as i32));
    let max = (w[0] & 32 != 0).then_some((w[7] as i32, w[8] as i32));
    (min, max)
}

/// _MOTIF_WM_HINTS: whether the window wants a frame (MWM_HINTS_DECORATIONS and its value).
pub fn wants_frame(p: &Property) -> bool {
    let w = p.words();
    !(w.len() >= 3 && w[0] & 2 != 0 && w[2] == 0)
}

/// WL_SURFACE_SERIAL: Xwayland's 64-bit serial of the window's wl_surface (low word first).
pub fn serial_of(p: &Property) -> Option<u64> {
    let w = p.words();
    (w.len() >= 2).then(|| w[0] as u64 | (w[1] as u64) << 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARDINAL: u32 = 6;
    const STRING: u32 = 31;

    #[test]
    fn requests_are_whole_words() {
        let b = intern_atom("WM_S0", false);
        // 8 bytes of header, 5 of the name, 3 of padding: 4 words.
        assert_eq!(b, vec![16, 0, 4, 0, 5, 0, 0, 0, b'W', b'M', b'_', b'S', b'0', 0, 0, 0]);
        assert_eq!(map_window(0x200001), vec![8, 0, 2, 0, 1, 0, 0x20, 0]);
        assert_eq!(set_input_focus(0x400003, 1, 0), vec![42, 1, 3, 0, 3, 0, 0x40, 0, 0, 0, 0, 0]);
        assert_eq!(kill_client(7), vec![113, 0, 2, 0, 7, 0, 0, 0]);
        assert_eq!(setup_request(), vec![b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let q = query_extension("Composite");
        assert_eq!(&q[..8], &[98, 0, 5, 0, 9, 0, 0, 0]);
        assert_eq!(&q[8..17], b"Composite");
        assert_eq!(composite_redirect_subwindows(142, 0x3f6), vec![142, 2, 3, 0, 0xf6, 3, 0, 0, 1, 0, 0, 0]);
        assert_eq!(composite_query_version(142), vec![142, 0, 3, 0, 0, 0, 0, 0, 4, 0, 0, 0]);
        let mut r = vec![0u8; 32];
        r[0] = REPLY;
        assert_eq!(extension_of(&r), None);
        r[8] = 1;
        r[9] = 142;
        assert_eq!(extension_of(&r), Some(142));
    }

    #[test]
    fn values_go_in_the_order_of_their_bits() {
        // Given out of order, and twice: once each, by bit.
        let b =
            configure_window(9, vec![(CONFIG_HEIGHT, 300), (CONFIG_X, (-5i32) as u32), (CONFIG_Y, 40), (CONFIG_X, 1)]);
        assert_eq!(&b[..12], &[12, 0, 6, 0, 9, 0, 0, 0, 0x0b, 0, 0, 0]);
        let words: Vec<u32> = b[12..].chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(words, vec![(-5i32) as u32, 40, 300]);
        let c = change_window_attributes(1, vec![(CW_EVENT_MASK, SUBSTRUCTURE_REDIRECT), (CW_OVERRIDE_REDIRECT, 1)]);
        assert_eq!(c.len(), 20);
        assert_eq!(u32_at(&c, 8), CW_OVERRIDE_REDIRECT | CW_EVENT_MASK);
        assert_eq!(u32_at(&c, 12), 1);
        assert_eq!(u32_at(&c, 16), SUBSTRUCTURE_REDIRECT);
        let w = create_window(0x200001, 0x223, (-100, -100, 1, 1), INPUT_ONLY, vec![(CW_OVERRIDE_REDIRECT, 1)]);
        assert_eq!(w.len(), 36);
        assert_eq!(u16_at(&w, 2), 9);
        assert_eq!(i16_at(&w, 12), -100);
        assert_eq!(u16_at(&w, 22), INPUT_ONLY);
    }

    #[test]
    fn properties_and_events_to_send() {
        let p = change_property(5, WM_NAME, STRING, 8, b"helix");
        // 24 bytes of header, 5 of text, 3 of padding.
        assert_eq!(p.len(), 32);
        assert_eq!(u16_at(&p, 2), 8);
        assert_eq!(p[16], 8);
        assert_eq!(u32_at(&p, 20), 5);
        let q = change_property32(5, 300, ATOM, &[1, 2, 3]);
        assert_eq!(u32_at(&q, 20), 3);
        assert_eq!(q.len(), 36);
        let m = client_message(0x200008, 301, [302, 0, 0, 0, 0]);
        assert_eq!(m[0], CLIENT_MESSAGE);
        assert_eq!(m[1], 32);
        let s = send_event(0x200008, 0, &m);
        assert_eq!(s.len(), 44);
        assert_eq!(u16_at(&s, 2), 11);
        // What it sends comes back as it went.
        match parse_message(&m) {
            Message::Event { event: Event::ClientMessage { window, kind, format, data }, .. } => {
                assert_eq!((window, kind, format, data[0]), (0x200008, 301, 32, 302));
            }
            other => panic!("{other:?}"),
        }
        match parse_message(&configure_notify(0x200008, (32, 96, 484, 316))) {
            Message::Event { event: Event::Configure { window, rect, .. }, .. } => {
                assert_eq!((window, rect), (0x200008, (32, 96, 484, 316)));
            }
            other => panic!("{other:?}"),
        }
    }

    /// A setup answer as Xwayland 23.2 gives it, in its shape: the vendor, two formats, one
    /// screen.
    fn a_setup() -> Vec<u8> {
        let vendor = b"The X.Org Foundation";
        let mut d = Vec::new();
        d.extend_from_slice(&12302006u32.to_le_bytes());
        d.extend_from_slice(&0x200000u32.to_le_bytes());
        d.extend_from_slice(&0x1fffffu32.to_le_bytes());
        d.extend_from_slice(&256u32.to_le_bytes());
        d.extend_from_slice(&(vendor.len() as u16).to_le_bytes());
        d.extend_from_slice(&0xffffu16.to_le_bytes());
        d.extend_from_slice(&[1, 2, 0, 0, 32, 32, 8, 255, 0, 0, 0, 0]);
        d.extend_from_slice(vendor);
        d.extend_from_slice(&[1, 1, 32, 0, 0, 0, 0, 0, 24, 32, 32, 0, 0, 0, 0, 0]);
        let mut screen = vec![0u8; 40];
        screen[0..4].copy_from_slice(&0x3f6u32.to_le_bytes());
        screen[20..22].copy_from_slice(&1280u16.to_le_bytes());
        screen[22..24].copy_from_slice(&800u16.to_le_bytes());
        screen[32..36].copy_from_slice(&0x21u32.to_le_bytes());
        screen[38] = 24;
        d.extend_from_slice(&screen);
        let mut b = vec![1, 0, 11, 0, 0, 0];
        b.extend_from_slice(&((d.len() / 4) as u16).to_le_bytes());
        b.extend_from_slice(&d);
        b
    }

    #[test]
    fn the_setup() {
        let b = a_setup();
        assert_eq!(parse_setup(&b[..20]), Ok(None));
        let (s, used) = parse_setup(&b).unwrap().unwrap();
        assert_eq!(used, b.len());
        assert_eq!((s.resource_base, s.resource_mask, s.root, s.root_visual), (0x200000, 0x1fffff, 0x3f6, 0x21));
        assert_eq!((s.width, s.height, s.root_depth), (1280, 800, 24));
        assert_eq!(s.vendor, "The X.Org Foundation");
        let mut refused = vec![0, 6, 11, 0, 0, 0, 2, 0];
        refused.extend_from_slice(b"no way\0\0");
        assert!(parse_setup(&refused).is_err());
    }

    #[test]
    fn messages_and_their_lengths() {
        let mut reply = vec![0u8; 32];
        reply[0] = REPLY;
        reply[1] = 8;
        reply[2..4].copy_from_slice(&7u16.to_le_bytes());
        reply[4..8].copy_from_slice(&2u32.to_le_bytes());
        reply[8..12].copy_from_slice(&STRING.to_le_bytes());
        reply[16..20].copy_from_slice(&5u32.to_le_bytes());
        reply.extend_from_slice(b"xterm\0\0\0");
        assert_eq!(message_len(&reply[..31]), None);
        assert_eq!(message_len(&reply), Some(40));
        let Message::Reply { seq, bytes } = parse_message(&reply) else { panic!() };
        assert_eq!(seq, 7);
        let p = property_of(&bytes);
        assert_eq!((p.kind, p.format), (STRING, 8));
        assert_eq!(text_of(&p, false), "xterm");
        // An error, and an event sent by a client (0x80).
        let mut e = [0u8; 32];
        e[1] = 3;
        e[2] = 9;
        e[4..8].copy_from_slice(&0x200001u32.to_le_bytes());
        e[10] = 12;
        assert_eq!(parse_message(&e), Message::Error { seq: 9, code: 3, value: 0x200001, major: 12 });
        let mut m = [0u8; 32];
        m[0] = MAP_REQUEST | 0x80;
        m[4..8].copy_from_slice(&0x3f6u32.to_le_bytes());
        m[8..12].copy_from_slice(&0x200008u32.to_le_bytes());
        assert_eq!(
            parse_message(&m),
            Message::Event { seq: 0, sent: true, event: Event::MapRequest { parent: 0x3f6, window: 0x200008 } }
        );
        let mut c = [0u8; 32];
        c[0] = CREATE_NOTIFY;
        c[4..8].copy_from_slice(&0x3f6u32.to_le_bytes());
        c[8..12].copy_from_slice(&0x400002u32.to_le_bytes());
        c[12..14].copy_from_slice(&(-3i16).to_le_bytes());
        c[16..18].copy_from_slice(&178u16.to_le_bytes());
        c[22] = 1;
        assert_eq!(
            parse_message(&c),
            Message::Event {
                seq: 0,
                sent: false,
                event: Event::Create {
                    parent: 0x3f6,
                    window: 0x400002,
                    rect: (-3, 0, 178, 0),
                    override_redirect: true
                }
            }
        );
        let mut g = [0u8; 32];
        g[0] = GENERIC_EVENT;
        g[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(message_len(&g), Some(44));
    }

    #[test]
    fn icccm_and_ewmh() {
        let words = |w: &[u32]| Property {
            kind: CARDINAL,
            format: 32,
            value: w.iter().flat_map(|x| x.to_le_bytes()).collect(),
        };
        let class = Property { kind: STRING, format: 8, value: b"xterm\0XTerm\0".to_vec() };
        assert_eq!(class_of(&class), ("xterm".into(), "XTerm".into()));
        assert_eq!(input_hint(&words(&[1, 1, 1])), Some(true));
        assert_eq!(input_hint(&words(&[1, 0])), Some(false));
        assert_eq!(input_hint(&words(&[0, 0])), None);
        let mut hints = vec![0u32; 18];
        hints[0] = 16 | 32;
        hints[5] = 100;
        hints[6] = 50;
        hints[7] = 800;
        hints[8] = 600;
        assert_eq!(size_hints(&words(&hints)), (Some((100, 50)), Some((800, 600))));
        hints[0] = 16;
        assert_eq!(size_hints(&words(&hints)), (Some((100, 50)), None));
        assert!(wants_frame(&Property::default()));
        assert!(!wants_frame(&words(&[2, 0, 0, 0, 0])));
        assert!(wants_frame(&words(&[2, 0, 1, 0, 0])));
        assert_eq!(serial_of(&words(&[5, 1])), Some(5 | 1 << 32));
        assert_eq!(serial_of(&words(&[5])), None);
        let latin = Property { kind: STRING, format: 8, value: vec![b'P', 0xe9, b'r', b'e', b'z', 0] };
        assert_eq!(text_of(&latin, false), "Pérez");
        let utf8 = Property { kind: 0, format: 8, value: "Pérez".as_bytes().to_vec() };
        assert_eq!(text_of(&utf8, true), "Pérez");
    }
}
