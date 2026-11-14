//! Surfaces (docs/ampliacion.md, C1): what a wl_surface holds, what its commit does (the
//! pixels it copies, only the damaged part when it can; a synchronized subsurface keeps them
//! until its parent's commit), where it is on the screen, how far its tree of subsurfaces
//! reaches, and which of its surfaces is under a point.

use crate::sys::Mapped;
use crate::wm::{Positioner, Rect};
use crate::{Client, Server};
use std::rc::Rc;

/// The pixels of a surface, copied from the buffer it committed: 0xAARRGGBB, premultiplied, the
/// alpha 0xff where the buffer has none (XRGB8888).
pub struct Content {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    /// Some pixel is not opaque: it is blended over what is under it.
    pub translucent: bool,
}

pub struct Buffer {
    pub memory: Rc<Mapped>,
    pub offset: usize,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    /// wl_shm's format: 0 ARGB8888, 1 XRGB8888.
    pub format: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Role {
    #[default]
    None,
    Toplevel,
    Popup,
    Sub,
    Cursor,
}

/// The decoration a program chose for its window (xdg-decoration or KDE's): with none said,
/// helix-display's frame.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Deco {
    #[default]
    Unset,
    Server,
    Client,
}

/// What a synchronized subsurface committed, waiting for its parent's commit.
#[derive(Default)]
pub struct Cached {
    pub content: Option<Option<Content>>,
    pub damage: Vec<Rect>,
    pub frames: Vec<u32>,
}

pub struct Sub {
    pub parent: u32,
    pub at: (i32, i32),
    pub pending_at: Option<(i32, i32)>,
    pub sync: bool,
    pub cached: Option<Cached>,
}

pub struct Popup {
    pub object: u32,
    /// The wl_surface of its parent (a window or another menu).
    pub parent: u32,
    pub positioner: Positioner,
    /// Where it is, from the corner of its parent's geometry.
    pub rel: Rect,
    pub grab: bool,
}

#[derive(Default)]
pub struct Surface {
    /// What the next commit attaches: nothing said, no buffer, or this one.
    pub attach: Option<Option<u32>>,
    pub damage: Vec<Rect>,
    pub pending_frames: Vec<u32>,
    pub pending_geometry: Option<Rect>,
    pub frames: Vec<u32>,
    pub content: Option<Content>,
    pub geometry: Option<Rect>,
    pub role: Role,
    pub xdg: Option<u32>,
    pub toplevel: Option<u32>,
    pub popup: Option<Popup>,
    /// Its window in the window manager (a toplevel).
    pub win: Option<u32>,
    pub sub: Option<Sub>,
    /// Its subsurfaces under it and over it, each list from the bottom up.
    pub below: Vec<u32>,
    pub above: Vec<u32>,
    pub configure_sent: bool,
    pub last_serial: u32,
    pub acked: u32,
    pub answered: u32,
    pub mapped: bool,
    pub app_id: String,
    pub deco: Deco,
    pub buffers_committed: u64,
    pub first_us: u64,
    pub last_us: u64,
}

impl Surface {
    /// The window geometry: what xdg_surface.set_window_geometry said, or the whole buffer.
    pub fn geometry(&self) -> Rect {
        let (w, h) = self.content.as_ref().map_or((0, 0), |c| (c.w as i32, c.h as i32));
        match self.geometry {
            Some(g) if !g.is_empty() => g,
            _ => Rect::new(0, 0, w, h),
        }
    }

    pub fn size(&self) -> (i32, i32) {
        self.content.as_ref().map_or((0, 0), |c| (c.w as i32, c.h as i32))
    }
}

/// The damaged rectangles of a buffer `w` by `h`, inside it; all of it if none was said.
fn clamp_damage(damage: &[Rect], w: usize, h: usize) -> Vec<Rect> {
    let all = Rect::new(0, 0, w as i32, h as i32);
    if damage.is_empty() {
        return vec![all];
    }
    damage.iter().map(|r| r.intersect(&all)).filter(|r| !r.is_empty()).collect()
}

