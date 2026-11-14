//! The window manager's own logic (docs/ampliacion.md, C1): the stack of windows, the focus,
//! where each window goes, what is under the pointer, moving and resizing with their limits,
//! the frame's parts, Alt+Tab, and where a menu goes (xdg_positioner). It makes no system call
//! and knows nothing of Wayland's wire: main.rs tells it what happened and does what it says
//! (`Effect`). So it builds for any host, and its tests run there.

use std::collections::HashSet;

/// The frame: the title bar above the content, a border around both, and the buttons.
pub const TITLE: i32 = 28;
pub const BORDER: i32 = 1;
pub const BUTTON_W: i32 = 36;
/// How far outside the frame an edge can still be taken, and how far along an edge a corner is.
pub const GRIP: i32 = 6;
pub const CORNER: i32 = 16;
/// The smallest a window is made by resizing it, besides what it asks for (set_min_size).
pub const MIN_W: i32 = 64;
pub const MIN_H: i32 = 32;
/// Where new windows go: the first one's content at (FIRST, FIRST) from the corner of the work
/// area, each next one STEP further, and back to the first every CASCADE (hito N12's places).
pub const FIRST: i32 = 32;
pub const STEP: i32 = 48;
pub const CASCADE: i32 = 8;
/// A second click on a title within this long and this near is a double click.
pub const DOUBLE_MS: u32 = 400;
pub const DOUBLE_PX: i32 = 4;
/// What of a title bar always stays on the screen when it is dragged.
pub const KEEP: i32 = 64;
/// The desktop's app_id (helix-kiosk sets it): always at the bottom, the whole screen, no frame.
pub const DESKTOP: &str = "helix-desktop";

/// xdg_toplevel's states.
pub const MAXIMIZED: u32 = 1;
pub const FULLSCREEN: u32 = 2;
pub const RESIZING: u32 = 3;
pub const ACTIVATED: u32 = 4;

/// The keys it takes for itself (evdev codes).
pub const KEY_TAB: u16 = 15;
pub const KEY_F4: u16 = 62;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_RIGHTALT: u16 = 100;
/// The left button: the only one that works the frame.
pub const BTN_LEFT: u16 = 0x110;

/// The edges of xdg_toplevel.resize_edge, as bits.
pub mod edge {
    pub const TOP: u32 = 1;
    pub const BOTTOM: u32 = 2;
    pub const LEFT: u32 = 4;
    pub const RIGHT: u32 = 8;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(&self, p: (i32, i32)) -> bool {
        p.0 >= self.x && p.0 < self.right() && p.1 >= self.y && p.1 < self.bottom()
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        if r <= x || b <= y { Rect::default() } else { Rect::new(x, y, r - x, b - y) }
    }
    /// The smallest rectangle with both (an empty one adds nothing).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn grow(&self, d: i32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2 * d, self.h + 2 * d)
    }
    pub fn moved(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// A part of a window: its content, or a part of its frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Content,
    Title,
    Button(Button),
    Edge(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    Maximized,
    Fullscreen,
}

/// What is at a place of the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// One of the desktop's regions over the windows (the bars, an open menu of the page).
    Top,
    Window(u32, Part),
    Nothing,
}

pub struct Win {
    pub id: u32,
    /// The window's geometry on the screen (its content, without the frame).
    pub rect: Rect,
    /// Where its surfaces reach, from the corner of `rect` (shadows, subsurfaces): what changes on
    /// the screen when it moves.
    pub reach: Rect,
    pub decorated: bool,
    pub desktop: bool,
    pub mode: Mode,
    pub minimized: bool,
    /// Where and how big it was before it was maximized or made fullscreen.
    pub restore: Option<Rect>,
    /// A size to ask for in the next configure (going back from maximized).
    pub ask: Option<(i32, i32)>,
    pub min: (i32, i32),
    pub max: (i32, i32),
    pub title: String,
    pub app_id: String,
    pub parent: Option<u32>,
    pub mapped: bool,
    /// A configure went, and the program has not answered it yet (ack_configure and commit).
    waiting: bool,
}

enum Grab {
    Move { id: u32, from: (i32, i32), start: Rect },
    Resize { id: u32, edges: u32, from: (i32, i32), start: Rect, size: (i32, i32), sent: (i32, i32) },
    Button { id: u32, button: Button },
}

/// What main.rs has to do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Send this window a configure (`configure_of` says what).
    Configure(u32),
    /// Ask this window to close (xdg_toplevel.close).
    Close(u32),
    /// Paint this part of the screen again.
    Damage(Rect),
    /// The keyboard goes to this window (or to nobody).
    Focus(Option<u32>),
    /// The list of windows changed (the control connection's `changed`).
    Changed,
}

/// A line of the control connection's `list`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub id: u32,
    pub state: &'static str,
    pub focused: bool,
    pub app_id: String,
    pub title: String,
}

pub struct Wm {
    pub screen: (i32, i32),
    pub area: Rect,
    pub top: Vec<Rect>,
    wins: Vec<Win>,
    /// The mapped windows, from the bottom up.
    pub stack: Vec<u32>,
    pub focus: Option<u32>,
    pub hover: Option<(u32, Button)>,
    pub version: u64,
    placed: i32,
    next_id: u32,
    grab: Option<Grab>,
    cycle: Option<(Vec<u32>, usize)>,
    swallowed: HashSet<u16>,
    last_click: Option<(u32, u32, (i32, i32))>,
}

impl Wm {
    pub fn new(width: i32, height: i32) -> Wm {
        Wm {
            screen: (width, height),
            area: Rect::new(0, 0, width, height),
            top: Vec::new(),
            wins: Vec::new(),
            stack: Vec::new(),
            focus: None,
            hover: None,
            version: 0,
            placed: 0,
            next_id: 1,
            grab: None,
            cycle: None,
            swallowed: HashSet::new(),
            last_click: None,
        }
    }

    pub fn screen_rect(&self) -> Rect {
        Rect::new(0, 0, self.screen.0, self.screen.1)
    }

