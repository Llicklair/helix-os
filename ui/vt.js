// T1 (docs/ampliacion.md): Hélix's own terminal emulator, without the DOM (ui/vtview.js draws
// it; ui/test/vt_test.mjs tests it in Node). Written here from ECMA-48 and xterm's documentation
// of its control sequences (ctlseqs): what BusyBox, coreutils and full-screen programs use.
//
// The screen is a grid of cells, each a character (a string: "" is the right half of a wide
// one, and combining marks stay with their letter) and a style (a number: each different style
// is kept once, in `styles`). Lines remember whether they go on in the next one (`wrapped`), and
// whether they changed since they were drawn (`dirty`). Lines that scroll off the top of the main
// screen go to the scrollback; the alternate screen has none. The parser is a state machine:
// ground, ESC, CSI (with its parameters, sub-parameters after ":", a private marker and
// intermediates), OSC, and the strings it skips (DCS, SOS, PM, APC). The page runs without a JIT
// on Hélix, so a run of plain ASCII goes by a short path, and nothing is drawn here.

export const BOLD = 1, DIM = 2, ITALIC = 4, UNDERLINE = 8, BLINK = 16, INVERSE = 32, HIDDEN = 64, STRIKE = 128;
export const TRUECOLOR = 0x1000000; // a color >= this is 0xRRGGBB + TRUECOLOR; -1 is the default; 0-255 the palette
const SCROLLBACK = 5000;
const TRIM = 256; // the scrollback is cut this many lines at a time: one shift per line costs the whole array

// DEC's special graphics (ESC ( 0): the line drawing characters, from 0x5f to 0x7e.
const DEC_GRAPHICS = {
  _: " ", "`": "◆", a: "▒", b: "␉", c: "␌", d: "␍", e: "␊", f: "°", g: "±", h: "␤", i: "␋", j: "┘", k: "┐", l: "┌", m: "└",
  n: "┼", o: "⎺", p: "⎻", q: "─", r: "⎼", s: "⎽", t: "├", u: "┤", v: "┴", w: "┬", x: "│", y: "≤", z: "≥", "{": "π", "|": "≠",
  "}": "£", "~": "·",
};

// Character widths, from Unicode's East Asian Width (W and F: two cells) and its combining marks
// (zero cells), as sorted ranges.
const ZERO = [[0x0300, 0x036f], [0x0483, 0x0489], [0x0591, 0x05bd], [0x05bf, 0x05bf], [0x05c1, 0x05c2], [0x05c4, 0x05c5],
  [0x05c7, 0x05c7], [0x0610, 0x061a], [0x064b, 0x065f], [0x0670, 0x0670], [0x06d6, 0x06dc], [0x06df, 0x06e4], [0x06e7, 0x06e8],
  [0x06ea, 0x06ed], [0x0e31, 0x0e31], [0x0e34, 0x0e3a], [0x0e47, 0x0e4e], [0x1ab0, 0x1aff], [0x1dc0, 0x1dff], [0x200b, 0x200f],
  [0x2060, 0x2064], [0x20d0, 0x20ff], [0xfe00, 0xfe0f], [0xfe20, 0xfe2f], [0xfeff, 0xfeff], [0x1f3fb, 0x1f3ff], [0xe0100, 0xe01ef]];
const WIDE = [[0x1100, 0x115f], [0x231a, 0x231b], [0x2329, 0x232a], [0x23e9, 0x23ec], [0x23f0, 0x23f0], [0x23f3, 0x23f3],
  [0x25fd, 0x25fe], [0x2614, 0x2615], [0x2648, 0x2653], [0x267f, 0x267f], [0x2693, 0x2693], [0x26a1, 0x26a1], [0x26aa, 0x26ab],
  [0x26bd, 0x26be], [0x26c4, 0x26c5], [0x26ce, 0x26ce], [0x26d4, 0x26d4], [0x26ea, 0x26ea], [0x26f2, 0x26f3], [0x26f5, 0x26f5],
  [0x26fa, 0x26fa], [0x26fd, 0x26fd], [0x2705, 0x2705], [0x270a, 0x270b], [0x2728, 0x2728], [0x274c, 0x274c], [0x274e, 0x274e],
  [0x2753, 0x2755], [0x2757, 0x2757], [0x2795, 0x2797], [0x27b0, 0x27b0], [0x27bf, 0x27bf], [0x2b1b, 0x2b1c], [0x2b50, 0x2b50],
  [0x2b55, 0x2b55], [0x2e80, 0x303e], [0x3041, 0x33ff], [0x3400, 0x4dbf], [0x4e00, 0x9fff], [0xa000, 0xa4cf], [0xa960, 0xa97f],
  [0xac00, 0xd7a3], [0xf900, 0xfaff], [0xfe10, 0xfe19], [0xfe30, 0xfe6f], [0xff00, 0xff60], [0xffe0, 0xffe6], [0x16fe0, 0x16fe4],
  [0x17000, 0x18aff], [0x1b000, 0x1b2ff], [0x1f004, 0x1f004], [0x1f0cf, 0x1f0cf], [0x1f18e, 0x1f18e], [0x1f191, 0x1f19a],
  [0x1f200, 0x1f202], [0x1f210, 0x1f23b], [0x1f240, 0x1f248], [0x1f250, 0x1f251], [0x1f260, 0x1f265], [0x1f300, 0x1f320],
  [0x1f32d, 0x1f335], [0x1f337, 0x1f37c], [0x1f37e, 0x1f393], [0x1f3a0, 0x1f3ca], [0x1f3cf, 0x1f3d3], [0x1f3e0, 0x1f3f0],
  [0x1f3f4, 0x1f3f4], [0x1f3f8, 0x1f43e], [0x1f440, 0x1f440], [0x1f442, 0x1f4fc], [0x1f4ff, 0x1f53d], [0x1f54b, 0x1f54e],
  [0x1f550, 0x1f567], [0x1f57a, 0x1f57a], [0x1f595, 0x1f596], [0x1f5a4, 0x1f5a4], [0x1f5fb, 0x1f64f], [0x1f680, 0x1f6c5],
  [0x1f6cc, 0x1f6cc], [0x1f6d0, 0x1f6d2], [0x1f6d5, 0x1f6d7], [0x1f6eb, 0x1f6ec], [0x1f6f4, 0x1f6fc], [0x1f7e0, 0x1f7eb],
  [0x1f90c, 0x1f93a], [0x1f93c, 0x1f945], [0x1f947, 0x1f9ff], [0x1fa70, 0x1faff], [0x20000, 0x2fffd], [0x30000, 0x3fffd]];