/// Copies `rects` of `buf` into `content`; whether any pixel copied is not opaque.
fn copy_rects(buf: &Buffer, content: &mut Content, rects: &[Rect]) -> bool {
    let bytes = buf.memory.bytes();
    let mut translucent = false;
    for r in rects {
        for y in r.y as usize..r.bottom() as usize {
            let from = buf.offset + y * buf.stride + r.x as usize * 4;
            let line = &bytes[from..from + r.w as usize * 4];
            let to = &mut content.px[y * content.w + r.x as usize..y * content.w + r.right() as usize];
            let (pixels, _) = line.as_chunks::<4>();
            if buf.format == 1 {
                for (d, p) in to.iter_mut().zip(pixels) {
                    *d = u32::from_le_bytes([p[0], p[1], p[2], 0xff]);
                }
            } else {
                for (d, p) in to.iter_mut().zip(pixels) {
                    translucent |= p[3] != 0xff;
                    *d = u32::from_le_bytes(*p);
                }
            }
        }
    }
    translucent
}

/// The pixels of `buf`, all of them.
pub fn full_copy(buf: &Buffer) -> Content {
    let mut c = Content { w: buf.width, h: buf.height, px: vec![0; buf.width * buf.height], translucent: false };
    c.translucent = copy_rects(buf, &mut c, &[Rect::new(0, 0, buf.width as i32, buf.height as i32)]);
    c
}

/// `buf` into `content` where it changed (`damage`), if it is the same size; else all of it.
/// The rectangles copied.
pub fn update(content: &mut Option<Content>, buf: &Buffer, damage: &[Rect]) -> Vec<Rect> {
    if let Some(c) = content.as_mut()
        && c.w == buf.width
        && c.h == buf.height
    {
        let rects = clamp_damage(damage, buf.width, buf.height);
        let whole = rects.len() == 1 && rects[0] == Rect::new(0, 0, buf.width as i32, buf.height as i32);
        let t = copy_rects(buf, c, &rects);
        c.translucent = if whole { t } else { c.translucent | t };
        return rects;
    }
    *content = Some(full_copy(buf));
    vec![Rect::new(0, 0, buf.width as i32, buf.height as i32)]
}

impl Server {
    /// Where surface `s` of client `c` has its corner on the screen, if it is on it.
    pub(crate) fn origin(&self, c: usize, s: u32) -> Option<(i32, i32)> {
        let cl = self.clients.get(c)?.as_ref()?;
        self.origin_in(cl, s, 0)
    }

    fn origin_in(&self, cl: &Client, s: u32, depth: u32) -> Option<(i32, i32)> {
        if depth > 32 {
            return None;
        }
        let surf = cl.surfaces.get(&s)?;
        let g = surf.geometry();
        match surf.role {
            Role::Toplevel => {
                let w = self.wm.get(surf.win?)?;
                Some((w.rect.x - g.x, w.rect.y - g.y))
            }
            Role::Popup => {
                let p = surf.popup.as_ref()?;
                let parent = self.geometry_origin_in(cl, p.parent, depth + 1)?;
                Some((parent.0 + p.rel.x - g.x, parent.1 + p.rel.y - g.y))
            }
            Role::Sub => {
                let sub = surf.sub.as_ref()?;
                let o = self.origin_in(cl, sub.parent, depth + 1)?;
                Some((o.0 + sub.at.0, o.1 + sub.at.1))
            }
            Role::Cursor | Role::None => None,
        }
    }

    /// Where the corner of a surface's window geometry is on the screen.
    pub(crate) fn geometry_origin_in(&self, cl: &Client, s: u32, depth: u32) -> Option<(i32, i32)> {
        let o = self.origin_in(cl, s, depth)?;
        let g = cl.surfaces.get(&s)?.geometry();
        Some((o.0 + g.x, o.1 + g.y))
    }

    /// The surface its tree hangs from (itself, if it is no subsurface).
    pub(crate) fn root_of(cl: &Client, mut s: u32) -> u32 {
        for _ in 0..32 {
            match cl.surfaces.get(&s).and_then(|x| x.sub.as_ref()) {
                Some(sub) => s = sub.parent,
                None => break,
            }
        }
        s
    }

