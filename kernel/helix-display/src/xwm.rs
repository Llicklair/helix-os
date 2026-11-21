//! The window manager of X11 (docs/ampliacion.md, X1): helix-display is the window manager of
//! every Xwayland that `helix-display x11` (x11run.rs) starts for a program, as Weston's xwm
//! is of its own. Each Xwayland comes with two connections, handed over on the control socket
//! (`xwayland :N`, the descriptors beside it): a Wayland one, which sees `xwayland_shell_v1`,
//! and the X11 one Xwayland made for its window manager (`-wm`). Here:
//!
//! - the window manager's side of X11: the setup, its atoms, the root's redirection, its own
//!   window for `_NET_SUPPORTING_WM_CHECK`, and `WM_S0` (Xwayland lets programs in after it);
//! - each X window that is a child of the root: its properties (ICCCM and EWMH), mapped when it
//!   asks, and joined to its wl_surface by their serial (`WL_SURFACE_SERIAL` and
//!   `xwayland_surface_v1.set_serial`, or the older `WL_SURFACE_ID`);
//! - a normal window becomes a window of wm.rs (its frame, title, focus, place and size, closing
//!   with `WM_DELETE_WINDOW`), and an override-redirect one a menu (`Role::Popup` without an
//!   xdg_popup) hanging from a normal window of its Xwayland, where X11 says it is;
//! - once a turn of the loop, what wm.rs wants is told to X11: places, sizes, states and the
//!   input focus.
//!
//! The bytes of X11 are x11proto.rs's.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;

use crate::surface::{Popup, Role};
use crate::wm::{self, Mode, Rect};
use crate::x11proto::{self as x, Event, Message, Property};
use crate::{Server, sys};

/// The most Xwaylands at once.
pub const MAX_SERVERS: usize = 16;

/// The atoms it uses, interned when it connects; their place in `Xconn::atoms`.
const NAMES: [&str; 26] = [
    "WM_PROTOCOLS",
    "WM_DELETE_WINDOW",
    "WM_TAKE_FOCUS",
    "WM_STATE",
    "WM_CHANGE_STATE",
    "WM_S0",
    "_NET_WM_CM_S0",
    "_NET_WM_NAME",
    "UTF8_STRING",
    "_NET_WM_WINDOW_TYPE",
    "_NET_WM_STATE",
    "_NET_WM_STATE_FULLSCREEN",
    "_NET_WM_STATE_MAXIMIZED_VERT",
    "_NET_WM_STATE_MAXIMIZED_HORZ",
    "_NET_WM_STATE_HIDDEN",
    "_NET_WM_STATE_FOCUSED",
    "_NET_ACTIVE_WINDOW",
    "_NET_SUPPORTED",
    "_NET_SUPPORTING_WM_CHECK",
    "_NET_WM_MOVERESIZE",
    "_MOTIF_WM_HINTS",
    "WL_SURFACE_ID",
    "WL_SURFACE_SERIAL",
    "_NET_WM_WINDOW_TYPE_NORMAL",
    "_NET_WM_WINDOW_TYPE_DIALOG",
    "_NET_WM_PID",
];
const WM_PROTOCOLS: usize = 0;
const WM_DELETE_WINDOW: usize = 1;
const WM_TAKE_FOCUS: usize = 2;
const WM_STATE: usize = 3;
const WM_CHANGE_STATE: usize = 4;
const WM_S0: usize = 5;
const NET_WM_CM_S0: usize = 6;
const NET_WM_NAME: usize = 7;
const UTF8_STRING: usize = 8;
const NET_WM_WINDOW_TYPE: usize = 9;
const NET_WM_STATE: usize = 10;
const STATE_FULLSCREEN: usize = 11;
const STATE_MAXIMIZED_VERT: usize = 12;
const STATE_MAXIMIZED_HORZ: usize = 13;
const STATE_HIDDEN: usize = 14;
const STATE_FOCUSED: usize = 15;
const NET_ACTIVE_WINDOW: usize = 16;
const NET_SUPPORTED: usize = 17;
const NET_SUPPORTING_WM_CHECK: usize = 18;
const NET_WM_MOVERESIZE: usize = 19;
const MOTIF_WM_HINTS: usize = 20;
const WL_SURFACE_ID: usize = 21;
const WL_SURFACE_SERIAL: usize = 22;

/// The properties of a window it reads, by their place in `NAMES` (or a predefined atom).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Prop {
    Name,
    NetName,
    Class,
    Protocols,
    Hints,
    NormalHints,
    TransientFor,
    Type,
    Motif,
    State,
    Serial,
    Command,
}

const ALL_PROPS: [Prop; 12] = [
    Prop::Name,
    Prop::NetName,
    Prop::Class,
    Prop::Protocols,
    Prop::Hints,
    Prop::NormalHints,
    Prop::TransientFor,
    Prop::Type,
    Prop::Motif,
    Prop::State,
    Prop::Serial,
    Prop::Command,
];

/// What a reply that comes is for.
#[derive(Clone, Copy, Debug)]
enum Ask {
    Atom(usize),
    /// QueryExtension of Composite.
    Composite,
    Prop(u32, Prop),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Hello,
    Atoms,
    Ready,
}

