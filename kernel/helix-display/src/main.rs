//! helix-display (hito N12, docs/nucleo.md; C1, docs/ampliacion.md): Hélix's display server. It
//! speaks Wayland, a public protocol, on $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY (/tmp and wayland-0
//! if they are not set), to the programs that draw in windows, and gives them:
//!
//! - wl_compositor 4, wl_subcompositor 1, wl_shm 1 (XRGB8888 and ARGB8888) and xdg_wm_base 2,
//!   with xdg_popup and xdg_positioner for menus;
//! - wl_seat 6: a keyboard, with the XKB keymap «us» of keymap-us.xkb, and a pointer, whose
//!   cursor a program may set;
//! - wl_output 3, and wl_data_device_manager 3: the clipboard (O1, data.rs), without drag and drop;
//! - zxdg_decoration_manager_v1 1 and org_kde_kwin_server_decoration_manager 1: the frame of a
//!   window is helix-display's, unless the program says it draws its own.
//!
//! Its window manager (wm.rs) keeps the desktop (the window whose app_id is helix-desktop) at the
//! bottom and over the whole screen, and the windows of programs over it, each with its frame
//! (deco.rs): moved by their title, resized by their edges, focused with a click, Alt+Tab, and
//! closed, maximized or minimized with their buttons. It paints only what changed, at most 60
//! times a second (paint.rs), on the screen (/dev/fb0), from the evdev devices
//! (/dev/input/event*, seat.rs). Whoever is the session lists and works the windows through
//! $XDG_RUNTIME_DIR/helix-display.ctl (ctl.rs). It runs on Linux as it is, which is what Hélix
//! is compared with. What it does goes to its standard output, a line each.
//!
//!   helix-display              the server
//!   helix-display ctl ORDER... an order to the running server, and its answer

mod constraints;
mod ctl;
mod data;
mod deco;
mod input;
mod listen;
mod paint;
mod screen;
mod seat;
mod surface;
mod sys;
mod wm;
// X1: X11 programs (Xwayland), and helix-display as their window manager.
mod x11proto;
mod x11run;
mod xwm;

use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::Rc;

use screen::Screen;
use seat::Cursor;
use surface::{Buffer, Deco, Popup, Role, Sub, Surface};
use sys::Mapped;
use wm::{Effect, Mode, Rect};

const KEYMAP: &str = include_str!("../keymap-us.xkb");

/// The globals, as (name, interface, version): a name is its place here, plus one.
const GLOBALS: [(&str, u32); 12] = [
    ("wl_compositor", 4),
    ("wl_shm", 1),
    ("wl_seat", 6),
    ("wl_data_device_manager", 3),
    ("wl_output", 3),
    ("xdg_wm_base", 2),
    ("wl_subcompositor", 1),
    ("zxdg_decoration_manager_v1", 1),
    ("org_kde_kwin_server_decoration_manager", 1),
    // W2: what Wine's Wayland driver will not start without (constraints.rs).
    ("zwp_pointer_constraints_v1", 1),
    ("zwp_relative_pointer_manager_v1", 1),
    // X1: only for the Wayland connections of an Xwayland (xwm.rs).
    ("xwayland_shell_v1", 1),
];

const POLLIN: i16 = 1;
/// ampliacion.md, B1: the kernel's consoles (helix-kernel/src/consoles.rs), on /dev/fb0.
const POLLPRI: i16 = 2;
const CONSOLE_CLAIM: u64 = 0x48c0;
const CONSOLE_STATE: u64 = 0x48c1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Display,
    Registry,
    Callback,
    Compositor,
    Subcompositor,
    Subsurface,
    Region,
    Surface,
    Shm,
    Pool,
    Buffer,
    Seat,
    Pointer,
    Keyboard,
    Touch,
    DataManager,
    DataDevice,
    DataSource,
    /// O1: made by the server (data.rs).
    DataOffer,
    Output,
    WmBase,
    Positioner,
    XdgSurface,
    Toplevel,
    Popup,
    DecoManager,
    Decoration,
    KdeManager,
    KdeDecoration,
    // W2 (constraints.rs).
    ConstraintsManager,
    LockedPointer,
    ConfinedPointer,
    RelativeManager,
    RelativePointer,
    XwaylandShell,
    XwaylandSurface,
}

struct Object {
    kind: Kind,
    version: u32,
    /// For an xdg_surface, xdg_toplevel, xdg_popup, subsurface or decoration: its wl_surface.
    surface: u32,
}

struct Pool {
    fd: RawFd,
    memory: Rc<Mapped>,
}

struct Client {
    stream: UnixStream,
    input: Vec<u8>,
    fds: VecDeque<RawFd>,
    out: Vec<u8>,
    out_fds: Vec<RawFd>,
    objects: HashMap<u32, Object>,
    pools: HashMap<u32, Pool>,
    buffers: HashMap<u32, Buffer>,
    surfaces: HashMap<u32, Surface>,
    positioners: HashMap<u32, wm::Positioner>,
    gone: bool,
    /// W2 (listen.rs): it came by a socket the session handed over, whose programs draw their own
    /// frame, and the app_id its windows get while they say none.
    program_frame: bool,
    app_hint: String,
}

/// An event being written: the object, the opcode, then its arguments.
struct Ev {
    bytes: Vec<u8>,
}

impl Ev {
    fn new(object: u32, opcode: u16) -> Ev {
        let mut bytes = Vec::with_capacity(32);
        bytes.extend_from_slice(&object.to_le_bytes());
        bytes.extend_from_slice(&(opcode as u32).to_le_bytes());
        Ev { bytes }
    }
    fn u(mut self, v: u32) -> Ev {
        self.bytes.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i(self, v: i32) -> Ev {
        self.u(v as u32)
    }
    /// A wl_fixed: 24.8 bits.
    fn fixed(self, v: i32) -> Ev {
        self.i(v * 256)
    }
    fn s(self, text: &str) -> Ev {
        let mut a = text.as_bytes().to_vec();
        a.push(0);
        let len = a.len() as u32;
        let mut e = self.u(len);
        a.resize(a.len().div_ceil(4) * 4, 0);
        e.bytes.extend_from_slice(&a);
        e
    }
    fn array(self, data: &[u8]) -> Ev {
        let mut e = self.u(data.len() as u32);
        e.bytes.extend_from_slice(data);
        e.bytes.resize(e.bytes.len().div_ceil(4) * 4, 0);
        e
    }
    fn done(mut self) -> Vec<u8> {
        let size = (self.bytes.len() as u32) << 16;
        let word = u32::from_le_bytes(self.bytes[4..8].try_into().unwrap()) | size;
        self.bytes[4..8].copy_from_slice(&word.to_le_bytes());
        self.bytes
    }
}

/// The arguments of a request being read.
struct Args<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Args<'_> {
    fn u(&mut self) -> Result<u32, String> {
        let b = self.bytes.get(self.at..self.at + 4).ok_or("a request too short")?;
        self.at += 4;
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn i(&mut self) -> Result<i32, String> {
        self.u().map(|v| v as i32)
    }
    fn s(&mut self) -> Result<String, String> {
        let len = self.u()? as usize;
        let b = self.bytes.get(self.at..self.at + len).ok_or("a string too long")?;
        self.at += len.div_ceil(4) * 4;
        Ok(String::from_utf8_lossy(&b[..len.saturating_sub(1)]).into_owned())
    }
    fn rect(&mut self) -> Result<Rect, String> {
        Ok(Rect::new(self.i()?, self.i()?, self.i()?, self.i()?))
    }
}

impl Client {
    fn new(stream: UnixStream) -> Client {
        Client {
            stream,
            input: Vec::new(),
            fds: VecDeque::new(),
            out: Vec::new(),
            out_fds: Vec::new(),
            objects: HashMap::from([(1, Object { kind: Kind::Display, version: 1, surface: 0 })]),
            pools: HashMap::new(),
            buffers: HashMap::new(),
            surfaces: HashMap::new(),
            positioners: HashMap::new(),
            gone: false,
            program_frame: false,
            app_hint: String::new(),
        }
    }

    fn send(&mut self, ev: Ev) {
        self.out.extend_from_slice(&ev.done());
    }

    fn delete(&mut self, id: u32) {
        self.objects.remove(&id);
        self.send(Ev::new(1, 1).u(id));
    }

    fn new_object(&mut self, id: u32, kind: Kind, version: u32, surface: u32) -> Result<(), String> {
        if id == 0 || self.objects.contains_key(&id) {
            return Err(format!("object {id} is already there"));
        }
        self.objects.insert(id, Object { kind, version, surface });
        Ok(())
    }

    fn kind_of(&self, id: u32) -> Option<Kind> {
        self.objects.get(&id).map(|o| o.kind)
    }

    /// The objects of `kind` this client has, with their versions.
    fn all(&self, kind: Kind) -> Vec<(u32, u32)> {
        let mut v: Vec<(u32, u32)> =
            self.objects.iter().filter(|(_, o)| o.kind == kind).map(|(&id, o)| (id, o.version)).collect();
        v.sort_unstable();
        v
    }