function within(table, cp) {
  let lo = 0;
  let hi = table.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (cp < table[mid][0]) hi = mid - 1;
    else if (cp > table[mid][1]) lo = mid + 1;
    else return true;
  }
  return false;
}

/** How many cells a code point takes: 0, 1 or 2. */
export function width(cp) {
  if (cp < 0x300) return 1;
  if (within(ZERO, cp)) return 0;
  return within(WIDE, cp) ? 2 : 1;
}

class Line {
  constructor(cols, style = 0) {
    this.chars = new Array(cols).fill(" ");
    this.attrs = new Array(cols).fill(style);
    this.wrapped = false;
    this.dirty = true;
    this.el = null; // the view's row, while it shows this line
  }
}

const GROUND = 0, ESC = 1, ESC_INTER = 2, CSI = 3, CSI_IGNORE = 4, OSC = 5, SKIP = 6;

export class Terminal {
  /** `reply(text)`: what the terminal answers to the program (DSR, DA); `title(text)`; `bell()`. */
  constructor(cols = 80, rows = 24, { reply = () => {}, title = () => {}, bell = () => {} } = {}) {
    this.onReply = reply;
    this.onTitle = title;
    this.onBell = bell;
    this.styles = [{ fg: -1, bg: -1, flags: 0 }];
    this.styleIds = new Map([["-1,-1,0", 0]]);
    this.cols = cols;
    this.rows = rows;
    this.scrollback = [];
    this.pushed = 0;     // lines that went to the scrollback, ever (the view keeps its place with it)
    this.dropped = 0;    // lines that left the scrollback at its other end, ever
    this.moved = true;   // the lines on screen changed order (a scroll): the view puts its rows in order
    this.title = "";
    this.reset();
  }

  reset() {
    this.main = this.blank(this.rows);
    this.alt = this.blank(this.rows);
    this.lines = this.main;
    this.altScreen = false;
    this.x = 0;
    this.y = 0;
    this.wrapPending = false;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.fg = -1;
    this.bg = -1;
    this.flags = 0;
    this.pen = 0;
    this.autowrap = true;
    this.originMode = false;
    this.insertMode = false;
    this.appCursor = false;
    this.appKeypad = false;
    this.cursorVisible = true;
    this.cursorStyle = 0;
    this.bracketedPaste = false;
    this.charsets = ["B", "B"];
    this.gl = 0;
    this.saved = [null, null]; // DECSC, on the main and on the alternate screen
    this.tabs = [];
    for (let i = 0; i < this.cols; i++) this.tabs.push(i % 8 === 0 && i > 0);
    this.state = GROUND;
    this.params = [];
    this.prefix = "";
    this.inter = "";
    this.osc = "";
    this.oscEsc = false;
    this.moved = true;
  }

  blank(n) {
    const out = [];
    for (let i = 0; i < n; i++) out.push(new Line(this.cols));
    return out;
  }

  // --- styles --------------------------------------------------------------------------------
  style(fg, bg, flags) {
    const key = `${fg},${bg},${flags}`;
    let id = this.styleIds.get(key);
    if (id === undefined) {
      id = this.styles.length;
      this.styles.push({ fg, bg, flags });
      this.styleIds.set(key, id);
    }
    return id;
  }

  setPen() { this.pen = this.style(this.fg, this.bg, this.flags); }

  /** What erasing leaves: blanks with the current background (xterm's bce). */
  eraseStyle() { return this.bg === -1 ? 0 : this.style(-1, this.bg, 0); }