/// An X window, a child of the root.
#[derive(Default, Debug)]
struct Xwin {
    override_redirect: bool,
    /// Where X11 says it is (the root's coordinates are the screen's).
    geometry: (i32, i32, i32, i32),
    /// What it was last told (ConfigureWindow): place and size.
    told: (i32, i32, i32, i32),
    mapped: bool,
    title_icccm: Option<String>,
    title_net: Option<String>,
    instance: String,
    class: String,
    /// WM_COMMAND's program (`xev` has no WM_CLASS): its app id if there is no class.
    command: String,
    protocols: Vec<u32>,
    input: Option<bool>,
    min: Option<(i32, i32)>,
    max: Option<(i32, i32)>,
    transient_for: Option<u32>,
    frame: bool,
    states: Vec<u32>,
    serial: Option<u64>,
    surface_id: Option<u32>,
    /// Its wl_surface, once joined.
    surface: Option<u32>,
    /// Its window of wm.rs (a normal window).
    win: Option<u32>,
    /// The _NET_WM_STATE and WM_STATE last set on it.
    state_told: Option<(Vec<u32>, u32)>,
}

impl Xwin {
    fn title(&self) -> String {
        self.title_net.clone().or_else(|| self.title_icccm.clone()).unwrap_or_default()
    }

    /// Its app id: WM_CLASS's class (`XTerm`), else its instance, else WM_COMMAND's program;
    /// never the desktop's.
    fn app_id(&self) -> String {
        let app = [&self.class, &self.instance, &self.command]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default();
        if app == wm::DESKTOP { format!("x11-{app}") } else { app }
    }
}

/// One Xwayland: the window manager's connection to it, and its Wayland client.
pub struct Xconn {
    /// Its display (`:1`).
    pub display: String,
    /// Its Wayland connection, a client of `Server::clients`.
    pub client: usize,
    stream: UnixStream,
    input: Vec<u8>,
    out: Vec<u8>,
    stage: Stage,
    setup: x::Setup,
    seq: u16,
    pending: VecDeque<(u16, Ask)>,
    atoms: [u32; NAMES.len()],
    /// The Composite extension's major opcode.
    composite: Option<u8>,
    wm_window: u32,
    windows: HashMap<u32, Xwin>,
    /// Its wl_surfaces' serials (xwayland_surface_v1.set_serial).
    serials: HashMap<u32, u64>,
    /// The window it was last given the input focus to (None: no window of it has it).
    focus_told: Option<Option<u32>>,
    gone: bool,
    debug: bool,
}

impl Xconn {
    fn request(&mut self, bytes: Vec<u8>) -> u16 {
        self.seq = self.seq.wrapping_add(1);
        self.out.extend_from_slice(&bytes);
        self.seq
    }

    fn ask(&mut self, bytes: Vec<u8>, what: Ask) {
        let seq = self.request(bytes);
        self.pending.push_back((seq, what));
    }

    fn atom(&self, i: usize) -> u32 {
        self.atoms[i]
    }

    fn prop_atom(&self, p: Prop) -> u32 {
        match p {
            Prop::Name => x::WM_NAME,
            Prop::NetName => self.atom(NET_WM_NAME),
            Prop::Class => x::WM_CLASS,
            Prop::Protocols => self.atom(WM_PROTOCOLS),
            Prop::Hints => x::WM_HINTS,
            Prop::NormalHints => x::WM_NORMAL_HINTS,
            Prop::TransientFor => x::WM_TRANSIENT_FOR,
            Prop::Type => self.atom(NET_WM_WINDOW_TYPE),
            Prop::Motif => self.atom(MOTIF_WM_HINTS),
            Prop::State => self.atom(NET_WM_STATE),
            Prop::Serial => self.atom(WL_SURFACE_SERIAL),
            Prop::Command => x::WM_COMMAND,
        }
    }

    fn prop_of_atom(&self, atom: u32) -> Option<Prop> {
        ALL_PROPS.iter().copied().find(|&p| self.prop_atom(p) == atom && atom != 0)
    }

    fn fetch(&mut self, window: u32, props: &[Prop]) {
        for &p in props {
            let atom = self.prop_atom(p);
            if atom != 0 {
                self.ask(x::get_property(window, atom, 1024), Ask::Prop(window, p));
            }
        }
    }

    fn configure(&mut self, window: u32, list: Vec<(u16, u32)>) {
        self.request(x::configure_window(window, list));
    }

    fn say(&self, what: &str) {
        println!("helix-display: x11: {} {what}", self.display);
    }