    fn surface(&mut self, id: u32) -> Result<&mut Surface, String> {
        self.surfaces.get_mut(&id).ok_or_else(|| "a surface that is gone".to_string())
    }

    fn flush(&mut self) {
        while !self.out.is_empty() {
            let fds: Vec<RawFd> = self.out_fds.drain(..).collect();
            let n = sys::send(self.stream.as_raw_fd(), &self.out, &fds);
            // O1: with its socket full, the descriptors wait with their bytes; sent, they are its.
            if n == -sys::EAGAIN {
                self.out_fds = fds;
                return;
            }
            for fd in fds {
                sys::close(fd);
            }
            if n <= 0 {
                if n != -sys::EAGAIN {
                    self.gone = true;
                }
                return;
            }
            self.out.drain(..n as usize);
        }
    }
}

/// A connection to the control socket.
struct Control {
    stream: UnixStream,
    input: Vec<u8>,
    out: Vec<u8>,
    watching: bool,
    gone: bool,
    /// W2: the descriptors that came beside its lines (X1: `xwayland` brings two), and the display
    /// socket it handed over.
    fds: VecDeque<RawFd>,
    handed: Option<listen::Handed>,
}

struct Server {
    screen: Screen,
    font: deco::Font,
    clients: Vec<Option<Client>>,
    wm: wm::Wm,
    /// The windows of the window manager: their client and wl_surface.
    windows: HashMap<u32, (usize, u32)>,
    /// The menus on the screen, from the bottom up.
    popups: Vec<(usize, u32)>,
    keyboard: Option<(usize, u32)>,
    pointer_on: Option<(usize, u32)>,
    /// The surface a held button went to: the pointer is its own until they are all up.
    implicit: Option<(usize, u32)>,
    /// How far the pointer moves in the move being told (W2's relative pointers): sent with
    /// that move's events, to the client the pointer is on after it (seat.rs).
    relative: Option<(i32, i32)>,
    buttons: u32,
    /// The buttons held now are the window manager's, not a program's.
    eaten: bool,
    pointer: (i32, i32),
    cursor: Cursor,
    keymap: std::fs::File,
    keymap_size: u32,
    serial: u32,
    depressed: u32,
    locked: u32,
    damage: paint::Damage,
    last_paint: u64,
    /// How long painting took: the whole screen, and a part of it.
    composed: Vec<u64>,
    composed_part: Vec<u64>,
    controls: Vec<Control>,
    told: u64,
    /// ampliacion.md, B1: whether it says each key on its output (not in the system boot, where
    /// they are the person's: HELIX_DISPLAY_KEYS=quiet), and the window that had the keyboard
    /// when its console went behind.
    log_keys: bool,
    away_focus: Option<(usize, u32)>,
    /// O1: the clipboard (data.rs).
    clipboard: data::Clipboard,
    /// X1: the window manager's connection to each Xwayland (xwm.rs).
    x11: Vec<Option<xwm::Xconn>>,
}

impl Server {
    /// B1: its console went behind (Ctrl+Alt+F2): what it draws no longer shows, and the window
    /// with the keyboard loses it, so that no key stays down for it.
    fn go_behind(&mut self) {
        self.away_focus = self.keyboard;
        self.focus_keyboard(None);
        self.depressed = 0;
        println!("helix-display: its console is behind");
    }

    /// B1: its console is in front again: the whole screen painted again, and the keyboard back.
    fn come_back(&mut self) {
        self.damage.add(self.wm.screen_rect());
        if let Some((c, s)) = self.away_focus.take()
            && self.clients.get(c).is_some_and(|cl| cl.as_ref().is_some_and(|cl| cl.surfaces.contains_key(&s)))
        {
            self.focus_keyboard(Some((c, s)));
        }
        println!("helix-display: its console is in front again");
    }

    fn next_serial(&mut self) -> u32 {
        self.serial += 1;
        self.serial
    }

    fn client(&mut self, c: usize) -> &mut Client {
        self.clients[c].as_mut().expect("a client that is there")
    }

    /// Does what the window manager says.
    fn apply(&mut self, fx: Vec<Effect>) {
        for e in fx {
            match e {
                // X1: an X window is told by X11 (xwm.rs).
                Effect::Configure(id) if self.x11_configure(id) => {}
                Effect::Close(id) if self.x11_close(id) => {}
                Effect::Configure(id) => self.send_configure(id),
                Effect::Close(id) => {
                    if let Some(&(c, s)) = self.windows.get(&id)
                        && let Some(t) = self.client(c).surfaces.get(&s).and_then(|x| x.toplevel)
                    {
                        println!("helix-display: wm: {id} asked to close");
                        self.client(c).send(Ev::new(t, 1));
                    }
                }
                Effect::Damage(r) => self.damage.add(r),
                Effect::Focus(to) => {
                    if let Some(id) = to {
                        println!("helix-display: wm: {id} has the keyboard");
                    }
                    self.sync_keyboard();
                }
                Effect::Changed => {}
            }
        }
    }

    /// xdg_toplevel.configure and xdg_surface.configure, as the window manager says.
    fn send_configure(&mut self, id: u32) {
        let Some(&(c, s)) = self.windows.get(&id) else { return };
        let ((w, h), states) = self.wm.configure_of(id);
        let serial = self.next_serial();
        let cl = self.client(c);
        let Some(surf) = cl.surfaces.get_mut(&s) else { return };
        let (Some(t), Some(x)) = (surf.toplevel, surf.xdg) else { return };
        if !surf.configure_sent {
            // The first configure goes with the first commit.
            return;
        }
        surf.last_serial = serial;
        let bytes: Vec<u8> = states.iter().flat_map(|v| v.to_le_bytes()).collect();
        cl.send(Ev::new(t, 0).i(w).i(h).array(&bytes));
        cl.send(Ev::new(x, 0).u(serial));
        self.wm.sent(id);
    }