  // --- input ---------------------------------------------------------------------------------
  /** What the program wrote, already decoded from UTF-8. */
  write(s) {
    const n = s.length;
    let i = 0;
    while (i < n) {
      const c = s.charCodeAt(i);
      if (this.state === GROUND) {
        if (c >= 0x20 && c < 0x7f) {
          let j = i + 1;
          while (j < n) {
            const d = s.charCodeAt(j);
            if (d < 0x20 || d >= 0x7f) break;
            j++;
          }
          this.printAscii(s, i, j);
          i = j;
          continue;
        }
        if (c < 0x20) this.control(c);
        else if (c >= 0xa0) {
          let cp = c;
          if (c >= 0xd800 && c < 0xdc00 && i + 1 < n) {
            const lo = s.charCodeAt(i + 1);
            if (lo >= 0xdc00 && lo < 0xe000) {
              cp = 0x10000 + ((c - 0xd800) << 10) + (lo - 0xdc00);
              i++;
            }
          }
          this.print(String.fromCodePoint(cp), width(cp));
        }
        i++;
        continue;
      }
      this.step(c, s[i]);
      i++;
    }
  }

  /** One character of a sequence (any state but ground). */
  step(c, ch) {
    if (c === 0x18 || c === 0x1a) { this.state = GROUND; return; } // CAN, SUB: the sequence is off
    switch (this.state) {
      case ESC:
        if (c < 0x20) { if (c === 0x1b) return; this.control(c); return; }
        if (ch === "[") { this.state = CSI; this.params = []; this.cur = -1; this.sub = null; this.prefix = ""; this.inter = ""; return; }
        if (ch === "]") { this.state = OSC; this.osc = ""; this.oscEsc = false; return; }
        if (ch === "P" || ch === "X" || ch === "^" || ch === "_") { this.state = SKIP; this.oscEsc = false; return; }
        if (c >= 0x20 && c <= 0x2f) { this.inter = ch; this.state = ESC_INTER; return; }
        this.state = GROUND;
        this.escape(ch);
        return;
      case ESC_INTER:
        if (c < 0x20) { this.control(c); return; }
        if (c >= 0x20 && c <= 0x2f) { this.inter += ch; return; }
        this.state = GROUND;
        if (this.inter === "(" || this.inter === ")") this.charsets[this.inter === "(" ? 0 : 1] = ch === "0" ? "0" : "B";
        else if (this.inter === "#" && ch === "8") this.alignment();
        return;
      case CSI:
        if (c >= 0x30 && c <= 0x39) { this.cur = (this.cur < 0 ? 0 : this.cur) * 10 + (c - 0x30); if (this.cur > 99999) this.cur = 99999; return; }
        if (ch === ";") { this.endParam(); this.sub = null; return; }
        if (ch === ":") { this.endSub(); return; }
        if (c >= 0x3c && c <= 0x3f) { if (this.params.length || this.cur >= 0 || this.prefix) this.state = CSI_IGNORE; else this.prefix = ch; return; }
        if (c >= 0x20 && c <= 0x2f) { this.inter += ch; return; }
        if (c >= 0x40 && c <= 0x7e) {
          this.endParam();
          this.state = GROUND;
          this.csi(ch);
          return;
        }
        if (c === 0x1b) { this.state = ESC; return; }
        if (c < 0x20) { this.control(c); return; }
        this.state = CSI_IGNORE;
        return;
      case CSI_IGNORE:
        if (c >= 0x40 && c <= 0x7e) this.state = GROUND;
        else if (c === 0x1b) this.state = ESC;
        else if (c < 0x20) this.control(c);
        return;
      case OSC:
        if (c === 0x07 || (this.oscEsc && ch === "\\")) { this.state = GROUND; this.oscEnd(); return; }
        if (this.oscEsc) { this.state = ESC; this.oscEnd(); this.step(c, ch); return; }
        if (c === 0x1b) { this.oscEsc = true; return; }
        if (this.osc.length < 4096) this.osc += ch;
        return;
      case SKIP:
        if (this.oscEsc && ch === "\\") { this.state = GROUND; return; }
        this.oscEsc = c === 0x1b;
        return;
      default:
        this.state = GROUND;
    }
  }

  endSub() {
    if (!this.sub) { this.sub = [this.cur]; this.params.push(this.sub); } else this.sub.push(this.cur);
    this.cur = -1;
  }

  endParam() {
    if (this.sub) { this.sub.push(this.cur); this.sub = null; } else this.params.push([this.cur]);
    this.cur = -1;
  }

  /** Parameter i, with 0 or nothing as `def` (most sequences count from 1). */
  n(i, def = 1) {
    const v = this.params[i] ? this.params[i][0] : -1;
    return v <= 0 ? def : v;
  }

  /** Parameter i where 0 means 0 (and nothing is 0). */
  z(i) {
    const v = this.params[i] ? this.params[i][0] : -1;
    return v < 0 ? 0 : v;
  }