    pub fn get(&self, id: u32) -> Option<&Win> {
        self.wins.iter().find(|w| w.id == id)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Win> {
        self.wins.iter_mut().find(|w| w.id == id)
    }

    /// The desktop, if it is on the screen.
    pub fn desktop(&self) -> Option<u32> {
        self.stack.iter().copied().find(|&id| self.get(id).is_some_and(|w| w.desktop))
    }

    /// Whether a window is on the screen now.
    pub fn shown(&self, id: u32) -> bool {
        self.get(id).is_some_and(|w| w.mapped && !w.minimized)
    }

    fn changed(&mut self, fx: &mut Vec<Effect>) {
        self.version += 1;
        if !fx.contains(&Effect::Changed) {
            fx.push(Effect::Changed);
        }
    }

    /// A new toplevel, not on the screen yet.
    pub fn add(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.wins.push(Win {
            id,
            rect: Rect::default(),
            reach: Rect::default(),
            decorated: true,
            desktop: false,
            mode: Mode::Normal,
            minimized: false,
            restore: None,
            ask: None,
            min: (0, 0),
            max: (0, 0),
            title: String::new(),
            app_id: String::new(),
            parent: None,
            mapped: false,
            waiting: false,
        });
        id
    }

    /// The toplevel went (xdg_toplevel.destroy, or its program).
    pub fn remove(&mut self, id: u32) -> Vec<Effect> {
        let fx = self.unmap(id);
        self.wins.retain(|w| w.id != id);
        for w in &mut self.wins {
            if w.parent == Some(id) {
                w.parent = None;
            }
        }
        fx
    }

    /// The whole of what a window covers on the screen: its frame and its surfaces.
    pub fn extent(&self, id: u32) -> Rect {
        let Some(w) = self.get(id) else { return Rect::default() };
        frame_rect(w).union(&w.reach.moved(w.rect.x, w.rect.y))
    }

    fn damage_win(&self, id: u32, fx: &mut Vec<Effect>) {
        let r = self.extent(id);
        if !r.is_empty() {
            fx.push(Effect::Damage(r));
        }
    }

    fn title_damage(&self, id: u32, fx: &mut Vec<Effect>) {
        if let Some(w) = self.get(id)
            && w.mapped
            && let Some(t) = title_rect(w)
        {
            // The border's color changes with the focus too.
            fx.push(Effect::Damage(if w.mode == Mode::Normal { frame_rect(w) } else { t }));
        }
    }

    /// The configure for a window: its size, and its states.
    pub fn configure_of(&self, id: u32) -> ((i32, i32), Vec<u32>) {
        let Some(w) = self.get(id) else { return ((0, 0), Vec::new()) };
        let mut states = Vec::new();
        let size = if w.desktop || w.mode == Mode::Fullscreen {
            states.push(FULLSCREEN);
            self.screen
        } else if w.mode == Mode::Maximized {
            states.push(MAXIMIZED);
            let th = if w.decorated { TITLE } else { 0 };
            (self.area.w, (self.area.h - th).max(1))
        } else if let Some(Grab::Resize { id: g, size, .. }) = &self.grab
            && *g == id
        {
            states.push(RESIZING);
            *size
        } else if let Some(ask) = w.ask {
            ask
        } else if w.mapped {
            (w.rect.w, w.rect.h)
        } else {
            (0, 0)
        };
        if self.focus == Some(id) {
            states.push(ACTIVATED);
        }
        states.sort_unstable();
        (size, states)
    }

    /// main.rs sent the configure that `Effect::Configure` asked for.
    pub fn sent(&mut self, id: u32) {
        let size = self.configure_of(id).0;
        if let Some(Grab::Resize { id: g, sent, .. }) = &mut self.grab
            && *g == id
        {
            *sent = size;
        }
        if let Some(w) = self.get_mut(id) {
            w.waiting = true;
        }
    }

    /// The window answered its last configure (ack_configure, then a commit): if a resize
    /// wants another size meanwhile, it is asked now.
    pub fn answered(&mut self, id: u32) -> Vec<Effect> {
        let mut fx = Vec::new();
        if let Some(w) = self.get_mut(id) {
            w.waiting = false;
            w.ask = None;
        }
        if let Some(Grab::Resize { id: g, size, sent, .. }) = &self.grab
            && *g == id
            && size != sent
        {
            fx.push(Effect::Configure(id));
        }
        fx
    }

    /// The program says what it is, and who its parent is.
    pub fn set_app_id(&mut self, id: u32, app_id: &str) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get_mut(id) else { return fx };
        if w.app_id == app_id {
            return fx;
        }
        w.app_id = app_id.to_string();
        let desktop = app_id == DESKTOP;
        let was = w.desktop;
        w.desktop = desktop;
        let mapped = w.mapped;
        if mapped && desktop != was {
            // It becomes (or stops being) the desktop while on the screen: to the bottom, or as it is.
            self.damage_win(id, &mut fx);
            if desktop {
                self.stack.retain(|&s| s != id);
                self.stack.insert(0, id);
                if let Some(w) = self.get_mut(id) {
                    w.rect.x = 0;
                    w.rect.y = 0;
                }
                fx.push(Effect::Configure(id));
            }
            self.damage_win(id, &mut fx);
        }
        if mapped {
            self.changed(&mut fx);
        }
        fx
    }

