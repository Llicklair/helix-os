//! What helix-display draws itself (docs/ampliacion.md, C1): the frames of the windows (the
//! title bar with its title and its three buttons, and the border), and the cursors (N12's
//! arrow, and double arrows on the edges). It draws on a canvas of XRGB pixels, always inside a
//! clip rectangle, and makes no system call: its tests run on any host. The title is written
//! with the kernel's letters (helix-kernel/src/font.txt, as helix-term), each dot 2 by 2.

use crate::wm::{self, Button, Mode, Rect, Win};

const FONT: &str = include_str!("../../helix-kernel/src/font.txt");

/// Hélix's ground (kernel/helix-kernel/src/screen.rs).
pub const GROUND: u32 = 0x0004_070c;
pub const BAR_FOCUS: u32 = 0x001d_2735;
pub const BAR_BLUR: u32 = 0x0012_1821;
pub const TEXT_FOCUS: u32 = 0x00f1_f4f8;
pub const TEXT_BLUR: u32 = 0x0086_92a3;
/// The border with the focus: the desktop's accent (ui/shell.js, «verde»).
pub const EDGE_FOCUS: u32 = 0x004f_c3a1;
pub const EDGE_BLUR: u32 = 0x002d_3644;
pub const HOVER: u32 = 0x002f_3a4b;
pub const CLOSE_HOVER: u32 = 0x00d6_4545;
pub const WHITE: u32 = 0x00ff_ffff;
pub const BLACK: u32 = 0;

/// A letter cell: 6 dots wide (5 and a space) and 9 high, each dot SCALE pixels.
const SCALE: i32 = 2;
pub const CELL_W: i32 = 6 * SCALE;
/// Where the text starts in the title bar, from its left and its top.
pub const TEXT_X: i32 = 10;
pub const TEXT_Y: i32 = 6;

/// A canvas of `w` by `h` pixels, a line after the other.
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: usize,
    pub h: usize,
}

impl Canvas<'_> {
    pub fn rect(&self) -> Rect {
        Rect::new(0, 0, self.w as i32, self.h as i32)
    }

    /// Fills `r` with `color`, only inside `clip`.
    pub fn fill(&mut self, r: Rect, clip: Rect, color: u32) {
        let r = r.intersect(&clip).intersect(&self.rect());
        if r.is_empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let at = y as usize * self.w;
            self.px[at + r.x as usize..at + r.right() as usize].fill(color);
        }
    }

    pub fn dot(&mut self, x: i32, y: i32, clip: Rect, color: u32) {
        if clip.contains((x, y)) && self.rect().contains((x, y)) {
            self.px[y as usize * self.w + x as usize] = color;
        }
    }
}

/// The kernel's letters: for each of the printable ASCII, its 7 rows of 5 dots, and how many dots
/// it drops below the line (g, p, q, y).
pub struct Font {
    glyphs: Vec<([u8; 7], i32)>,
}

impl Font {
    pub fn load() -> Font {
        let mut glyphs = vec![([0u8; 7], 0); 95];
        for line in FONT.lines().filter(|l| !l.starts_with("//") && l.len() >= 2) {
            let c = line.as_bytes()[0];
            if !(b' '..=b'~').contains(&c) {
                continue;
            }
            let glyph = &mut glyphs[(c - b' ') as usize];
            let mut rows = line[2..].split_whitespace().peekable();
            if let Some(drop) = rows.peek().and_then(|r| r.strip_prefix('+')).and_then(|d| d.parse().ok()) {
                glyph.1 = drop;
                rows.next();
            }
            for (row, dots) in rows.take(7).enumerate() {
                glyph.0[row] = dots.bytes().fold(0, |m, d| m << 1 | (d == b'#') as u8);
            }
        }
        Font { glyphs }
    }

    /// Writes `text` (ASCII, as `ascii` leaves it) with its top left corner at (x, y).
    pub fn write(&self, c: &mut Canvas, text: &str, x: i32, y: i32, clip: Rect, color: u32) {
        for (i, ch) in text.bytes().enumerate() {
            let Some((rows, drop)) = ch.checked_sub(b' ').and_then(|k| self.glyphs.get(k as usize)) else { continue };
            let x0 = x + i as i32 * CELL_W;
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..5 {
                    if bits >> (4 - col) & 1 == 1 {
                        let (dx, dy) = (x0 + col * SCALE, y + (row as i32 + drop) * SCALE);
                        c.fill(Rect::new(dx, dy, SCALE, SCALE), clip, color);
                    }
                }
            }
        }
    }
}

