//! The seat (docs/ampliacion.md, C1): where the pointer is and whose it is, the buttons (the
//! window manager's on a frame, the program's on its content, and the program keeps the
//! pointer while a button is held), the keys (Alt+Tab and Alt+F4 are the window manager's), the
//! keyboard's focus (a menu with a grab, else the window the window manager says), and the
//! cursor (the program's over it, helix-display's elsewhere).

use crate::deco::{self, Shape};
use crate::surface::Role;
use crate::wm::{Hit, Part, Rect};
use crate::{Ev, Kind, Server, sys};

/// What cursor is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cursor {
    Shape(Shape),
    /// A program's surface, with its hot spot.
    Surface {
        c: usize,
        s: u32,
        hot: (i32, i32),
    },
    Hidden,
}

/// The XKB modifiers of keymap-us.xkb, by their bit.
pub const SHIFT: u32 = 1;
pub const LOCK: u32 = 2;
pub const CONTROL: u32 = 4;
pub const MOD1: u32 = 8;
pub const MOD4: u32 = 64;

/// What is under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// A program's surface, and where in it.
    Surface(usize, u32, (i32, i32)),
    /// A window's frame.
    Frame(u32, Part),
    Nothing,
}

impl Server {
    /// What is at `p`: the menus first, then the desktop's regions over the windows, then the
    /// windows with their frames, then the desktop.
    pub(crate) fn target_at(&self, p: (i32, i32)) -> Target {
        for &(c, s) in self.popups.iter().rev() {
            let Some(cl) = self.clients.get(c).and_then(|x| x.as_ref()) else { continue };
            if let Some(o) = Server::popup_origin(&self.wm, cl, s)
                && let Some((hit, local)) = Server::surface_at(cl, s, o, p, 0)
            {
                return Target::Surface(c, hit, local);
            }
        }
        let content = |id: u32| -> Target {
            let Some(&(c, s)) = self.windows.get(&id) else { return Target::Nothing };
            let Some(cl) = self.clients.get(c).and_then(|x| x.as_ref()) else { return Target::Nothing };
            let Some(o) = self.origin(c, s) else { return Target::Nothing };
            match Server::surface_at(cl, s, o, p, 0) {
                Some((hit, local)) => Target::Surface(c, hit, local),
                None => Target::Surface(c, s, (p.0 - o.0, p.1 - o.1)),
            }
        };
        match self.wm.hit(p) {
            Hit::Top => self.wm.desktop().map_or(Target::Nothing, content),
            Hit::Window(id, Part::Content) => content(id),
            Hit::Window(id, part) => Target::Frame(id, part),
            Hit::Nothing => Target::Nothing,
        }
    }

    /// The window a surface belongs to (through its subsurfaces), if a window.
    fn window_of(&self, c: usize, s: u32) -> Option<u32> {
        let cl = self.clients.get(c)?.as_ref()?;
        let root = Server::root_of(cl, s);
        let surf = cl.surfaces.get(&root)?;
        (surf.role == Role::Toplevel).then_some(surf.win).flatten()
    }

    /// Where the cursor covers the screen now.
    fn cursor_rect(&self) -> Rect {
        match self.cursor {
            Cursor::Shape(shape) => deco::cursor_rect(shape, self.pointer),
            Cursor::Surface { c, s, hot } => {
                let size = self
                    .clients
                    .get(c)
                    .and_then(|x| x.as_ref())
                    .and_then(|cl| cl.surfaces.get(&s))
                    .map_or((0, 0), |x| x.size());
                Rect::new(self.pointer.0 - hot.0, self.pointer.1 - hot.1, size.0, size.1)
            }
            Cursor::Hidden => Rect::default(),
        }
    }

    /// A new cursor, or the same one somewhere else: where it was and where it is, damaged.
    pub(crate) fn set_cursor(&mut self, cursor: Cursor, at: (i32, i32)) {
        if cursor == self.cursor && at == self.pointer {
            return;
        }
        let before = self.cursor_rect();
        self.cursor = cursor;
        self.pointer = at;
        let after = self.cursor_rect();
        self.damage.add(before);
        self.damage.add(after);
    }