  // --- what C0 controls and ESC sequences do ---------------------------------------------------
  control(c) {
    switch (c) {
      case 0x07: this.onBell(); break;
      case 0x08: if (this.x > 0) this.x = Math.min(this.x, this.cols - 1) - 1; this.wrapPending = false; break;
      case 0x09: this.tab(1); break;
      case 0x0a: case 0x0b: case 0x0c: this.index(); break;
      case 0x0d: this.x = 0; this.wrapPending = false; break;
      case 0x0e: this.gl = 1; break;
      case 0x0f: this.gl = 0; break;
      case 0x1b: this.state = ESC; this.inter = ""; break;
      default: break;
    }
  }

  escape(ch) {
    switch (ch) {
      case "7": this.saveCursor(); break;
      case "8": this.restoreCursor(); break;
      case "D": this.index(); break;
      case "E": this.x = 0; this.wrapPending = false; this.index(); break;
      case "M": this.reverseIndex(); break;
      case "H": this.tabs[this.x] = true; break;
      case "c": this.reset(); this.dirtyAll(); break;
      case "=": this.appKeypad = true; break;
      case ">": this.appKeypad = false; break;
      default: break;
    }
  }

  oscEnd() {
    const at = this.osc.indexOf(";");
    const what = at < 0 ? this.osc : this.osc.slice(0, at);
    if ((what === "0" || what === "2") && at >= 0) {
      this.title = this.osc.slice(at + 1);
      this.onTitle(this.title);
    }
    this.osc = "";
    this.oscEsc = false;
  }

  // --- CSI ------------------------------------------------------------------------------------
  csi(final) {
    const p = this.prefix;
    const inter = this.inter;
    if (p === "?") {
      if (final === "h" || final === "l") for (let i = 0; i < this.params.length; i++) this.decMode(this.params[i][0], final === "h");
      else if (final === "J") this.eraseDisplay(this.z(0));
      else if (final === "K") this.eraseLine(this.z(0));
      else if (final === "n" && this.z(0) === 6) this.onReply(`\x1b[?${this.y + 1 - (this.originMode ? this.top : 0)};${Math.min(this.x, this.cols - 1) + 1}R`);
      return;
    }
    if (p === ">") {
      if (final === "c" && this.z(0) === 0) this.onReply("\x1b[>1;10;0c");
      return;
    }
    if (p) return;
    if (inter === " " && final === "q") { this.cursorStyle = this.z(0); return; }
    if (inter === "!" && final === "p") { this.softReset(); return; }
    if (inter) return;
    const cols = this.cols;
    switch (final) {
      case "@": this.insertChars(this.n(0)); break;
      case "A": this.cursorUp(this.n(0)); break;
      case "B": case "e": this.cursorDown(this.n(0)); break;
      case "C": case "a": this.moveTo(this.x + this.n(0), this.y); break;
      case "D": this.moveTo(Math.min(this.x, cols - 1) - this.n(0), this.y); break;
      case "E": this.cursorDown(this.n(0)); this.x = 0; break;
      case "F": this.cursorUp(this.n(0)); this.x = 0; break;
      case "G": case "`": this.moveTo(this.n(0) - 1, this.y); break;
      case "H": case "f": this.position(this.n(0), this.n(1)); break;
      case "I": this.tab(this.n(0)); break;
      case "J": this.eraseDisplay(this.z(0)); break;
      case "K": this.eraseLine(this.z(0)); break;
      case "L": this.insertLines(this.n(0)); break;
      case "M": this.deleteLines(this.n(0)); break;
      case "P": this.deleteChars(this.n(0)); break;
      case "S": this.scrollUp(this.n(0)); break;
      case "T": if (this.params.length <= 1) this.scrollDown(this.n(0)); break;
      case "X": this.eraseChars(this.n(0)); break;
      case "Z": this.tab(-this.n(0)); break;
      case "b": this.repeat(this.n(0)); break;
      case "c": if (this.z(0) === 0) this.onReply("\x1b[?62;22c"); break;
      case "d": this.position(this.n(0), Math.min(this.x, cols - 1) + 1); break;
      case "g": if (this.z(0) === 0) this.tabs[this.x] = false; else if (this.z(0) === 3) this.tabs.fill(false); break;
      case "h": case "l": for (const [m] of this.params) if (m === 4) this.insertMode = final === "h"; break;
      case "m": this.sgr(); break;
      case "n":
        if (this.z(0) === 5) this.onReply("\x1b[0n");
        else if (this.z(0) === 6) this.onReply(`\x1b[${this.y + 1 - (this.originMode ? this.top : 0)};${Math.min(this.x, cols - 1) + 1}R`);
        break;
      case "r": this.margins(this.n(0), this.n(1, this.rows)); break;
      case "s": this.saveCursor(); break;
      case "u": this.restoreCursor(); break;
      case "t": if (this.z(0) === 18) this.onReply(`\x1b[8;${this.rows};${cols}t`); break;
      default: break;
    }
  }

  decMode(m, on) {
    switch (m) {
      case 1: this.appCursor = on; break;
      case 6: this.originMode = on; this.position(1, 1); break;
      case 7: this.autowrap = on; if (!on) this.wrapPending = false; break;
      case 25: this.cursorVisible = on; this.dirtyCursor(); break;
      case 47: case 1047: this.screen(on, false); break;
      case 1048: if (on) this.saveCursor(); else this.restoreCursor(); break;
      case 1049: this.screen(on, true); break;
      case 2004: this.bracketedPaste = on; break;
      default: break;
    }
  }