    pub fn set_title(&mut self, id: u32, title: &str) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get_mut(id) else { return fx };
        if w.title == title {
            return fx;
        }
        w.title = title.to_string();
        if w.mapped {
            self.title_damage(id, &mut fx);
            self.changed(&mut fx);
        }
        fx
    }

    pub fn set_parent(&mut self, id: u32, parent: Option<u32>) {
        let parent = parent.filter(|&p| p != id && self.get(p).is_some());
        if let Some(w) = self.get_mut(id) {
            w.parent = parent;
        }
    }

    pub fn set_limits(&mut self, id: u32, min: Option<(i32, i32)>, max: Option<(i32, i32)>) {
        if let Some(w) = self.get_mut(id) {
            if let Some(m) = min {
                w.min = (m.0.max(0), m.1.max(0));
            }
            if let Some(m) = max {
                w.max = (m.0.max(0), m.1.max(0));
            }
        }
    }

    /// Whether the window has its frame (the decoration the program chose).
    pub fn set_decorated(&mut self, id: u32, on: bool) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get_mut(id) else { return fx };
        if w.decorated == on {
            return fx;
        }
        w.decorated = on;
        let mapped = w.mapped;
        if mapped {
            self.damage_win(id, &mut fx);
            if let Some(w) = self.get_mut(id) {
                w.decorated = !on;
            }
            self.damage_win(id, &mut fx);
            if let Some(w) = self.get_mut(id) {
                w.decorated = on;
            }
            fx.push(Effect::Configure(id));
        }
        fx
    }

    /// Where its surfaces reach, from the corner of its geometry (main.rs, on each commit).
    pub fn set_reach(&mut self, id: u32, reach: Rect) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get(id) else { return fx };
        if w.reach == reach {
            return fx;
        }
        let mapped = w.mapped && !w.minimized;
        if mapped {
            self.damage_win(id, &mut fx);
        }
        if let Some(w) = self.get_mut(id) {
            w.reach = reach;
        }
        if mapped {
            self.damage_win(id, &mut fx);
        }
        fx
    }

    /// It is on the screen for the first time, `size` big (its geometry).
    pub fn map(&mut self, id: u32, size: (i32, i32)) -> Vec<Effect> {
        let mut fx = Vec::new();
        let area = self.area;
        let Some(w) = self.get(id) else { return fx };
        if w.mapped {
            return fx;
        }
        let (desktop, mode, parent) = (w.desktop, w.mode, w.parent.and_then(|p| self.get(p)).map(|p| p.rect));
        let decorated = w.decorated && !desktop;
        let th = if decorated { TITLE } else { 0 };
        let at = if desktop || mode == Mode::Fullscreen {
            (0, 0)
        } else if mode == Mode::Maximized {
            (area.x, area.y + th)
        } else if let Some(p) = parent {
            let x = (p.x + (p.w - size.0) / 2).clamp(area.x, (area.right() - size.0).max(area.x));
            let y = (p.y + (p.h - size.1) / 2).clamp(area.y + th, (area.bottom() - size.1).max(area.y + th));
            (x, y)
        } else {
            let k = self.placed % CASCADE;
            self.placed += 1;
            (area.x + FIRST + STEP * k, area.y + FIRST + STEP * k)
        };
        let w = self.get_mut(id).unwrap();
        w.mapped = true;
        w.minimized = false;
        w.rect = Rect::new(at.0, at.1, size.0, size.1);
        if desktop {
            self.stack.insert(0, id);
        } else {
            self.stack.push(id);
        }
        self.damage_win(id, &mut fx);
        if !desktop || self.focus.is_none() {
            self.set_focus(Some(id), &mut fx);
        }
        self.changed(&mut fx);
        fx
    }

    /// It went from the screen (no buffer, or gone).
    pub fn unmap(&mut self, id: u32) -> Vec<Effect> {
        let mut fx = Vec::new();
        if !self.get(id).is_some_and(|w| w.mapped) {
            return fx;
        }
        if !self.get(id).unwrap().minimized {
            self.damage_win(id, &mut fx);
        }
        self.stack.retain(|&s| s != id);
        if let Some(w) = self.get_mut(id) {
            w.mapped = false;
            w.minimized = false;
            w.waiting = false;
        }
        if matches!(&self.grab, Some(Grab::Move { id: g, .. } | Grab::Resize { id: g, .. } | Grab::Button { id: g, .. }) if *g == id)
        {
            self.grab = None;
        }
        if self.hover.is_some_and(|h| h.0 == id) {
            self.hover = None;
        }
        if self.focus == Some(id) {
            self.focus = None;
            let next = self.next_focus();
            self.set_focus(next, &mut fx);
            if next.is_none() {
                fx.push(Effect::Focus(None));
            }
        }
        self.changed(&mut fx);
        fx
    }

    /// Who gets the keyboard when the focused window goes: the top window on the screen, else
    /// the desktop.
    fn next_focus(&self) -> Option<u32> {
        self.stack
            .iter()
            .rev()
            .copied()
            .find(|&id| self.get(id).is_some_and(|w| !w.minimized && !w.desktop))
            .or(self.desktop())
    }

    fn set_focus(&mut self, to: Option<u32>, fx: &mut Vec<Effect>) {
        if self.focus == to {
            return;
        }
        let old = self.focus;
        self.focus = to;
        for id in [old, to].into_iter().flatten() {
            if self.get(id).is_some_and(|w| w.mapped) {
                self.title_damage(id, fx);
                fx.push(Effect::Configure(id));
            }
        }
        fx.push(Effect::Focus(to));
        self.changed(fx);
    }

    /// To the top of the stack (the desktop stays at the bottom).
    fn raise(&mut self, id: u32, fx: &mut Vec<Effect>) {
        if self.get(id).is_none_or(|w| w.desktop || !w.mapped) || self.stack.last() == Some(&id) {
            return;
        }
        self.stack.retain(|&s| s != id);
        self.stack.push(id);
        self.damage_win(id, fx);
        self.changed(fx);
    }

    /// Brings a window back if minimized, raises it and gives it the keyboard.
    pub fn activate(&mut self, id: u32) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get_mut(id) else { return fx };
        if !w.mapped {
            return fx;
        }
        if w.minimized {
            w.minimized = false;
            self.damage_win(id, &mut fx);
            self.changed(&mut fx);
        }
        self.raise(id, &mut fx);
        self.set_focus(Some(id), &mut fx);
        fx
    }

    pub fn minimize(&mut self, id: u32) -> Result<Vec<Effect>, &'static str> {
        let mut fx = Vec::new();
        let w = self.get(id).filter(|w| w.mapped).ok_or("no such window")?;
        if w.desktop {
            return Err("the desktop is not minimized");
        }
        if w.minimized {
            return Ok(fx);
        }
        self.damage_win(id, &mut fx);
        self.get_mut(id).unwrap().minimized = true;
        if self.hover.is_some_and(|h| h.0 == id) {
            self.hover = None;
        }
        if self.focus == Some(id) {
            let next = self.next_focus();
            self.set_focus(next, &mut fx);
        }
        self.changed(&mut fx);
        Ok(fx)
    }

    /// Maximized, or back to how it was.
    pub fn toggle_maximize(&mut self, id: u32) -> Result<Vec<Effect>, &'static str> {
        let w = self.get(id).filter(|w| w.mapped).ok_or("no such window")?;
        if w.desktop {
            return Err("the desktop is the whole screen already");
        }
        Ok(self.set_mode(id, if w.mode == Mode::Maximized { Mode::Normal } else { Mode::Maximized }))
    }

    /// Normal, maximized or fullscreen, as the person or the program asks.
    pub fn set_mode(&mut self, id: u32, mode: Mode) -> Vec<Effect> {
        let mut fx = Vec::new();
        let area = self.area;
        let Some(w) = self.get(id) else { return fx };
        if w.mode == mode || w.desktop {
            return fx;
        }
        let (mapped, old, rect) = (w.mapped, w.mode, w.rect);
        if mapped {
            self.damage_win(id, &mut fx);
        }
        let w = self.get_mut(id).unwrap();
        if old == Mode::Normal {
            w.restore = Some(rect);
        }
        w.mode = mode;
        let th = if w.decorated { TITLE } else { 0 };
        match mode {
            Mode::Maximized => {
                w.rect.x = area.x;
                w.rect.y = area.y + th;
            }
            Mode::Fullscreen => {
                w.rect.x = 0;
                w.rect.y = 0;
            }
            Mode::Normal => {
                if let Some(r) = w.restore.take() {
                    w.rect.x = r.x;
                    w.rect.y = r.y;
                    w.ask = Some((r.w, r.h));
                }
            }
        }
        if mapped {
            self.damage_win(id, &mut fx);
            self.changed(&mut fx);
        }
        fx.push(Effect::Configure(id));
        fx
    }

    /// The program drew itself at a new size (its geometry): the side being dragged moves, the
    /// other stays.
    pub fn resized(&mut self, id: u32, size: (i32, i32)) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get(id) else { return fx };
        if (w.rect.w, w.rect.h) == size {
            return fx;
        }
        let shown = w.mapped && !w.minimized;
        if shown {
            self.damage_win(id, &mut fx);
        }
        let anchor = match &self.grab {
            Some(Grab::Resize { id: g, edges, start, .. }) if *g == id => Some((*edges, *start)),
            _ => None,
        };
        let screen = self.screen;
        let w = self.get_mut(id).unwrap();
        if let Some((edges, start)) = anchor {
            if edges & edge::LEFT != 0 {
                w.rect.x = start.right() - size.0;
            }
            if edges & edge::TOP != 0 {
                w.rect.y = start.bottom() - size.1;
            }
        }
        if w.desktop || w.mode == Mode::Fullscreen {
            w.rect.x = 0;
            w.rect.y = 0;
        }
        let _ = screen;
        w.rect.w = size.0;
        w.rect.h = size.1;
        if shown {
            self.damage_win(id, &mut fx);
        }
        fx
    }

    /// The work area: where windows go and are maximized (the page says it: the screen without
    /// its bars).
    pub fn set_area(&mut self, r: Rect) -> Vec<Effect> {
        let mut fx = Vec::new();
        let r = r.intersect(&self.screen_rect());
        let r = if r.is_empty() { self.screen_rect() } else { r };
        if r == self.area {
            return fx;
        }
        self.area = r;
        let maximized: Vec<u32> =
            self.wins.iter().filter(|w| w.mapped && w.mode == Mode::Maximized).map(|w| w.id).collect();
        for id in maximized {
            self.damage_win(id, &mut fx);
            let w = self.get_mut(id).unwrap();
            let th = if w.decorated { TITLE } else { 0 };
            w.rect.x = r.x;
            w.rect.y = r.y + th;
            self.damage_win(id, &mut fx);
            fx.push(Effect::Configure(id));
        }
        // The others, into the area as a move puts them (moved_to), if they were out of it.
        let normal: Vec<u32> =
            self.wins.iter().filter(|w| w.mapped && !w.desktop && w.mode == Mode::Normal).map(|w| w.id).collect();
        for id in normal {
            let w = self.get(id).unwrap();
            let (x, y) = moved_to(w.rect, (0, 0), r, w.decorated);
            if (x, y) != (w.rect.x, w.rect.y) {
                self.damage_win(id, &mut fx);
                let w = self.get_mut(id).unwrap();
                (w.rect.x, w.rect.y) = (x, y);
                self.damage_win(id, &mut fx);
            }
        }
        fx
    }

    /// The desktop's regions that go over the windows.
    pub fn set_top(&mut self, rects: Vec<Rect>) -> Vec<Effect> {
        let mut fx = Vec::new();
        let screen = self.screen_rect();
        let rects: Vec<Rect> = rects.iter().map(|r| r.intersect(&screen)).filter(|r| !r.is_empty()).take(16).collect();
        if rects == self.top {
            return fx;
        }
        for r in self.top.iter().chain(rects.iter()) {
            fx.push(Effect::Damage(*r));
        }
        self.top = rects;
        fx
    }

    /// What is at `p`: a region of the desktop over the windows, a window and its part, or
    /// nothing. (Menus are main.rs's: they go over all of this.)
    pub fn hit(&self, p: (i32, i32)) -> Hit {
        if self.desktop().is_some() && self.top.iter().any(|r| r.contains(p)) {
            return Hit::Top;
        }
        for &id in self.stack.iter().rev() {
            let Some(w) = self.get(id) else { continue };
            if w.minimized {
                continue;
            }
            if let Some(part) = part_at(w, p) {
                return Hit::Window(id, part);
            }
        }
        Hit::Nothing
    }

    /// A button went down at `p`, where `hit` is: what it does to the windows. main.rs gives the
    /// button to the program if it was on content or on the desktop.
    pub fn press(&mut self, hit: Hit, button: u16, p: (i32, i32), now_ms: u32) -> Vec<Effect> {
        let mut fx = Vec::new();
        match hit {
            Hit::Top => {
                if let Some(d) = self.desktop() {
                    self.set_focus(Some(d), &mut fx);
                }
            }
            Hit::Nothing => {}
            Hit::Window(id, part) => {
                fx.extend(self.activate(id));
                if button != BTN_LEFT {
                    return fx;
                }
                match part {
                    Part::Content => {}
                    Part::Title => {
                        let double = self.last_click.is_some_and(|(w, t, at)| {
                            w == id
                                && now_ms.wrapping_sub(t) <= DOUBLE_MS
                                && (at.0 - p.0).abs() <= DOUBLE_PX
                                && (at.1 - p.1).abs() <= DOUBLE_PX
                        });
                        if double {
                            self.last_click = None;
                            if let Ok(more) = self.toggle_maximize(id) {
                                fx.extend(more);
                            }
                        } else {
                            self.last_click = Some((id, now_ms, p));
                            let start = self.get(id).unwrap().rect;
                            self.grab = Some(Grab::Move { id, from: p, start });
                        }
                    }
                    Part::Button(b) => {
                        self.grab = Some(Grab::Button { id, button: b });
                    }
                    Part::Edge(edges) => fx.extend(self.begin_resize(id, edges, p)),
                }
            }
        }
        fx
    }

    /// A move the program asked for (xdg_toplevel.move), with the pointer at `p`.
    pub fn begin_move(&mut self, id: u32, p: (i32, i32)) {
        if let Some(w) = self.get(id).filter(|w| w.mapped && !w.desktop && w.mode == Mode::Normal) {
            self.grab = Some(Grab::Move { id, from: p, start: w.rect });
        }
    }

    /// A resize from `edges`, by the person on the frame or asked by the program.
    pub fn begin_resize(&mut self, id: u32, edges: u32, p: (i32, i32)) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some(w) = self.get(id).filter(|w| w.mapped && !w.desktop && w.mode == Mode::Normal) else { return fx };
        if edges == 0 || edges & !(edge::TOP | edge::BOTTOM | edge::LEFT | edge::RIGHT) != 0 {
            return fx;
        }
        let size = (w.rect.w, w.rect.h);
        self.grab = Some(Grab::Resize { id, edges, from: p, start: w.rect, size, sent: size });
        // The state RESIZING, from now on.
        fx.push(Effect::Configure(id));
        fx
    }

    /// Whether the person is moving or resizing a window, or holds a frame button.
    pub fn grabbing(&self) -> bool {
        self.grab.is_some()
    }

    /// The edges of the resize going on, for the cursor.
    pub fn resizing_edges(&self) -> Option<u32> {
        match &self.grab {
            Some(Grab::Resize { edges, .. }) => Some(*edges),
            _ => None,
        }
    }

    /// The pointer moved to `p`.
    pub fn motion(&mut self, p: (i32, i32)) -> Vec<Effect> {
        let mut fx = Vec::new();
        let area = self.area;
        match self.grab.as_mut() {
            Some(Grab::Move { id, from, start }) => {
                let (id, from, start) = (*id, *from, *start);
                let to = moved_to(start, (p.0 - from.0, p.1 - from.1), area, self.get(id).is_some_and(|w| w.decorated));
                if let Some(w) = self.get(id)
                    && (w.rect.x, w.rect.y) != to
                {
                    self.damage_win(id, &mut fx);
                    let w = self.get_mut(id).unwrap();
                    w.rect.x = to.0;
                    w.rect.y = to.1;
                    self.damage_win(id, &mut fx);
                }
            }
            Some(Grab::Resize { id, edges, from, start, size, .. }) => {
                let (id, edges, from, start, before) = (*id, *edges, *from, *start, *size);
                let (min, max, waiting) =
                    self.get(id).map(|w| (w.min, w.max, w.waiting)).unwrap_or(((0, 0), (0, 0), false));
                let want = resized_to(start, edges, (p.0 - from.0, p.1 - from.1), min, max);
                if want != before {
                    if let Some(Grab::Resize { size, .. }) = self.grab.as_mut() {
                        *size = want;
                    }
                    if !waiting {
                        fx.push(Effect::Configure(id));
                    }
                }
            }
            Some(Grab::Button { .. }) => {}
            None => {
                let hover = match self.hit(p) {
                    Hit::Window(id, Part::Button(b)) => Some((id, b)),
                    _ => None,
                };
                if hover != self.hover {
                    let old = self.hover;
                    self.hover = hover;
                    for (id, _) in [old, hover].into_iter().flatten() {
                        self.title_damage(id, &mut fx);
                    }
                }
            }
        }
        fx
    }

    /// The left button went up at `p`: a move or a resize ends, or a frame button acts if it is
    /// let go over the same button.
    pub fn release(&mut self, p: (i32, i32)) -> Vec<Effect> {
        let mut fx = Vec::new();
        match self.grab.take() {
            Some(Grab::Button { id, button }) => {
                if self.hit(p) == Hit::Window(id, Part::Button(button)) {
                    match button {
                        Button::Close => fx.push(Effect::Close(id)),
                        Button::Maximize => fx.extend(self.toggle_maximize(id).unwrap_or_default()),
                        Button::Minimize => fx.extend(self.minimize(id).unwrap_or_default()),
                    }
                }
            }
            Some(Grab::Resize { id, .. }) => fx.push(Effect::Configure(id)),
            Some(Grab::Move { .. }) => self.changed(&mut fx),
            None => {}
        }
        fx.extend(self.motion(p));
        fx
    }

    /// A key, with Alt and Shift as they are: whether it is the window manager's (and nobody
    /// else gets it, down or up), and what it does.
    pub fn key(&mut self, code: u16, pressed: bool, alt: bool, shift: bool) -> (bool, Vec<Effect>) {
        let mut fx = Vec::new();
        if !pressed {
            if code == KEY_LEFTALT || code == KEY_RIGHTALT {
                self.cycle = None;
            }
            return (self.swallowed.remove(&code), fx);
        }
        if alt && code == KEY_TAB {
            let mut list: Vec<u32> =
                self.stack.iter().rev().copied().filter(|&id| self.get(id).is_some_and(|w| !w.desktop)).collect();
            if list.is_empty() {
                return (false, fx);
            }
            if let Some(d) = self.desktop() {
                list.push(d);
            }
            let (list, at) = match self.cycle.take() {
                Some((old, at)) => (old, at),
                None => {
                    let at = list.iter().position(|&id| Some(id) == self.focus).unwrap_or(0);
                    (list, at)
                }
            };
            let live: Vec<u32> = list.iter().copied().filter(|&id| self.get(id).is_some_and(|w| w.mapped)).collect();
            if live.is_empty() {
                return (false, fx);
            }
            let n = live.len();
            let here = live.iter().position(|&id| Some(id) == list.get(at).copied()).unwrap_or(0);
            let next = if shift { (here + n - 1) % n } else { (here + 1) % n };
            let target = live[next];
            fx.extend(self.activate(target));
            self.cycle = Some((live, next));
            self.swallowed.insert(code);
            return (true, fx);
        }
        if alt
            && code == KEY_F4
            && let Some(f) = self.focus.filter(|&f| self.get(f).is_some_and(|w| !w.desktop))
        {
            fx.push(Effect::Close(f));
            self.swallowed.insert(code);
            return (true, fx);
        }
        (false, fx)
    }

    /// The control connection's list: the windows of programs, from the top down (not the
    /// desktop).
    pub fn list(&self) -> Vec<Entry> {
        self.stack
            .iter()
            .rev()
            .filter_map(|&id| self.get(id))
            .filter(|w| !w.desktop)
            .map(|w| Entry {
                id: w.id,
                state: if w.minimized {
                    "minimized"
                } else {
                    match w.mode {
                        Mode::Normal => "normal",
                        Mode::Maximized => "maximized",
                        Mode::Fullscreen => "fullscreen",
                    }
                },
                focused: self.focus == Some(w.id),
                app_id: w.app_id.clone(),
                title: w.title.clone(),
            })
            .collect()
    }

    /// Whether `id` is a window of a program the control connection may act on.
    pub fn listed(&self, id: u32) -> bool {
        self.get(id).is_some_and(|w| w.mapped && !w.desktop)
    }
}