    fn request(&mut self, c: usize, id: u32, opcode: u16, args: &[u8]) -> Result<(), String> {
        let kind = self.client(c).kind_of(id).ok_or(format!("a request to object {id}, which is not there"))?;
        let (version, object_surface) = {
            let o = &self.client(c).objects[&id];
            (o.version, o.surface)
        };
        let mut a = Args { bytes: args, at: 0 };
        match (kind, opcode) {
            (Kind::Display, 0) => {
                let cb = a.u()?;
                let serial = self.next_serial();
                let cl = self.client(c);
                cl.new_object(cb, Kind::Callback, 1, 0)?;
                cl.send(Ev::new(cb, 0).u(serial));
                cl.delete(cb);
            }
            (Kind::Display, 1) => {
                let reg = a.u()?;
                let xwayland = self.x11_client(c);
                let cl = self.client(c);
                cl.new_object(reg, Kind::Registry, 1, 0)?;
                for (i, (name, v)) in GLOBALS.iter().enumerate() {
                    if *name == "xwayland_shell_v1" && !xwayland {
                        continue;
                    }
                    // X1: with W2's relative pointer, an X program lost its Ctrl+click after the
                    // pointer had left its window and come back (xterm's menu, in x1-host.sh;
                    // the relative motion of a move went to the client the pointer left, before
                    // the move: since 2026-11-21 it goes with the move, to the client the pointer
                    // is on, seat.rs). The pointer is never locked here (constraints.rs), so
                    // Xwayland still goes without both.
                    if xwayland && matches!(*name, "zwp_relative_pointer_manager_v1" | "zwp_pointer_constraints_v1") {
                        continue;
                    }
                    cl.send(Ev::new(reg, 0).u(i as u32 + 1).s(name).u(*v));
                }
            }
            (Kind::Registry, 0) => {
                let name = a.u()?;
                let interface = a.s()?;
                let v = a.u()?;
                let new = a.u()?;
                let &(global, most) =
                    GLOBALS.get((name as usize).wrapping_sub(1)).ok_or(format!("no global {name}"))?;
                if global != interface || v == 0 || v > most {
                    return Err(format!("bind of {interface} {v} to global {name}, {global} {most}"));
                }
                self.bind(c, global, v, new)?;
            }
            (Kind::Compositor, 0) => {
                let s = a.u()?;
                let cl = self.client(c);
                cl.new_object(s, Kind::Surface, version, 0)?;
                cl.surfaces.insert(s, Surface::default());
            }
            (Kind::Compositor, 1) => self.client(c).new_object(a.u()?, Kind::Region, version, 0)?,
            (Kind::Region, 0) => self.client(c).delete(id),
            (Kind::Region, _) => {}
            (Kind::Surface, 0) => {
                self.forget_surface(c, id);
                self.client(c).delete(id);
            }
            (Kind::Surface, 1) => {
                let buffer = a.u()?;
                self.client(c).surface(id)?.attach = Some((buffer != 0).then_some(buffer));
            }
            // damage (surface coordinates) and damage_buffer (the buffer's): the same, at scale 1.
            (Kind::Surface, 2 | 9) => {
                let r = a.rect()?;
                let r =
                    Rect::new(r.x.max(-(1 << 20)), r.y.max(-(1 << 20)), r.w.clamp(0, 1 << 20), r.h.clamp(0, 1 << 20));
                self.client(c).surface(id)?.damage.push(r);
            }
            (Kind::Surface, 3) => {
                let cb = a.u()?;
                let cl = self.client(c);
                cl.new_object(cb, Kind::Callback, 1, 0)?;
                cl.surface(id)?.pending_frames.push(cb);
            }
            (Kind::Surface, 6) => self.commit(c, id)?,
            (Kind::Surface, _) => {} // regions, transform, scale: the whole of it is shown, at scale 1
            (Kind::Subcompositor, 0) => self.client(c).delete(id),
            (Kind::Subcompositor, 1) => {
                let (new, s, parent) = (a.u()?, a.u()?, a.u()?);
                let cl = self.client(c);
                if s == parent || !cl.surfaces.contains_key(&parent) || cl.surface(s)?.role != Role::None {
                    return Err(format!("get_subsurface of {s} on {parent}: not a surface without a role"));
                }
                cl.new_object(new, Kind::Subsurface, version, s)?;
                let surf = cl.surface(s)?;
                surf.role = Role::Sub;
                surf.sub = Some(Sub { parent, at: (0, 0), pending_at: None, sync: true, cached: None });
                cl.surface(parent)?.above.push(s);
            }
            (Kind::Subsurface, 0) => {
                self.unhook_sub(c, object_surface);
                self.client(c).delete(id);
            }
            (Kind::Subsurface, 1) => {
                let at = (a.i()?, a.i()?);
                if let Some(sub) = self.client(c).surface(object_surface)?.sub.as_mut() {
                    sub.pending_at = Some(at);
                }
            }
            (Kind::Subsurface, 2 | 3) => {
                let sibling = a.u()?;
                self.restack_sub(c, object_surface, sibling, opcode == 2)?;
            }
            (Kind::Subsurface, 4 | 5) => {
                if let Some(sub) = self.client(c).surface(object_surface)?.sub.as_mut() {
                    sub.sync = opcode == 4;
                }
            }
            (Kind::Shm, 0) => {
                let pool = a.u()?;
                let fd = self.client(c).fds.pop_front().ok_or("create_pool without its descriptor")?;
                let size = a.i()?;
                let memory = Mapped::new(fd, size.max(0) as usize, false)
                    .map_err(|e| format!("a pool that does not map: error {e}"))?;
                let cl = self.client(c);
                cl.new_object(pool, Kind::Pool, version, 0)?;
                cl.pools.insert(pool, Pool { fd, memory: Rc::new(memory) });
            }
            (Kind::Shm, _) => self.client(c).delete(id),
            (Kind::Pool, 0) => {
                let (b, offset, width, height, stride, format) = (a.u()?, a.i()?, a.i()?, a.i()?, a.i()?, a.u()?);
                let cl = self.client(c);
                let memory = cl.pools.get(&id).ok_or("a pool that is gone")?.memory.clone();
                let (offset, width, height, stride) =
                    (offset.max(0) as usize, width.max(0) as usize, height.max(0) as usize, stride.max(0) as usize);
                if format > 1 || stride < width * 4 || offset + stride * height > memory.len {
                    return Err(format!(
                        "a buffer {width}x{height} (stride {stride}, format {format}) that does not fit its pool"
                    ));
                }
                cl.new_object(b, Kind::Buffer, 1, 0)?;
                cl.buffers.insert(b, Buffer { memory, offset, width, height, stride, format });
            }
            (Kind::Pool, 1) => {
                let cl = self.client(c);
                if let Some(p) = cl.pools.remove(&id) {
                    sys::close(p.fd);
                }
                cl.delete(id);
            }
            (Kind::Pool, 2) => {
                let size = a.i()?.max(0) as usize;
                let cl = self.client(c);
                let p = cl.pools.get_mut(&id).ok_or("a pool that is gone")?;
                p.memory = Rc::new(
                    Mapped::new(p.fd, size, false).map_err(|e| format!("a pool that does not map: error {e}"))?,
                );
            }
            (Kind::Buffer, 0) => {
                let cl = self.client(c);
                cl.buffers.remove(&id);
                cl.delete(id);
            }
            (Kind::Seat, 0) => {
                let p = a.u()?;
                self.client(c).new_object(p, Kind::Pointer, version, 0)?;
            }
            (Kind::Seat, 1) => {
                let k = a.u()?;
                self.client(c).new_object(k, Kind::Keyboard, version, 0)?;
                let fd = unsafe { libc_dup(self.keymap.as_raw_fd()) };
                let size = self.keymap_size;
                let cl = self.client(c);
                // The descriptor goes beside the message (SCM_RIGHTS), not in it.
                cl.out_fds.push(fd);
                cl.send(Ev::new(k, 0).u(1).u(size));
                if version >= 4 {
                    cl.send(Ev::new(k, 5).i(25).i(600));
                }
                if let Some((fc, fs)) = self.keyboard
                    && fc == c
                {
                    let serial = self.next_serial();
                    let mods = (self.depressed, self.locked);
                    let cl = self.client(c);
                    cl.send(Ev::new(k, 1).u(serial).u(fs).array(&[]));
                    cl.send(Ev::new(k, 4).u(serial).u(mods.0).u(0).u(mods.1).u(0));
                }
            }
            (Kind::Seat, 2) => self.client(c).new_object(a.u()?, Kind::Touch, version, 0)?,
            (Kind::Seat, _) | (Kind::Pointer, 1) | (Kind::Keyboard, 0) | (Kind::Touch, 0) | (Kind::Output, 0) => {
                self.client(c).delete(id)
            }
            (Kind::Pointer, 0) => {
                let (_serial, surface, hx, hy) = (a.u()?, a.u()?, a.i()?, a.i()?);
                self.program_cursor(c, surface, (hx, hy));
            }
            // O1: the clipboard (data.rs).
            (Kind::DataManager | Kind::DataSource | Kind::DataDevice | Kind::DataOffer, _) => {
                self.data_request(c, id, kind, version, opcode, &mut a)?
            }
            (Kind::WmBase, 0) => self.client(c).delete(id),
            (Kind::WmBase, 1) => {
                let p = a.u()?;
                let cl = self.client(c);
                cl.new_object(p, Kind::Positioner, version, 0)?;
                cl.positioners.insert(p, wm::Positioner::default());
            }
            (Kind::WmBase, 2) => {
                let (x, s) = (a.u()?, a.u()?);
                let cl = self.client(c);
                if cl.kind_of(s) != Some(Kind::Surface) {
                    return Err(format!("get_xdg_surface of {s}, not a surface"));
                }
                cl.new_object(x, Kind::XdgSurface, version, s)?;
                cl.surface(s)?.xdg = Some(x);
            }
            (Kind::WmBase, _) => {} // pong
            (Kind::Positioner, 0) => {
                let cl = self.client(c);
                cl.positioners.remove(&id);
                cl.delete(id);
            }
            (Kind::Positioner, _) => {
                let cl = self.client(c);
                let p = cl.positioners.get_mut(&id).ok_or("a positioner that is gone")?;
                match opcode {
                    1 => p.size = (a.i()?.max(1), a.i()?.max(1)),
                    2 => p.anchor_rect = a.rect()?,
                    3 => p.anchor = a.u()?,
                    4 => p.gravity = a.u()?,
                    5 => p.adjust = a.u()?,
                    6 => p.offset = (a.i()?, a.i()?),
                    _ => {}
                }
            }
            (Kind::XdgSurface, 0) => {
                if let Some(surf) = self.client(c).surfaces.get_mut(&object_surface) {
                    surf.xdg = None;
                }
                self.client(c).delete(id);
            }
            (Kind::XdgSurface, 1) => {
                let t = a.u()?;
                let s = object_surface;
                let cl = self.client(c);
                if cl.surface(s)?.role != Role::None {
                    return Err(format!("get_toplevel of surface {s}, which has a role"));
                }
                cl.new_object(t, Kind::Toplevel, version, s)?;
                let win = self.wm.add();
                let (program_frame, hint) = (self.client(c).program_frame, self.client(c).app_hint.clone());
                let surf = self.client(c).surface(s)?;
                surf.role = Role::Toplevel;
                surf.toplevel = Some(t);
                surf.win = Some(win);
                let decorated = surf.deco != Deco::Client && !program_frame;
                self.windows.insert(win, (c, s));
                self.wm.set_decorated(win, decorated);
                if !hint.is_empty() {
                    self.client(c).surface(s)?.app_id = hint.clone();
                    let fx = self.wm.set_app_id(win, &hint);
                    self.apply(fx);
                }
            }
            (Kind::XdgSurface, 2) => {
                let (p, parent, positioner) = (a.u()?, a.u()?, a.u()?);
                let s = object_surface;
                let cl = self.client(c);
                let parent_surface = cl.objects.get(&parent).filter(|o| o.kind == Kind::XdgSurface).map(|o| o.surface);
                let pos = *cl.positioners.get(&positioner).ok_or("get_popup without a positioner")?;
                // O1: a surface may be a menu again (GTK 4 makes one anew to move it).
                let again = cl.surface(s)?.role == Role::Popup && cl.surface(s)?.popup.is_none();
                if cl.surface(s)?.role != Role::None && !again {
                    return Err(format!("get_popup of surface {s}, which has a role"));
                }
                cl.new_object(p, Kind::Popup, version, s)?;
                let surf = cl.surface(s)?;
                surf.role = Role::Popup;
                if let Some(ps) = parent_surface {
                    surf.popup =
                        Some(Popup { object: p, parent: ps, positioner: pos, rel: Rect::default(), grab: false });
                } else {
                    // Without a parent (layer-shell's way), it has nowhere to go: it is told it closed.
                    cl.send(Ev::new(p, 1));
                }
            }
            (Kind::XdgSurface, 3) => {
                let g = a.rect()?;
                self.client(c).surface(object_surface)?.pending_geometry = Some(g);
            }
            (Kind::XdgSurface, 4) => {
                let serial = a.u()?;
                let mut answered = None;
                if let Some(surf) = self.client(c).surfaces.get_mut(&object_surface) {
                    surf.acked = serial;
                    if serial == surf.last_serial && surf.answered != serial {
                        surf.answered = serial;
                        answered = surf.win;
                    }
                }
                // It took the last configure: a resize may ask for the next size.
                if let Some(win) = answered {
                    let fx = self.wm.answered(win);
                    self.apply(fx);
                }
            }
            (Kind::XdgSurface, _) => {}
            (Kind::Toplevel, 0) => {
                self.forget_toplevel(c, object_surface);
                self.client(c).delete(id);
            }
            (Kind::Toplevel, _) => self.toplevel_request(c, object_surface, opcode, &mut a)?,
            (Kind::Popup, 0) => {
                self.unmap_popup(c, object_surface);
                if let Some(surf) = self.client(c).surfaces.get_mut(&object_surface) {
                    surf.popup = None;
                    // O1: unmapped; a new xdg_popup on it starts again from its first commit.
                    (surf.configure_sent, surf.acked, surf.content) = (false, 0, None);
                }
                self.client(c).delete(id);
            }
            (Kind::Popup, 1) => {
                if let Some(p) = self.client(c).surface(object_surface)?.popup.as_mut() {
                    p.grab = true;
                }
                self.sync_keyboard();
            }
            (Kind::Popup, _) => {}
            (Kind::DecoManager, 0) => self.client(c).delete(id),
            (Kind::DecoManager, 1) => {
                let (d, t) = (a.u()?, a.u()?);
                let cl = self.client(c);
                let s = cl
                    .objects
                    .get(&t)
                    .filter(|o| o.kind == Kind::Toplevel)
                    .map(|o| o.surface)
                    .ok_or("a decoration of no toplevel")?;
                cl.new_object(d, Kind::Decoration, version, s)?;
                self.decorate(c, s, Deco::Server, Some(d));
            }
            (Kind::Decoration, 0) => self.client(c).delete(id),
            (Kind::Decoration, 1 | 2) => {
                // set_mode: 1 the program's own, 2 helix-display's; unset_mode: helix-display's.
                let mode = if opcode == 1 { a.u()? } else { 2 };
                self.decorate(c, object_surface, if mode == 1 { Deco::Client } else { Deco::Server }, Some(id));
            }
            (Kind::KdeManager, 0) => {
                let (d, s) = (a.u()?, a.u()?);
                let cl = self.client(c);
                if !cl.surfaces.contains_key(&s) {
                    return Err(format!("a KDE decoration of {s}, not a surface"));
                }
                cl.new_object(d, Kind::KdeDecoration, version, s)?;
                cl.send(Ev::new(d, 0).u(2));
                if cl.surface(s)?.deco == Deco::Unset {
                    cl.surface(s)?.deco = Deco::Server;
                }
            }
            (Kind::KdeDecoration, 0) => self.client(c).delete(id),
            (Kind::KdeDecoration, 1) => {
                // None (0) and Client (1): no frame of helix-display's; Server (2): its frame.
                let mode = a.u()?.min(2);
                self.decorate(c, object_surface, if mode == 2 { Deco::Server } else { Deco::Client }, None);
                self.client(c).send(Ev::new(id, 0).u(mode));
            }
            // X1: xwayland_shell_v1 (destroy, get_xwayland_surface) and xwayland_surface_v1
            // (set_serial, destroy): the serial joins a surface to its X window (xwm.rs).
            (Kind::XwaylandShell, 0) | (Kind::XwaylandSurface, 1) => self.client(c).delete(id),
            (Kind::XwaylandShell, 1) => {
                let (x, s) = (a.u()?, a.u()?);
                let cl = self.client(c);
                if cl.kind_of(s) != Some(Kind::Surface) {
                    return Err(format!("get_xwayland_surface of {s}, not a surface"));
                }
                cl.new_object(x, Kind::XwaylandSurface, version, s)?;
            }
            (Kind::XwaylandSurface, 0) => {
                let (lo, hi) = (a.u()?, a.u()?);
                self.x11_serial(c, object_surface, lo as u64 | (hi as u64) << 32);
            }
            (k, op) => {
                if !self.constraints_request(c, id, k, op, args)? {
                    return Err(format!("request {op} to a {}, not known", name_of(k)));
                }
            }
        }
        Ok(())
    }

