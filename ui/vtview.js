// T1 (docs/ampliacion.md): what the terminal of ui/vt.js looks like, and its keys. One row of the
// DOM per line, drawn as runs (spans) of one style, with textContent, never HTML. What comes in
// is parsed as it comes, and drawn once per animation frame (requestAnimationFrame), only the
// rows that changed: when the screen scrolls, rows of the DOM move instead of being drawn again.
// The page runs without a JIT on Hélix, so the work per frame has to stay small.
//
// Keys become bytes as xterm sends them. The desktop keeps its own (Alt+Tab, Ctrl+Alt+T, Super);
// with the terminal in front, the rest are the shell's (Ctrl+K and Esc too). Ctrl+Shift+C copies
// what is selected with the mouse, Ctrl+Shift+V and Shift+Insert paste (between ESC [200~ and
// ESC [201~ with mode 2004); the wheel and Shift+PgUp/PgDn go through the scrollback.
import { BLINK, BOLD, DIM, HIDDEN, INVERSE, ITALIC, paletteColor, STRIKE, TRUECOLOR, UNDERLINE } from "./vt.js";

const CSI = "\x1b[";
const FUNCTION = { F1: "P", F2: "Q", F3: "R", F4: "S", F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24 };
const TILDE = { Insert: 2, Delete: 3, PageUp: 5, PageDown: 6 };
const ARROW = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D", Home: "H", End: "F" };
const WORD = /[^\s"'`()[\]{}<>|;,]/u;

/** The bytes for a key, as xterm sends them; null when the key is not the terminal's. */
export function keyBytes(e, appCursor) {
  const mod = 1 + (e.shiftKey ? 1 : 0) + (e.altKey ? 2 : 0) + (e.ctrlKey ? 4 : 0);
  const k = e.key;
  if (ARROW[k]) return mod > 1 ? `${CSI}1;${mod}${ARROW[k]}` : (appCursor ? "\x1bO" : CSI) + ARROW[k];
  if (TILDE[k]) return `${CSI}${TILDE[k]}${mod > 1 ? `;${mod}` : ""}~`;
  if (FUNCTION[k] !== undefined) {
    const f = FUNCTION[k];
    if (typeof f === "string") return mod > 1 ? `${CSI}1;${mod}${f}` : `\x1bO${f}`;
    return `${CSI}${f}${mod > 1 ? `;${mod}` : ""}~`;
  }
  const alt = e.altKey ? "\x1b" : "";
  switch (k) {
    case "Enter": return alt + "\r";
    case "Backspace": return alt + (e.ctrlKey ? "\x08" : "\x7f");
    case "Tab": return e.shiftKey ? `${CSI}Z` : alt + "\t";
    case "Escape": return "\x1b";
    default: break;
  }
  if (k.length !== 1 && [...k].length !== 1) return null; // Shift, Dead, Unidentified...
  if (e.ctrlKey && !e.altKey) {
    const c = k.toLowerCase();
    if (c >= "a" && c <= "z") return String.fromCharCode(c.charCodeAt(0) - 96);
    const more = { " ": "\0", "@": "\0", 2: "\0", "[": "\x1b", 3: "\x1b", "\\": "\x1c", 4: "\x1c", "]": "\x1d", 5: "\x1d",
      "^": "\x1e", 6: "\x1e", "_": "\x1f", "-": "\x1f", "/": "\x1f", 7: "\x1f", "?": "\x7f", 8: "\x7f" };
    return more[c] ?? null;
  }
  if (e.altKey && !e.ctrlKey) return "\x1b" + k;
  return null; // plain letters come by the input event (dead keys and input methods too)
}

export class View {
  /** `send(text)`: to the program; `resized(cols, rows)`; `keys(e)`: the app's own keys (true if
   *  it took the key). */
  constructor(term, { el, send, resized = () => {}, keys = () => false }) {
    this.term = term;
    this.el = el;
    this.send = (text) => { this.offset = 0; this.selection = null; send(text); this.schedule(); };
    this.resized = resized;
    this.appKeys = keys;
    this.offset = 0;           // lines scrolled back from the bottom
    this.seen = term.pushed;   // to keep the place while scrolled back
    this.selection = null;     // { a: [line, col], b: [line, col] }, lines counted with term.dropped
    this.pool = [];
    this.shown = [];
    this.frame = 0;
    this.cw = 8;
    this.ch = 17;
    this.focused = false;
    this.styleCache = new Map();
    this.pasteExpected = false;
    this.rowsBox = el("div", { class: "vt-rows" });
    this.input = el("textarea", { class: "vt-input", "aria-label": "Entrada de la terminal", autocomplete: "off", autocorrect: "off",
      autocapitalize: "off", spellcheck: "false" });
    this.probe = el("span", { class: "vt-probe", "aria-hidden": "true", text: "MMMMMMMMMM" });
    this.back = el("div", { class: "vt-back", hidden: "" });
    this.root = el("div", { class: "vt", role: "log", "aria-label": "Terminal" }, this.rowsBox, this.input, this.probe, this.back);
    this.root.vt = term;     // for the tests (ui/test/terminal_test.py)
    this.root.view = this;
    this.listen();
  }

  // --- size ------------------------------------------------------------------------------------
  measure() {
    // In layout pixels: a window that is opening is scaled (a transform) for a moment.
    const box = this.rowsBox;
    const scale = box.offsetWidth ? box.getBoundingClientRect().width / box.offsetWidth : 1;
    const r = this.probe.getBoundingClientRect();
    if (r.width > 0) this.cw = r.width / 10 / (scale || 1);
    const h = parseFloat(getComputedStyle(this.rowsBox).lineHeight);
    if (h > 0) this.ch = h;
    this.root.style.setProperty("--cw", `${this.cw}px`);
    this.root.style.setProperty("--ch", `${this.ch}px`);
  }

  /** Cols and rows that fit in the view now. */
  fits() {
    const box = this.rowsBox;
    return [Math.max(2, Math.floor(box.clientWidth / this.cw)), Math.max(1, Math.floor(box.clientHeight / this.ch))];
  }

  fit() {
    if (!this.root.isConnected || this.root.offsetParent === null) return;
    this.measure();
    const [cols, rows] = this.fits();
    if (cols !== this.term.cols || rows !== this.term.rows) {
      this.term.resize(cols, rows);
      this.resized(cols, rows);
    }
    this.schedule();
  }

  // --- drawing ---------------------------------------------------------------------------------
  schedule() {
    if (!this.frame) this.frame = requestAnimationFrame(() => this.render());
  }

  /** The lines on view: the screen, or part of the scrollback and of the screen. */
  visible() {
    const t = this.term;
    if (t.altScreen) this.offset = 0;
    // Scrolled back, what went into the scrollback meanwhile moves the place, so that what is on
    // view stays; at the bottom, the view follows.
    if (this.offset > 0) this.offset += t.pushed - this.seen;
    this.seen = t.pushed;
    if (this.offset <= 0 || t.altScreen) { this.offset = 0; return t.lines; }
    this.offset = Math.min(this.offset, t.scrollback.length);
    const start = t.scrollback.length - this.offset;
    const out = [];
    for (let i = 0; i < t.rows; i++) out.push(t.lineAt(start + i));
    return out;
  }

  render() {
    this.frame = 0;
    const t = this.term;
    const lines = this.visible();
    const want = new Set(lines);
    for (const line of this.shown) {
      if (!want.has(line) && line.el) {
        line.el.remove();
        this.pool.push(line.el);
        line.el = null;
      }
    }
    const first = (t.altScreen ? 0 : t.scrollback.length) - this.offset; // the line number of the top row
    const cursorLine = this.offset === 0 && t.cursorVisible ? t.lines[t.y] : null;
    const box = this.rowsBox;
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      let fresh = false;
      if (!line.el) {
        line.el = this.pool.pop() || document.createElement("div");
        line.el.className = "vt-row";
        fresh = true;
      }
      const at = box.children[i];
      if (at !== line.el) box.insertBefore(line.el, at || null);
      const cx = line === cursorLine ? Math.min(t.x, t.cols - 1) : -1;
      const [s0, s1] = this.selected(first + i);
      const key = `${cx}|${s0}|${s1}|${this.focused}|${t.cursorStyle}`;
      if (fresh || line.dirty || line.drawn !== key) {
        this.row(line, cx, s0, s1);
        line.dirty = false;
        line.drawn = key;
      }
    }
    while (box.children.length > lines.length) box.lastChild.remove();
    this.shown = lines;
    t.moved = false;
    this.back.hidden = this.offset === 0;
    this.back.textContent = `↑ ${this.offset} ${this.offset === 1 ? "línea" : "líneas"} atrás`;
    // The input follows the cursor (where an input method shows what it composes).
    this.input.style.transform = `translate(${Math.min(t.x, t.cols - 1) * this.cw}px, ${t.y * this.ch}px)`;
  }

  /** The selected columns of line k ([from, to], or [-1, -1]). */
  selected(k) {
    const s = this.selection;
    if (!s) return [-1, -1];
    let a = [s.a[0] - this.term.dropped, s.a[1]];
    let b = [s.b[0] - this.term.dropped, s.b[1]];
    if (a[0] > b[0] || (a[0] === b[0] && a[1] > b[1])) [a, b] = [b, a];
    if (k < a[0] || k > b[0]) return [-1, -1];
    return [k === a[0] ? a[1] : 0, k === b[0] ? b[1] : this.term.cols - 1];
  }

  /** The class and inline style of a style of the terminal. */
  look(id) {
    let s = this.styleCache.get(id);
    if (s) return s;
    const st = this.term.styles[id];
    let fg = st.fg;
    let bg = st.bg;
    if (st.flags & BOLD && fg >= 0 && fg < 8) fg += 8; // bold colors are the bright ones, as in xterm
    if (st.flags & INVERSE) [fg, bg] = [bg === -1 ? "bg" : bg, fg === -1 ? "fg" : fg];
    const cls = [];
    let css = "";
    const color = (c, prop, letter) => {
      if (c === -1) return;
      if (c === "fg" || c === "bg") cls.push(`${letter}${c}`);
      else if (c < 16) cls.push(`${letter}${c}`);
      else if (c < 256) css += `${prop}:${paletteColor(c)};`;
      else if (c >= TRUECOLOR) css += `${prop}:#${(c - TRUECOLOR).toString(16).padStart(6, "0")};`;
    };
    color(fg, "color", "f");
    color(bg, "background-color", "g");
    if (st.flags & BOLD) cls.push("b");
    if (st.flags & DIM) cls.push("d");
    if (st.flags & ITALIC) cls.push("i");
    if (st.flags & UNDERLINE) cls.push("u");
    if (st.flags & STRIKE) cls.push("s");
    if (st.flags & BLINK) cls.push("k");
    if (st.flags & HIDDEN) cls.push("h");
    s = { cls: cls.join(" "), css };
    this.styleCache.set(id, s);
    return s;
  }

  span(text, id, extra) {
    const s = this.look(id);
    const e = document.createElement("span");
    const cls = extra ? (s.cls ? `${s.cls} ${extra}` : extra) : s.cls;
    if (cls) e.className = cls;
    if (s.css) e.style.cssText = s.css;
    e.textContent = text;
    return e;
  }

  /** One row: runs of cells of one style, with the cursor and the selection apart. */
  row(line, cx, s0, s1) {
    const el = line.el;
    const chars = line.chars;
    const attrs = line.attrs;
    const n = Math.min(chars.length, this.term.cols);
    let plain = cx < 0 && s0 < 0;
    for (let i = 0; plain && i < n; i++) if (attrs[i] !== 0 || chars[i] === "") plain = false;
    if (plain) { el.textContent = chars.slice(0, n).join(""); return; }
    const out = document.createDocumentFragment();
    const cursorClass = `cur${this.term.cursorStyle >= 5 ? " bar" : this.term.cursorStyle >= 3 ? " under" : ""}`;
    let i = 0;
    while (i < n) {
      const id = attrs[i];
      const sel = i >= s0 && i <= s1;
      const wide = i + 1 < n && chars[i + 1] === "";
      if (i === cx || wide) {
        const extra = [i === cx ? cursorClass : "", sel ? "sel" : "", wide ? "w" : ""].filter(Boolean).join(" ");
        out.append(this.span(chars[i] || " ", id, extra));
        i += wide ? 2 : 1;
        continue;
      }
      let j = i + 1;
      while (j < n && attrs[j] === id && (j >= s0 && j <= s1) === sel && j !== cx && !(j + 1 < n && chars[j + 1] === "") && chars[j] !== "") j++;
      const text = chars.slice(i, j).join("");
      if (id === 0 && !sel) out.append(text);
      else out.append(this.span(text, id, sel ? "sel" : ""));
      i = j;
    }
    el.replaceChildren(out);
  }

  // --- input -----------------------------------------------------------------------------------
  focus() { this.input.focus({ preventScroll: true }); }

  paste(text) {
    if (!text) return;
    let data = text.replace(/\r\n|\n/g, "\r");
    if (this.term.bracketedPaste) data = `\x1b[200~${data.replaceAll("\x1b[201~", "")}\x1b[201~`;
    this.send(data);
  }

  async copy() {
    const s = this.selection;
    if (!s) return;
    const text = this.term.textBetween([s.a[0] - this.term.dropped, s.a[1]], [s.b[0] - this.term.dropped, s.b[1]]);
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      // Without the clipboard API: through the hidden input, which is selected for it.
      this.input.value = text;
      this.input.select();
      document.execCommand("copy");
      this.input.value = "";
    }
    this.copied = text;
  }

  scroll(lines) {
    if (this.term.altScreen) return;
    this.offset = Math.max(0, Math.min(this.term.scrollback.length, this.offset + lines));
    this.schedule();
  }

  /** The cell under a point of the screen: [line of all there is, column]. */
  cell(e) {
    const r = this.rowsBox.getBoundingClientRect();
    const col = Math.max(0, Math.min(this.term.cols - 1, Math.floor((e.clientX - r.left) / this.cw)));
    const row = Math.max(0, Math.min(this.term.rows - 1, Math.floor((e.clientY - r.top) / this.ch)));
    const first = (this.term.altScreen ? 0 : this.term.scrollback.length) - this.offset;
    return [first + row + this.term.dropped, col];
  }

  word(at) {
    const line = this.term.lineAt(at[0] - this.term.dropped);
    if (!line) return;
    let a = at[1];
    let b = at[1];
    if (!WORD.test(line.chars[a] || " ")) return;
    while (a > 0 && WORD.test(line.chars[a - 1] || " ")) a--;
    while (b < line.chars.length - 1 && WORD.test(line.chars[b + 1] || " ")) b++;
    this.selection = { a: [at[0], a], b: [at[0], b] };
    this.schedule();
  }

  listen() {
    const input = this.input;
    input.addEventListener("focus", () => { this.focused = true; this.root.classList.add("focused"); this.schedule(); });
    input.addEventListener("blur", () => { this.focused = false; this.root.classList.remove("focused"); this.schedule(); });
    input.addEventListener("keydown", (e) => this.keydown(e));
    input.addEventListener("input", (e) => {
      if (e.isComposing) return;
      const text = input.value;
      input.value = "";
      if (text) this.send(text.replace(/\n/g, "\r"));
    });
    input.addEventListener("compositionend", () => {
      const text = input.value;
      input.value = "";
      if (text) this.send(text);
    });
    input.addEventListener("paste", (e) => {
      e.preventDefault();
      this.pasteExpected = false;
      this.paste(e.clipboardData?.getData("text/plain") || "");
    });
    // The mouse: select by dragging (a word with a double click); a click puts the keys here.
    const move = (e) => { this.selection.b = this.cell(e); this.schedule(); };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      const s = this.selection;
      if (s && s.a[0] === s.b[0] && s.a[1] === s.b[1]) this.selection = null;
      this.schedule();
      this.focus();
    };
    this.rowsBox.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault(); // the keys stay in the input
      const at = this.cell(e);
      if (e.detail >= 2) { this.word(at); this.focus(); return; }
      this.selection = { a: at, b: at };
      window.addEventListener("mousemove", move);
      window.addEventListener("mouseup", up);
      this.schedule();
    });
    this.root.addEventListener("wheel", (e) => {
      e.preventDefault();
      const dir = Math.sign(e.deltaY);
      if (!dir) return;
      if (this.term.altScreen) this.send(((this.term.appCursor ? "\x1bO" : CSI) + (dir < 0 ? "A" : "B")).repeat(3));
      else this.scroll(-dir * 3);
    }, { passive: false });
  }

  keydown(e) {
    if (e.isComposing || e.keyCode === 229) return;
    // The desktop's own keys go on to it: Super by any of its names (WebKitGTK under Wayland calls
    // it «Super»: N14's boots on 2026-12-10, where Super in the Terminal opened nothing).
    if (e.metaKey || ["Meta", "OS", "Super"].includes(e.key) || /^(Meta|OS)(Left|Right)$/.test(e.code)) return;
    if (e.altKey && e.key === "Tab") return;
    if (e.ctrlKey && e.altKey && e.key.toLowerCase() === "t") return;
    const stop = () => { e.preventDefault(); e.stopPropagation(); };
    if (this.appKeys(e)) return stop();
    const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    if (e.ctrlKey && e.shiftKey && key === "c") { stop(); this.copy(); return undefined; }
    if ((e.ctrlKey && e.shiftKey && key === "v") || (e.shiftKey && e.key === "Insert")) {
      // A paste event brings the text (no permission needed); if none comes, the clipboard API.
      e.stopPropagation();
      this.pasteExpected = true;
      setTimeout(async () => {
        if (!this.pasteExpected) return;
        this.pasteExpected = false;
        try { this.paste(await navigator.clipboard.readText()); } catch { /* nothing to paste from here */ }
      }, 150);
      return undefined;
    }
    if (e.shiftKey && !e.ctrlKey && (e.key === "PageUp" || e.key === "PageDown")) { stop(); this.scroll((e.key === "PageUp" ? 1 : -1) * Math.max(1, this.term.rows - 1)); return undefined; }
    // AltGr letters (Ctrl and Alt, or AltGraph) are letters: they come by the input event.
    if (e.getModifierState?.("AltGraph") && e.key.length === 1) { e.stopPropagation(); return undefined; }
    const bytes = keyBytes(e, this.term.appCursor);
    if (bytes === null) { e.stopPropagation(); return undefined; }
    stop();
    this.send(bytes);
    return undefined;
  }
}