    /// Whether a surface is on the screen now (its window not minimized, its menu open, its
    /// parent shown, or the cursor's).
    pub(crate) fn shown(&self, c: usize, s: u32) -> bool {
        let Some(cl) = self.clients.get(c).and_then(|x| x.as_ref()) else { return false };
        self.shown_in(c, cl, s, 0)
    }

    fn shown_in(&self, c: usize, cl: &Client, s: u32, depth: u32) -> bool {
        let Some(surf) = cl.surfaces.get(&s) else { return false };
        if depth > 32 {
            return false;
        }
        match surf.role {
            Role::Toplevel => surf.mapped && surf.win.is_some_and(|w| self.wm.shown(w)),
            Role::Popup => {
                surf.mapped
                    && surf
                        .popup
                        .as_ref()
                        .is_some_and(|p| self.shown_in(c, cl, Server::root_of(cl, p.parent), depth + 1))
            }
            Role::Sub => surf.sub.as_ref().is_some_and(|sub| self.shown_in(c, cl, sub.parent, depth + 1)),
            Role::Cursor => {
                matches!(self.cursor, crate::seat::Cursor::Surface { c: cc, s: ss, .. } if cc == c && ss == s)
            }
            Role::None => false,
        }
    }

    /// How far a surface and its subsurfaces reach, from its own corner.
    pub(crate) fn reach(cl: &Client, s: u32, depth: u32) -> Rect {
        let Some(surf) = cl.surfaces.get(&s) else { return Rect::default() };
        let (w, h) = surf.size();
        let mut r = Rect::new(0, 0, w, h);
        if depth > 32 {
            return r;
        }
        for &child in surf.below.iter().chain(surf.above.iter()) {
            if let Some(sub) = cl.surfaces.get(&child).and_then(|x| x.sub.as_ref()) {
                r = r.union(&Server::reach(cl, child, depth + 1).moved(sub.at.0, sub.at.1));
            }
        }
        r
    }

    /// The surface of the tree of `s` (whose corner is at `origin`) that is at `p`, from the
    /// top down, and where in it.
    pub(crate) fn surface_at(
        cl: &Client,
        s: u32,
        origin: (i32, i32),
        p: (i32, i32),
        depth: u32,
    ) -> Option<(u32, (i32, i32))> {
        let surf = cl.surfaces.get(&s)?;
        if depth > 32 {
            return None;
        }
        let child_at = |child: &u32| -> Option<(u32, (i32, i32))> {
            let sub = cl.surfaces.get(child)?.sub.as_ref()?;
            Server::surface_at(cl, *child, (origin.0 + sub.at.0, origin.1 + sub.at.1), p, depth + 1)
        };
        if let Some(hit) = surf.above.iter().rev().find_map(child_at) {
            return Some(hit);
        }
        let (w, h) = surf.size();
        if Rect::new(origin.0, origin.1, w, h).contains(p) {
            return Some((s, (p.0 - origin.0, p.1 - origin.1)));
        }
        surf.below.iter().rev().find_map(child_at)
    }

    /// The screen's damage for what surface `s` changed (`rects`, in its own coordinates), if
    /// it is on the screen.
    pub(crate) fn damage_surface(&mut self, c: usize, s: u32, rects: &[Rect]) {
        if !self.shown(c, s) {
            return;
        }
        if let Some(o) = self.origin(c, s) {
            for r in rects {
                self.damage.add(r.moved(o.0, o.1));
            }
        }
    }

    /// A window's surfaces changed how far they reach: the window manager is told.
    pub(crate) fn update_reach(&mut self, c: usize, s: u32) {
        let Some(cl) = self.clients.get(c).and_then(|x| x.as_ref()) else { return };
        let root = Server::root_of(cl, s);
        let Some(surf) = cl.surfaces.get(&root) else { return };
        let Some(win) = surf.win else { return };
        let g = surf.geometry();
        let reach = Server::reach(cl, root, 0).moved(-g.x, -g.y);
        let fx = self.wm.set_reach(win, reach);
        self.apply(fx);
    }
}