    /// The requests of an xdg_toplevel (but destroy).
    fn toplevel_request(&mut self, c: usize, s: u32, opcode: u16, a: &mut Args) -> Result<(), String> {
        let Some(win) = self.client(c).surface(s)?.win else { return Ok(()) };
        let fx = match opcode {
            1 => {
                let parent = a.u()?;
                let cl = self.client(c);
                let p = cl
                    .objects
                    .get(&parent)
                    .filter(|o| o.kind == Kind::Toplevel)
                    .and_then(|o| cl.surfaces.get(&o.surface))
                    .and_then(|x| x.win);
                self.wm.set_parent(win, p);
                Vec::new()
            }
            2 => {
                let title = a.s()?;
                self.wm.set_title(win, &title)
            }
            3 => {
                let app = a.s()?;
                self.client(c).surface(s)?.app_id = app.clone();
                self.wm.set_app_id(win, &app)
            }
            5 => {
                self.program_grab(c, win, None);
                Vec::new()
            }
            6 => {
                let (_seat, _serial, edges) = (a.u()?, a.u()?, a.u()?);
                self.program_grab(c, win, Some(edges));
                Vec::new()
            }
            7 | 8 => {
                let size = (a.i()?, a.i()?);
                if opcode == 7 {
                    self.wm.set_limits(win, None, Some(size));
                } else {
                    self.wm.set_limits(win, Some(size), None);
                }
                Vec::new()
            }
            9 => self.wm.set_mode(win, Mode::Maximized),
            10 => self.wm.set_mode(win, Mode::Normal),
            // Hito N13: set_fullscreen and unset_fullscreen.
            11 => self.wm.set_mode(win, Mode::Fullscreen),
            12 => self.wm.set_mode(win, Mode::Normal),
            13 => self.wm.minimize(win).unwrap_or_default(),
            _ => Vec::new(), // show_window_menu
        };
        self.apply(fx);
        Ok(())
    }

    /// The decoration a program chose for surface `s`; with xdg-decoration (`object`), it is
    /// told back, and the window is configured again.
    fn decorate(&mut self, c: usize, s: u32, deco: Deco, object: Option<u32>) {
        let cl = self.client(c);
        let Some(surf) = cl.surfaces.get_mut(&s) else { return };
        surf.deco = deco;
        let win = surf.win;
        if let Some(d) = object {
            cl.send(Ev::new(d, 0).u(if deco == Deco::Client { 1 } else { 2 }));
        }
        if let Some(w) = win {
            let program_frame = self.client(c).program_frame;
            let fx = self.wm.set_decorated(w, deco != Deco::Client && !program_frame);
            self.apply(fx);
            if object.is_some() {
                self.send_configure(w);
            }
        }
    }