  softReset() {
    this.cursorVisible = true;
    this.originMode = false;
    this.autowrap = true;
    this.insertMode = false;
    this.appCursor = false;
    this.appKeypad = false;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.fg = -1; this.bg = -1; this.flags = 0; this.setPen();
    this.charsets = ["B", "B"];
    this.gl = 0;
  }

  /** The alternate screen on or off; `save`: also save the cursor and clear it (1049). */
  screen(on, save) {
    if (on === this.altScreen) return;
    if (on) {
      if (save) this.saveCursor();
      this.altScreen = true;
      this.lines = this.alt;
      if (save) for (const line of this.alt) this.clearLine(line, 0, this.cols, 0);
    } else {
      this.altScreen = false;
      this.lines = this.main;
      if (save) this.restoreCursor();
    }
    this.moved = true;
    this.dirtyAll();
  }

  sgr() {
    const ps = this.params.length ? this.params : [[0]];
    for (let i = 0; i < ps.length; i++) {
      const g = ps[i];
      const v = g[0] < 0 ? 0 : g[0];
      if (v === 38 || v === 48) {
        let color = null;
        if (g.length > 1) { // 38:5:n, 38:2::r:g:b or 38:2:r:g:b
          if (g[1] === 5) color = g[2] >= 0 ? g[2] & 255 : null;
          else if (g[1] === 2) { const c = g.length >= 6 ? g.slice(3, 6) : g.slice(2, 5); color = TRUECOLOR + rgb(c); }
        } else if (ps[i + 1] && ps[i + 1][0] === 5) {
          color = ps[i + 2] && ps[i + 2][0] >= 0 ? ps[i + 2][0] & 255 : null;
          i += 2;
        } else if (ps[i + 1] && ps[i + 1][0] === 2) {
          color = TRUECOLOR + rgb([ps[i + 2]?.[0], ps[i + 3]?.[0], ps[i + 4]?.[0]]);
          i += 4;
        }
        if (color !== null) { if (v === 38) this.fg = color; else this.bg = color; }
        continue;
      }
      if (v === 0) { this.fg = -1; this.bg = -1; this.flags = 0; }
      else if (v === 1) this.flags |= BOLD;
      else if (v === 2) this.flags |= DIM;
      else if (v === 3) this.flags |= ITALIC;
      else if (v === 4) { if (g.length > 1 && g[1] === 0) this.flags &= ~UNDERLINE; else this.flags |= UNDERLINE; }
      else if (v === 5 || v === 6) this.flags |= BLINK;
      else if (v === 7) this.flags |= INVERSE;
      else if (v === 8) this.flags |= HIDDEN;
      else if (v === 9) this.flags |= STRIKE;
      else if (v === 21) this.flags |= UNDERLINE;
      else if (v === 22) this.flags &= ~(BOLD | DIM);
      else if (v === 23) this.flags &= ~ITALIC;
      else if (v === 24) this.flags &= ~UNDERLINE;
      else if (v === 25) this.flags &= ~BLINK;
      else if (v === 27) this.flags &= ~INVERSE;
      else if (v === 28) this.flags &= ~HIDDEN;
      else if (v === 29) this.flags &= ~STRIKE;
      else if (v >= 30 && v <= 37) this.fg = v - 30;
      else if (v === 39) this.fg = -1;
      else if (v >= 40 && v <= 47) this.bg = v - 40;
      else if (v === 49) this.bg = -1;
      else if (v >= 90 && v <= 97) this.fg = v - 90 + 8;
      else if (v >= 100 && v <= 107) this.bg = v - 100 + 8;
    }
    this.setPen();
  }

  // --- the cursor ------------------------------------------------------------------------------
  dirtyCursor() { const line = this.lines[this.y]; if (line) line.dirty = true; }

  moveTo(x, y) {
    this.dirtyCursor();
    this.x = Math.max(0, Math.min(this.cols - 1, x));
    this.y = Math.max(0, Math.min(this.rows - 1, y));
    this.wrapPending = false;
    this.dirtyCursor();
  }

  /** CUP and VPA: row and column from 1, from the top margin with the origin mode. */
  position(row, col) {
    const top = this.originMode ? this.top : 0;
    const bottom = this.originMode ? this.bottom : this.rows - 1;
    this.moveTo(col - 1, Math.min(bottom, top + row - 1));
  }

  cursorUp(n) {
    const stop = this.y >= this.top ? this.top : 0;
    this.moveTo(Math.min(this.x, this.cols - 1), Math.max(stop, this.y - n));
  }

  cursorDown(n) {
    const stop = this.y <= this.bottom ? this.bottom : this.rows - 1;
    this.moveTo(Math.min(this.x, this.cols - 1), Math.min(stop, this.y + n));
  }