/// Where a moved window goes: its title bar stays below the top of the work area, above its
/// bottom, and at least KEEP pixels of it on the screen sideways.
pub fn moved_to(start: Rect, d: (i32, i32), area: Rect, decorated: bool) -> (i32, i32) {
    let th = if decorated { TITLE + BORDER } else { 0 };
    let x = (start.x + d.0).clamp(area.x + KEEP - start.w, (area.right() - KEEP).max(area.x));
    let y = (start.y + d.1).clamp(area.y + th, (area.bottom() - th.max(KEEP / 2)).max(area.y + th));
    (x, y)
}

/// The size a resize from `edges` asks for, `d` from where it started: within the window's own
/// limits (0: none) and the window manager's least.
pub fn resized_to(start: Rect, edges: u32, d: (i32, i32), min: (i32, i32), max: (i32, i32)) -> (i32, i32) {
    let mut w = start.w;
    let mut h = start.h;
    if edges & edge::RIGHT != 0 {
        w += d.0;
    } else if edges & edge::LEFT != 0 {
        w -= d.0;
    }
    if edges & edge::BOTTOM != 0 {
        h += d.1;
    } else if edges & edge::TOP != 0 {
        h -= d.1;
    }
    let (lo_w, lo_h) = (MIN_W.max(min.0), MIN_H.max(min.1));
    w = w.max(lo_w);
    h = h.max(lo_h);
    if max.0 > 0 {
        w = w.min(max.0.max(lo_w));
    }
    if max.1 > 0 {
        h = h.min(max.1.max(lo_h));
    }
    (w, h)
}