    fn bind(&mut self, c: usize, global: &str, v: u32, new: u32) -> Result<(), String> {
        let (w, h) = (self.screen.width as i32, self.screen.height as i32);
        let cl = self.client(c);
        match global {
            "wl_compositor" => cl.new_object(new, Kind::Compositor, v, 0)?,
            "wl_subcompositor" => cl.new_object(new, Kind::Subcompositor, v, 0)?,
            "wl_shm" => {
                cl.new_object(new, Kind::Shm, v, 0)?;
                cl.send(Ev::new(new, 0).u(0));
                cl.send(Ev::new(new, 0).u(1));
            }
            "wl_seat" => {
                cl.new_object(new, Kind::Seat, v, 0)?;
                cl.send(Ev::new(new, 0).u(3));
                if v >= 2 {
                    cl.send(Ev::new(new, 1).s("seat0"));
                }
            }
            "wl_data_device_manager" => cl.new_object(new, Kind::DataManager, v, 0)?,
            "wl_output" => {
                cl.new_object(new, Kind::Output, v, 0)?;
                cl.send(Ev::new(new, 0).i(0).i(0).i(0).i(0).i(0).s("Hélix").s("framebuffer").i(0));
                cl.send(Ev::new(new, 1).u(3).i(w).i(h).i(60000));
                if v >= 2 {
                    cl.send(Ev::new(new, 3).i(1));
                    cl.send(Ev::new(new, 2));
                }
            }
            "zxdg_decoration_manager_v1" => cl.new_object(new, Kind::DecoManager, v, 0)?,
            "org_kde_kwin_server_decoration_manager" => {
                cl.new_object(new, Kind::KdeManager, v, 0)?;
                // Server (2): helix-display draws the frames.
                cl.send(Ev::new(new, 0).u(2));
            }
            "zwp_pointer_constraints_v1" => cl.new_object(new, Kind::ConstraintsManager, v, 0)?,
            "zwp_relative_pointer_manager_v1" => cl.new_object(new, Kind::RelativeManager, v, 0)?,
            "xwayland_shell_v1" => {
                if !self.x11_client(c) {
                    return Err("xwayland_shell_v1 is only for an Xwayland".into());
                }
                self.client(c).new_object(new, Kind::XwaylandShell, v, 0)?;
            }
            _ => cl.new_object(new, Kind::WmBase, v, 0)?,
        }
        Ok(())
    }

    fn commit(&mut self, c: usize, id: u32) -> Result<(), String> {
        let cl = self.client(c);
        let surf = cl.surface(id)?;
        let frames = std::mem::take(&mut surf.pending_frames);
        let attach = surf.attach.take();
        let damage = std::mem::take(&mut surf.damage);
        if let Some(g) = surf.pending_geometry.take() {
            surf.geometry = Some(g);
        }
        // A synchronized subsurface: what it committed waits for its parent's commit.
        if let Some(sub) = surf.sub.as_ref()
            && sub.sync
        {
            let content = match attach {
                Some(Some(b)) => {
                    let buf = cl.buffers.get(&b).ok_or(format!("buffer {b}, which is not there"))?;
                    let copy = surface::full_copy(buf);
                    cl.send(Ev::new(b, 0));
                    Some(Some(copy))
                }
                Some(None) => Some(None),
                None => None,
            };
            let surf = cl.surface(id)?;
            let sub = surf.sub.as_mut().unwrap();
            let cached = sub.cached.get_or_insert_with(Default::default);
            if content.is_some() {
                cached.content = content;
            }
            cached.damage.extend(damage);
            cached.frames.extend(frames);
            return Ok(());
        }
        let surf = cl.surface(id)?;
        surf.frames.extend(frames);
        let mut changed = Vec::new();
        let before = surf.size();
        match attach {
            Some(Some(b)) => {
                let buf = cl.buffers.get(&b).ok_or(format!("buffer {b}, which is not there"))?;
                let mut content = cl.surfaces.get_mut(&id).unwrap().content.take();
                changed = surface::update(&mut content, buf, &damage);
                let s = cl.surfaces.get_mut(&id).unwrap();
                s.content = content;
                s.buffers_committed += 1;
                let now = sys::now_us();
                if s.first_us == 0 {
                    s.first_us = now;
                }
                s.last_us = now;
                cl.send(Ev::new(b, 0));
            }
            Some(None) => {
                surf.content = None;
            }
            None => {
                if let Some(content) = surf.content.as_ref() {
                    let all = Rect::new(0, 0, content.w as i32, content.h as i32);
                    changed = damage.iter().map(|r| r.intersect(&all)).filter(|r| !r.is_empty()).collect();
                }
            }
        }
        // Its subsurfaces' new places, and what they kept for this commit.
        self.apply_children(c, id);
        let after = self.client(c).surface(id)?.size();
        if before != after {
            changed = vec![Rect::new(0, 0, before.0.max(after.0), before.1.max(after.1))];
        }
        self.damage_surface(c, id, &changed);
        self.roles_after_commit(c, id)?;
        self.update_reach(c, id);
        Ok(())
    }

    /// A parent's commit: its subsurfaces take their new places and what they kept.
    fn apply_children(&mut self, c: usize, id: u32) {
        let children: Vec<u32> = {
            let cl = self.client(c);
            let Some(s) = cl.surfaces.get(&id) else { return };
            s.below.iter().chain(s.above.iter()).copied().collect()
        };
        for child in children {
            let (moved, cached) = {
                let cl = self.client(c);
                let Some(sub) = cl.surfaces.get_mut(&child).and_then(|x| x.sub.as_mut()) else { continue };
                let moved = sub.pending_at.take().filter(|&at| at != sub.at);
                (moved, sub.cached.take())
            };
            if let Some(at) = moved {
                let reach = self.client(c).surfaces.get(&child).map(|_| ()).is_some();
                if reach {
                    let size = {
                        let cl = self.client(c);
                        Server::reach(cl, child, 0)
                    };
                    self.damage_surface(c, child, &[size]);
                    if let Some(sub) = self.client(c).surfaces.get_mut(&child).and_then(|x| x.sub.as_mut()) {
                        sub.at = at;
                    }
                    self.damage_surface(c, child, &[size]);
                }
            }
            if let Some(k) = cached {
                let surf = self.client(c).surfaces.get_mut(&child).unwrap();
                surf.frames.extend(k.frames);
                let mut rects = k.damage;
                if let Some(content) = k.content {
                    let before = surf.size();
                    surf.content = content;
                    let after = surf.size();
                    rects = vec![Rect::new(0, 0, before.0.max(after.0), before.1.max(after.1))];
                    surf.buffers_committed += 1;
                }
                self.damage_surface(c, child, &rects);
            }
            self.apply_children(c, child);
        }
    }

    /// What a commit means for a window or a menu: its first configure, mapping it, its new size.
    fn roles_after_commit(&mut self, c: usize, id: u32) -> Result<(), String> {
        let surf = self.client(c).surface(id)?;
        match surf.role {
            Role::Toplevel => {
                let Some(win) = surf.win else { return Ok(()) };
                if !surf.configure_sent {
                    surf.configure_sent = true;
                    self.send_configure(win);
                    return Ok(());
                }
                let surf = self.client(c).surface(id)?;
                let acked = surf.acked;
                let has = surf.content.is_some();
                let mapped = surf.mapped;
                let g = surf.geometry();
                if acked != 0 && has && !mapped {
                    self.client(c).surface(id)?.mapped = true;
                    let fx = self.wm.map(win, (g.w, g.h));
                    let at = self.wm.get(win).map(|w| w.rect).unwrap_or_default();
                    let app = self.client(c).surface(id)?.app_id.clone();
                    println!("helix-display: window {app} at {},{}, {}x{}", at.x, at.y, at.w, at.h);
                    self.apply(fx);
                    self.update_pointer(None);
                } else if mapped && !has {
                    self.client(c).surface(id)?.mapped = false;
                    self.dismiss_children_of(c, id);
                    let fx = self.wm.unmap(win);
                    self.apply(fx);
                    self.update_pointer(None);
                } else if mapped {
                    let fx = self.wm.resized(win, (g.w, g.h));
                    if !fx.is_empty() {
                        self.apply(fx);
                        self.update_pointer(None);
                    }
                }
            }
            Role::Popup => {
                let Some(p) = surf.popup.as_ref() else { return Ok(()) };
                let (object, parent, pos) = (p.object, p.parent, p.positioner);
                if !surf.configure_sent {
                    surf.configure_sent = true;
                    let Some(xdg) = surf.xdg else { return Ok(()) };
                    let origin = {
                        let cl = self.clients[c].as_ref().unwrap();
                        self.geometry_origin_in(cl, parent, 0)
                    };
                    let rel = wm::place_popup(&pos, origin.unwrap_or((0, 0)), self.wm.screen_rect());
                    let serial = self.next_serial();
                    let cl = self.client(c);
                    if let Some(p) = cl.surface(id)?.popup.as_mut() {
                        p.rel = rel;
                    }
                    cl.surface(id)?.last_serial = serial;
                    cl.send(Ev::new(object, 0).i(rel.x).i(rel.y).i(rel.w).i(rel.h));
                    cl.send(Ev::new(xdg, 0).u(serial));
                    return Ok(());
                }
                let (acked, has, mapped) = (surf.acked, surf.content.is_some(), surf.mapped);
                if acked != 0 && has && !mapped {
                    let parent_shown = self.shown(c, {
                        let cl = self.clients[c].as_ref().unwrap();
                        Server::root_of(cl, parent)
                    }) || self.client(c).surfaces.get(&parent).is_some_and(|x| x.mapped);
                    if !parent_shown {
                        // Its parent is not on the screen: it closes (X1: an X menu has no
                        // xdg_popup, object 0, to tell).
                        if object != 0 {
                            self.client(c).send(Ev::new(object, 1));
                        }
                        return Ok(());
                    }
                    self.client(c).surface(id)?.mapped = true;
                    self.popups.push((c, id));
                    let extent = self.popup_extent(c, id);
                    self.damage.add(extent);
                    println!("helix-display: wm: a menu at {},{}, {}x{}", extent.x, extent.y, extent.w, extent.h);
                    self.update_pointer(None);
                } else if mapped && !has {
                    self.unmap_popup(c, id);
                }
            }
            Role::Cursor => {
                if matches!(self.cursor, Cursor::Surface { c: cc, s, .. } if cc == c && s == id) {
                    let (cursor, at) = (self.cursor, self.pointer);
                    self.cursor = Cursor::Hidden;
                    self.set_cursor(cursor, at);
                }
            }
            Role::Sub | Role::None => {}
        }
        Ok(())
    }