  tab(n) {
    let x = Math.min(this.x, this.cols - 1);
    if (n > 0) {
      for (; n > 0; n--) {
        x++;
        while (x < this.cols - 1 && !this.tabs[x]) x++;
        if (x >= this.cols - 1) { x = this.cols - 1; break; }
      }
    } else {
      for (; n < 0; n++) {
        x--;
        while (x > 0 && !this.tabs[x]) x--;
        if (x <= 0) { x = 0; break; }
      }
    }
    this.moveTo(x, this.y);
  }

  saveCursor() {
    this.saved[this.altScreen ? 1 : 0] = { x: this.x, y: this.y, fg: this.fg, bg: this.bg, flags: this.flags, wrapPending: this.wrapPending,
      originMode: this.originMode, charsets: [...this.charsets], gl: this.gl };
  }

  restoreCursor() {
    const s = this.saved[this.altScreen ? 1 : 0];
    this.dirtyCursor();
    if (!s) { this.x = 0; this.y = 0; this.fg = -1; this.bg = -1; this.flags = 0; this.wrapPending = false; this.originMode = false; }
    else {
      this.x = Math.min(s.x, this.cols - 1);
      this.y = Math.min(s.y, this.rows - 1);
      this.fg = s.fg; this.bg = s.bg; this.flags = s.flags;
      this.wrapPending = s.wrapPending;
      this.originMode = s.originMode;
      this.charsets = [...s.charsets];
      this.gl = s.gl;
    }
    this.setPen();
    this.dirtyCursor();
  }

  margins(top, bottom) {
    top = Math.max(1, top);
    bottom = Math.min(this.rows, bottom);
    if (top >= bottom) return;
    this.top = top - 1;
    this.bottom = bottom - 1;
    this.position(1, 1);
  }

  // --- printing --------------------------------------------------------------------------------
  /** The next line, as at the end of one: scrolls the region when at its bottom. */
  index() {
    this.dirtyCursor();
    if (this.y === this.bottom) this.scrollUp(1);
    else if (this.y < this.rows - 1) this.y++;
    this.dirtyCursor();
  }

  reverseIndex() {
    this.dirtyCursor();
    if (this.y === this.top) this.scrollDown(1);
    else if (this.y > 0) this.y--;
    this.dirtyCursor();
  }

  wrap() {
    this.lines[this.y].wrapped = true;
    this.x = 0;
    this.wrapPending = false;
    this.index();
  }

  /** A run of plain ASCII, s[from..to), with nothing in it to look at but the line's end. */
  printAscii(s, from, to) {
    if (this.charsets[this.gl] !== "B" || this.insertMode) {
      for (let i = from; i < to; i++) this.print(s[i], 1);
      return;
    }
    const cols = this.cols;
    const pen = this.pen;
    let line = this.lines[this.y];
    let chars = line.chars;
    let attrs = line.attrs;
    line.dirty = true;
    for (let i = from; i < to; i++) {
      if (this.wrapPending) {
        if (this.autowrap) {
          this.wrap();
          line = this.lines[this.y];
          chars = line.chars;
          attrs = line.attrs;
          line.dirty = true;
        } else this.wrapPending = false;
      }
      const x = this.x;
      if (chars[x] === "" || (x + 1 < cols && chars[x + 1] === "")) this.splitWide(line, x);
      chars[x] = s[i];
      attrs[x] = pen;
      if (x >= cols - 1) { this.x = cols - 1; if (this.autowrap) this.wrapPending = true; } else this.x = x + 1;
    }
  }

  /** Breaks a wide character that `x` overwrites half of. */
  splitWide(line, x) {
    if (line.chars[x] === "" && x > 0) line.chars[x - 1] = " ";
    if (x + 1 < this.cols && line.chars[x + 1] === "") line.chars[x + 1] = " ";
  }

  print(ch, w) {
    if (w === 0) { // a combining mark: with the letter before
      const x = this.wrapPending ? this.x : this.x - 1;
      if (x >= 0) {
        const line = this.lines[this.y];
        const at = line.chars[x] === "" && x > 0 ? x - 1 : x;
        line.chars[at] += ch;
        line.dirty = true;
      }
      return;
    }
    if (this.charsets[this.gl] === "0" && DEC_GRAPHICS[ch]) ch = DEC_GRAPHICS[ch];
    if (this.wrapPending) {
      if (this.autowrap) this.wrap();
      else this.wrapPending = false;
    }
    const cols = this.cols;
    if (w === 2 && this.x >= cols - 1) {
      if (cols < 2) return;
      if (this.autowrap) {
        const line = this.lines[this.y];
        this.splitWide(line, this.x);
        line.chars[this.x] = " ";
        line.attrs[this.x] = this.pen;
        this.wrap();
      } else this.x = cols - 2;
    }
    if (this.insertMode) this.insertChars(w);
    const line = this.lines[this.y];
    const x = this.x;
    this.splitWide(line, x);
    if (w === 2) this.splitWide(line, x + 1);
    line.chars[x] = ch;
    line.attrs[x] = this.pen;
    if (w === 2) {
      line.chars[x + 1] = "";
      line.attrs[x + 1] = this.pen;
    }
    line.dirty = true;
    if (x + w >= cols) { this.x = cols - 1; if (this.autowrap) this.wrapPending = true; } else this.x = x + w;
  }

