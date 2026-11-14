//! helix-display (hito N12, docs/nucleo.md): Hélix's display server. It speaks Wayland, a public
//! protocol, on $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY (/tmp and wayland-0 if they are not set), to
//! the programs that draw in windows, and gives them:
//!
//! - wl_compositor 4, wl_shm 1 (XRGB8888 and ARGB8888, both taken as opaque) and xdg_wm_base 2;
//! - wl_seat 6: a keyboard, with the XKB keymap «us» of keymap-us.xkb, and a pointer;
//! - wl_output 3, and wl_data_device_manager 3, empty (no clipboard yet);
//! - hito N13: xdg_popup (GTK's tooltips and menus), over its parent where its positioner says,
//!   closed by a press outside it.
//!
//! It puts every window on the screen (/dev/fb0) at a fixed place, one after the other (hito
//! N13: or over the whole screen, if it asks to be fullscreen), gives the keyboard to the last one, and the pointer to the one under it, from the evdev devices
//! (/dev/input/event*). It draws its own cursor. It runs on Linux as it is, which is what
//! Hélix is compared with. What it does goes to its standard output, a line each.

mod input;
mod screen;
mod sys;

use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::Rc;

use screen::{Screen, Window};
use sys::Mapped;

const KEYMAP: &str = include_str!("../keymap-us.xkb");

/// The globals, as (name, interface, version): a name is its place here, plus one.
const GLOBALS: [(&str, u32); 6] = [
    ("wl_compositor", 4),
    ("wl_shm", 1),
    ("wl_seat", 6),
    ("wl_data_device_manager", 3),
    ("wl_output", 3),
    ("xdg_wm_base", 2),
];

/// Where the first window goes, and how far from the one before each next one is.
const FIRST: (i32, i32) = (32, 32);
const STEP: (i32, i32) = (48, 48);

/// The XKB modifiers of keymap-us.xkb, by their bit.
const SHIFT: u32 = 1;
const LOCK: u32 = 2;
const CONTROL: u32 = 4;
const MOD1: u32 = 8;
const MOD4: u32 = 64;

const POLLIN: i16 = 1;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Display,
    Registry,
    Callback,
    Compositor,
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
    Output,
    WmBase,
    Positioner,
    XdgSurface,
    Toplevel,
    Popup,
}

/// Hito N13: what an xdg_positioner says, for a popup (GTK's tooltips and menus): its size, the
/// rectangle of the parent it is anchored to, the anchor and gravity (xdg-shell's enums) and an
/// offset; of its constraints, only sliding into the screen (the rest: where it asks).
#[derive(Clone, Copy, Default)]
struct Placement {
    size: (i32, i32),
    rect: (i32, i32, i32, i32),
    anchor: u32,
    gravity: u32,
    offset: (i32, i32),
    /// constraint_adjustment: slide_x (1) and slide_y (2) are applied, within the screen.
    adjust: u32,
}

impl Placement {
    /// Where the popup goes, from its parent's window geometry, as xdg-shell says: the anchor's
    /// point of the rectangle, the popup on the gravity's side of it, then the offset.
    fn at(&self) -> (i32, i32) {
        // anchor and gravity: 0 none, 1 top, 2 bottom, 3 left, 4 right, 5 top_left,
        // 6 bottom_left, 7 top_right, 8 bottom_right: (left, right, top, bottom).
        fn sides(e: u32) -> (bool, bool, bool, bool) {
            (matches!(e, 3 | 5 | 6), matches!(e, 4 | 7 | 8), matches!(e, 1 | 5 | 7), matches!(e, 2 | 6 | 8))
        }
        let (x, y, w, h) = self.rect;
        let (left, right, top, bottom) = sides(self.anchor);
        let ax = if left {
            x
        } else if right {
            x + w
        } else {
            x + w / 2
        };
        let ay = if top {
            y
        } else if bottom {
            y + h
        } else {
            y + h / 2
        };
        let (gl, gr, gt, gb) = sides(self.gravity);
        let (pw, ph) = self.size;
        let px = if gl {
            ax - pw
        } else if gr {
            ax
        } else {
            ax - pw / 2
        };
        let py = if gt {
            ay - ph
        } else if gb {
            ay
        } else {
            ay - ph / 2
        };
        (px + self.offset.0, py + self.offset.1)
    }
}