    /// Where a menu and its subsurfaces cover the screen.
    fn popup_extent(&self, c: usize, s: u32) -> Rect {
        let Some(cl) = self.clients.get(c).and_then(|x| x.as_ref()) else { return Rect::default() };
        match Server::popup_origin(&self.wm, cl, s) {
            Some(o) => Server::reach(cl, s, 0).moved(o.0, o.1),
            None => Rect::default(),
        }
    }

    /// A menu leaves the screen (and the menus that hang from it).
    fn unmap_popup(&mut self, c: usize, s: u32) {
        let Some(at) = self.popups.iter().position(|&p| p == (c, s)) else { return };
        let extent = self.popup_extent(c, s);
        self.damage.add(extent);
        self.popups.remove(at);
        if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
            surf.mapped = false;
        }
        self.dismiss_children_of(c, s);
        if self.pointer_on.is_some_and(|p| p.0 == c) || self.implicit.is_some_and(|p| p.0 == c) {
            self.update_pointer(None);
        }
        self.sync_keyboard();
    }

    /// The menus whose parent is `s` close (popup_done).
    fn dismiss_children_of(&mut self, c: usize, s: u32) {
        let children: Vec<u32> = self
            .popups
            .iter()
            .filter(|p| p.0 == c)
            .filter(|p| {
                self.clients[c]
                    .as_ref()
                    .and_then(|cl| cl.surfaces.get(&p.1)?.popup.as_ref())
                    .is_some_and(|x| x.parent == s)
            })
            .map(|p| p.1)
            .collect();
        for child in children {
            let obj = self.client(c).surfaces.get(&child).and_then(|x| x.popup.as_ref()).map(|p| p.object);
            self.unmap_popup(c, child);
            if let Some(o) = obj.filter(|&o| o != 0) {
                self.client(c).send(Ev::new(o, 1));
            }
        }
    }

    /// The window of surface `s` goes (its xdg_toplevel was destroyed, or its surface).
    fn forget_toplevel(&mut self, c: usize, s: u32) {
        let Some(win) = self.client(c).surfaces.get(&s).and_then(|x| x.win) else { return };
        self.dismiss_children_of(c, s);
        if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
            surf.win = None;
            surf.toplevel = None;
            surf.mapped = false;
            surf.configure_sent = false;
            surf.role = Role::None;
        }
        let fx = self.wm.remove(win);
        self.windows.remove(&win);
        self.apply(fx);
        self.update_pointer(None);
    }

    /// A subsurface leaves its parent.
    fn unhook_sub(&mut self, c: usize, s: u32) {
        let reach = {
            let cl = self.client(c);
            Server::reach(cl, s, 0)
        };
        self.damage_surface(c, s, &[reach]);
        let cl = self.client(c);
        let Some(parent) = cl.surfaces.get_mut(&s).and_then(|x| x.sub.take()).map(|sub| sub.parent) else { return };
        if let Some(surf) = cl.surfaces.get_mut(&s) {
            surf.role = Role::None;
        }
        if let Some(p) = cl.surfaces.get_mut(&parent) {
            p.below.retain(|&x| x != s);
            p.above.retain(|&x| x != s);
        }
        self.update_reach(c, parent);
    }

    /// wl_subsurface.place_above and place_below: next to a sibling, or to its parent.
    fn restack_sub(&mut self, c: usize, s: u32, sibling: u32, above: bool) -> Result<(), String> {
        let cl = self.client(c);
        let parent = cl.surface(s)?.sub.as_ref().map(|x| x.parent).ok_or("not a subsurface")?;
        let p = cl.surface(parent)?;
        p.below.retain(|&x| x != s);
        p.above.retain(|&x| x != s);
        if sibling == parent {
            if above { p.above.insert(0, s) } else { p.below.push(s) }
        } else if let Some(i) = p.above.iter().position(|&x| x == sibling) {
            p.above.insert(if above { i + 1 } else { i }, s);
        } else if let Some(i) = p.below.iter().position(|&x| x == sibling) {
            p.below.insert(if above { i + 1 } else { i }, s);
        } else {
            p.above.push(s);
        }
        let reach = Server::reach(self.client(c), parent, 0);
        self.damage_surface(c, parent, &[reach]);
        Ok(())
    }

    /// A wl_surface goes: whatever it was, it is no longer.
    fn forget_surface(&mut self, c: usize, s: u32) {
        let role = self.client(c).surfaces.get(&s).map(|x| x.role);
        match role {
            Some(Role::Toplevel) => self.forget_toplevel(c, s),
            Some(Role::Popup) => self.unmap_popup(c, s),
            Some(Role::Sub) => self.unhook_sub(c, s),
            _ => {}
        }
        // Its own subsurfaces lose their parent.
        let children: Vec<u32> = self
            .client(c)
            .surfaces
            .get(&s)
            .map(|x| x.below.iter().chain(x.above.iter()).copied().collect())
            .unwrap_or_default();
        for child in children {
            if let Some(sub) = self.client(c).surfaces.get_mut(&child).and_then(|x| x.sub.as_mut()) {
                sub.parent = 0;
            }
        }
        if matches!(self.cursor, Cursor::Surface { c: cc, s: ss, .. } if cc == c && ss == s) {
            self.set_cursor(Cursor::Shape(deco::Shape::Arrow), self.pointer);
        }
        if self.pointer_on == Some((c, s)) {
            self.pointer_on = None;
        }
        if self.implicit == Some((c, s)) {
            self.implicit = None;
        }
        self.client(c).surfaces.remove(&s);
        if self.keyboard == Some((c, s)) {
            self.keyboard = None;
            self.sync_keyboard();
        }
    }

    /// A client that went: its windows go too, and what it did is said.
    fn drop_client(&mut self, c: usize, why: &str) {
        let wins: Vec<u32> = self.windows.iter().filter(|(_, w)| w.0 == c).map(|(&id, _)| id).collect();
        let popups: Vec<u32> = self.popups.iter().filter(|p| p.0 == c).map(|p| p.1).collect();
        for s in popups {
            self.unmap_popup(c, s);
        }
        for id in wins {
            let fx = self.wm.remove(id);
            self.windows.remove(&id);
            self.apply(fx);
        }
        if matches!(self.cursor, Cursor::Surface { c: cc, .. } if cc == c) {
            self.set_cursor(Cursor::Shape(deco::Shape::Arrow), self.pointer);
        }
        if self.pointer_on.is_some_and(|p| p.0 == c) {
            self.pointer_on = None;
        }
        if self.implicit.is_some_and(|p| p.0 == c) {
            self.implicit = None;
        }
        if self.keyboard.is_some_and(|k| k.0 == c) {
            self.keyboard = None;
        }
        let cl = self.clients[c].take().expect("a client that is there");
        self.data_client_gone(c);
        self.sync_keyboard();
        self.update_pointer(None);
        let median = |v: &Vec<u64>| {
            let mut v = v.clone();
            v.sort_unstable();
            v.get(v.len() / 2).copied().unwrap_or(0)
        };
        let (whole, part) = (median(&self.composed), median(&self.composed_part));
        for s in cl.surfaces.values().filter(|s| s.buffers_committed > 0 && s.role == Role::Toplevel) {
            println!(
                "helix-display: client {c} ({why}): {}: {} frames in {} ms; the whole screen composed and shown in {whole} us (median of {}); a part of it in {part} us (median of {})",
                s.app_id,
                s.buffers_committed,
                (s.last_us - s.first_us) / 1000,
                self.composed.len(),
                self.composed_part.len()
            );
        }
        for p in cl.pools.values() {
            sys::close(p.fd);
        }
        for fd in cl.fds {
            sys::close(fd);
        }
    }

    /// Serves what client `c` sent: an error if it is to go.
    fn serve(&mut self, c: usize) -> Result<(), String> {
        let cl = self.client(c);
        let fd = cl.stream.as_raw_fd();
        let n = sys::recv(fd, &mut cl.input, &mut cl.fds);
        if n == 0 {
            return Err("it closed the connection".into());
        }
        if n < 0 && n != -sys::EAGAIN && n != -sys::EINTR {
            return Err(format!("recvmsg: error {}", -n));
        }
        loop {
            let cl = self.client(c);
            if cl.input.len() < 8 {
                return Ok(());
            }
            let id = u32::from_le_bytes(cl.input[0..4].try_into().unwrap());
            let word = u32::from_le_bytes(cl.input[4..8].try_into().unwrap());
            let (size, opcode) = ((word >> 16) as usize, (word & 0xffff) as u16);
            if size < 8 || size % 4 != 0 {
                return Err(format!("a message of {size} bytes"));
            }
            if cl.input.len() < size {
                return Ok(());
            }
            let message: Vec<u8> = cl.input.drain(..size).collect();
            self.request(c, id, opcode, &message[8..])?;
        }
    }

    /// An order of the control connection, and its answer.
    fn order(&mut self, line: &str, watching: &mut bool) -> String {
        let order = match ctl::parse(line) {
            Ok(o) => o,
            Err(e) => return format!("error {e}\n"),
        };
        let result: Result<Vec<Effect>, &str> = match order {
            ctl::Order::List => {
                let mut out: String = self.wm.list().iter().map(ctl::window_line).collect();
                out.push_str(&format!("end {}\n", self.wm.version));
                return out;
            }
            ctl::Order::Watch => {
                *watching = true;
                Ok(Vec::new())
            }
            ctl::Order::Focus(id) if self.wm.listed(id) => Ok(self.wm.activate(id)),
            ctl::Order::Minimize(id) if self.wm.listed(id) => self.wm.minimize(id),
            ctl::Order::Maximize(id) if self.wm.listed(id) => self.wm.toggle_maximize(id),
            ctl::Order::Close(id) if self.wm.listed(id) => Ok(vec![Effect::Close(id)]),
            ctl::Order::Focus(_) | ctl::Order::Minimize(_) | ctl::Order::Maximize(_) | ctl::Order::Close(_) => {
                Err("no such window")
            }
            ctl::Order::Area(r) => {
                println!("helix-display: the work area {},{}, {}x{}", r.x, r.y, r.w, r.h);
                Ok(self.wm.set_area(r))
            }
            ctl::Order::Top(rects) => Ok(self.wm.set_top(rects)),
            ctl::Order::Listen { .. } => Err("listen comes with a socket's descriptor"),
        };
        match result {
            Ok(fx) => {
                self.apply(fx);
                self.update_pointer(None);
                "ok\n".into()
            }
            Err(e) => format!("error {e}\n"),
        }
    }

    /// Reads and answers what control connection `k` sent.
    fn control(&mut self, k: usize) {
        // W2: with recvmsg, for the descriptor `listen` brings.
        let fd = self.controls[k].stream.as_raw_fd();
        let conn = &mut self.controls[k];
        let n = sys::recv(fd, &mut conn.input, &mut conn.fds);
        if n == 0 || (n < 0 && n != -sys::EAGAIN && n != -sys::EINTR) {
            conn.gone = true;
            return;
        }
        if n < 0 {
            return;
        }
        loop {
            let Some(end) = self.controls[k].input.iter().position(|&b| b == b'\n') else {
                if self.controls[k].input.len() > ctl::MAX_LINE {
                    self.controls[k].out.extend_from_slice(b"error a line too long\n");
                    self.controls[k].gone = true;
                }
                return;
            };
            let line: Vec<u8> = self.controls[k].input.drain(..=end).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            let mut watching = self.controls[k].watching;
            // O1: `selection` is answered later, by data.rs; X1's `xwayland` and W2's `listen` take
            // descriptors.
            let answer = if text.trim() == "selection" {
                self.selection_order(k)
            } else if let Some(display) = text.strip_prefix("xwayland ") {
                // X1: an Xwayland's two connections (xwm.rs).
                let fds: Vec<RawFd> = self.controls[k].fds.drain(..).collect();
                match self.x11_adopt(display.trim(), fds) {
                    Ok(()) => "ok\n".to_string(),
                    Err(e) => format!("error {e}\n"),
                }
            } else {
                match ctl::parse(&text) {
                    Ok(ctl::Order::Listen { program_frame, app_id }) => self.listen(k, program_frame, app_id),
                    _ => self.order(&text, &mut watching),
                }
            };
            let conn = &mut self.controls[k];
            conn.watching = watching;
            conn.out.extend_from_slice(answer.as_bytes());
        }
    }
}