/// Whether a window wears its frame now.
pub fn framed(w: &Win) -> bool {
    w.decorated && !w.desktop && w.mode != Mode::Fullscreen
}

/// What is drawn of a window besides its surfaces: its frame (or just its geometry, without one).
pub fn frame_rect(w: &Win) -> Rect {
    let r = w.rect;
    if !framed(w) {
        return r;
    }
    if w.mode == Mode::Maximized {
        return Rect::new(r.x, r.y - TITLE, r.w, r.h + TITLE);
    }
    Rect::new(r.x - BORDER, r.y - TITLE - BORDER, r.w + 2 * BORDER, r.h + TITLE + 2 * BORDER)
}

/// The title bar, if it has one.
pub fn title_rect(w: &Win) -> Option<Rect> {
    framed(w).then(|| Rect::new(w.rect.x, w.rect.y - TITLE, w.rect.w, TITLE))
}

/// A button of the title bar: from the right, close, maximize and minimize.
pub fn button_rect(w: &Win, b: Button) -> Rect {
    let t = title_rect(w).unwrap_or_default();
    let k = match b {
        Button::Close => 1,
        Button::Maximize => 2,
        Button::Minimize => 3,
    };
    Rect::new(t.right() - k * BUTTON_W, t.y, BUTTON_W, TITLE)
}

/// What part of window `w` is at `p`, if any.
pub fn part_at(w: &Win, p: (i32, i32)) -> Option<Part> {
    if !w.mapped || w.minimized {
        return None;
    }
    if !framed(w) {
        return w.rect.contains(p).then_some(Part::Content);
    }
    let outer = frame_rect(w);
    if w.mode == Mode::Normal && outer.grow(GRIP).contains(p) {
        let mut edges = 0;
        let (l, r) = (p.0 < outer.x + BORDER, p.0 >= outer.right() - BORDER);
        let (t, b) = (p.1 < outer.y + BORDER, p.1 >= outer.bottom() - BORDER);
        if l || r || t || b {
            if t || (p.1 < outer.y + CORNER && (l || r)) {
                edges |= edge::TOP;
            }
            if b || (p.1 >= outer.bottom() - CORNER && (l || r)) {
                edges |= edge::BOTTOM;
            }
            if l || (p.0 < outer.x + CORNER && (t || b)) {
                edges |= edge::LEFT;
            }
            if r || (p.0 >= outer.right() - CORNER && (t || b)) {
                edges |= edge::RIGHT;
            }
            return Some(Part::Edge(edges));
        }
    }
    if let Some(t) = title_rect(w)
        && t.contains(p)
    {
        for b in [Button::Close, Button::Maximize, Button::Minimize] {
            if button_rect(w, b).contains(p) {
                return Some(Part::Button(b));
            }
        }
        return Some(Part::Title);
    }
    w.rect.contains(p).then_some(Part::Content)
}

/// xdg_positioner's state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Positioner {
    pub size: (i32, i32),
    pub anchor_rect: Rect,
    pub anchor: u32,
    pub gravity: u32,
    pub adjust: u32,
    pub offset: (i32, i32),
}

/// constraint_adjustment's bits.
pub mod adjust {
    pub const SLIDE_X: u32 = 1;
    pub const SLIDE_Y: u32 = 2;
    pub const FLIP_X: u32 = 4;
    pub const FLIP_Y: u32 = 8;
    pub const RESIZE_X: u32 = 16;
    pub const RESIZE_Y: u32 = 32;
}

/// Of the anchor and gravity values (none 0, top 1, bottom 2, left 3, right 4, top_left 5,
/// bottom_left 6, top_right 7, bottom_right 8): whether it is to the left (-1), the middle (0) or
/// the right (1), and to the top (-1), the middle or the bottom (1).
fn sides(v: u32) -> (i32, i32) {
    match v {
        1 => (0, -1),
        2 => (0, 1),
        3 => (-1, 0),
        4 => (1, 0),
        5 => (-1, -1),
        6 => (-1, 1),
        7 => (1, -1),
        8 => (1, 1),
        _ => (0, 0),
    }
}

fn flip_x(v: u32) -> u32 {
    match v {
        3 => 4,
        4 => 3,
        5 => 7,
        7 => 5,
        6 => 8,
        8 => 6,
        other => other,
    }
}

fn flip_y(v: u32) -> u32 {
    match v {
        1 => 2,
        2 => 1,
        5 => 6,
        6 => 5,
        7 => 8,
        8 => 7,
        other => other,
    }
}

/// Where the popup goes, from the parent's geometry, before any constraint.
fn unconstrained(p: &Positioner) -> Rect {
    let a = p.anchor_rect;
    let (ax, ay) = sides(p.anchor);
    let point = (
        match ax {
            -1 => a.x,
            1 => a.right(),
            _ => a.x + a.w / 2,
        },
        match ay {
            -1 => a.y,
            1 => a.bottom(),
            _ => a.y + a.h / 2,
        },
    );
    let (gx, gy) = sides(p.gravity);
    let (w, h) = p.size;
    let x = match gx {
        -1 => point.0 - w,
        1 => point.0,
        _ => point.0 - w / 2,
    };
    let y = match gy {
        -1 => point.1 - h,
        1 => point.1,
        _ => point.1 - h / 2,
    };
    Rect::new(x + p.offset.0, y + p.offset.1, w, h)
}