/// What the kernel's letters can write of `text`: a letter with a mark becomes the letter, and
/// anything else that is not printable ASCII a «?».
pub fn ascii(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            ' '..='~' => ch,
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'A',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'É' | 'È' | 'Ê' | 'Ë' => 'E',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'Í' | 'Ì' | 'Î' | 'Ï' => 'I',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' => 'O',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'Ú' | 'Ù' | 'Û' | 'Ü' => 'U',
            'ñ' => 'n',
            'Ñ' => 'N',
            'ç' => 'c',
            'Ç' => 'C',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201c}' | '\u{201d}' | '«' | '»' => '"',
            _ => '?',
        })
        .collect()
}

/// The title as it fits in `width` pixels: cut, with «...», if it does not.
pub fn fit(title: &str, width: i32) -> String {
    let text = ascii(title);
    let most = (width / CELL_W).max(0) as usize;
    if text.chars().count() <= most {
        return text;
    }
    if most <= 3 {
        return ".".repeat(most);
    }
    let mut cut: String = text.chars().take(most - 3).collect();
    cut.push_str("...");
    cut
}

/// Draws window `w`'s frame, the part of it inside `clip`: its border (not maximized), its title
/// bar, its title and its buttons, `hover` lit.
pub fn draw_frame(c: &mut Canvas, clip: Rect, w: &Win, focused: bool, hover: Option<Button>, font: &Font) {
    if !wm::framed(w) {
        return;
    }
    let outer = wm::frame_rect(w);
    if outer.intersect(&clip).is_empty() {
        return;
    }
    let (bar, text, edge) =
        if focused { (BAR_FOCUS, TEXT_FOCUS, EDGE_FOCUS) } else { (BAR_BLUR, TEXT_BLUR, EDGE_BLUR) };
    if w.mode == Mode::Normal {
        let b = wm::BORDER;
        c.fill(Rect::new(outer.x, outer.y, outer.w, b), clip, edge);
        c.fill(Rect::new(outer.x, outer.bottom() - b, outer.w, b), clip, edge);
        c.fill(Rect::new(outer.x, outer.y, b, outer.h), clip, edge);
        c.fill(Rect::new(outer.right() - b, outer.y, b, outer.h), clip, edge);
    }
    let Some(t) = wm::title_rect(w) else { return };
    c.fill(t, clip, bar);
    let room = t.w - 3 * wm::BUTTON_W - 2 * TEXT_X;
    let shown = fit(&w.title, room);
    // The title does not run into the buttons.
    let text_clip = clip.intersect(&Rect::new(t.x, t.y, (t.w - 3 * wm::BUTTON_W).max(0), t.h));
    font.write(c, &shown, t.x + TEXT_X, t.y + TEXT_Y, text_clip, text);
    for button in [Button::Minimize, Button::Maximize, Button::Close] {
        let r = wm::button_rect(w, button);
        let lit = hover == Some(button);
        let mut ink = text;
        if lit {
            let back = if button == Button::Close { CLOSE_HOVER } else { HOVER };
            c.fill(r, clip, back);
            if button == Button::Close {
                ink = WHITE;
            }
        }
        let clip = clip.intersect(&r);
        let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
        match button {
            Button::Minimize => c.fill(Rect::new(cx - 5, cy + 3, 10, 2), clip, ink),
            Button::Maximize if w.mode == Mode::Maximized => {
                // Back to how it was: two squares, one behind the other.
                outline(c, Rect::new(cx - 3, cy - 6, 9, 9), clip, ink);
                c.fill(Rect::new(cx - 6, cy - 3, 9, 9), clip, if lit { HOVER } else { bar });
                outline(c, Rect::new(cx - 6, cy - 3, 9, 9), clip, ink);
            }
            Button::Maximize => outline(c, Rect::new(cx - 5, cy - 5, 11, 11), clip, ink),
            Button::Close => {
                for i in 0..11 {
                    for d in 0..2 {
                        c.dot(cx - 5 + i + d, cy - 5 + i, clip, ink);
                        c.dot(cx + 5 - i - d, cy - 5 + i, clip, ink);
                    }
                }
            }
        }
    }
}

fn outline(c: &mut Canvas, r: Rect, clip: Rect, color: u32) {
    c.fill(Rect::new(r.x, r.y, r.w, 1), clip, color);
    c.fill(Rect::new(r.x, r.bottom() - 1, r.w, 1), clip, color);
    c.fill(Rect::new(r.x, r.y, 1, r.h), clip, color);
    c.fill(Rect::new(r.right() - 1, r.y, 1, r.h), clip, color);
}