struct Object {
    kind: Kind,
    version: u32,
    /// For an xdg_surface or an xdg_toplevel, its wl_surface.
    surface: u32,
}

struct Pool {
    fd: RawFd,
    memory: Rc<Mapped>,
}

struct Buffer {
    memory: Rc<Mapped>,
    offset: usize,
    width: usize,
    height: usize,
    stride: usize,
}

#[derive(Default)]
struct Surface {
    /// What the next commit attaches: nothing said, no buffer, or this one.
    attach: Option<Option<u32>>,
    pending_frames: Vec<u32>,
    frames: Vec<u32>,
    /// Its pixels, copied from the buffer last committed: (width, height, pixels).
    content: Option<(usize, usize, Vec<u32>)>,
    toplevel: Option<u32>,
    xdg: Option<u32>,
    configure_sent: bool,
    acked: bool,
    /// Hito N13: it asked for the whole screen (xdg_toplevel.set_fullscreen).
    fullscreen: bool,
    /// Hito N13: a popup (a tooltip, a menu): its xdg_popup, its parent's wl_surface, and where it
    /// goes and how big, from the parent's window geometry (its positioner, when it was made).
    popup: Option<u32>,
    parent: u32,
    placed_at: (i32, i32),
    size: (i32, i32),
    /// Its positioner's slide_x (1) and slide_y (2).
    slide: u32,
    /// Where its window geometry starts in it (xdg_surface.set_window_geometry): a popup is placed
    /// from there.
    geometry: (i32, i32),
    mapped: bool,
    at: (i32, i32),
    app_id: String,
    buffers_committed: u64,
    first_us: u64,
    last_us: u64,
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
    /// Hito N13: what each xdg_positioner says.
    positioners: HashMap<u32, Placement>,
    gone: bool,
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
}

impl Client {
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

