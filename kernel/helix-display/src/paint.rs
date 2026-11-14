//! Painting (docs/ampliacion.md, C1): only what changed (the damage), at most 60 times a
//! second, and the frame callbacks of what is on the screen after it. Each damaged rectangle is
//! put together whole, from the bottom up: the ground, the windows with their frames, the
//! desktop's regions over them, the menus and the cursor; and then copied to the framebuffer.

use crate::deco::{self, Canvas};
use crate::seat::Cursor;
use crate::surface::Content;
use crate::wm::{self, Rect};
use crate::{Client, Ev, Server, sys};

/// Between two paintings, at least this long (60 a second).
pub const FRAME_US: u64 = 16_000;
/// The most rectangles kept apart; with more, the one that has them all.
const MAX_RECTS: usize = 16;

#[derive(Default)]
pub struct Damage {
    rects: Vec<Rect>,
}

impl Damage {
    pub fn add(&mut self, r: Rect) {
        if r.is_empty() || self.rects.iter().any(|d| d.intersect(&r) == r) {
            return;
        }
        self.rects.retain(|d| r.intersect(d) != *d);
        self.rects.push(r);
        if self.rects.len() > MAX_RECTS {
            let all = self.rects.iter().fold(Rect::default(), |a, b| a.union(b));
            self.rects = vec![all];
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    fn take(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.rects)
    }
}

/// Puts `content` with its corner at `origin` on the canvas, inside `clip`: copied if it is
/// opaque, else blended over (its pixels are premultiplied). The canvas keeps no alpha.
pub fn blit(c: &mut Canvas, content: &Content, origin: (i32, i32), clip: Rect) {
    let r = Rect::new(origin.0, origin.1, content.w as i32, content.h as i32).intersect(&clip).intersect(&c.rect());
    if r.is_empty() {
        return;
    }
    for y in r.y..r.bottom() {
        let from = (y - origin.1) as usize * content.w + (r.x - origin.0) as usize;
        let src = &content.px[from..from + r.w as usize];
        let at = y as usize * c.w + r.x as usize;
        let dst = &mut c.px[at..at + r.w as usize];
        if !content.translucent {
            for (d, &s) in dst.iter_mut().zip(src) {
                *d = s & 0x00ff_ffff;
            }
            continue;
        }
        for (d, &s) in dst.iter_mut().zip(src) {
            let a = s >> 24;
            if a == 0xff {
                *d = s & 0x00ff_ffff;
            } else if a != 0 || s & 0x00ff_ffff != 0 {
                let keep = 255 - a;
                let mix = |shift: u32| {
                    let sc = (s >> shift) & 0xff;
                    let dc = (*d >> shift) & 0xff;
                    ((sc + (dc * keep + 127) / 255).min(255)) << shift
                };
                *d = mix(16) | mix(8) | mix(0);
            }
        }
    }
}

impl Server {
    /// Draws the tree of surface `s` of `cl`, its corner at `origin`, inside `clip`: the
    /// subsurfaces under it, itself, and those over it.
    fn draw_tree(canvas: &mut Canvas, cl: &Client, s: u32, origin: (i32, i32), clip: Rect, depth: u32) {
        let Some(surf) = cl.surfaces.get(&s) else { return };
        if depth > 32 {
            return;
        }
        let child = |canvas: &mut Canvas, id: &u32| {
            if let Some(sub) = cl.surfaces.get(id).and_then(|x| x.sub.as_ref()) {
                Server::draw_tree(canvas, cl, *id, (origin.0 + sub.at.0, origin.1 + sub.at.1), clip, depth + 1);
            }
        };
        for id in &surf.below {
            child(canvas, id);
        }
        if let Some(content) = &surf.content {
            blit(canvas, content, origin, clip);
        }
        for id in &surf.above {
            child(canvas, id);
        }
    }