fn name_of(k: Kind) -> &'static str {
    match k {
        Kind::Display => "wl_display",
        Kind::Registry => "wl_registry",
        Kind::Callback => "wl_callback",
        Kind::Compositor => "wl_compositor",
        Kind::Subcompositor => "wl_subcompositor",
        Kind::Subsurface => "wl_subsurface",
        Kind::Region => "wl_region",
        Kind::Surface => "wl_surface",
        Kind::Shm => "wl_shm",
        Kind::Pool => "wl_shm_pool",
        Kind::Buffer => "wl_buffer",
        Kind::Seat => "wl_seat",
        Kind::Pointer => "wl_pointer",
        Kind::Keyboard => "wl_keyboard",
        Kind::Touch => "wl_touch",
        Kind::DataManager => "wl_data_device_manager",
        Kind::DataDevice => "wl_data_device",
        Kind::DataSource => "wl_data_source",
        Kind::DataOffer => "wl_data_offer",
        Kind::Output => "wl_output",
        Kind::WmBase => "xdg_wm_base",
        Kind::Positioner => "xdg_positioner",
        Kind::XdgSurface => "xdg_surface",
        Kind::Toplevel => "xdg_toplevel",
        Kind::Popup => "xdg_popup",
        Kind::DecoManager => "zxdg_decoration_manager_v1",
        Kind::Decoration => "zxdg_toplevel_decoration_v1",
        Kind::KdeManager => "org_kde_kwin_server_decoration_manager",
        Kind::KdeDecoration => "org_kde_kwin_server_decoration",
        Kind::XwaylandShell => "xwayland_shell_v1",
        Kind::XwaylandSurface => "xwayland_surface_v1",
        Kind::ConstraintsManager => "zwp_pointer_constraints_v1",
        Kind::LockedPointer => "zwp_locked_pointer_v1",
        Kind::ConfinedPointer => "zwp_confined_pointer_v1",
        Kind::RelativeManager => "zwp_relative_pointer_manager_v1",
        Kind::RelativePointer => "zwp_relative_pointer_v1",
    }
}

/// dup(2), with close-on-exec: each keymap event gets its own descriptor of the keymap.
unsafe fn libc_dup(fd: RawFd) -> RawFd {
    unsafe { sys::syscall(72, fd as u64, 1030, 3, 0, 0, 0) as RawFd } // fcntl(F_DUPFD_CLOEXEC, 3)
}

/// On Linux, the text console stops drawing on the framebuffer (KDSETMODE, KD_GRAPHICS). Where
/// there is no console, nothing happens.
fn quiet_console() {
    if let Ok(tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty0") {
        sys::ioctl(tty.as_raw_fd(), 0x4b3a, 1 as *mut u8);
        std::mem::forget(tty);
    }
}