/// Where a popup goes, from the corner of its parent's geometry, which is at `origin` on the
/// screen; kept inside `bounds` (the screen) as the positioner allows: flipped first, then slid,
/// then made smaller.
pub fn place_popup(p: &Positioner, origin: (i32, i32), bounds: Rect) -> Rect {
    let mut r = unconstrained(p);
    let on_screen = |r: &Rect| r.moved(origin.0, origin.1);
    let out_x = |r: &Rect| on_screen(r).x < bounds.x || on_screen(r).right() > bounds.right();
    let out_y = |r: &Rect| on_screen(r).y < bounds.y || on_screen(r).bottom() > bounds.bottom();
    if out_x(&r) && p.adjust & adjust::FLIP_X != 0 {
        let q = Positioner {
            anchor: flip_x(p.anchor),
            gravity: flip_x(p.gravity),
            offset: (-p.offset.0, p.offset.1),
            ..*p
        };
        let f = unconstrained(&q);
        if !out_x(&f) {
            r.x = f.x;
        }
    }
    if out_y(&r) && p.adjust & adjust::FLIP_Y != 0 {
        let q = Positioner {
            anchor: flip_y(p.anchor),
            gravity: flip_y(p.gravity),
            offset: (p.offset.0, -p.offset.1),
            ..*p
        };
        let f = unconstrained(&q);
        if !out_y(&f) {
            r.y = f.y;
        }
    }
    if out_x(&r) && p.adjust & adjust::SLIDE_X != 0 {
        let s = on_screen(&r);
        if s.right() > bounds.right() {
            r.x -= s.right() - bounds.right();
        }
        if on_screen(&r).x < bounds.x {
            r.x += bounds.x - on_screen(&r).x;
        }
    }
    if out_y(&r) && p.adjust & adjust::SLIDE_Y != 0 {
        let s = on_screen(&r);
        if s.bottom() > bounds.bottom() {
            r.y -= s.bottom() - bounds.bottom();
        }
        if on_screen(&r).y < bounds.y {
            r.y += bounds.y - on_screen(&r).y;
        }
    }
    if out_x(&r) && p.adjust & adjust::RESIZE_X != 0 {
        let s = on_screen(&r).intersect(&Rect::new(bounds.x, on_screen(&r).y, bounds.w, r.h.max(1)));
        if !s.is_empty() {
            r.x = s.x - origin.0;
            r.w = s.w;
        }
    }
    if out_y(&r) && p.adjust & adjust::RESIZE_Y != 0 {
        let s = on_screen(&r).intersect(&Rect::new(on_screen(&r).x, bounds.y, r.w.max(1), bounds.h));
        if !s.is_empty() {
            r.y = s.y - origin.1;
            r.h = s.h;
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wm() -> Wm {
        Wm::new(1280, 800)
    }

    /// A window `w` by `h`, on the screen.
    fn shown(m: &mut Wm, w: i32, h: i32) -> u32 {
        let id = m.add();
        m.map(id, (w, h));
        id
    }

    #[test]
    fn rects() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersect(&b), Rect::new(5, 5, 5, 5));
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert!(a.intersect(&Rect::new(10, 0, 5, 5)).is_empty());
        assert_eq!(Rect::default().union(&b), b);
        assert!(a.contains((9, 9)) && !a.contains((10, 9)));
    }

    #[test]
    fn places_as_n12() {
        // Hito N12's places, with the work area the whole screen: 32,32, then 80,80, then 128,128.
        let mut m = wm();
        let a = shown(&mut m, 640, 480);
        let b = shown(&mut m, 250, 250);
        let c = shown(&mut m, 640, 480);
        assert_eq!(m.get(a).unwrap().rect, Rect::new(32, 32, 640, 480));
        assert_eq!(m.get(b).unwrap().rect, Rect::new(80, 80, 250, 250));
        assert_eq!(m.get(c).unwrap().rect, Rect::new(128, 128, 640, 480));
        // From the corner of the work area, and back to the first every 8.
        m.set_area(Rect::new(0, 40, 1280, 680));
        for _ in 3..8 {
            shown(&mut m, 10, 10);
        }
        let d = shown(&mut m, 100, 100);
        assert_eq!(m.get(d).unwrap().rect, Rect::new(32, 72, 100, 100));
    }

    #[test]
    fn a_new_area_takes_the_windows_in() {
        // Placed with the whole screen as the area, then the page says its bars: the title bar
        // goes below the top bar, as a move would put it.
        let mut m = wm();
        let a = shown(&mut m, 640, 480);
        assert_eq!(m.get(a).unwrap().rect, Rect::new(32, 32, 640, 480));
        m.set_area(Rect::new(0, 44, 1280, 680));
        assert_eq!(m.get(a).unwrap().rect, Rect::new(32, 44 + TITLE + BORDER, 640, 480));
        // Already in: it stays where it is.
        let b = shown(&mut m, 100, 100);
        let before = m.get(b).unwrap().rect;
        m.set_area(Rect::new(0, 40, 1280, 684));
        assert_eq!(m.get(b).unwrap().rect, before);
    }

    #[test]
    fn the_desktop_stays_below() {
        let mut m = wm();
        let d = m.add();
        m.set_app_id(d, DESKTOP);
        m.map(d, (1280, 800));
        assert_eq!(m.focus, Some(d));
        assert_eq!(m.get(d).unwrap().rect, Rect::new(0, 0, 1280, 800));
        assert_eq!(m.configure_of(d), ((1280, 800), vec![FULLSCREEN, ACTIVATED]));
        let a = shown(&mut m, 300, 200);
        assert_eq!(m.stack, vec![d, a]);
        assert_eq!(m.focus, Some(a));
        // A click on the desktop gives it the keyboard; it stays below.
        let fx = m.press(Hit::Window(d, Part::Content), BTN_LEFT, (1000, 700), 0);
        assert_eq!(m.stack, vec![d, a]);
        assert_eq!(m.focus, Some(d));
        assert!(fx.contains(&Effect::Focus(Some(d))));
        // It is not listed, minimized or maximized.
        assert_eq!(m.list().len(), 1);
        assert!(m.minimize(d).is_err() && m.toggle_maximize(d).is_err());
        // A desktop that maps again (the kiosk again) goes below the windows, without the focus.
        m.unmap(d);
        m.press(Hit::Window(a, Part::Content), BTN_LEFT, (50, 50), 0);
        m.map(d, (1280, 800));
        assert_eq!(m.stack, vec![d, a]);
        assert_eq!(m.focus, Some(a));
    }

    #[test]
    fn frame_parts() {
        let mut m = wm();
        let a = shown(&mut m, 400, 300); // content at 32,32
        let w = m.get(a).unwrap();
        assert_eq!(frame_rect(w), Rect::new(31, 3, 402, 330));
        assert_eq!(title_rect(w), Some(Rect::new(32, 4, 400, 28)));
        assert_eq!(part_at(w, (100, 100)), Some(Part::Content));
        assert_eq!(part_at(w, (100, 10)), Some(Part::Title));
        assert_eq!(part_at(w, (431, 10)), Some(Part::Button(Button::Close)));
        assert_eq!(part_at(w, (432 - 36 - 1, 10)), Some(Part::Button(Button::Maximize)));
        assert_eq!(part_at(w, (432 - 72 - 1, 10)), Some(Part::Button(Button::Minimize)));
        // The edges: from GRIP outside to the border, and the corners along them.
        assert_eq!(part_at(w, (26, 200)), Some(Part::Edge(edge::LEFT)));
        assert_eq!(part_at(w, (31, 200)), Some(Part::Edge(edge::LEFT)));
        assert_eq!(part_at(w, (25, 200)), Some(Part::Edge(edge::LEFT)));
        assert_eq!(part_at(w, (24, 200)), None);
        assert_eq!(part_at(w, (432, 200)), Some(Part::Edge(edge::RIGHT)));
        assert_eq!(part_at(w, (200, 332)), Some(Part::Edge(edge::BOTTOM)));
        assert_eq!(part_at(w, (200, 0)), Some(Part::Edge(edge::TOP)));
        assert_eq!(part_at(w, (432, 330)), Some(Part::Edge(edge::BOTTOM | edge::RIGHT)));
        assert_eq!(part_at(w, (40, 0)), Some(Part::Edge(edge::TOP | edge::LEFT)));
        // Without a frame: only its content.
        m.set_decorated(a, false);
        let w = m.get(a).unwrap();
        assert_eq!(part_at(w, (100, 10)), None);
        assert_eq!(frame_rect(w), Rect::new(32, 32, 400, 300));
    }

    #[test]
    fn click_raises_and_focuses() {
        let mut m = wm();
        let a = shown(&mut m, 400, 300);
        let b = shown(&mut m, 400, 300);
        assert_eq!(m.stack, vec![a, b]);
        assert_eq!(m.focus, Some(b));
        // (40, 40) is a's alone: b starts at 80,80.
        assert_eq!(m.hit((40, 40)), Hit::Window(a, Part::Content));
        assert_eq!(m.hit((200, 200)), Hit::Window(b, Part::Content));
        let fx = m.press(m.hit((40, 40)), BTN_LEFT, (40, 40), 0);
        assert_eq!(m.stack, vec![b, a]);
        assert_eq!(m.focus, Some(a));
        assert!(fx.contains(&Effect::Configure(a)) && fx.contains(&Effect::Configure(b)));
        assert!(fx.contains(&Effect::Focus(Some(a))) && fx.contains(&Effect::Changed));
        assert_eq!(m.configure_of(a), ((400, 300), vec![ACTIVATED]));
        assert_eq!(m.configure_of(b), ((400, 300), vec![]));
        assert_eq!(m.hit((200, 200)), Hit::Window(a, Part::Content));
    }

    #[test]
    fn move_by_the_title() {
        let mut m = wm();
        let a = shown(&mut m, 400, 300);
        let from = (100, 10);
        m.press(m.hit(from), BTN_LEFT, from, 0);
        assert!(m.grabbing());
        let fx = m.motion((150, 60));
        assert_eq!(m.get(a).unwrap().rect, Rect::new(82, 82, 400, 300));
        assert!(fx.contains(&Effect::Damage(Rect::new(31, 3, 402, 330))));
        assert!(fx.contains(&Effect::Damage(Rect::new(81, 53, 402, 330))));
        // The title bar does not go above the work area, and some of it stays on the screen.
        m.motion((100, -500));
        assert_eq!(m.get(a).unwrap().rect.y, TITLE + BORDER);
        m.motion((-5000, 10));
        assert_eq!(m.get(a).unwrap().rect.x, KEEP - 400);
        m.motion((5000, 10));
        assert_eq!(m.get(a).unwrap().rect.x, 1280 - KEEP);
        let fx = m.release((5000, 10));
        assert!(!m.grabbing());
        assert!(fx.contains(&Effect::Changed));
    }

    #[test]
    fn double_click_maximizes() {
        let mut m = wm();
        m.set_area(Rect::new(0, 32, 1280, 700));
        let a = shown(&mut m, 400, 300); // content at 32,64
        let p = (100, 50);
        m.press(m.hit(p), BTN_LEFT, p, 1000);
        m.release(p);
        m.press(m.hit(p), BTN_LEFT, p, 1300);
        let w = m.get(a).unwrap();
        assert_eq!(w.mode, Mode::Maximized);
        assert_eq!((w.rect.x, w.rect.y), (0, 32 + TITLE));
        assert_eq!(m.configure_of(a), ((1280, 700 - TITLE), vec![MAXIMIZED, ACTIVATED]));
        assert_eq!(frame_rect(w), Rect::new(0, 32, 400, 300 + TITLE));
        // It draws itself that big; then back, where and how big it was.
        m.resized(a, (1280, 700 - TITLE));
        m.release(p);
        let fx = m.toggle_maximize(a).unwrap();
        assert!(fx.contains(&Effect::Configure(a)));
        assert_eq!(m.configure_of(a), ((400, 300), vec![ACTIVATED]));
        assert_eq!((m.get(a).unwrap().rect.x, m.get(a).unwrap().rect.y), (32, 64));
        // Too slow: not a double click.
        let t = (100, 50);
        m.press(m.hit(t), BTN_LEFT, t, 5000);
        m.release(t);
        m.press(m.hit(t), BTN_LEFT, t, 5500);
        assert_eq!(m.get(a).unwrap().mode, Mode::Normal);
    }

    #[test]
    fn resize_from_the_left_keeps_the_right() {
        let mut m = wm();
        let a = shown(&mut m, 400, 300); // content 32..432
        m.set_limits(a, Some((200, 100)), Some((600, 0)));
        let p = (29, 200);
        assert_eq!(m.hit(p), Hit::Window(a, Part::Edge(edge::LEFT)));
        let fx = m.press(m.hit(p), BTN_LEFT, p, 0);
        assert!(fx.contains(&Effect::Configure(a)));
        assert_eq!(m.configure_of(a), ((400, 300), vec![RESIZING, ACTIVATED]));
        m.sent(a);
        // 50 to the left: 50 wider. It has not answered yet: nothing is asked.
        assert!(m.motion((p.0 - 50, 200)).is_empty());
        assert_eq!(m.configure_of(a).0, (450, 300));
        // It answers the first: now the new size is asked.
        assert_eq!(m.answered(a), vec![Effect::Configure(a)]);
        m.sent(a);
        m.resized(a, (450, 300));
        assert_eq!(m.get(a).unwrap().rect, Rect::new(-18, 32, 450, 300));
        // Its own limits, and the window manager's.
        m.motion((p.0 - 900, 200));
        assert_eq!(m.configure_of(a).0, (600, 300));
        m.motion((p.0 + 900, 200));
        assert_eq!(m.configure_of(a).0, (200, 300));
        let fx = m.release((p.0 + 900, 200));
        assert!(fx.contains(&Effect::Configure(a)));
        assert_eq!(m.configure_of(a).1, vec![ACTIVATED]);
        assert_eq!(
            resized_to(Rect::new(0, 0, 100, 100), edge::BOTTOM | edge::RIGHT, (-90, -90), (0, 0), (0, 0)),
            (MIN_W, MIN_H)
        );
        assert_eq!(resized_to(Rect::new(0, 0, 100, 100), edge::TOP, (0, 30), (0, 0), (0, 0)), (100, 70));
    }

    #[test]
    fn buttons_act_on_release_over_them() {
        let mut m = wm();
        let a = shown(&mut m, 400, 300);
        let b = shown(&mut m, 400, 300); // content 80..480, title 52..80
        let close = (479, 60);
        assert_eq!(m.hit(close), Hit::Window(b, Part::Button(Button::Close)));
        m.press(m.hit(close), BTN_LEFT, close, 0);
        // Let go elsewhere: nothing.
        assert!(!m.release((300, 300)).contains(&Effect::Close(b)));
        m.press(m.hit(close), BTN_LEFT, close, 0);
        assert!(m.release(close).contains(&Effect::Close(b)));
        // Minimize: the keyboard goes to the one below.
        let min = (479 - 72, 60);
        m.press(m.hit(min), BTN_LEFT, min, 0);
        let fx = m.release(min);
        assert!(m.get(b).unwrap().minimized);
        assert_eq!(m.focus, Some(a));
        assert!(fx.contains(&Effect::Focus(Some(a))));
        assert_eq!(m.hit((200, 200)), Hit::Window(a, Part::Content));
        // Minimized, it keeps its place in the stack.
        assert_eq!(m.list()[0].id, b);
        assert_eq!(m.list()[0].state, "minimized");
        // Back from the taskbar (the control connection's focus).
        m.activate(b);
        assert!(!m.get(b).unwrap().minimized);
        assert_eq!(m.stack, vec![a, b]);
        assert_eq!(m.focus, Some(b));
    }

    #[test]
    fn hover_lights_a_button() {
        let mut m = wm();
        let a = shown(&mut m, 400, 300);
        let fx = m.motion((431, 10));
        assert_eq!(m.hover, Some((a, Button::Close)));
        assert!(!fx.is_empty());
        assert!(m.motion((431, 11)).is_empty());
        m.motion((100, 100));
        assert_eq!(m.hover, None);
    }

    #[test]
    fn alt_tab() {
        let mut m = wm();
        let d = m.add();
        m.set_app_id(d, DESKTOP);
        m.map(d, (1280, 800));
        let a = shown(&mut m, 100, 100);
        let b = shown(&mut m, 100, 100);
        let c = shown(&mut m, 100, 100);
        assert_eq!(m.focus, Some(c));
        // Alt held: c, then b, then a, then the desktop, then c again.
        let (taken, _) = m.key(KEY_TAB, true, true, false);
        assert!(taken);
        assert_eq!(m.focus, Some(b));
        assert!(m.key(KEY_TAB, false, true, false).0);
        m.key(KEY_TAB, true, true, false);
        assert_eq!(m.focus, Some(a));
        m.key(KEY_TAB, false, true, false);
        m.key(KEY_TAB, true, true, false);
        assert_eq!(m.focus, Some(d));
        assert_eq!(*m.stack.last().unwrap(), a);
        m.key(KEY_TAB, false, true, false);
        m.key(KEY_TAB, true, true, false);
        assert_eq!(m.focus, Some(c));
        // Alt let go: a new round starts from the top, and Shift goes back.
        m.key(KEY_TAB, false, true, false);
        assert!(!m.key(KEY_LEFTALT, false, false, false).0);
        m.key(KEY_TAB, true, true, true);
        assert_eq!(m.focus, Some(d));
        m.key(KEY_TAB, false, true, true);
        m.key(KEY_LEFTALT, false, false, false);
        // A minimized window comes back.
        m.minimize(b).unwrap();
        m.activate(c);
        m.key(KEY_TAB, true, true, false);
        m.key(KEY_TAB, false, true, false);
        m.key(KEY_TAB, true, true, false);
        assert_eq!(m.focus, Some(b));
        assert!(!m.get(b).unwrap().minimized);
        m.key(KEY_TAB, false, true, false);
        m.key(KEY_LEFTALT, false, false, false);
        // Without Alt, or with only the desktop, Tab is the program's.
        assert!(!m.key(KEY_TAB, true, false, false).0);
        assert!(!m.key(KEY_TAB, false, false, false).0);
        let mut alone = wm();
        let d = alone.add();
        alone.set_app_id(d, DESKTOP);
        alone.map(d, (1280, 800));
        assert!(!alone.key(KEY_TAB, true, true, false).0);
    }

    #[test]
    fn alt_f4_closes() {
        let mut m = wm();
        let a = shown(&mut m, 100, 100);
        let (taken, fx) = m.key(KEY_F4, true, true, false);
        assert!(taken);
        assert_eq!(fx, vec![Effect::Close(a)]);
        assert!(m.key(KEY_F4, false, true, false).0);
    }

    #[test]
    fn unmapping_moves_the_focus() {
        let mut m = wm();
        let d = m.add();
        m.set_app_id(d, DESKTOP);
        m.map(d, (1280, 800));
        let a = shown(&mut m, 100, 100);
        let b = shown(&mut m, 100, 100);
        m.remove(b);
        assert_eq!(m.focus, Some(a));
        m.remove(a);
        assert_eq!(m.focus, Some(d));
        assert_eq!(m.stack, vec![d]);
        let v = m.version;
        let c = shown(&mut m, 100, 100);
        assert!(m.version > v);
        m.unmap(d);
        m.unmap(c);
        assert_eq!(m.focus, None);
    }

    #[test]
    fn a_dialog_goes_over_its_parent() {
        let mut m = wm();
        let p = shown(&mut m, 600, 400); // 32,32
        let c = m.add();
        m.set_parent(c, Some(p));
        m.map(c, (200, 100));
        assert_eq!(m.get(c).unwrap().rect, Rect::new(232, 182, 200, 100));
    }

    #[test]
    fn fullscreen_and_back() {
        let mut m = wm();
        let a = shown(&mut m, 300, 200);
        m.set_mode(a, Mode::Fullscreen);
        assert_eq!(m.configure_of(a), ((1280, 800), vec![FULLSCREEN, ACTIVATED]));
        assert_eq!(frame_rect(m.get(a).unwrap()), Rect::new(0, 0, 300, 200));
        m.set_mode(a, Mode::Normal);
        assert_eq!(m.configure_of(a), ((300, 200), vec![ACTIVATED]));
        assert_eq!(m.get(a).unwrap().rect, Rect::new(32, 32, 300, 200));
    }

    #[test]
    fn top_regions_go_to_the_desktop() {
        let mut m = wm();
        let d = m.add();
        m.set_app_id(d, DESKTOP);
        m.map(d, (1280, 800));
        let a = shown(&mut m, 1000, 700);
        assert_eq!(m.hit((500, 720)), Hit::Window(a, Part::Content));
        let fx = m.set_top(vec![Rect::new(400, 700, 480, 100)]);
        assert_eq!(fx, vec![Effect::Damage(Rect::new(400, 700, 480, 100))]);
        assert_eq!(m.hit((500, 720)), Hit::Top);
        m.press(Hit::Top, BTN_LEFT, (500, 720), 0);
        assert_eq!(m.focus, Some(d));
        // Off the screen, cut; the same again, nothing.
        assert!(m.set_top(vec![Rect::new(400, 700, 480, 100)]).is_empty());
        m.set_top(vec![Rect::new(1200, 780, 200, 200)]);
        assert_eq!(m.top, vec![Rect::new(1200, 780, 80, 20)]);
    }

    #[test]
    fn maximized_follow_the_area() {
        let mut m = wm();
        let a = shown(&mut m, 300, 200);
        m.toggle_maximize(a).unwrap();
        let fx = m.set_area(Rect::new(0, 40, 1280, 680));
        assert!(fx.contains(&Effect::Configure(a)));
        assert_eq!((m.get(a).unwrap().rect.x, m.get(a).unwrap().rect.y), (0, 40 + TITLE));
        assert_eq!(m.configure_of(a).0, (1280, 680 - TITLE));
    }

    #[test]
    fn popups() {
        let bounds = Rect::new(0, 0, 1280, 800);
        // A menu under a button: anchored at the bottom left, growing to the bottom right.
        let p = Positioner {
            size: (200, 300),
            anchor_rect: Rect::new(10, 20, 80, 30),
            anchor: 6,
            gravity: 8,
            adjust: adjust::FLIP_Y | adjust::SLIDE_X,
            offset: (0, 0),
        };
        assert_eq!(place_popup(&p, (100, 100), bounds), Rect::new(10, 50, 200, 300));
        // Near the bottom: flipped, above the button.
        assert_eq!(place_popup(&p, (100, 600), bounds), Rect::new(10, -280, 200, 300));
        // Near the right: slid back in.
        assert_eq!(place_popup(&p, (1150, 100), bounds), Rect::new(-70, 50, 200, 300));
        // A submenu to the right of its item, flipped to the left at the edge.
        let s = Positioner {
            size: (150, 100),
            anchor_rect: Rect::new(0, 40, 200, 20),
            anchor: 7,
            gravity: 8,
            adjust: adjust::FLIP_X | adjust::FLIP_Y | adjust::SLIDE_Y,
            offset: (0, 0),
        };
        assert_eq!(place_popup(&s, (100, 100), bounds), Rect::new(200, 40, 150, 100));
        assert_eq!(place_popup(&s, (1000, 100), bounds), Rect::new(-150, 40, 150, 100));
        // Centered, with an offset; and made smaller when nothing else is allowed.
        let c =
            Positioner { size: (100, 100), anchor_rect: Rect::new(0, 0, 50, 50), offset: (5, 7), ..Default::default() };
        assert_eq!(place_popup(&c, (500, 500), bounds), Rect::new(-20, -18, 100, 100));
        let r = Positioner { adjust: adjust::RESIZE_Y, ..c };
        assert_eq!(place_popup(&r, (500, 0), bounds), Rect::new(-20, 0, 100, 82));
    }

    #[test]
    fn list_is_from_the_top_down() {
        let mut m = wm();
        let a = shown(&mut m, 100, 100);
        m.set_app_id(a, "wev");
        m.set_title(a, "wev");
        let b = shown(&mut m, 100, 100);
        m.set_app_id(b, "simple-touch");
        m.toggle_maximize(b).unwrap();
        let l = m.list();
        assert_eq!(
            l[0],
            Entry { id: b, state: "maximized", focused: true, app_id: "simple-touch".into(), title: String::new() }
        );
        assert_eq!(l[1], Entry { id: a, state: "normal", focused: false, app_id: "wev".into(), title: "wev".into() });
        assert!(m.listed(a) && !m.listed(99));
    }
}
