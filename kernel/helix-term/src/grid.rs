//! The terminal: a grid of letters, and what a shell's output does to it, as a VT100 with
//! colors does (docs/ampliacion.md, K1): the letters and \r, \n, \b, the tab and the bell;
//! ESC [ to move the cursor (A B C D H f), erase (J K), colors and inverse (m), put in and take
//! out letters and lines (@ P L M), say where the cursor is (6n), and ?25 to hide and show it;
//! ESC 7, ESC 8, s and u to keep the cursor and give it back; ESC c to start again. What is not
//! ASCII is a '?'.

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub c: u8,
    pub fg: u8,
    pub bg: u8,
    pub inverse: bool,
}

/// The colors a letter starts with: the palette's 7 on its 0.
pub const FG: u8 = 7;
pub const BG: u8 = 0;
const BLANK: Cell = Cell { c: b' ', fg: FG, bg: BG, inverse: false };

enum State {
    Ground,
    Escape,
    Csi(Vec<u8>),
}

pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Cell>,
    pub x: usize,
    pub y: usize,
    pub cursor_shown: bool,
    /// The rows to draw again.
    pub dirty: Vec<bool>,
    /// What the terminal answers (6n), for the shell to read.
    pub replies: Vec<u8>,
    pen: Cell,
    saved: (usize, usize),
    /// The cursor is past the last column: the next letter goes to the next line first.
    wrap: bool,
    state: State,
    /// Bytes of a UTF-8 letter still to come.
    utf8_left: u8,
}

impl Grid {
    pub fn new(cols: usize, rows: usize) -> Grid {
        Grid {
            cols,
            rows,
            cells: vec![BLANK; cols * rows],
            x: 0,
            y: 0,
            cursor_shown: true,
            dirty: vec![true; rows],
            replies: Vec::new(),
            pen: BLANK,
            saved: (0, 0),
            wrap: false,
            state: State::Ground,
            utf8_left: 0,
        }
    }

    fn touch(&mut self, row: usize) {
        if row < self.rows {
            self.dirty[row] = true;
        }
    }

    fn blank(&self) -> Cell {
        Cell { c: b' ', ..self.pen }
    }

    fn put(&mut self, c: u8) {
        if self.wrap {
            self.wrap = false;
            self.x = 0;
            self.line_feed();
        }
        let at = self.y * self.cols + self.x;
        self.cells[at] = Cell { c, ..self.pen };
        self.touch(self.y);
        if self.x + 1 >= self.cols {
            self.wrap = true;
        } else {
            self.x += 1;
        }
    }

    /// Down a line, the screen going up a line at the bottom.
    fn line_feed(&mut self) {
        self.touch(self.y);
        if self.y + 1 < self.rows {
            self.y += 1;
        } else {
            self.cells.drain(..self.cols);
            let blank = self.blank();
            self.cells.extend(std::iter::repeat_n(blank, self.cols));
            self.dirty.fill(true);
        }
        self.touch(self.y);
    }

    fn move_to(&mut self, x: usize, y: usize) {
        self.touch(self.y);
        self.x = x.min(self.cols - 1);
        self.y = y.min(self.rows - 1);
        self.wrap = false;
        self.touch(self.y);
    }