/// A listening socket at `path`, made anew, without blocking.
fn listen(path: &str) -> UnixListener {
    let _ = std::fs::remove_file(path);
    match UnixListener::bind(path) {
        Ok(l) => {
            l.set_nonblocking(true).expect("a listening socket");
            l
        }
        Err(e) => {
            println!("helix-display: {path}: {e}");
            std::process::exit(1);
        }
    }
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().is_some_and(|w| w == "ctl") {
        std::process::exit(ctl::client(&words[1..]));
    }
    // X1: a program of X11 with its own Xwayland (x11run.rs).
    if words.first().is_some_and(|w| w == "x11") {
        std::process::exit(x11run::main(&words[1..]));
    }
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let name = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let path = format!("{dir}/{name}");
    // B1: its own folder, only its account's, if it is not there (the system boot's,
    // /tmp/helix/display): nobody else connects; helix-session hands a session its connection.
    if std::env::var("XDG_RUNTIME_DIR").is_ok() && !std::path::Path::new(&dir).exists() {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    }
    let screen = match Screen::open() {
        Ok(s) => s,
        Err(e) => {
            println!("helix-display: {e}");
            std::process::exit(1);
        }
    };
    // B1: console 1 of the kernel's (HELIX_CONSOLE_CLAIM); on Linux, ENOTTY, and nothing changes.
    let claimed = sys::ioctl(screen.fd(), CONSOLE_CLAIM, std::ptr::without_provenance_mut(1));
    if claimed == -1 || claimed == -13 {
        println!("helix-display: the kernel did not give it the screen (error {})", -claimed);
        std::process::exit(1);
    }
    let consoles = claimed == 0;
    let mut in_front = !consoles || sys::ioctl(screen.fd(), CONSOLE_STATE, std::ptr::null_mut()) != 0;
    let listener = listen(&path);
    // C1: the control connection, for whoever is the session.
    let ctl_path = format!("{dir}/helix-display.ctl");
    let ctl_listener = listen(&ctl_path);
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&ctl_path, std::fs::Permissions::from_mode(0o600));
    }
    sys::on_sigterm();
    let mut keymap = sys::anonymous_file("helix-keymap", &dir).expect("a file for the keymap");
    keymap.write_all(KEYMAP.as_bytes()).and_then(|_| keymap.write_all(&[0])).expect("the keymap written");
    quiet_console();
    let devices = input::open();
    let (width, height) = (screen.width as i32, screen.height as i32);
    let mut server = Server {
        screen,
        font: deco::Font::load(),
        clients: Vec::new(),
        wm: wm::Wm::new(width, height),
        windows: HashMap::new(),
        popups: Vec::new(),
        keyboard: None,
        pointer_on: None,
        implicit: None,
        relative: None,
        buttons: 0,
        eaten: false,
        pointer: (width / 2, height / 2),
        cursor: Cursor::Shape(deco::Shape::Arrow),
        keymap,
        keymap_size: KEYMAP.len() as u32 + 1,
        serial: 0,
        depressed: 0,
        locked: 0,
        damage: paint::Damage::default(),
        last_paint: 0,
        composed: Vec::new(),
        composed_part: Vec::new(),
        controls: Vec::new(),
        told: 0,
        log_keys: std::env::var("HELIX_DISPLAY_KEYS").as_deref() != Ok("quiet"),
        away_focus: None,
        clipboard: data::Clipboard::default(),
        x11: Vec::new(),
    };
    server.damage.add(server.wm.screen_rect());
    server.paint();
    println!(
        "helix-display: ready on {path}, the screen {}x{}, {} input device(s)",
        server.screen.width,
        server.screen.height,
        devices.len()
    );
    let _ = std::io::stdout().flush();
    let mut pending: Vec<(Option<i32>, Option<i32>, i32, i32)> = vec![(None, None, 0, 0); devices.len()];
    let mut ending: Option<u64> = None;
    loop {
        // SIGTERM: every window is asked to close (xdg_toplevel.close), and the server ends
        // when its clients have gone, or 2 s after.
        if sys::TERM.load(std::sync::atomic::Ordering::SeqCst) && ending.is_none() {
            ending = Some(sys::now_us());
            for cl in server.clients.iter_mut().flatten() {
                for (t, _) in cl.all(Kind::Toplevel) {
                    cl.send(Ev::new(t, 1));
                }
                cl.flush();
            }
        }
        if let Some(since) = ending
            && (server.clients.iter().all(|c| c.is_none()) || sys::now_us() - since > 2_000_000)
        {
            for c in 0..server.clients.len() {
                if server.clients[c].is_some() {
                    server.drop_client(c, "the server ended");
                }
            }
            println!("helix-display: ended");
            let _ = std::io::stdout().flush();
            let _ = std::fs::remove_file(&ctl_path);
            std::process::exit(0);
        }
        let mut fds: Vec<(RawFd, i16)> = vec![(listener.as_raw_fd(), POLLIN), (ctl_listener.as_raw_fd(), POLLIN)];
        fds.extend(devices.iter().map(|d| (d.fd(), POLLIN)));
        let live: Vec<usize> = (0..server.clients.len()).filter(|&c| server.clients[c].is_some()).collect();
        fds.extend(live.iter().map(|&c| (server.clients[c].as_ref().unwrap().stream.as_raw_fd(), POLLIN)));
        fds.extend(server.controls.iter().map(|k| (k.stream.as_raw_fd(), POLLIN)));
        let polled = server.controls.len();
        let handed = server.handed_fds();
        fds.extend(handed.iter().map(|&(_, fd)| (fd, POLLIN)));
        // X1: the window manager's connection to each Xwayland.
        let xpolled = server.x11_poll();
        let xbase = fds.len();
        fds.extend(xpolled.iter().map(|&(_, fd)| (fd, POLLIN)));
        // B1: the kernel says (POLLPRI) when its console comes to the front or goes behind.
        if consoles {
            fds.push((server.screen.fd(), POLLPRI));
        }
        // Something to paint: not before 1/60 s after the last time; nothing, or behind: no limit.
        let timeout = if server.wants_paint() && in_front {
            let since = sys::now_us().saturating_sub(server.last_paint);
            (paint::FRAME_US.saturating_sub(since)).div_ceil(1000) as i32
        } else {
            -1
        };
        let timeout = if ending.is_some() { timeout.clamp(0, 100) } else { timeout };
        let got = sys::poll(&fds, timeout);
        if consoles && got.last().is_some_and(|&r| r & POLLPRI != 0) {
            let now = sys::ioctl(server.screen.fd(), CONSOLE_STATE, std::ptr::null_mut()) == 1;
            if now != in_front {
                in_front = now;
                if now { server.come_back() } else { server.go_behind() }
            }
        }
        if got[0] != 0 {
            while let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(true);
                server.clients.push(Some(Client::new(stream)));
            }
        }
        if got[1] != 0 {
            while let Ok((stream, _)) = ctl_listener.accept() {
                if server.controls.len() >= ctl::MAX_CONNECTIONS {
                    continue;
                }
                let _ = stream.set_nonblocking(true);
                server.controls.push(Control {
                    stream,
                    input: Vec::new(),
                    out: Vec::new(),
                    watching: false,
                    gone: false,
                    fds: VecDeque::new(),
                    handed: None,
                });
            }
        }
        for (i, d) in devices.iter().enumerate() {
            if got[2 + i] != 0 {
                for e in d.events() {
                    match (e.kind, e.code) {
                        (input::EV_KEY, code) if code < input::BUTTONS => {
                            if e.value != 2 {
                                server.key(code, e.value == 1);
                            }
                        }
                        (input::EV_KEY, code) => server.button(code, e.value == 1),
                        (input::EV_ABS, input::ABS_X) => pending[i].0 = Some(e.value),
                        (input::EV_ABS, input::ABS_Y) => pending[i].1 = Some(e.value),
                        (input::EV_REL, input::REL_X) => pending[i].2 += e.value,
                        (input::EV_REL, input::REL_Y) => pending[i].3 += e.value,
                        (input::EV_SYN, input::SYN_REPORT) => {
                            let (w, h) = (server.screen.width as i64, server.screen.height as i64);
                            let mut p = server.pointer;
                            if let Some(x) = pending[i].0 {
                                p.0 = (x as i64 * w / d.abs_range.0 as i64) as i32;
                            }
                            if let Some(y) = pending[i].1 {
                                p.1 = (y as i64 * h / d.abs_range.1 as i64) as i32;
                            }
                            p.0 = (p.0 + pending[i].2).clamp(0, w as i32 - 1);
                            p.1 = (p.1 + pending[i].3).clamp(0, h as i32 - 1);
                            pending[i] = (None, None, 0, 0);
                            if p != server.pointer {
                                server.relative = Some((p.0 - server.pointer.0, p.1 - server.pointer.1));
                                server.moved(p);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let base = 2 + devices.len();
        for (j, &c) in live.iter().enumerate() {
            if got[base + j] != 0
                && server.clients[c].is_some()
                && let Err(why) = server.serve(c)
            {
                server.drop_client(c, &why);
            }
        }
        let base = base + live.len();
        for k in 0..polled {
            if got.get(base + k).is_some_and(|&g| g != 0) {
                server.control(k);
            }
        }
        for (j, &(k, _)) in handed.iter().enumerate() {
            if got.get(base + polled + j).is_some_and(|&g| g != 0) {
                server.accept_handed(k);
            }
        }
        // X1: what the Xwaylands said, and what wm.rs wants told to them.
        server.x11_step(&xpolled, got.get(xbase..xbase + xpolled.len()).unwrap_or(&[]));
        if in_front && server.wants_paint() && sys::now_us().saturating_sub(server.last_paint) >= paint::FRAME_US {
            server.paint();
        }
        for c in 0..server.clients.len() {
            if let Some(cl) = server.clients[c].as_mut() {
                cl.flush();
                if cl.gone {
                    server.drop_client(c, "its socket broke");
                }
            }
        }
        // Those who watch hear that the list changed.
        if server.wm.version != server.told {
            server.told = server.wm.version;
            let line = format!("changed {}\n", server.told);
            for k in server.controls.iter_mut().filter(|k| k.watching) {
                k.out.extend_from_slice(line.as_bytes());
            }
        }
        for k in &mut server.controls {
            while !k.out.is_empty() {
                match k.stream.write(&k.out) {
                    Ok(n) if n > 0 => {
                        k.out.drain(..n);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if k.out.len() > 1 << 20 {
                            k.gone = true;
                        }
                        break;
                    }
                    _ => {
                        k.gone = true;
                        break;
                    }
                }
            }
        }
        // X1: descriptors a closing connection brought and no order took, closed.
        for k in server.controls.iter().filter(|k| k.gone) {
            k.fds.iter().for_each(|&fd| sys::close(fd));
        }
        server.controls.retain(|k| !k.gone);
        let _ = std::io::stdout().flush();
    }
}