/// helix-display's own cursors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Arrow,
    /// ↔, ↕, and the two diagonals: ⤡ (top left and bottom right) and ⤢.
    Sideways,
    Upright,
    Falling,
    Rising,
}

/// The cursor for resizing from `edges`.
pub fn shape_for(edges: u32) -> Shape {
    use wm::edge::{BOTTOM, LEFT, RIGHT, TOP};
    match edges {
        e if e == TOP | LEFT || e == BOTTOM | RIGHT => Shape::Falling,
        e if e == TOP | RIGHT || e == BOTTOM | LEFT => Shape::Rising,
        e if e & (LEFT | RIGHT) != 0 => Shape::Sideways,
        _ => Shape::Upright,
    }
}

/// N12's arrow: `#` its outline, `.` its inside, its point at the top left.
const ARROW: [&str; 19] = [
    "#",
    "##",
    "#.#",
    "#..#",
    "#...#",
    "#....#",
    "#.....#",
    "#......#",
    "#.......#",
    "#........#",
    "#.....#####",
    "#..#..#",
    "#.# #..#",
    "##  #..#",
    "#    #..#",
    "     #..#",
    "      #..#",
    "      #..#",
    "       ##",
];

/// A shape's size and its hot spot (the pixel that points).
fn shape_box(s: Shape) -> (i32, i32, (i32, i32)) {
    match s {
        Shape::Arrow => (11, 19, (0, 0)),
        Shape::Sideways => (17, 11, (8, 5)),
        Shape::Upright => (11, 17, (5, 8)),
        Shape::Falling | Shape::Rising => (15, 15, (7, 7)),
    }
}

/// Whether (x, y) is inside a double arrow: a shaft and two heads.
fn inside(s: Shape, x: i32, y: i32) -> bool {
    match s {
        Shape::Arrow => ARROW.get(y as usize).and_then(|l| l.as_bytes().get(x as usize)).is_some_and(|&c| c != b' '),
        Shape::Sideways => {
            let d = (y - 5).abs();
            (d <= 1 && (4..=12).contains(&x)) || (x <= 4 && d <= x) || (x >= 12 && d <= 16 - x)
        }
        Shape::Upright => inside(Shape::Sideways, y, x),
        Shape::Falling => (x - y).abs() <= 1 || x + y <= 6 || (14 - x) + (14 - y) <= 6,
        Shape::Rising => inside(Shape::Falling, 14 - x, y),
    }
}

/// The color of a cursor's pixel (x, y), if it has one: white inside, black on its edge.
fn ink(s: Shape, x: i32, y: i32) -> Option<u32> {
    let (w, h, _) = shape_box(s);
    if x < 0 || y < 0 || x >= w || y >= h || !inside(s, x, y) {
        return None;
    }
    if s == Shape::Arrow {
        return Some(if ARROW[y as usize].as_bytes()[x as usize] == b'#' { BLACK } else { WHITE });
    }
    let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dy)| {
        let (nx, ny) = (x + dx, y + dy);
        nx < 0 || ny < 0 || nx >= w || ny >= h || !inside(s, nx, ny)
    });
    Some(if edge { BLACK } else { WHITE })
}

/// Where a cursor covers the screen, with its hot spot at `at`.
pub fn cursor_rect(s: Shape, at: (i32, i32)) -> Rect {
    let (w, h, hot) = shape_box(s);
    Rect::new(at.0 - hot.0, at.1 - hot.1, w, h)
}