    fn erase(&mut self, from: usize, to: usize) {
        let blank = self.blank();
        for at in from..to.min(self.cells.len()) {
            self.cells[at] = blank;
        }
        for row in from / self.cols..to.div_ceil(self.cols).min(self.rows) {
            self.touch(row);
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match std::mem::replace(&mut self.state, State::Ground) {
            State::Ground => self.ground(b),
            State::Escape => self.escape(b),
            State::Csi(mut params) => {
                if (0x30..=0x3f).contains(&b) {
                    params.push(b);
                    self.state = State::Csi(params);
                } else if (0x20..=0x2f).contains(&b) {
                    self.state = State::Csi(params);
                } else {
                    self.csi(&params, b);
                }
            }
        }
    }

    fn ground(&mut self, b: u8) {
        if self.utf8_left > 0 {
            if b & 0xc0 == 0x80 {
                self.utf8_left -= 1;
                if self.utf8_left == 0 {
                    self.put(b'?');
                }
                return;
            }
            self.utf8_left = 0;
        }
        match b {
            0x1b => self.state = State::Escape,
            b'\r' => self.move_to(0, self.y),
            b'\n' | 0x0b | 0x0c => {
                self.wrap = false;
                self.line_feed();
            }
            8 => {
                if self.wrap {
                    self.wrap = false;
                } else if self.x > 0 {
                    self.move_to(self.x - 1, self.y);
                }
            }
            b'\t' => {
                let next = ((self.x / 8) + 1) * 8;
                self.move_to(next.min(self.cols - 1), self.y);
            }
            7 | 0 => {}
            0x20..=0x7e => self.put(b),
            0xc0..=0xdf => self.utf8_left = 1,
            0xe0..=0xef => self.utf8_left = 2,
            0xf0..=0xf7 => self.utf8_left = 3,
            _ => {}
        }
    }

    fn escape(&mut self, b: u8) {
        match b {
            b'[' => self.state = State::Csi(Vec::new()),
            b'7' => self.saved = (self.x, self.y),
            b'8' => self.move_to(self.saved.0, self.saved.1),
            b'c' => {
                *self = Grid::new(self.cols, self.rows);
            }
            b'M' => {
                // Up a line, the screen going down at the top.
                if self.y > 0 {
                    self.move_to(self.x, self.y - 1);
                } else {
                    self.lines(0, true);
                }
            }
            _ => {}
        }
    }

    /// Puts in (`insert`) or takes out a line at row `at`: the ones below move.
    fn lines(&mut self, at: usize, insert: bool) {
        let blank = self.blank();
        let (from, end) = (at * self.cols, self.rows * self.cols);
        if insert {
            self.cells.splice(from..from, std::iter::repeat_n(blank, self.cols));
            self.cells.truncate(end);
        } else {
            self.cells.drain(from..from + self.cols);
            self.cells.extend(std::iter::repeat_n(blank, self.cols));
        }
        for row in at..self.rows {
            self.dirty[row] = true;
        }
    }

    fn csi(&mut self, raw: &[u8], end: u8) {
        let private = raw.first() == Some(&b'?');
        let text = String::from_utf8_lossy(if private { &raw[1..] } else { raw }).into_owned();
        let params: Vec<usize> = text.split(';').map(|p| p.parse().unwrap_or(0)).collect();
        let n = |i: usize| params.get(i).copied().filter(|&v| v > 0).unwrap_or(1);
        let (x, y) = (self.x, self.y);
        match end {
            b'A' => self.move_to(x, y.saturating_sub(n(0))),
            b'B' => self.move_to(x, y + n(0)),
            b'C' => self.move_to(x + n(0), y),
            b'D' => self.move_to(x.saturating_sub(n(0)), y),
            b'G' => self.move_to(n(0) - 1, y),
            b'd' => self.move_to(x, n(0) - 1),
            b'H' | b'f' => self.move_to(n(1) - 1, n(0) - 1),
            b'J' => {
                let at = y * self.cols + x;
                match params.first().copied().unwrap_or(0) {
                    0 => self.erase(at, self.cells.len()),
                    1 => self.erase(0, at + 1),
                    _ => self.erase(0, self.cells.len()),
                }
            }
            b'K' => {
                let row = y * self.cols;
                match params.first().copied().unwrap_or(0) {
                    0 => self.erase(row + x, row + self.cols),
                    1 => self.erase(row, row + x + 1),
                    _ => self.erase(row, row + self.cols),
                }
            }
            b'@' | b'P' => {
                let row = y * self.cols;
                let count = n(0).min(self.cols - x);
                let blank = self.blank();
                let line = &mut self.cells[row + x..row + self.cols];
                if end == b'@' {
                    line.rotate_right(count);
                    line[..count].fill(blank);
                } else {
                    line.rotate_left(count);
                    let len = line.len();
                    line[len - count..].fill(blank);
                }
                self.touch(y);
            }
            b'L' | b'M' => {
                for _ in 0..n(0).min(self.rows - y) {
                    self.lines(y, end == b'L');
                }
            }
            b'm' => self.colors(&params),
            b'n' if params.first() == Some(&6) => {
                self.replies.extend(format!("\x1b[{};{}R", y + 1, x + 1).bytes());
            }
            b'h' | b'l' if private && params.first() == Some(&25) => {
                self.cursor_shown = end == b'h';
                self.touch(y);
            }
            b's' => self.saved = (x, y),
            b'u' => self.move_to(self.saved.0, self.saved.1),
            _ => {}
        }
    }

    fn colors(&mut self, params: &[usize]) {
        for &p in params {
            match p {
                0 => self.pen = BLANK,
                1 => self.pen.fg |= 8,
                22 => self.pen.fg &= 7,
                7 => self.pen.inverse = true,
                27 => self.pen.inverse = false,
                30..=37 => self.pen.fg = (self.pen.fg & 8) | (p - 30) as u8,
                39 => self.pen.fg = (self.pen.fg & 8) | FG,
                40..=47 => self.pen.bg = (p - 40) as u8,
                49 => self.pen.bg = BG,
                90..=97 => self.pen.fg = 8 | (p - 90) as u8,
                100..=107 => self.pen.bg = 8 | (p - 100) as u8,
                _ => {}
            }
        }
    }
}