    /// Whether something waits to be painted: damage, or frame callbacks of what is shown.
    pub(crate) fn wants_paint(&self) -> bool {
        if !self.damage.is_empty() {
            return true;
        }
        self.clients.iter().enumerate().any(|(c, cl)| {
            cl.as_ref()
                .is_some_and(|cl| cl.surfaces.iter().any(|(&s, surf)| !surf.frames.is_empty() && self.shown(c, s)))
        })
    }

    /// Paints what is damaged, and answers the frame callbacks of what is on the screen.
    pub(crate) fn paint(&mut self) {
        let rects = self.damage.take();
        let screen_rect = self.wm.screen_rect();
        let t0 = sys::now_us();
        let mut whole = false;
        for r in &rects {
            let r = r.intersect(&screen_rect);
            if r.is_empty() {
                continue;
            }
            whole |= r == screen_rect;
            self.paint_rect(r);
            self.screen.show_rect(r);
        }
        if !rects.is_empty() {
            let took = sys::now_us() - t0;
            if whole { self.composed.push(took) } else { self.composed_part.push(took) }
        }
        self.last_paint = sys::now_us();
        let time = sys::now_ms();
        let shown: Vec<(usize, Vec<u32>)> = (0..self.clients.len())
            .filter_map(|c| {
                let cl = self.clients[c].as_ref()?;
                let ids: Vec<u32> = cl
                    .surfaces
                    .iter()
                    .filter(|(s, x)| !x.frames.is_empty() && self.shown(c, **s))
                    .map(|(s, _)| *s)
                    .collect();
                (!ids.is_empty()).then_some((c, ids))
            })
            .collect();
        for (c, ids) in shown {
            let cl = self.client(c);
            let mut done = Vec::new();
            for s in ids {
                if let Some(surf) = cl.surfaces.get_mut(&s) {
                    done.append(&mut surf.frames);
                }
            }
            done.sort_unstable();
            for cb in done {
                cl.send(Ev::new(cb, 0).u(time));
                cl.delete(cb);
            }
        }
    }

    fn paint_rect(&mut self, r: Rect) {
        let Server { screen, clients, wm, windows, popups, font, cursor, pointer, .. } = self;
        let (w, h) = (screen.width, screen.height);
        let mut canvas = Canvas { px: &mut screen.canvas, w, h };
        canvas.fill(r, r, deco::GROUND);
        let tree_of = |id: u32| -> Option<(&Client, u32)> {
            let &(c, s) = windows.get(&id)?;
            Some((clients.get(c)?.as_ref()?, s))
        };
        for &id in &wm.stack {
            let Some(win) = wm.get(id) else { continue };
            if win.minimized || !win.mapped {
                continue;
            }
            if let Some((cl, s)) = tree_of(id) {
                let g = cl.surfaces.get(&s).map(|x| x.geometry()).unwrap_or_default();
                Server::draw_tree(&mut canvas, cl, s, (win.rect.x - g.x, win.rect.y - g.y), r, 0);
            }
            let hover = wm.hover.filter(|h| h.0 == id).map(|h| h.1);
            deco::draw_frame(&mut canvas, r, win, wm.focus == Some(id), hover, font);
        }
        // The desktop's regions over the windows.
        if let Some(d) = wm.desktop()
            && let Some((cl, s)) = tree_of(d)
            && let Some(win) = wm.get(d)
        {
            for t in &wm.top {
                let clip = r.intersect(t);
                if !clip.is_empty() {
                    let g = cl.surfaces.get(&s).map(|x| x.geometry()).unwrap_or_default();
                    Server::draw_tree(&mut canvas, cl, s, (win.rect.x - g.x, win.rect.y - g.y), clip, 0);
                }
            }
        }
        // The menus, from the bottom up.
        let menus: Vec<(usize, u32)> = popups.clone();
        for (c, s) in menus {
            let Some(cl) = clients.get(c).and_then(|x| x.as_ref()) else { continue };
            if let Some(o) = Server::popup_origin(wm, cl, s) {
                Server::draw_tree(&mut canvas, cl, s, o, r, 0);
            }
        }
        // The cursor.
        match *cursor {
            Cursor::Shape(shape) => deco::draw_cursor(&mut canvas, r, shape, *pointer),
            Cursor::Surface { c, s, hot } => {
                if let Some(content) =
                    clients.get(c).and_then(|x| x.as_ref()).and_then(|cl| cl.surfaces.get(&s)?.content.as_ref())
                {
                    blit(&mut canvas, content, (pointer.0 - hot.0, pointer.1 - hot.1), r);
                }
            }
            Cursor::Hidden => {}
        }
    }