    fn flush(&mut self) {
        while !self.out.is_empty() {
            let fds: Vec<RawFd> = self.out_fds.drain(..).collect();
            let n = sys::send(self.stream.as_raw_fd(), &self.out, &fds);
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

struct Server {
    screen: Screen,
    clients: Vec<Option<Client>>,
    /// The windows on the screen, from the bottom up: (client, wl_surface).
    windows: Vec<(usize, u32)>,
    placed: i32,
    keyboard: Option<(usize, u32)>,
    pointer_on: Option<(usize, u32)>,
    pointer: (i32, i32),
    keymap: std::fs::File,
    keymap_size: u32,
    serial: u32,
    depressed: u32,
    locked: u32,
    dirty: bool,
    composed: Vec<u64>,
}

impl Server {
    fn next_serial(&mut self) -> u32 {
        self.serial += 1;
        self.serial
    }

    fn client(&mut self, c: usize) -> &mut Client {
        self.clients[c].as_mut().expect("a client that is there")
    }

    fn request(&mut self, c: usize, id: u32, opcode: u16, args: &[u8]) -> Result<(), String> {
        let kind = self.client(c).kind_of(id).ok_or(format!("a request to object {id}, which is not there"))?;
        let version = self.client(c).objects[&id].version;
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
                let cl = self.client(c);
                cl.new_object(reg, Kind::Registry, 1, 0)?;
                for (i, (name, v)) in GLOBALS.iter().enumerate() {
                    cl.send(Ev::new(reg, 0).u(i as u32 + 1).s(name).u(*v));
                }
            }
            (Kind::Registry, 0) => {
                let name = a.u()?;
                let interface = a.s()?;
                let v = a.u()?;
                let new = a.u()?;
                let &(global, most) = GLOBALS.get(name as usize - 1).ok_or(format!("no global {name}"))?;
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
                self.unmap(c, id);
                let cl = self.client(c);
                cl.surfaces.remove(&id);
                cl.delete(id);
            }
            (Kind::Surface, 1) => {
                let buffer = a.u()?;
                let s = self.client(c).surfaces.get_mut(&id).ok_or("a surface that is gone")?;
                s.attach = Some((buffer != 0).then_some(buffer));
            }
            (Kind::Surface, 3) => {
                let cb = a.u()?;
                let cl = self.client(c);
                cl.new_object(cb, Kind::Callback, 1, 0)?;
                cl.surfaces.get_mut(&id).ok_or("a surface that is gone")?.pending_frames.push(cb);
            }
            (Kind::Surface, 6) => self.commit(c, id)?,
            (Kind::Surface, _) => {} // damage, regions, transform, scale, offset: the whole of it is shown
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
                cl.buffers.insert(b, Buffer { memory, offset, width, height, stride });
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
            (Kind::Pointer, 0) => {} // set_cursor: the server's own arrow is drawn
            (Kind::DataManager, 0) => self.client(c).new_object(a.u()?, Kind::DataSource, version, 0)?,
            (Kind::DataManager, 1) => self.client(c).new_object(a.u()?, Kind::DataDevice, version, 0)?,
            (Kind::DataSource, 1) | (Kind::DataDevice, 2) => self.client(c).delete(id),
            (Kind::DataSource, _) | (Kind::DataDevice, _) => {}
            (Kind::WmBase, 0) => self.client(c).delete(id),
            (Kind::WmBase, 1) => {
                let p = a.u()?;
                let cl = self.client(c);
                cl.new_object(p, Kind::Positioner, version, 0)?;
                cl.positioners.insert(p, Placement::default());
            }
            // Hito N13: what a positioner says (size, anchor rectangle, anchor, gravity, offset).
            (Kind::Positioner, 1..=6) => {
                let cl = self.client(c);
                let p = cl.positioners.entry(id).or_default();
                match opcode {
                    1 => p.size = (a.i()?, a.i()?),
                    2 => p.rect = (a.i()?, a.i()?, a.i()?, a.i()?),
                    3 => p.anchor = a.u()?,
                    4 => p.gravity = a.u()?,
                    5 => p.adjust = a.u()?,
                    6 => p.offset = (a.i()?, a.i()?),
                    _ => {}
                }
            }
            // Hito N13: get_popup (GTK's tooltips and menus): made, placed by its positioner from
            // its parent, and configured at its first commit, as a toplevel is.
            (Kind::XdgSurface, 2) => {
                let (p, parent, positioner) = (a.u()?, a.u()?, a.u()?);
                let cl = self.client(c);
                let s = cl.objects[&id].surface;
                let parent_surface = cl.objects.get(&parent).map(|o| o.surface).unwrap_or(0);
                let place = cl.positioners.get(&positioner).copied().unwrap_or_default();
                cl.new_object(p, Kind::Popup, version, s)?;
                let surf = cl.surfaces.get_mut(&s).ok_or("a surface that is gone")?;
                surf.popup = Some(p);
                surf.parent = parent_surface;
                surf.placed_at = place.at();
                surf.size = place.size;
                surf.slide = place.adjust & 3;
            }
            (Kind::XdgSurface, 3) => {
                let (x, y) = (a.i()?, a.i()?);
                let s = self.client(c).objects[&id].surface;
                if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
                    surf.geometry = (x, y);
                }
            }
            // xdg_popup.destroy: off the screen; grab: it takes the keyboard while it is there.
            (Kind::Popup, 0) => {
                let s = self.client(c).objects[&id].surface;
                self.unmap(c, s);
                if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
                    surf.popup = None;
                }
                self.client(c).delete(id);
            }
            (Kind::Popup, 1) => {
                let s = self.client(c).objects[&id].surface;
                if self.client(c).surfaces.get(&s).is_some_and(|surf| surf.mapped) {
                    self.focus_keyboard(Some((c, s)));
                }
            }
            (Kind::Popup, _) => {}
            (Kind::WmBase, 2) => {
                let (x, s) = (a.u()?, a.u()?);
                let cl = self.client(c);
                if cl.kind_of(s) != Some(Kind::Surface) {
                    return Err(format!("get_xdg_surface of {s}, not a surface"));
                }
                cl.new_object(x, Kind::XdgSurface, version, s)?;
                cl.surfaces.get_mut(&s).ok_or("a surface that is gone")?.xdg = Some(x);
            }
            (Kind::WmBase, 3) | (Kind::Positioner, _) if opcode != 0 || kind == Kind::WmBase => {}
            (Kind::Positioner, 0) => {
                let cl = self.client(c);
                cl.positioners.remove(&id);
                cl.delete(id);
            }
            (Kind::XdgSurface, 0) | (Kind::Toplevel, 0) => {
                let s = self.client(c).objects[&id].surface;
                if kind == Kind::Toplevel {
                    self.unmap(c, s);
                    if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
                        surf.toplevel = None;
                    }
                }
                self.client(c).delete(id);
            }
            (Kind::XdgSurface, 1) => {
                let t = a.u()?;
                let s = self.client(c).objects[&id].surface;
                let cl = self.client(c);
                cl.new_object(t, Kind::Toplevel, version, s)?;
                cl.surfaces.get_mut(&s).ok_or("a surface that is gone")?.toplevel = Some(t);
            }
            (Kind::XdgSurface, 4) => {
                let s = self.client(c).objects[&id].surface;
                if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
                    surf.acked = true;
                }
            }
            (Kind::XdgSurface, _) => {}
            (Kind::Toplevel, 3) => {
                let app = a.s()?;
                let s = self.client(c).objects[&id].surface;
                if let Some(surf) = self.client(c).surfaces.get_mut(&s) {
                    surf.app_id = app;
                }
            }
            // Hito N13: set_fullscreen (11) and unset_fullscreen (12), configured again if the
            // first configure went already.
            (Kind::Toplevel, 11 | 12) => {
                let s = self.client(c).objects[&id].surface;
                let again = match self.client(c).surfaces.get_mut(&s) {
                    Some(surf) => {
                        surf.fullscreen = opcode == 11;
                        surf.configure_sent
                    }
                    None => false,
                };
                if again {
                    self.configure(c, s);
                }
            }
            (Kind::Toplevel, _) => {}
            (k, op) => {
                return Err(format!("request {op} to a {}, not known", name_of(k)));
            }
        }
        Ok(())
    }

    fn bind(&mut self, c: usize, global: &str, v: u32, new: u32) -> Result<(), String> {
        let (w, h) = (self.screen.width as i32, self.screen.height as i32);
        let cl = self.client(c);
        match global {
            "wl_compositor" => cl.new_object(new, Kind::Compositor, v, 0)?,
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
            _ => cl.new_object(new, Kind::WmBase, v, 0)?,
        }
        Ok(())
    }

    fn commit(&mut self, c: usize, id: u32) -> Result<(), String> {
        let cl = self.client(c);
        let s = cl.surfaces.get_mut(&id).ok_or("a surface that is gone")?;
        let frames = std::mem::take(&mut s.pending_frames);
        s.frames.extend(frames);
        let attach = s.attach.take();
        let mut released = None;
        match attach {
            Some(Some(b)) => {
                let buf = cl.buffers.get(&b).ok_or(format!("buffer {b}, which is not there"))?;
                let bytes = buf.memory.bytes();
                let mut pixels = Vec::with_capacity(buf.width * buf.height);
                for y in 0..buf.height {
                    let line = &bytes[buf.offset + y * buf.stride..buf.offset + y * buf.stride + buf.width * 4];
                    pixels.extend(line.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])));
                }
                let (w, h) = (buf.width, buf.height);
                let s = cl.surfaces.get_mut(&id).unwrap();
                s.content = Some((w, h, pixels));
                s.buffers_committed += 1;
                let now = sys::now_us();
                if s.first_us == 0 {
                    s.first_us = now;
                }
                s.last_us = now;
                released = Some(b);
            }
            Some(None) => cl.surfaces.get_mut(&id).unwrap().content = None,
            None => {}
        }
        if let Some(b) = released {
            cl.send(Ev::new(b, 0));
        }
        let s = cl.surfaces.get_mut(&id).unwrap();
        if (s.toplevel.is_some() || s.popup.is_some()) && s.xdg.is_some() && !s.configure_sent {
            s.configure_sent = true;
            self.configure(c, id);
        }
        let s = self.client(c).surfaces.get(&id).unwrap();
        let role = s.toplevel.is_some() || s.popup.is_some();
        let (ready, has, mapped) = (s.acked && role, s.content.is_some(), s.mapped);
        if ready && has && !mapped {
            self.map(c, id);
        } else if mapped && !has {
            self.unmap(c, id);
        }
        self.dirty = true;
        Ok(())
    }

    /// xdg_toplevel.configure and xdg_surface.configure: the size the client chooses (0, 0), or,
    /// fullscreen, the screen's, with the states FULLSCREEN (2) and ACTIVATED (4).
    fn configure(&mut self, c: usize, id: u32) {
        let (w, h) = (self.screen.width as i32, self.screen.height as i32);
        let serial = self.next_serial();
        let cl = self.client(c);
        let Some(s) = cl.surfaces.get(&id) else { return };
        // Hito N13: a popup, where its positioner put it and the size it asked for; slid into
        // the screen if it allows that (a tooltip near the screen's edge).
        if let (Some(p), Some(x)) = (s.popup, s.xdg) {
            let ((mut px, mut py), (pw, ph), slide, parent) = (s.placed_at, s.size, s.slide, s.parent);
            let (pat, pgeo) = cl.surfaces.get(&parent).map_or(((0, 0), (0, 0)), |p| (p.at, p.geometry));
            let (ox, oy) = (pat.0 + pgeo.0, pat.1 + pgeo.1);
            if slide & 1 != 0 {
                px = px.min(w - pw - ox).max(-ox);
            }
            if slide & 2 != 0 {
                py = py.min(h - ph - oy).max(-oy);
            }
            if let Some(s) = cl.surfaces.get_mut(&id) {
                s.placed_at = (px, py);
            }
            cl.send(Ev::new(p, 0).i(px).i(py).i(pw).i(ph));
            cl.send(Ev::new(x, 0).u(serial));
            return;
        }
        let (Some(t), Some(x), full) = (s.toplevel, s.xdg, s.fullscreen) else { return };
        if full {
            let states: Vec<u8> = [2u32, 4].iter().flat_map(|v| v.to_le_bytes()).collect();
            cl.send(Ev::new(t, 0).i(w).i(h).array(&states));
        } else {
            cl.send(Ev::new(t, 0).i(0).i(0).array(&[]));
        }
        cl.send(Ev::new(x, 0).u(serial));
    }

    fn map(&mut self, c: usize, id: u32) {
        // Hito N13: a popup goes over its parent, where it was placed from the parent's window
        // geometry and less its own (a shadow GTK draws around it), and does not take the keyboard.
        let popup =
            self.client(c).surfaces.get(&id).filter(|s| s.popup.is_some()).map(|s| (s.parent, s.placed_at, s.geometry));
        if let Some((parent, (px, py), (gx, gy))) = popup {
            let (pat, pgeo) = self.client(c).surfaces.get(&parent).map_or(((0, 0), (0, 0)), |p| (p.at, p.geometry));
            let at = (pat.0 + pgeo.0 + px - gx, pat.1 + pgeo.1 + py - gy);
            let s = self.client(c).surfaces.get_mut(&id).unwrap();
            s.mapped = true;
            s.at = at;
            let (w, h) = s.content.as_ref().map(|c| (c.0, c.1)).unwrap_or((0, 0));
            println!("helix-display: popup at {},{}, {w}x{h}", at.0, at.1);
            self.windows.push((c, id));
            self.update_pointer(None);
            return;
        }
        let full = self.client(c).surfaces.get(&id).is_some_and(|s| s.fullscreen);
        let at = if full { (0, 0) } else { (FIRST.0 + STEP.0 * self.placed, FIRST.1 + STEP.1 * self.placed) };
        if !full {
            self.placed += 1;
        }
        let s = self.client(c).surfaces.get_mut(&id).unwrap();
        s.mapped = true;
        s.at = at;
        let (w, h) = s.content.as_ref().map(|c| (c.0, c.1)).unwrap_or((0, 0));
        println!("helix-display: window {} at {},{}, {w}x{h}", s.app_id, at.0, at.1);
        self.windows.push((c, id));
        self.focus_keyboard(Some((c, id)));
        self.update_pointer(None);
    }

    fn unmap(&mut self, c: usize, id: u32) {
        let Some(at) = self.windows.iter().position(|&w| w == (c, id)) else { return };
        self.windows.remove(at);
        if let Some(s) = self.clients[c].as_mut().and_then(|cl| cl.surfaces.get_mut(&id)) {
            s.mapped = false;
        }
        if self.keyboard == Some((c, id)) {
            self.keyboard = None;
            self.focus_keyboard(self.windows.last().copied());
        }
        if self.pointer_on == Some((c, id)) {
            self.pointer_on = None;
        }
        self.update_pointer(None);
        self.dirty = true;
    }

    fn focus_keyboard(&mut self, to: Option<(usize, u32)>) {
        if self.keyboard == to {
            return;
        }
        if let Some((c, s)) = self.keyboard
            && let Some(cl) = self.clients[c].as_mut()
        {
            self.serial += 1;
            let serial = self.serial;
            for (k, _) in cl.all(Kind::Keyboard) {
                cl.send(Ev::new(k, 2).u(serial).u(s));
            }
        }
        self.keyboard = to;
        if let Some((c, s)) = to {
            self.serial += 1;
            let (serial, mods) = (self.serial, (self.depressed, self.locked));
            let cl = self.client(c);
            for (k, _) in cl.all(Kind::Keyboard) {
                cl.send(Ev::new(k, 1).u(serial).u(s).array(&[]));
                cl.send(Ev::new(k, 4).u(serial).u(mods.0).u(0).u(mods.1).u(0));
            }
        }
    }

    /// The window under the pointer, from the top down, and where in it.
    fn under(&self) -> Option<((usize, u32), (i32, i32))> {
        for &(c, id) in self.windows.iter().rev() {
            let s = self.clients[c].as_ref()?.surfaces.get(&id)?;
            let (w, h) = s.content.as_ref().map(|c| (c.0 as i32, c.1 as i32))?;
            let (x, y) = (self.pointer.0 - s.at.0, self.pointer.1 - s.at.1);
            if (0..w).contains(&x) && (0..h).contains(&y) {
                return Some(((c, id), (x, y)));
            }
        }
        None
    }

    /// Tells the pointer's window it left or came, and where it is (`time`: it moved).
    fn update_pointer(&mut self, time: Option<u32>) {
        let now = self.under();
        let target = now.map(|n| n.0);
        if target != self.pointer_on {
            if let Some((c, s)) = self.pointer_on
                && let Some(cl) = self.clients[c].as_mut()
            {
                self.serial += 1;
                let serial = self.serial;
                for (p, v) in cl.all(Kind::Pointer) {
                    cl.send(Ev::new(p, 1).u(serial).u(s));
                    if v >= 5 {
                        cl.send(Ev::new(p, 5));
                    }
                }
            }
            self.pointer_on = target;
            if let Some(((c, s), (x, y))) = now {
                self.serial += 1;
                let serial = self.serial;
                let cl = self.client(c);
                for (p, v) in cl.all(Kind::Pointer) {
                    cl.send(Ev::new(p, 0).u(serial).u(s).fixed(x).fixed(y));
                    if v >= 5 {
                        cl.send(Ev::new(p, 5));
                    }
                }
            }
        } else if let (Some(t), Some(((c, _), (x, y)))) = (time, now) {
            let cl = self.client(c);
            for (p, v) in cl.all(Kind::Pointer) {
                cl.send(Ev::new(p, 2).u(t).fixed(x).fixed(y));
                if v >= 5 {
                    cl.send(Ev::new(p, 5));
                }
            }
        }
    }

    fn key(&mut self, code: u16, pressed: bool) {
        println!("helix-display: key {code} {}", if pressed { "down" } else { "up" });
        let time = sys::now_ms();
        let bit = match code {
            42 | 54 => SHIFT,
            29 | 97 => CONTROL,
            56 | 100 => MOD1,
            125 | 126 => MOD4,
            _ => 0,
        };
        if let Some((c, _)) = self.keyboard {
            self.serial += 1;
            let serial = self.serial;
            let cl = self.client(c);
            for (k, _) in cl.all(Kind::Keyboard) {
                cl.send(Ev::new(k, 3).u(serial).u(time).u(code as u32).u(pressed as u32));
            }
        }
        let before = (self.depressed, self.locked);
        if bit != 0 {
            if pressed { self.depressed |= bit } else { self.depressed &= !bit }
        }
        if code == 58 && pressed {
            self.locked ^= LOCK;
        }
        if (self.depressed, self.locked) != before
            && let Some((c, _)) = self.keyboard
        {
            self.serial += 1;
            let (serial, mods) = (self.serial, (self.depressed, self.locked));
            let cl = self.client(c);
            for (k, _) in cl.all(Kind::Keyboard) {
                cl.send(Ev::new(k, 4).u(serial).u(mods.0).u(0).u(mods.1).u(0));
            }
        }
    }

    fn button(&mut self, code: u16, pressed: bool) {
        println!("helix-display: button {code} {}", if pressed { "down" } else { "up" });
        let time = sys::now_ms();
        // Hito N13: a press outside the popups on the screen closes them (xdg_popup.popup_done),
        // the last one first, as a menu closes when one clicks elsewhere.
        if pressed {
            let outside: Vec<(usize, u32)> = self
                .windows
                .iter()
                .rev()
                .filter(|&&w| Some(w) != self.pointer_on)
                .filter_map(|&(c, s)| {
                    let p = self.clients[c].as_ref()?.surfaces.get(&s)?.popup?;
                    Some((c, p))
                })
                .collect();
            for (c, p) in outside {
                self.client(c).send(Ev::new(p, 1));
            }
        }
        if let Some((c, s)) = self.pointer_on {
            self.serial += 1;
            let serial = self.serial;
            let cl = self.client(c);
            for (p, v) in cl.all(Kind::Pointer) {
                cl.send(Ev::new(p, 3).u(serial).u(time).u(code as u32).u(pressed as u32));
                if v >= 5 {
                    cl.send(Ev::new(p, 5));
                }
            }
            if pressed {
                self.focus_keyboard(Some((c, s)));
            }
        }
    }

    fn input(&mut self, device: &input::Device, pending: &mut (Option<i32>, Option<i32>, i32, i32)) {
        for e in device.events() {
            match (e.kind, e.code) {
                (input::EV_KEY, code) if code < input::BUTTONS => {
                    if e.value != 2 {
                        self.key(code, e.value == 1);
                    }
                }
                (input::EV_KEY, code) => self.button(code, e.value == 1),
                (input::EV_ABS, input::ABS_X) => pending.0 = Some(e.value),
                (input::EV_ABS, input::ABS_Y) => pending.1 = Some(e.value),
                (input::EV_REL, input::REL_X) => pending.2 += e.value,
                (input::EV_REL, input::REL_Y) => pending.3 += e.value,
                (input::EV_SYN, input::SYN_REPORT) => {
                    let (w, h) = (self.screen.width as i64, self.screen.height as i64);
                    let mut p = self.pointer;
                    if let Some(x) = pending.0 {
                        p.0 = (x as i64 * w / device.abs_range.0 as i64) as i32;
                    }
                    if let Some(y) = pending.1 {
                        p.1 = (y as i64 * h / device.abs_range.1 as i64) as i32;
                    }
                    p.0 = (p.0 + pending.2).clamp(0, w as i32 - 1);
                    p.1 = (p.1 + pending.3).clamp(0, h as i32 - 1);
                    *pending = (None, None, 0, 0);
                    if p != self.pointer {
                        println!("helix-display: pointer at {},{}", p.0, p.1);
                        self.pointer = p;
                        self.update_pointer(Some(sys::now_ms()));
                        self.dirty = true;
                    }
                }
                _ => {}
            }
        }
    }

    fn compose(&mut self) {
        let t0 = sys::now_us();
        let mut windows = Vec::new();
        for &(c, id) in &self.windows {
            let Some(s) = self.clients[c].as_ref().and_then(|cl| cl.surfaces.get(&id)) else { continue };
            if let Some((w, h, pixels)) = &s.content {
                windows.push(Window { x: s.at.0, y: s.at.1, width: *w, height: *h, pixels });
            }
        }
        let cursor = self.pointer;
        self.screen.compose(&windows, cursor);
        self.screen.show();
        self.composed.push(sys::now_us() - t0);
        let time = sys::now_ms();
        for cl in self.clients.iter_mut().flatten() {
            let mut done = Vec::new();
            for s in cl.surfaces.values_mut() {
                done.append(&mut s.frames);
            }
            done.sort_unstable();
            for cb in done {
                cl.send(Ev::new(cb, 0).u(time));
                cl.delete(cb);
            }
        }
        self.dirty = false;
    }

    /// A client that went: its windows go too, and what it did is said.
    fn drop_client(&mut self, c: usize, why: &str) {
        let ids: Vec<u32> = self.windows.iter().filter(|w| w.0 == c).map(|w| w.1).collect();
        for id in ids {
            self.unmap(c, id);
        }
        let cl = self.clients[c].take().expect("a client that is there");
        let mut composed = self.composed.clone();
        composed.sort_unstable();
        let median = composed.get(composed.len() / 2).copied().unwrap_or(0);
        for s in cl.surfaces.values().filter(|s| s.buffers_committed > 0) {
            println!(
                "helix-display: client {c} ({why}): {}: {} frames in {} ms; the whole screen composed and shown in {median} us (median of {})",
                s.app_id,
                s.buffers_committed,
                (s.last_us - s.first_us) / 1000,
                composed.len()
            );
        }
        for p in cl.pools.values() {
            sys::close(p.fd);
        }
        for fd in cl.fds {
            sys::close(fd);
        }
        self.dirty = true;
    }

    /// Serves what client `c` sent: false if it is to go.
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
}