/// Draws cursor `s` with its hot spot at `at`, inside `clip`.
pub fn draw_cursor(c: &mut Canvas, clip: Rect, s: Shape, at: (i32, i32)) {
    let r = cursor_rect(s, at);
    let todo = r.intersect(&clip);
    for y in todo.y..todo.bottom() {
        for x in todo.x..todo.right() {
            if let Some(color) = ink(s, x - r.x, y - r.y) {
                c.dot(x, y, clip, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wm::Wm;

    fn canvas(px: &mut Vec<u32>) -> Canvas<'_> {
        Canvas { px, w: 640, h: 400 }
    }

    #[test]
    fn letters() {
        let f = Font::load();
        // "A" has dots, " " none; g drops two dots.
        assert!(f.glyphs[(b'A' - b' ') as usize].0.iter().any(|&r| r != 0));
        assert!(f.glyphs[0].0.iter().all(|&r| r == 0));
        assert_eq!(f.glyphs[(b'g' - b' ') as usize].1, 2);
        assert_eq!(ascii("Nota rápida — ñandú «x»"), "Nota rapida - nandu \"x\"");
        assert_eq!(ascii("日本"), "??");
        assert_eq!(fit("abcdef", 6 * CELL_W), "abcdef");
        assert_eq!(fit("abcdefgh", 6 * CELL_W), "abc...");
        assert_eq!(fit("abcdefgh", 2 * CELL_W), "..");
    }

    #[test]
    fn a_frame_with_and_without_the_focus() {
        let mut m = Wm::new(640, 400);
        let a = m.add();
        m.map(a, (300, 200)); // content at 32,32
        m.set_title(a, "Hola");
        let f = Font::load();
        let mut px = vec![GROUND; 640 * 400];
        let all = Rect::new(0, 0, 640, 400);
        draw_frame(&mut canvas(&mut px), all, m.get(a).unwrap(), true, None, &f);
        let at = |px: &Vec<u32>, x: usize, y: usize| px[y * 640 + x];
        // The border, the title bar, a letter, the content left alone.
        assert_eq!(at(&px, 31, 100), EDGE_FOCUS);
        assert_eq!(at(&px, 100, 3), EDGE_FOCUS);
        assert_eq!(at(&px, 332, 100), EDGE_FOCUS);
        assert_eq!(at(&px, 100, 232), EDGE_FOCUS);
        assert_eq!(at(&px, 200, 10), BAR_FOCUS);
        assert_eq!(at(&px, 100, 100), GROUND);
        let letters = (4 + 6..4 + 6 + 14).flat_map(|y| (42..42 + 4 * CELL_W as usize).map(move |x| (x, y)));
        assert!(letters.clone().any(|(x, y)| at(&px, x, y) == TEXT_FOCUS));
        // The close button's cross, at its middle.
        let close = wm::button_rect(m.get(a).unwrap(), Button::Close);
        let mid = ((close.x + close.w / 2) as usize, (close.y + close.h / 2) as usize);
        assert_eq!(at(&px, mid.0, mid.1), TEXT_FOCUS);
        // Without the focus, and the close button lit.
        draw_frame(&mut canvas(&mut px), all, m.get(a).unwrap(), false, Some(Button::Close), &f);
        assert_eq!(at(&px, 31, 100), EDGE_BLUR);
        assert_eq!(at(&px, 200, 10), BAR_BLUR);
        assert_eq!(at(&px, mid.0, mid.1), WHITE);
        assert_eq!(at(&px, close.x as usize + 1, close.y as usize + 1), CLOSE_HOVER);
        assert!(letters.clone().any(|(x, y)| at(&px, x, y) == TEXT_BLUR));
        // Only inside the clip.
        let mut px = vec![GROUND; 640 * 400];
        draw_frame(&mut canvas(&mut px), Rect::new(0, 0, 100, 100), m.get(a).unwrap(), true, None, &f);
        assert_eq!(at(&px, 31, 99), EDGE_FOCUS);
        assert_eq!(at(&px, 31, 100), GROUND);
        assert_eq!(at(&px, 200, 10), GROUND);
    }

    #[test]
    fn cursors() {
        let mut px = vec![GROUND; 640 * 400];
        let all = Rect::new(0, 0, 640, 400);
        draw_cursor(&mut canvas(&mut px), all, Shape::Arrow, (100, 100));
        assert_eq!(px[100 * 640 + 100], BLACK);
        assert_eq!(px[103 * 640 + 101], WHITE);
        assert_eq!(cursor_rect(Shape::Arrow, (100, 100)), Rect::new(100, 100, 11, 19));
        for s in [Shape::Sideways, Shape::Upright, Shape::Falling, Shape::Rising] {
            let mut px = vec![GROUND; 640 * 400];
            draw_cursor(&mut canvas(&mut px), all, s, (200, 200));
            // White at its hot spot, black around.
            assert_eq!(px[200 * 640 + 200], WHITE, "{s:?}");
            let r = cursor_rect(s, (200, 200));
            assert!(r.contains((200, 200)));
            assert!((r.y..r.bottom()).any(|y| (r.x..r.right()).any(|x| px[y as usize * 640 + x as usize] == BLACK)));
        }
        use crate::wm::edge::*;
        assert_eq!(shape_for(LEFT), Shape::Sideways);
        assert_eq!(shape_for(BOTTOM), Shape::Upright);
        assert_eq!(shape_for(TOP | LEFT), Shape::Falling);
        assert_eq!(shape_for(BOTTOM | LEFT), Shape::Rising);
    }
}