    /// The window manager's own requests once its atoms are there: the root's redirection, its
    /// check window, what it supports, and the selections that say it is here.
    fn become_manager(&mut self) {
        let root = self.setup.root;
        self.wm_window = self.setup.resource_base | 1;
        let wmw = self.wm_window;
        // Xwayland gives a wl_surface only to the windows redirected by hand (Composite).
        match self.composite {
            Some(major) => {
                self.request(x::composite_query_version(major));
                self.request(x::composite_redirect_subwindows(major, root));
            }
            None => self.say("has no Composite: its windows get no surface"),
        }
        self.request(x::change_window_attributes(
            root,
            vec![(
                x::CW_EVENT_MASK,
                x::SUBSTRUCTURE_REDIRECT | x::SUBSTRUCTURE_NOTIFY | x::PROPERTY_CHANGE | x::FOCUS_CHANGE,
            )],
        ));
        self.request(x::create_window(
            wmw,
            root,
            (-100, -100, 1, 1),
            x::INPUT_ONLY,
            vec![(x::CW_OVERRIDE_REDIRECT, 1)],
        ));
        let check = self.atom(NET_SUPPORTING_WM_CHECK);
        self.request(x::change_property32(root, check, x::WINDOW, &[wmw]));
        self.request(x::change_property32(wmw, check, x::WINDOW, &[wmw]));
        let (name, utf8) = (self.atom(NET_WM_NAME), self.atom(UTF8_STRING));
        self.request(x::change_property(wmw, name, utf8, 8, b"helix-display"));
        let supported: Vec<u32> = [
            NET_WM_NAME,
            NET_WM_STATE,
            STATE_FULLSCREEN,
            STATE_MAXIMIZED_VERT,
            STATE_MAXIMIZED_HORZ,
            STATE_HIDDEN,
            STATE_FOCUSED,
            NET_ACTIVE_WINDOW,
            NET_SUPPORTING_WM_CHECK,
            NET_WM_MOVERESIZE,
            NET_WM_WINDOW_TYPE,
        ]
        .iter()
        .map(|&i| self.atom(i))
        .collect();
        let s = self.atom(NET_SUPPORTED);
        self.request(x::change_property32(root, s, x::ATOM, &supported));
        let a = self.atom(NET_ACTIVE_WINDOW);
        self.request(x::change_property32(root, a, x::WINDOW, &[x::NONE]));
        let (s0, cm) = (self.atom(WM_S0), self.atom(NET_WM_CM_S0));
        self.request(x::set_selection_owner(wmw, s0, 0));
        self.request(x::set_selection_owner(wmw, cm, 0));
        self.stage = Stage::Ready;
        self.say("ready");
    }

    /// Writes what waits to go, without blocking.
    fn flush(&mut self) {
        while !self.out.is_empty() {
            match self.stream.write(&self.out) {
                Ok(n) if n > 0 => {
                    self.out.drain(..n);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {
                    if self.out.len() > 4 << 20 {
                        self.gone = true;
                    }
                    return;
                }
                _ => {
                    self.gone = true;
                    return;
                }
            }
        }
    }
}

/// _NET_WM_MOVERESIZE's direction, as wm.rs's edges (8: a move).
fn moveresize_edges(direction: u32) -> Option<Option<u32>> {
    use wm::edge::{BOTTOM, LEFT, RIGHT, TOP};
    Some(Some(match direction {
        0 => TOP | LEFT,
        1 => TOP,
        2 => TOP | RIGHT,
        3 => RIGHT,
        4 => BOTTOM | RIGHT,
        5 => BOTTOM,
        6 => BOTTOM | LEFT,
        7 => LEFT,
        8 => return Some(None),
        _ => return None,
    }))
}

impl Server {
    /// The Wayland client `c` is one of an Xwayland's: it may see xwayland_shell_v1.
    pub(crate) fn x11_client(&self, c: usize) -> bool {
        self.x11.iter().flatten().any(|x| x.client == c)
    }

    /// The control connection's `xwayland :N`, with its two descriptors: the Wayland connection
    /// of that Xwayland, and its window manager's (`-wm`).
    pub(crate) fn x11_adopt(&mut self, display: &str, fds: Vec<RawFd>) -> Result<(), String> {
        let valid = display.len() <= 4
            && display.strip_prefix(':').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if fds.len() != 2 || !valid {
            for fd in fds {
                sys::close(fd);
            }
            return Err("xwayland takes a display (:N) and two descriptors".into());
        }
        if self.x11.iter().flatten().count() >= MAX_SERVERS {
            for fd in fds {
                sys::close(fd);
            }
            return Err("too many Xwaylands".into());
        }
        let wayland = unsafe { UnixStream::from_raw_fd(fds[0]) };
        let wm = unsafe { UnixStream::from_raw_fd(fds[1]) };
        let _ = wayland.set_nonblocking(true);
        let _ = wm.set_nonblocking(true);
        self.clients.push(Some(crate::Client::new(wayland)));
        let c = self.clients.len() - 1;
        let mut conn = Xconn {
            display: display.to_string(),
            client: c,
            stream: wm,
            input: Vec::new(),
            out: x::setup_request(),
            stage: Stage::Hello,
            setup: x::Setup::default(),
            seq: 0,
            pending: VecDeque::new(),
            atoms: [0; NAMES.len()],
            composite: None,
            wm_window: 0,
            windows: HashMap::new(),
            serials: HashMap::new(),
            focus_told: None,
            gone: false,
            debug: std::env::var("HELIX_DISPLAY_X11_DEBUG").is_ok_and(|v| v == "1"),
        };
        conn.flush();
        conn.say("connected");
        self.x11.push(Some(conn));
        Ok(())
    }

    /// The descriptors to wait on: (its place in `x11`, its descriptor).
    pub(crate) fn x11_poll(&self) -> Vec<(usize, RawFd)> {
        self.x11.iter().enumerate().filter_map(|(k, x)| x.as_ref().map(|x| (k, x.stream.as_raw_fd()))).collect()
    }