    /// helix-display's own cursor for what is at the pointer.
    fn own_shape(&self, target: Target) -> Shape {
        if let Some(edges) = self.wm.resizing_edges() {
            return deco::shape_for(edges);
        }
        match target {
            Target::Frame(_, Part::Edge(edges)) => deco::shape_for(edges),
            _ => Shape::Arrow,
        }
    }

    /// Tells the pointer's surface it left or came, and where it is (`time`: it moved).
    pub(crate) fn update_pointer(&mut self, time: Option<u32>) {
        let p = self.pointer;
        // While a button is held on a program, the pointer stays its own, wherever it goes.
        if let Some((c, s)) = self.implicit {
            if let Some(t) = time
                && let Some(o) = self.origin(c, s)
            {
                let cl = self.client(c);
                for (ptr, _) in cl.all(Kind::Pointer) {
                    cl.send(Ev::new(ptr, 2).u(t).fixed(p.0 - o.0).fixed(p.1 - o.1));
                }
                self.pointer_frame(c, true);
            }
            self.relative = None;
            return;
        }
        let target = if self.wm.grabbing() { Target::Nothing } else { self.target_at(p) };
        let now = match target {
            Target::Surface(c, s, local) => Some(((c, s), local)),
            _ => None,
        };
        let on = now.map(|n| n.0);
        if on != self.pointer_on {
            if let Some((c, s)) = self.pointer_on
                && self.clients.get(c).is_some_and(|x| x.is_some())
            {
                self.serial += 1;
                let serial = self.serial;
                let cl = self.client(c);
                if cl.surfaces.contains_key(&s) {
                    for (ptr, _) in cl.all(Kind::Pointer) {
                        cl.send(Ev::new(ptr, 1).u(serial).u(s));
                    }
                    self.pointer_frame(c, false);
                }
            }
            self.pointer_on = on;
            if let Some(((c, s), (x, y))) = now {
                self.serial += 1;
                let serial = self.serial;
                let cl = self.client(c);
                for (ptr, _) in cl.all(Kind::Pointer) {
                    cl.send(Ev::new(ptr, 0).u(serial).u(s).fixed(x).fixed(y));
                }
                self.pointer_frame(c, true);
            }
            // Until the program says its own, helix-display's.
            self.set_cursor(Cursor::Shape(self.own_shape(target)), p);
        } else if let (Some(t), Some(((c, _), (x, y)))) = (time, now) {
            let cl = self.client(c);
            for (ptr, _) in cl.all(Kind::Pointer) {
                cl.send(Ev::new(ptr, 2).u(t).fixed(x).fixed(y));
            }
            self.pointer_frame(c, true);
        }
        self.relative = None;
        if now.is_none() {
            self.set_cursor(Cursor::Shape(self.own_shape(target)), p);
        }
    }

    /// Ends a group of client `c`'s pointer events (wl_pointer.frame, version 5 and up); with
    /// `relative`, the relative motion of the move being told goes first, in the same group, as
    /// Mutter sends it.
    fn pointer_frame(&mut self, c: usize, relative: bool) {
        if relative && let Some((dx, dy)) = self.relative.take() {
            self.send_relative(c, dx, dy);
        }
        let cl = self.client(c);
        for (ptr, v) in cl.all(Kind::Pointer) {
            if v >= 5 {
                cl.send(Ev::new(ptr, 5));
            }
        }
    }

    /// The pointer moved to `p`.
    pub(crate) fn moved(&mut self, p: (i32, i32)) {
        println!("helix-display: pointer at {},{}", p.0, p.1);
        self.set_cursor(self.cursor, p);
        let fx = self.wm.motion(p);
        self.apply(fx);
        self.update_pointer(Some(sys::now_ms()));
    }