  /** REP: the last character printed, n more times. */
  repeat(n) {
    const line = this.lines[this.y];
    const x = this.wrapPending ? this.x : this.x - 1;
    if (x < 0) return;
    const ch = line.chars[x] === "" ? line.chars[x - 1] : line.chars[x];
    for (let i = 0; i < Math.min(n, 65535); i++) this.print(ch, 1);
  }

  alignment() {
    for (const line of this.lines) { line.chars.fill("E"); line.attrs.fill(0); line.wrapped = false; line.dirty = true; }
    this.moveTo(0, 0);
  }

  // --- erasing, inserting, deleting ------------------------------------------------------------
  clearLine(line, from, to, style) {
    if (from > 0 && line.chars[from] === "") line.chars[from - 1] = " ";
    if (to < this.cols && line.chars[to] === "") line.chars[to] = " ";
    line.chars.fill(" ", from, to);
    line.attrs.fill(style, from, to);
    if (to >= this.cols) line.wrapped = false;
    line.dirty = true;
  }

  eraseDisplay(how) {
    const s = this.eraseStyle();
    const x = Math.min(this.x, this.cols - 1);
    this.wrapPending = false;
    if (how === 0) {
      this.clearLine(this.lines[this.y], x, this.cols, s);
      for (let y = this.y + 1; y < this.rows; y++) this.clearLine(this.lines[y], 0, this.cols, s);
    } else if (how === 1) {
      for (let y = 0; y < this.y; y++) this.clearLine(this.lines[y], 0, this.cols, s);
      this.clearLine(this.lines[this.y], 0, x + 1, s);
    } else if (how === 2) {
      for (const line of this.lines) this.clearLine(line, 0, this.cols, s);
    } else if (how === 3 && !this.altScreen) {
      this.dropped += this.scrollback.length;
      this.scrollback = [];
      this.moved = true;
    }
  }

  eraseLine(how) {
    const x = Math.min(this.x, this.cols - 1);
    const line = this.lines[this.y];
    const s = this.eraseStyle();
    this.wrapPending = false;
    if (how === 0) this.clearLine(line, x, this.cols, s);
    else if (how === 1) this.clearLine(line, 0, x + 1, s);
    else if (how === 2) this.clearLine(line, 0, this.cols, s);
  }

  eraseChars(n) {
    const x = Math.min(this.x, this.cols - 1);
    this.clearLine(this.lines[this.y], x, Math.min(this.cols, x + n), this.eraseStyle());
    this.wrapPending = false;
  }

  insertChars(n) {
    const line = this.lines[this.y];
    const x = Math.min(this.x, this.cols - 1);
    n = Math.min(n, this.cols - x);
    this.splitWide(line, x);
    line.chars.copyWithin(x + n, x, this.cols - n);
    line.attrs.copyWithin(x + n, x, this.cols - n);
    const last = line.chars[this.cols - 1];
    if (last && width(last.codePointAt(0)) === 2) line.chars[this.cols - 1] = " "; // its right half went off the end
    line.chars.fill(" ", x, x + n);
    line.attrs.fill(this.eraseStyle(), x, x + n);
    line.dirty = true;
    this.wrapPending = false;
  }

  deleteChars(n) {
    const line = this.lines[this.y];
    const x = Math.min(this.x, this.cols - 1);
    n = Math.min(n, this.cols - x);
    this.splitWide(line, x);
    if (x + n < this.cols) this.splitWide(line, x + n);
    line.chars.copyWithin(x, x + n);
    line.attrs.copyWithin(x, x + n);
    line.chars.fill(" ", this.cols - n);
    line.attrs.fill(this.eraseStyle(), this.cols - n);
    line.dirty = true;
    this.wrapPending = false;
  }

  /** Lines out at the top of the region, blank ones in at its bottom. */
  scrollUp(n) {
    n = Math.min(n, this.bottom - this.top + 1);
    const s = this.eraseStyle();
    for (let k = 0; k < n; k++) {
      const out = this.lines.splice(this.top, 1)[0];
      if (!this.altScreen && this.top === 0) {
        this.scrollback.push(out);
        this.pushed++;
        if (this.scrollback.length > SCROLLBACK + TRIM) this.trim();
      }
      this.lines.splice(this.bottom, 0, new Line(this.cols, s));
    }
    this.moved = true;
  }

  scrollDown(n) {
    n = Math.min(n, this.bottom - this.top + 1);
    const s = this.eraseStyle();
    for (let k = 0; k < n; k++) {
      this.lines.splice(this.bottom, 1);
      this.lines.splice(this.top, 0, new Line(this.cols, s));
    }
    this.moved = true;
  }

  insertLines(n) {
    if (this.y < this.top || this.y > this.bottom) return;
    const top = this.top;
    this.top = this.y;
    this.scrollDown(n);
    this.top = top;
    this.x = 0;
    this.wrapPending = false;
  }