    /// xwayland_surface_v1.set_serial of surface `s` of client `c`.
    pub(crate) fn x11_serial(&mut self, c: usize, s: u32, serial: u64) {
        if let Some(conn) = self.x11.iter_mut().flatten().find(|x| x.client == c) {
            conn.serials.insert(s, serial);
        }
    }

    /// A turn of the loop: what each Xwayland sent (`got`, for the descriptors of `x11_poll`),
    /// what wm.rs wants told to X11, and what goes to it.
    pub(crate) fn x11_step(&mut self, polled: &[(usize, RawFd)], got: &[i16]) {
        for (&(k, _), &r) in polled.iter().zip(got) {
            if r != 0 {
                self.x11_read(k);
            }
        }
        for k in 0..self.x11.len() {
            let Some(mut conn) = self.x11[k].take() else { continue };
            let client_there = self.clients.get(conn.client).is_some_and(|c| c.is_some());
            if conn.gone || !client_there {
                conn.say("gone");
                if client_there {
                    // Its Wayland connection goes with it.
                    self.drop_client(conn.client, "its X11 connection closed");
                }
                continue;
            }
            if conn.stage == Stage::Ready {
                self.x11_sync(&mut conn);
            }
            conn.flush();
            self.x11[k] = Some(conn);
        }
    }

    fn x11_read(&mut self, k: usize) {
        let Some(mut conn) = self.x11[k].take() else { return };
        let mut buf = [0u8; 65536];
        match conn.stream.read(&mut buf) {
            Ok(0) => conn.gone = true,
            Ok(n) => conn.input.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => conn.gone = true,
        }
        loop {
            if conn.stage == Stage::Hello {
                match x::parse_setup(&conn.input) {
                    Ok(Some((setup, used))) => {
                        conn.input.drain(..used);
                        conn.setup = setup;
                        for (i, name) in NAMES.iter().enumerate() {
                            conn.ask(x::intern_atom(name, false), Ask::Atom(i));
                        }
                        conn.ask(x::query_extension("Composite"), Ask::Composite);
                        conn.stage = Stage::Atoms;
                        continue;
                    }
                    Ok(None) => break,
                    Err(e) => {
                        conn.say(&format!("refused: {e}"));
                        conn.gone = true;
                        break;
                    }
                }
            }
            let Some(len) = x::message_len(&conn.input) else { break };
            if conn.input.len() < len {
                break;
            }
            let bytes: Vec<u8> = conn.input.drain(..len).collect();
            let message = x::parse_message(&bytes);
            self.x11_message(&mut conn, message);
        }
        self.x11[k] = Some(conn);
    }

    fn x11_message(&mut self, conn: &mut Xconn, message: Message) {
        match message {
            Message::Reply { seq, bytes } => {
                let Some(at) = conn.pending.iter().position(|p| p.0 == seq) else { return };
                let (_, what) = conn.pending.remove(at).unwrap();
                match what {
                    Ask::Atom(i) => conn.atoms[i] = x::atom_of(&bytes),
                    Ask::Composite => conn.composite = x::extension_of(&bytes),
                    Ask::Prop(window, p) => self.x11_property(conn, window, p, x::property_of(&bytes)),
                }
                if conn.stage == Stage::Atoms
                    && !conn.pending.iter().any(|p| matches!(p.1, Ask::Atom(_) | Ask::Composite))
                {
                    conn.become_manager();
                }
            }
            Message::Error { seq, code, value, major } => {
                if let Some(at) = conn.pending.iter().position(|p| p.0 == seq) {
                    conn.pending.remove(at);
                }
                // A window that went meanwhile (BadWindow, 3) is no news.
                if conn.debug || (code != 3 && conn.stage != Stage::Ready) {
                    conn.say(&format!("error {code} of request {major} ({value:#x})"));
                }
            }
            Message::Event { event, .. } => {
                if conn.debug {
                    conn.say(&format!("{event:?}"));
                }
                self.x11_event(conn, event);
            }
        }
    }