    /// A button. The first one down decides whose the press is until they are all up: a
    /// program's (the pointer stays its own), or the window manager's (a frame, a click that
    /// closes menus, or nothing under it), and then no program gets it.
    pub(crate) fn button(&mut self, code: u16, pressed: bool) {
        println!("helix-display: button {code} {}", if pressed { "down" } else { "up" });
        let time = sys::now_ms();
        let p = self.pointer;
        if pressed {
            self.buttons += 1;
            if self.buttons > 1 {
                if self.implicit.is_some() {
                    self.deliver(code, true, time);
                }
                return;
            }
            self.eaten = true;
            if self.wm.grabbing() {
                return;
            }
            // Whatever the pointer is on now, it has been told (a window may have come over it).
            self.update_pointer(None);
            let target = self.target_at(p);
            // A menu with a grab: a click outside its program's surfaces closes its menus, and
            // goes to nobody.
            if let Some(gc) = self.grabbing_client()
                && !matches!(target, Target::Surface(c, ..) if c == gc)
            {
                self.dismiss_popups(gc);
                self.update_pointer(None);
                return;
            }
            match target {
                Target::Surface(c, s, _) => {
                    let in_menu = {
                        let cl = self.client(c);
                        let root = Server::root_of(cl, s);
                        cl.surfaces.get(&root).is_some_and(|x| x.role == Role::Popup)
                    };
                    if !in_menu && let Some(id) = self.window_of(c, s) {
                        let fx = self.wm.press(Hit::Window(id, Part::Content), code, p, time);
                        self.apply(fx);
                    }
                    self.eaten = false;
                    self.implicit = Some((c, s));
                    self.update_pointer(None);
                    self.deliver(code, true, time);
                }
                Target::Frame(id, part) => {
                    let fx = self.wm.press(Hit::Window(id, part), code, p, time);
                    self.apply(fx);
                    // The window manager has the pointer: the program under it, no longer.
                    self.update_pointer(None);
                }
                Target::Nothing => {}
            }
            return;
        }
        self.buttons = self.buttons.saturating_sub(1);
        if self.wm.grabbing() {
            if self.buttons == 0 {
                let fx = self.wm.release(p);
                self.apply(fx);
                self.eaten = false;
                self.implicit = None;
                self.update_pointer(None);
            }
            return;
        }
        if !self.eaten {
            self.deliver(code, false, time);
        }
        if self.buttons == 0 {
            self.eaten = false;
            self.implicit = None;
            self.update_pointer(None);
        }
    }

    /// A button to the program the pointer is on (or the one holding it).
    fn deliver(&mut self, code: u16, pressed: bool, time: u32) {
        let Some((c, _)) = self.implicit.or(self.pointer_on) else { return };
        if !self.clients.get(c).is_some_and(|x| x.is_some()) {
            return;
        }
        self.serial += 1;
        let serial = self.serial;
        let cl = self.client(c);
        for (ptr, v) in cl.all(Kind::Pointer) {
            cl.send(Ev::new(ptr, 3).u(serial).u(time).u(code as u32).u(pressed as u32));
            if v >= 5 {
                cl.send(Ev::new(ptr, 5));
            }
        }
    }

    /// A program asked to be moved or resized (xdg_toplevel.move, resize), as it may while a
    /// button is held on it: from now on, the window manager's.
    pub(crate) fn program_grab(&mut self, c: usize, id: u32, edges: Option<u32>) {
        if self.buttons == 0 || self.implicit.map(|i| i.0) != Some(c) {
            return;
        }
        let fx = match edges {
            None => {
                self.wm.begin_move(id, self.pointer);
                Vec::new()
            }
            Some(e) => self.wm.begin_resize(id, e, self.pointer),
        };
        self.apply(fx);
        if self.wm.grabbing() {
            self.implicit = None;
            self.eaten = true;
            self.update_pointer(None);
        }
    }

    /// The client whose menus hold a grab, if any.
    pub(crate) fn grabbing_client(&self) -> Option<usize> {
        self.popups.iter().rev().find_map(|&(c, s)| {
            let cl = self.clients.get(c)?.as_ref()?;
            cl.surfaces.get(&s)?.popup.as_ref()?.grab.then_some(c)
        })
    }