  deleteLines(n) {
    if (this.y < this.top || this.y > this.bottom) return;
    const top = this.top;
    const s = this.eraseStyle();
    n = Math.min(n, this.bottom - this.y + 1);
    for (let k = 0; k < n; k++) {
      this.lines.splice(this.y, 1);
      this.lines.splice(this.bottom, 0, new Line(this.cols, s));
    }
    this.top = top;
    this.x = 0;
    this.wrapPending = false;
    this.moved = true;
  }

  dirtyAll() { for (const line of this.lines) line.dirty = true; }

  /** The scrollback back to SCROLLBACK lines, the oldest out. */
  trim() {
    const n = this.scrollback.length - SCROLLBACK;
    this.scrollback.splice(0, n);
    this.dropped += n;
    this.moved = true;
  }

  // --- size ------------------------------------------------------------------------------------
  /** A new size: lines cut or made longer (not flowed again); when there are fewer rows, the top
   *  ones go to the scrollback, as long as the cursor stays on the screen. */
  resize(cols, rows) {
    cols = Math.max(2, cols | 0);
    rows = Math.max(1, rows | 0);
    if (cols === this.cols && rows === this.rows) return;
    const fit = (line) => {
      if (line.chars.length < cols) {
        const more = cols - line.chars.length;
        line.chars.push(...new Array(more).fill(" "));
        line.attrs.push(...new Array(more).fill(0));
      } else if (line.chars.length > cols) {
        line.chars.length = cols;
        line.attrs.length = cols;
        if (line.chars[cols - 1] !== "" && line.chars[cols - 1] && width(line.chars[cols - 1].codePointAt(0)) === 2) line.chars[cols - 1] = " ";
      }
      line.dirty = true;
    };
    this.cols = cols;
    for (const screen of [this.main, this.alt]) {
      for (const line of screen) fit(line);
      while (screen.length > rows) {
        const onThis = screen === this.lines;
        // Blank lines under the cursor go first; then from the top (into the scrollback).
        const last = screen[screen.length - 1];
        if (onThis && this.y < screen.length - 1 && last.chars.every((c) => c === " ")) { screen.pop(); continue; }
        const out = screen.shift();
        if (screen === this.main) { this.scrollback.push(out); this.pushed++; }
        if (onThis) this.y = Math.max(0, this.y - 1);
      }
      while (screen.length < rows) screen.push(new Line(cols));
    }
    if (this.scrollback.length > SCROLLBACK) this.trim();
    this.rows = rows;
    this.top = 0;
    this.bottom = rows - 1;
    this.x = Math.min(this.x, cols - 1);
    this.y = Math.min(this.y, rows - 1);
    this.wrapPending = false;
    const tabs = [];
    for (let i = 0; i < cols; i++) tabs.push(i < this.tabs.length ? this.tabs[i] : i % 8 === 0 && i > 0);
    this.tabs = tabs;
    for (const s of this.saved) if (s) { s.x = Math.min(s.x, cols - 1); s.y = Math.min(s.y, rows - 1); }
    this.moved = true;
  }

  // --- reading it back ---------------------------------------------------------------------------
  static text(line, from = 0, to = line.chars.length) {
    return line.chars.slice(from, to).join("");
  }

  /** The screen as text: one line per row, without the blanks at their end. */
  screenText() {
    return this.lines.map((l) => Terminal.text(l).replace(/ +$/, "")).join("\n");
  }

  /** Line k of all there is (the scrollback, then the screen). */
  lineAt(k) {
    const sb = this.altScreen ? 0 : this.scrollback.length;
    return k < sb ? this.scrollback[k] : this.lines[k - sb];
  }

  get total() { return (this.altScreen ? 0 : this.scrollback.length) + this.rows; }

  /** The text between two cells of all there is ([line, column], both included), with the
   *  lines that go on in the next one joined, as copying wants it. */
  textBetween(a, b) {
    if (a[0] > b[0] || (a[0] === b[0] && a[1] > b[1])) [a, b] = [b, a];
    const out = [];
    for (let k = a[0]; k <= b[0]; k++) {
      const line = this.lineAt(k);
      if (!line) continue;
      const from = k === a[0] ? a[1] : 0;
      const to = k === b[0] ? b[1] + 1 : line.chars.length;
      let text = Terminal.text(line, from, to);
      if (!(line.wrapped && k < b[0])) text = text.replace(/ +$/, "");
      out.push(text + (k < b[0] && !line.wrapped ? "\n" : ""));
    }
    return out.join("");
  }
}

function rgb(c) {
  const v = (x) => (x === undefined || x < 0 ? 0 : Math.min(255, x));
  return (v(c[0]) << 16) | (v(c[1]) << 8) | v(c[2]);
}

/** The 256 colors' palette: the 16 of the theme first (CSS variables of the view), then the
 *  6x6x6 cube and the 24 grays, as xterm makes them. */
export function paletteColor(n) {
  if (n < 16) return null;
  if (n < 232) {
    const i = n - 16;
    const level = (v) => (v === 0 ? 0 : 55 + v * 40);
    return `rgb(${level(Math.floor(i / 36))},${level(Math.floor(i / 6) % 6)},${level(i % 6)})`;
  }
  const g = 8 + (n - 232) * 10;
  return `rgb(${g},${g},${g})`;
}