    fn x11_event(&mut self, conn: &mut Xconn, event: Event) {
        let root = conn.setup.root;
        match event {
            Event::Create { parent, window, rect, override_redirect } => {
                if parent != root || window == conn.wm_window {
                    return;
                }
                let g = (rect.0 as i32, rect.1 as i32, rect.2 as i32, rect.3 as i32);
                conn.windows.insert(
                    window,
                    Xwin { override_redirect, geometry: g, told: g, frame: true, ..Default::default() },
                );
                conn.request(x::change_window_attributes(
                    window,
                    vec![(x::CW_EVENT_MASK, x::PROPERTY_CHANGE | x::FOCUS_CHANGE)],
                ));
                conn.fetch(window, &ALL_PROPS);
            }
            Event::MapRequest { window, .. } => {
                if !conn.windows.contains_key(&window) {
                    return;
                }
                // What it set before asking to be mapped; its frame is helix-display's.
                conn.fetch(window, &ALL_PROPS);
                let state = conn.atom(WM_STATE);
                conn.request(x::change_property32(window, state, state, &[1, x::NONE]));
                conn.configure(window, vec![(x::CONFIG_BORDER, 0)]);
                conn.request(x::map_window(window));
            }
            Event::Map { window, .. } => {
                if let Some(w) = conn.windows.get_mut(&window) {
                    w.mapped = true;
                    if w.override_redirect {
                        conn.fetch(window, &[Prop::TransientFor, Prop::Type, Prop::Serial]);
                    }
                }
            }
            Event::Unmap { window, .. } => {
                let Some(w) = conn.windows.get_mut(&window) else { return };
                w.mapped = false;
                // A new serial comes with the next map, and a new surface.
                w.serial = None;
                w.surface_id = None;
                w.state_told = None;
                if !w.override_redirect {
                    let state = conn.atom(WM_STATE);
                    conn.request(x::change_property32(window, state, state, &[0, x::NONE]));
                }
                self.x11_forget(conn, window);
            }
            Event::Destroy { window } => {
                self.x11_forget(conn, window);
                conn.windows.remove(&window);
            }
            Event::Configure { window, rect, .. } => {
                if let Some(w) = conn.windows.get_mut(&window) {
                    w.geometry = (rect.0 as i32, rect.1 as i32, rect.2 as i32, rect.3 as i32);
                }
            }
            Event::ConfigureRequest { window, rect, mask, .. } => self.x11_configure_request(conn, window, rect, mask),
            Event::Property { window, atom, deleted } => {
                let Some(p) = conn.prop_of_atom(atom) else { return };
                if !conn.windows.contains_key(&window) {
                    return;
                }
                if deleted {
                    self.x11_property(conn, window, p, Property::default());
                } else {
                    conn.fetch(window, &[p]);
                }
            }
            Event::ClientMessage { window, kind, data, .. } => self.x11_client_message(conn, window, kind, data),
            Event::SelectionClear { selection, .. } => {
                if selection == conn.atom(WM_S0) {
                    conn.say("lost WM_S0 to another window manager");
                }
            }
            _ => {}
        }
    }

    /// A program asks to be placed or sized: as it says before it is on the screen; then only its
    /// size (the place is the window manager's), and it is told where it is (ICCCM 4.1.5).
    fn x11_configure_request(&mut self, conn: &mut Xconn, window: u32, rect: (i16, i16, u16, u16), mask: u16) {
        let Some(w) = conn.windows.get_mut(&window) else { return };
        let mut list = Vec::new();
        let (mut tx, mut ty, mut tw, mut th) = w.told;
        if w.win.is_none() {
            if mask & x::CONFIG_X != 0 {
                tx = rect.0 as i32;
                list.push((x::CONFIG_X, tx as u32));
            }
            if mask & x::CONFIG_Y != 0 {
                ty = rect.1 as i32;
                list.push((x::CONFIG_Y, ty as u32));
            }
        }
        if mask & x::CONFIG_WIDTH != 0 && rect.2 > 0 {
            tw = rect.2 as i32;
            list.push((x::CONFIG_WIDTH, tw as u32));
        }
        if mask & x::CONFIG_HEIGHT != 0 && rect.3 > 0 {
            th = rect.3 as i32;
            list.push((x::CONFIG_HEIGHT, th as u32));
        }
        list.push((x::CONFIG_BORDER, 0));
        w.told = (tx, ty, tw, th);
        let managed = w.win.is_some();
        conn.configure(window, list);
        if managed {
            let e = x::configure_notify(window, (tx as i16, ty as i16, tw as u16, th as u16));
            conn.request(x::send_event(window, x::STRUCTURE_NOTIFY, &e));
        }
    }

    fn x11_property(&mut self, conn: &mut Xconn, window: u32, p: Prop, prop: Property) {
        let utf8 = conn.atom(UTF8_STRING);
        let Some(w) = conn.windows.get_mut(&window) else { return };
        let there = prop.kind != 0;
        match p {
            Prop::Name => w.title_icccm = there.then(|| x::text_of(&prop, prop.kind == utf8)),
            Prop::NetName => w.title_net = there.then(|| x::text_of(&prop, true)),
            Prop::Class => (w.instance, w.class) = x::class_of(&prop),
            Prop::Protocols => w.protocols = prop.words(),
            Prop::Hints => w.input = x::input_hint(&prop),
            Prop::NormalHints => (w.min, w.max) = x::size_hints(&prop),
            Prop::TransientFor => w.transient_for = prop.words().first().copied().filter(|&t| t != 0),
            Prop::Type => {}
            Prop::Motif => w.frame = x::wants_frame(&prop),
            Prop::State => w.states = prop.words(),
            // Xwayland 23.2 says it by a message, which may come before this reply: kept.
            Prop::Serial => w.serial = x::serial_of(&prop).or(w.serial),
            Prop::Command => w.command = x::class_of(&prop).0.rsplit('/').next().unwrap_or_default().to_string(),
        }
        let Some(win) = w.win else { return };
        let (title, app, min, max, transient, frame, surface) =
            (w.title(), w.app_id(), w.min, w.max, w.transient_for, w.frame, w.surface);
        // A normal window on the screen: wm.rs hears what changed.
        let fx = match p {
            Prop::Name | Prop::NetName => self.wm.set_title(win, &title),
            Prop::Class | Prop::Command => {
                if let Some(s) = surface
                    && let Some(surf) =
                        self.clients.get_mut(conn.client).and_then(|c| c.as_mut()).and_then(|c| c.surfaces.get_mut(&s))
                {
                    surf.app_id = app.clone();
                }
                self.wm.set_app_id(win, &app)
            }
            Prop::NormalHints => {
                self.wm.set_limits(win, Some(min.unwrap_or((0, 0))), Some(max.unwrap_or((0, 0))));
                Vec::new()
            }
            Prop::TransientFor => {
                let parent = transient.and_then(|t| conn.windows.get(&t)).and_then(|t| t.win);
                self.wm.set_parent(win, parent);
                Vec::new()
            }
            Prop::Motif => self.wm.set_decorated(win, frame),
            _ => Vec::new(),
        };
        self.apply(fx);
    }