fn name_of(k: Kind) -> &'static str {
    match k {
        Kind::Display => "wl_display",
        Kind::Registry => "wl_registry",
        Kind::Callback => "wl_callback",
        Kind::Compositor => "wl_compositor",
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
        Kind::Output => "wl_output",
        Kind::WmBase => "xdg_wm_base",
        Kind::Positioner => "xdg_positioner",
        Kind::XdgSurface => "xdg_surface",
        Kind::Toplevel => "xdg_toplevel",
        Kind::Popup => "xdg_popup",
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

fn main() {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let name = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let path = format!("{dir}/{name}");
    let screen = match Screen::open() {
        Ok(s) => s,
        Err(e) => {
            println!("helix-display: {e}");
            std::process::exit(1);
        }
    };
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            println!("helix-display: {path}: {e}");
            std::process::exit(1);
        }
    };
    listener.set_nonblocking(true).expect("a listening socket");
    sys::on_sigterm();
    let mut keymap = sys::anonymous_file("helix-keymap", &dir).expect("a file for the keymap");
    keymap.write_all(KEYMAP.as_bytes()).and_then(|_| keymap.write_all(&[0])).expect("the keymap written");
    quiet_console();
    let devices = input::open();
    let mut server = Server {
        screen,
        clients: Vec::new(),
        windows: Vec::new(),
        placed: 0,
        keyboard: None,
        pointer_on: None,
        pointer: (0, 0),
        keymap,
        keymap_size: KEYMAP.len() as u32 + 1,
        serial: 0,
        depressed: 0,
        locked: 0,
        dirty: true,
        composed: Vec::new(),
    };
    server.pointer = (server.screen.width as i32 / 2, server.screen.height as i32 / 2);
    server.compose();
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
            std::process::exit(0);
        }
        let mut fds: Vec<(RawFd, i16)> = vec![(listener.as_raw_fd(), POLLIN)];
        fds.extend(devices.iter().map(|d| (d.fd(), POLLIN)));
        let live: Vec<usize> = (0..server.clients.len()).filter(|&c| server.clients[c].is_some()).collect();
        fds.extend(live.iter().map(|&c| (server.clients[c].as_ref().unwrap().stream.as_raw_fd(), POLLIN)));
        let got = sys::poll(&fds, if ending.is_some() { 100 } else { -1 });
        if got[0] != 0 {
            while let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(true);
                server.clients.push(Some(Client {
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
                }));
            }
        }
        for (i, d) in devices.iter().enumerate() {
            if got[1 + i] != 0 {
                server.input(d, &mut pending[i]);
            }
        }
        for (j, &c) in live.iter().enumerate() {
            if got[1 + devices.len() + j] != 0
                && let Err(why) = server.serve(c)
            {
                server.drop_client(c, &why);
            }
        }
        if server.dirty {
            server.compose();
        }
        for c in 0..server.clients.len() {
            if let Some(cl) = server.clients[c].as_mut() {
                cl.flush();
                if cl.gone {
                    server.drop_client(c, "its socket broke");
                }
            }
        }
        let _ = std::io::stdout().flush();
    }
}