    /// Where a menu's surface has its corner, with the window manager as it is (for painting,
    /// where `self` is borrowed in parts).
    pub(crate) fn popup_origin(wm: &wm::Wm, cl: &Client, s: u32) -> Option<(i32, i32)> {
        let mut chain = Vec::new();
        let mut at = s;
        for _ in 0..32 {
            let surf = cl.surfaces.get(&at)?;
            match surf.role {
                crate::surface::Role::Popup => {
                    let p = surf.popup.as_ref()?;
                    chain.push((p.rel, surf.geometry()));
                    at = p.parent;
                }
                crate::surface::Role::Toplevel => {
                    let w = wm.get(surf.win?)?;
                    // From the parent window's geometry, down the chain of menus.
                    let mut corner = (w.rect.x, w.rect.y);
                    let mut origin = corner;
                    for (rel, g) in chain.iter().rev() {
                        let geo = (corner.0 + rel.x, corner.1 + rel.y);
                        origin = (geo.0 - g.x, geo.1 - g.y);
                        corner = geo;
                    }
                    return Some(origin);
                }
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_keeps_few_rects() {
        let mut d = Damage::default();
        d.add(Rect::new(0, 0, 10, 10));
        d.add(Rect::new(2, 2, 3, 3)); // inside: nothing new
        assert_eq!(d.rects.len(), 1);
        d.add(Rect::new(-5, -5, 30, 30)); // over it: it replaces it
        assert_eq!(d.rects, vec![Rect::new(-5, -5, 30, 30)]);
        for i in 0..20 {
            d.add(Rect::new(100 + i * 20, 0, 5, 5));
        }
        // Never more than 16, and nothing lost.
        assert!(d.rects.len() <= MAX_RECTS);
        let all = d.rects.iter().fold(Rect::default(), |a, b| a.union(b));
        assert_eq!(all, Rect::new(-5, -5, 100 + 19 * 20 + 5 + 5, 30));
        for i in 0..20 {
            let r = Rect::new(100 + i * 20, 0, 5, 5);
            assert!(d.rects.iter().any(|d| d.intersect(&r) == r));
        }
    }

    #[test]
    fn blending() {
        let mut px = vec![0x0010_2030u32; 4];
        let mut c = Canvas { px: &mut px, w: 2, h: 2 };
        let all = c.rect();
        // Opaque: copied, without its alpha.
        let opaque = Content { w: 1, h: 1, px: vec![0xff11_2233], translucent: false };
        blit(&mut c, &opaque, (0, 0), all);
        // Half: premultiplied 0x40 of white over the ground.
        let half = Content { w: 1, h: 1, px: vec![0x8080_8080], translucent: true };
        blit(&mut c, &half, (1, 0), all);
        // Nothing: what was there.
        let none = Content { w: 1, h: 1, px: vec![0], translucent: true };
        blit(&mut c, &none, (0, 1), all);
        // Outside the clip: nothing either.
        blit(&mut c, &opaque, (1, 1), Rect::new(0, 0, 1, 1));
        assert_eq!(px[0], 0x0011_2233);
        let keep = |v: u32| (v * 127 + 127) / 255;
        assert_eq!(px[1], ((0x80 + keep(0x10)) << 16) | ((0x80 + keep(0x20)) << 8) | (0x80 + keep(0x30)));
        assert_eq!(px[2], 0x0010_2030);
        assert_eq!(px[3], 0x0010_2030);
    }
}