    /// Closes every menu of client `c`, from the top down (xdg_popup.popup_done).
    pub(crate) fn dismiss_popups(&mut self, c: usize) {
        let mine: Vec<u32> = self.popups.iter().rev().filter(|p| p.0 == c).map(|p| p.1).collect();
        for s in mine {
            let obj = self.client(c).surfaces.get(&s).and_then(|x| x.popup.as_ref()).map(|p| p.object);
            self.unmap_popup(c, s);
            // X1: an X menu has no xdg_popup (object 0).
            if let Some(o) = obj.filter(|&o| o != 0) {
                self.client(c).send(Ev::new(o, 1));
            }
        }
    }

    pub(crate) fn key(&mut self, code: u16, pressed: bool) {
        if self.log_keys {
            println!("helix-display: key {code} {}", if pressed { "down" } else { "up" });
        }
        let time = sys::now_ms();
        let bit = match code {
            42 | 54 => SHIFT,
            29 | 97 => CONTROL,
            56 | 100 => MOD1,
            125 | 126 => MOD4,
            _ => 0,
        };
        let (alt, shift) = (self.depressed & MOD1 != 0, self.depressed & SHIFT != 0);
        let (taken, fx) = self.wm.key(code, pressed, alt, shift);
        self.apply(fx);
        if !taken && let Some((c, _)) = self.keyboard {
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

    /// The keyboard goes where it should: the top menu with a grab, else the window the window
    /// manager gave it to.
    pub(crate) fn sync_keyboard(&mut self) {
        let menu = self.popups.iter().rev().copied().find(|&(c, s)| {
            self.clients
                .get(c)
                .and_then(|x| x.as_ref())
                .and_then(|cl| cl.surfaces.get(&s)?.popup.as_ref())
                .is_some_and(|p| p.grab)
        });
        let to = menu.or_else(|| self.wm.focus.and_then(|id| self.windows.get(&id).copied()));
        self.focus_keyboard(to);
    }

    pub(crate) fn focus_keyboard(&mut self, to: Option<(usize, u32)>) {
        if self.keyboard == to {
            return;
        }
        if let Some((c, s)) = self.keyboard
            && let Some(cl) = self.clients.get_mut(c).and_then(|x| x.as_mut())
            && cl.surfaces.contains_key(&s)
        {
            self.serial += 1;
            let serial = self.serial;
            for (k, _) in cl.all(Kind::Keyboard) {
                cl.send(Ev::new(k, 2).u(serial).u(s));
            }
        }
        let before = self.keyboard.map(|k| k.0);
        self.keyboard = to;
        if let Some((c, s)) = to {
            // O1: a program that gets the keyboard gets the selection first (data.rs).
            if before != Some(c) {
                self.offer_selection(c);
            }
            self.serial += 1;
            let (serial, mods) = (self.serial, (self.depressed, self.locked));
            let cl = self.client(c);
            for (k, _) in cl.all(Kind::Keyboard) {
                cl.send(Ev::new(k, 1).u(serial).u(s).array(&[]));
                cl.send(Ev::new(k, 4).u(serial).u(mods.0).u(0).u(mods.1).u(0));
            }
        }
    }

    /// wl_pointer.set_cursor: the program's surface (or none) as the cursor, while the pointer
    /// is on it.
    pub(crate) fn program_cursor(&mut self, c: usize, surface: u32, hot: (i32, i32)) {
        if self.pointer_on.map(|p| p.0) != Some(c) && self.implicit.map(|p| p.0) != Some(c) {
            return;
        }
        if surface == 0 {
            self.set_cursor(Cursor::Hidden, self.pointer);
            return;
        }
        let cl = self.client(c);
        let Some(surf) = cl.surfaces.get_mut(&surface) else { return };
        if surf.role != Role::None && surf.role != Role::Cursor {
            return;
        }
        surf.role = Role::Cursor;
        self.set_cursor(Cursor::Surface { c, s: surface, hot }, self.pointer);
    }
}