    fn x11_client_message(&mut self, conn: &mut Xconn, window: u32, kind: u32, data: [u32; 5]) {
        if kind == conn.atom(WL_SURFACE_ID) {
            if let Some(w) = conn.windows.get_mut(&window) {
                w.surface_id = Some(data[0]);
            }
            return;
        }
        // Xwayland 23.2 says the serial with a message to the window manager (low word first).
        if kind == conn.atom(WL_SURFACE_SERIAL) {
            if let Some(w) = conn.windows.get_mut(&window) {
                w.serial = Some(data[0] as u64 | (data[1] as u64) << 32);
            }
            return;
        }
        let Some(win) = conn.windows.get(&window).and_then(|w| w.win) else { return };
        let fx = if kind == conn.atom(NET_WM_STATE) {
            // Remove (0), add (1) or toggle (2) one or two states.
            let full = conn.atom(STATE_FULLSCREEN);
            let maxed = [conn.atom(STATE_MAXIMIZED_VERT), conn.atom(STATE_MAXIMIZED_HORZ)];
            let mode = self.wm.get(win).map_or(Mode::Normal, |w| w.mode);
            let want = |on: bool| match data[0] {
                0 => false,
                1 => true,
                _ => !on,
            };
            if data[1] == full || data[2] == full {
                let on = want(mode == Mode::Fullscreen);
                self.wm.set_mode(win, if on { Mode::Fullscreen } else { Mode::Normal })
            } else if maxed.contains(&data[1]) || maxed.contains(&data[2]) {
                let on = want(mode == Mode::Maximized);
                self.wm.set_mode(win, if on { Mode::Maximized } else { Mode::Normal })
            } else {
                Vec::new()
            }
        } else if kind == conn.atom(WM_CHANGE_STATE) && data[0] == 3 {
            self.wm.minimize(win).unwrap_or_default()
        } else if kind == conn.atom(NET_ACTIVE_WINDOW) {
            self.wm.activate(win)
        } else if kind == conn.atom(NET_WM_MOVERESIZE) {
            if let Some(edges) = moveresize_edges(data[2]) {
                self.program_grab(conn.client, win, edges);
            }
            Vec::new()
        } else {
            Vec::new()
        };
        self.apply(fx);
    }

    /// The window left the screen in X11: whatever it was here, it is no longer (its
    /// wl_surface goes too, when Xwayland destroys it).
    fn x11_forget(&mut self, conn: &mut Xconn, window: u32) {
        let Some(w) = conn.windows.get_mut(&window) else { return };
        let (surface, win) = (w.surface.take(), w.win.take());
        let c = conn.client;
        if let Some(id) = win
            && self.windows.get(&id).is_some_and(|&(cc, _)| cc == c)
            && let Some(s) = surface
        {
            self.forget_toplevel(c, s);
        } else if let Some(s) = surface
            && self
                .clients
                .get(c)
                .and_then(|x| x.as_ref())
                .and_then(|cl| cl.surfaces.get(&s))
                .is_some_and(|x| x.role == Role::Popup)
        {
            self.unmap_popup(c, s);
            if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
                surf.popup = None;
                surf.role = Role::None;
            }
        }
    }

    /// The X window of wm.rs's window `id`, if it is one: its Xwayland and its id.
    fn x11_window_of(&self, id: u32) -> Option<(usize, u32)> {
        self.x11.iter().enumerate().find_map(|(k, x)| {
            let x = x.as_ref()?;
            x.windows.iter().find(|(_, w)| w.win == Some(id)).map(|(&xid, _)| (k, xid))
        })
    }

    /// wm.rs asks window `id` for a size (Effect::Configure): if it is an X window, it is told
    /// now, with its place, and the window manager hears it answered. False if it is not one.
    pub(crate) fn x11_configure(&mut self, id: u32) -> bool {
        let Some((k, xid)) = self.x11_window_of(id) else { return false };
        let (size, _) = self.wm.configure_of(id);
        let rect = self.wm.get(id).map(|w| w.rect).unwrap_or_default();
        if let Some(conn) = self.x11[k].as_mut()
            && let Some(w) = conn.windows.get_mut(&xid)
            && size.0 > 0
            && size.1 > 0
        {
            let want = (rect.x, rect.y, size.0, size.1);
            if want != w.told {
                w.told = want;
                conn.configure(
                    xid,
                    vec![
                        (x::CONFIG_X, want.0 as u32),
                        (x::CONFIG_Y, want.1 as u32),
                        (x::CONFIG_WIDTH, want.2 as u32),
                        (x::CONFIG_HEIGHT, want.3 as u32),
                    ],
                );
            }
        }
        self.wm.sent(id);
        let fx = self.wm.answered(id);
        self.apply(fx);
        true
    }

    /// wm.rs asks window `id` to close (Effect::Close): WM_DELETE_WINDOW, or KillClient for a
    /// window that does not take it. False if it is not an X window.
    pub(crate) fn x11_close(&mut self, id: u32) -> bool {
        let Some((k, xid)) = self.x11_window_of(id) else { return false };
        let Some(conn) = self.x11[k].as_mut() else { return false };
        let (protocols, wm_delete) = (conn.atom(WM_PROTOCOLS), conn.atom(WM_DELETE_WINDOW));
        let Some(w) = conn.windows.get(&xid) else { return false };
        let app = w.app_id();
        if w.protocols.contains(&wm_delete) {
            let e = x::client_message(xid, protocols, [wm_delete, 0, 0, 0, 0]);
            conn.request(x::send_event(xid, 0, &e));
            conn.say(&format!("asked {app} to close (WM_DELETE_WINDOW)"));
        } else {
            conn.request(x::kill_client(xid));
            conn.say(&format!("closed {app} (KillClient)"));
        }
        true
    }

    /// What wm.rs wants, told to X11; and the windows whose surface came, joined.
    fn x11_sync(&mut self, conn: &mut Xconn) {
        let c = conn.client;
        // The surfaces that went.
        let alive: Vec<u32> = match self.clients.get(c).and_then(|x| x.as_ref()) {
            Some(cl) => cl.surfaces.keys().copied().collect(),
            None => return,
        };
        conn.serials.retain(|s, _| alive.contains(s));
        for w in conn.windows.values_mut() {
            if w.surface.is_some_and(|s| !alive.contains(&s)) {
                w.surface = None;
                w.win = None;
            }
            if w.win.is_some_and(|id| !self.windows.contains_key(&id)) {
                w.win = None;
            }
        }
        // Windows and surfaces that meet.
        let ids: Vec<u32> = conn.windows.keys().copied().collect();
        for xid in &ids {
            self.x11_join(conn, *xid);
        }
        // Places, states, and the menus' places.
        for xid in &ids {
            self.x11_tell(conn, *xid);
        }
        // The input focus.
        let focused =
            self.wm.focus.and_then(|id| conn.windows.iter().find(|(_, w)| w.win == Some(id)).map(|(&x, _)| x));
        if conn.focus_told != Some(focused) {
            conn.focus_told = Some(focused);
            let (protocols, take, active) =
                (conn.atom(WM_PROTOCOLS), conn.atom(WM_TAKE_FOCUS), conn.atom(NET_ACTIVE_WINDOW));
            let root = conn.setup.root;
            match focused.and_then(|xid| conn.windows.get(&xid).map(|w| (xid, w.input, w.protocols.contains(&take)))) {
                Some((xid, input, takes)) => {
                    if input != Some(false) {
                        conn.request(x::set_input_focus(xid, x::REVERT_POINTER_ROOT, 0));
                    }
                    if takes {
                        let e = x::client_message(xid, protocols, [take, 0, 0, 0, 0]);
                        conn.request(x::send_event(xid, 0, &e));
                    }
                    conn.request(x::change_property32(root, active, x::WINDOW, &[xid]));
                }
                None => {
                    conn.request(x::set_input_focus(x::NONE, x::REVERT_POINTER_ROOT, 0));
                    conn.request(x::change_property32(root, active, x::WINDOW, &[x::NONE]));
                }
            }
        }
    }

    /// Joins X window `xid` to its wl_surface, if both are there and it has none yet: a window
    /// of wm.rs, or a menu.
    fn x11_join(&mut self, conn: &mut Xconn, xid: u32) {
        let c = conn.client;
        let Some(w) = conn.windows.get(&xid) else { return };
        if !w.mapped {
            return;
        }
        let s = match w.surface {
            Some(s) => {
                // A menu that found no window to hang from yet tries again.
                let roleless = self
                    .clients
                    .get(c)
                    .and_then(|x| x.as_ref())
                    .and_then(|cl| cl.surfaces.get(&s))
                    .is_some_and(|x| x.role == Role::None);
                if !(roleless && w.override_redirect) {
                    return;
                }
                s
            }
            None => {
                let by_serial = w.serial.and_then(|n| conn.serials.iter().find(|(_, v)| **v == n).map(|(&s, _)| s));
                let Some(s) = by_serial.or(w.surface_id) else { return };
                let free = self
                    .clients
                    .get(c)
                    .and_then(|x| x.as_ref())
                    .and_then(|cl| cl.surfaces.get(&s))
                    .is_some_and(|x| x.role == Role::None);
                if !free {
                    return;
                }
                s
            }
        };
        conn.windows.get_mut(&xid).unwrap().surface = Some(s);
        let w = conn.windows.get(&xid).unwrap();
        if w.override_redirect {
            // A menu: from the normal window it belongs to, of this Xwayland.
            let mine = |id: u32| conn.windows.values().any(|o| o.win == Some(id));
            let parent_win = w
                .transient_for
                .and_then(|t| conn.windows.get(&t))
                .and_then(|t| t.win)
                .or(self.wm.focus.filter(|&f| mine(f)))
                .or_else(|| self.wm.stack.iter().rev().copied().find(|&id| mine(id) && self.wm.shown(id)));
            let Some(pw) = parent_win else { return };
            let Some(&(_, ps)) = self.windows.get(&pw) else { return };
            let prect = self.wm.get(pw).map(|p| p.rect).unwrap_or_default();
            let rel = Rect::new(w.geometry.0 - prect.x, w.geometry.1 - prect.y, w.geometry.2, w.geometry.3);
            let surf = self.client(c).surfaces.get_mut(&s).unwrap();
            surf.role = Role::Popup;
            surf.popup = Some(Popup { object: 0, parent: ps, positioner: Default::default(), rel, grab: false });
            surf.configure_sent = true;
            surf.acked = 1;
        } else {
            let (title, app, frame) = (w.title(), w.app_id(), w.frame);
            let (min, max) = (w.min, w.max);
            let parent = w.transient_for.and_then(|t| conn.windows.get(&t)).and_then(|t| t.win);
            let full = w.states.contains(&conn.atom(STATE_FULLSCREEN));
            let maxed = w.states.contains(&conn.atom(STATE_MAXIMIZED_VERT));
            let win = self.wm.add();
            conn.windows.get_mut(&xid).unwrap().win = Some(win);
            let surf = self.client(c).surfaces.get_mut(&s).unwrap();
            surf.role = Role::Toplevel;
            surf.win = Some(win);
            surf.configure_sent = true;
            surf.acked = 1;
            surf.app_id = app.clone();
            self.windows.insert(win, (c, s));
            let mut fx = self.wm.set_decorated(win, frame);
            fx.extend(self.wm.set_title(win, &title));
            fx.extend(self.wm.set_app_id(win, &app));
            self.wm.set_parent(win, parent);
            self.wm.set_limits(win, Some(min.unwrap_or((0, 0))), Some(max.unwrap_or((0, 0))));
            if full {
                fx.extend(self.wm.set_mode(win, Mode::Fullscreen));
            } else if maxed {
                fx.extend(self.wm.set_mode(win, Mode::Maximized));
            }
            self.apply(fx);
        }
        // On the screen now, if it has drawn already; else with its first commit.
        let _ = self.roles_after_commit(c, s);
        self.update_reach(c, s);
    }

    /// Tells X11 where window `xid` is now (it moved, or was placed), its states, and moves a
    /// menu to where X11 says it is.
    fn x11_tell(&mut self, conn: &mut Xconn, xid: u32) {
        let c = conn.client;
        let Some(w) = conn.windows.get(&xid) else { return };
        let Some(s) = w.surface else { return };
        if let Some(win) = w.win {
            let Some(ww) = self.wm.get(win) else { return };
            if !ww.mapped {
                return;
            }
            let (rect, mode, minimized, focused) = (ww.rect, ww.mode, ww.minimized, self.wm.focus == Some(win));
            let mut states = Vec::new();
            if mode == Mode::Fullscreen {
                states.push(conn.atom(STATE_FULLSCREEN));
            }
            if mode == Mode::Maximized {
                states.push(conn.atom(STATE_MAXIMIZED_VERT));
                states.push(conn.atom(STATE_MAXIMIZED_HORZ));
            }
            if minimized {
                states.push(conn.atom(STATE_HIDDEN));
            }
            if focused {
                states.push(conn.atom(STATE_FOCUSED));
            }
            let icccm = if minimized { 3 } else { 1 };
            let (net_state, wm_state) = (conn.atom(NET_WM_STATE), conn.atom(WM_STATE));
            let w = conn.windows.get_mut(&xid).unwrap();
            let mut place = Vec::new();
            if (rect.x, rect.y) != (w.told.0, w.told.1) {
                w.told.0 = rect.x;
                w.told.1 = rect.y;
                place = vec![(x::CONFIG_X, rect.x as u32), (x::CONFIG_Y, rect.y as u32)];
            }
            let told = (states.clone(), icccm);
            let state_changed = w.state_told.as_ref() != Some(&told);
            if state_changed {
                w.state_told = Some(told);
            }
            if !place.is_empty() {
                conn.configure(xid, place);
            }
            if state_changed {
                conn.request(x::change_property32(xid, net_state, x::ATOM, &states));
                conn.request(x::change_property32(xid, wm_state, wm_state, &[icccm, x::NONE]));
            }
            return;
        }
        // A menu: where X11 has it, from its parent window's corner.
        let g = w.geometry;
        let Some(cl) = self.clients.get(c).and_then(|x| x.as_ref()) else { return };
        let Some(surf) = cl.surfaces.get(&s) else { return };
        let Some(p) = surf.popup.as_ref() else { return };
        let parent = p.parent;
        let Some(pw) = cl.surfaces.get(&parent).and_then(|x| x.win) else { return };
        let Some(prect) = self.wm.get(pw).map(|w| w.rect) else { return };
        let rel = Rect::new(g.0 - prect.x, g.1 - prect.y, g.2, g.3);
        if rel == p.rel {
            return;
        }
        let mapped = surf.mapped;
        if mapped {
            let before = self.popup_extent(c, s);
            self.damage.add(before);
        }
        if let Some(p) = self.client(c).surfaces.get_mut(&s).and_then(|x| x.popup.as_mut()) {
            p.rel = rel;
        }
        if mapped {
            let after = self.popup_extent(c, s);
            self.damage.add(after);
            self.update_pointer(None);
        }
    }
}
