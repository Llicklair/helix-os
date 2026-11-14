// T1 (docs/ampliacion.md): ui/vt.js, sequence by sequence.   node ui/test/vt_test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { BOLD, INVERSE, Terminal, TRUECOLOR, UNDERLINE, width } from "../vt.js";

const ESC = "\x1b";
const make = (cols = 20, rows = 5) => {
  const replies = [];
  const titles = [];
  const t = new Terminal(cols, rows, { reply: (s) => replies.push(s), title: (s) => titles.push(s) });
  return { t, replies, titles };
};
const row = (t, y) => Terminal.text(t.lines[y]).replace(/ +$/, "");
const style = (t, y, x) => t.styles[t.lines[y].attrs[x]];
const at = (t) => [t.x, t.y];

test("text, CR and LF", () => {
  const { t } = make();
  t.write("hola\r\nmundo");
  assert.equal(row(t, 0), "hola");
  assert.equal(row(t, 1), "mundo");
  assert.deepEqual(at(t), [5, 1]);
});

test("autowrap, and the pending wrap at the last column", () => {
  const { t } = make(10, 4);
  t.write("0123456789");
  assert.deepEqual(at(t), [9, 0]);
  assert.equal(t.wrapPending, true);
  t.write("\r\nx");
  assert.equal(row(t, 1), "x"); // no empty line between
  t.write("\r\n0123456789AB");
  assert.equal(row(t, 2), "0123456789");
  assert.equal(t.lines[2].wrapped, true);
  assert.equal(row(t, 3), "AB");
  t.write(`${ESC}[?7l\r\n${ESC}[3;1H0123456789XY`);
  assert.equal(row(t, 2), "012345678Y"); // without autowrap, the last column is written over
});

test("scrolling into the scrollback", () => {
  const { t } = make(10, 3);
  t.write("1\r\n2\r\n3\r\n4");
  assert.equal(t.screenText(), "2\n3\n4");
  assert.deepEqual(t.scrollback.map((l) => Terminal.text(l).trim()), ["1"]);
  assert.equal(t.pushed, 1);
});

test("cursor movement: CUP, HVP, CUU, CUD, CUF, CUB, CHA, VPA, CNL, CPL", () => {
  const { t } = make(20, 10);
  t.write(`${ESC}[5;7H`);
  assert.deepEqual(at(t), [6, 4]);
  t.write(`${ESC}[2A`); assert.deepEqual(at(t), [6, 2]);
  t.write(`${ESC}[3B`); assert.deepEqual(at(t), [6, 5]);
  t.write(`${ESC}[4C`); assert.deepEqual(at(t), [10, 5]);
  t.write(`${ESC}[20D`); assert.deepEqual(at(t), [0, 5]);
  t.write(`${ESC}[12G`); assert.deepEqual(at(t), [11, 5]);
  t.write(`${ESC}[2d`); assert.deepEqual(at(t), [11, 1]);
  t.write(`${ESC}[3;4f`); assert.deepEqual(at(t), [3, 2]);
  t.write(`${ESC}[2E`); assert.deepEqual(at(t), [0, 4]);
  t.write(`${ESC}[5;5H${ESC}[F`); assert.deepEqual(at(t), [0, 3]);
  t.write(`${ESC}[H`); assert.deepEqual(at(t), [0, 0]);
  t.write(`${ESC}[99;99H`); assert.deepEqual(at(t), [19, 9]);
});

test("ED and EL, and ECH", () => {
  const { t } = make(10, 3);
  t.write("aaaaaaaaaa\r\nbbbbbbbbbb\r\ncccccccccc");
  t.write(`${ESC}[2;5H${ESC}[K`);
  assert.equal(row(t, 1), "bbbb");
  t.write(`${ESC}[1K`);
  assert.equal(Terminal.text(t.lines[1]), "          ");
  t.write(`${ESC}[1;3H${ESC}[3X`);
  assert.equal(row(t, 0), "aa   aaaaa");
  t.write(`${ESC}[3;5H${ESC}[1J`);
  assert.equal(t.screenText(), "\n\n     ccccc");
  t.write(`${ESC}[2J`);
  assert.equal(t.screenText(), "\n\n");
  t.write("x\r\n");
  t.write(`${ESC}[1;1Hyyy${ESC}[1;2H${ESC}[0J`);
  assert.equal(t.screenText(), "y\n\n");
});

test("erasing keeps the background (bce)", () => {
  const { t } = make(10, 2);
  t.write(`${ESC}[44m${ESC}[2J`);
  assert.equal(style(t, 0, 3).bg, 4);
  assert.equal(style(t, 0, 3).fg, -1);
});

test("ICH, DCH, IL and DL", () => {
  const { t } = make(10, 4);
  t.write("abcdefghij");
  t.write(`${ESC}[1;3H${ESC}[2@`);
  assert.equal(row(t, 0), "ab  cdefgh");
  t.write(`${ESC}[3P`);
  assert.equal(row(t, 0), "abdefgh");
  t.write(`${ESC}[2;1H1\r\n2\r\n3`);
  t.write(`${ESC}[2;5H${ESC}[L`);
  assert.equal(t.screenText(), "abdefgh\n\n1\n2");
  assert.deepEqual(at(t), [0, 1]);
  t.write(`${ESC}[2M`);
  assert.equal(t.screenText(), "abdefgh\n2\n\n");
});

test("SGR: 16, 256 and 24-bit colors, with ; and :", () => {
  const { t } = make(30, 2);
  t.write(`${ESC}[31mR${ESC}[1;32mG${ESC}[0mN${ESC}[38;5;208mO${ESC}[38;2;1;2;3mT${ESC}[38:2::10:20:30mU${ESC}[48;5;17mB${ESC}[7mI${ESC}[39;49;27mD`);
  t.write(`${ESC}[90mg${ESC}[107mw${ESC}[0;4mu${ESC}[4:0mn${ESC}[38:5:9mc${ESC}[m.`);
  const s = [...Array(17).keys()].map((x) => style(t, 0, x));
  assert.deepEqual([s[0].fg, s[0].flags], [1, 0]);
  assert.deepEqual([s[1].fg, s[1].flags], [2, BOLD]);
  assert.deepEqual([s[2].fg, s[2].flags], [-1, 0]);
  assert.equal(s[3].fg, 208);
  assert.equal(s[4].fg, TRUECOLOR + 0x010203);
  assert.equal(s[5].fg, TRUECOLOR + 0x0a141e);
  assert.equal(s[6].bg, 17);
  assert.equal(s[7].flags & INVERSE, INVERSE);
  assert.deepEqual([s[8].fg, s[8].bg, s[8].flags], [-1, -1, 0]);
  assert.equal(s[9].fg, 8);
  assert.equal(s[10].bg, 15);
  assert.equal(s[11].flags, UNDERLINE);
  assert.equal(s[12].flags, 0);
  assert.equal(s[13].fg, 9);
  assert.deepEqual(s[14], { fg: -1, bg: -1, flags: 0 });
});

test("the scroll region (DECSTBM), with IND, RI, SU and SD", () => {
  const { t } = make(10, 5);
  t.write("0\r\n1\r\n2\r\n3\r\n4");
  t.write(`${ESC}[2;4r`);
  assert.deepEqual(at(t), [0, 0]); // DECSTBM homes the cursor
  t.write(`${ESC}[4;1H\n`);
  assert.equal(t.screenText(), "0\n2\n3\n\n4");
  assert.equal(t.scrollback.length, 0); // not from the top of the screen
  t.write(`${ESC}[2;1H${ESC}M`);
  assert.equal(t.screenText(), "0\n\n2\n3\n4");
  t.write(`${ESC}[S`);
  assert.equal(t.screenText(), "0\n2\n3\n\n4");
  t.write(`${ESC}[2T`);
  assert.equal(t.screenText(), "0\n\n\n2\n4");
  t.write(`${ESC}[4;1H${ESC}Dx${ESC}E`);
  assert.deepEqual(at(t), [0, 3]);
});

test("origin mode (DECOM)", () => {
  const { t, replies } = make(10, 6);
  t.write(`${ESC}[2;5r${ESC}[?6h${ESC}[1;1H`);
  assert.deepEqual(at(t), [0, 1]);
  t.write(`${ESC}[9;1H`);
  assert.deepEqual(at(t), [0, 4]);
  t.write(`${ESC}[6n`);
  assert.equal(replies.at(-1), `${ESC}[4;1R`);
  t.write(`${ESC}[?6l`);
  assert.deepEqual(at(t), [0, 0]);
});

test("DECSC and DECRC, and CSI s / u", () => {
  const { t } = make(20, 5);
  t.write(`${ESC}[3;4H${ESC}[31m${ESC}7${ESC}[1;1H${ESC}[32m${ESC}8x`);
  assert.deepEqual(at(t), [4, 2]);
  assert.equal(style(t, 2, 3).fg, 1);
  t.write(`${ESC}[2;2H${ESC}[s${ESC}[5;5H${ESC}[u`);
  assert.deepEqual(at(t), [1, 1]);
});

test("the alternate screen (1049) and 47", () => {
  const { t } = make(10, 3);
  t.write("main\r\nline");
  t.write(`${ESC}[?1049h`);
  assert.equal(t.altScreen, true);
  assert.equal(t.screenText(), "\n\n");
  t.write(`${ESC}[1;1Halt`);
  assert.equal(row(t, 0), "alt");
  t.write(`${ESC}[?1049l`);
  assert.equal(t.screenText(), "main\nline\n");
  assert.deepEqual(at(t), [4, 1]);
  t.write(`${ESC}[?47h`);
  assert.equal(t.lines, t.alt);
  t.write(`${ESC}[?47l`);
  assert.equal(t.lines, t.main);
});

test("modes: cursor, application keys, bracketed paste, insert", () => {
  const { t } = make(10, 2);
  t.write(`${ESC}[?25l${ESC}[?1h${ESC}[?2004h`);
  assert.deepEqual([t.cursorVisible, t.appCursor, t.bracketedPaste], [false, true, true]);
  t.write(`${ESC}[?25h${ESC}[?1l${ESC}[?2004l`);
  assert.deepEqual([t.cursorVisible, t.appCursor, t.bracketedPaste], [true, false, false]);
  t.write(`abc${ESC}[1;1H${ESC}[4hX${ESC}[4lY`);
  assert.equal(row(t, 0), "XYbc");
});

test("DSR, DA and window size answers", () => {
  const { t, replies } = make(20, 5);
  t.write(`ab\r\nc${ESC}[6n${ESC}[5n${ESC}[c${ESC}[>c${ESC}[18t`);
  assert.deepEqual(replies, [`${ESC}[2;2R`, `${ESC}[0n`, `${ESC}[?62;22c`, `${ESC}[>1;10;0c`, `${ESC}[8;5;20t`]);
});

test("OSC 0 and 2: the title, ended by BEL or ST", () => {
  const { t, titles } = make();
  t.write(`${ESC}]0;uno\x07${ESC}]2;dos${ESC}\\${ESC}]7;file://x\x07ok`);
  assert.deepEqual(titles, ["uno", "dos"]);
  assert.equal(row(t, 0), "ok");
});

test("UTF-8: wide letters, emoji and combining marks", () => {
  const { t } = make(10, 3);
  t.write("a字b");
  assert.deepEqual(t.lines[0].chars.slice(0, 4), ["a", "字", "", "b"]);
  assert.deepEqual(at(t), [4, 0]);
  t.write("\r\néx😀y");
  assert.deepEqual(t.lines[1].chars.slice(0, 5), ["é", "x", "😀", "", "y"]); // the mark stays with its letter
  t.write("\r\n123456789字"); // no room for a wide letter in the last column: it goes to the next line
  assert.equal(row(t, 1), "123456789");
  assert.equal(t.lines[1].wrapped, true);
  assert.equal(row(t, 2), "字");
  assert.equal(width(0x4e00), 2);
  assert.equal(width(0x0301), 0);
  assert.equal(width(0x00e1), 1);
});

test("writing over half of a wide letter", () => {
  const { t } = make(10, 2);
  t.write("字字");
  t.write(`${ESC}[1;2Hx`);
  assert.deepEqual(t.lines[0].chars.slice(0, 4), [" ", "x", "字", ""]);
});

test("DEC line drawing, by ESC ( 0 and by SO", () => {
  const { t } = make(10, 2);
  t.write(`${ESC}(0lqk${ESC}(Bq\r\n${ESC})0\x0exq\x0fq`);
  assert.equal(row(t, 0), "┌─┐q");
  assert.equal(row(t, 1), "│─q");
});

test("tabs: HT, HTS, TBC, CHT and CBT", () => {
  const { t } = make(30, 2);
  t.write("\tX");
  assert.equal(t.lines[0].chars[8], "X");
  t.write(`${ESC}[1;4H${ESC}H${ESC}[1;1H\tY`);
  assert.equal(t.lines[0].chars[3], "Y");
  t.write(`${ESC}[1;20H${ESC}[Z`);
  assert.deepEqual(at(t), [16, 0]);
  t.write(`${ESC}[3g${ESC}[1;1H\t`);
  assert.deepEqual(at(t), [29, 0]);
});

test("sequences cut between writes", () => {
  const { t } = make(10, 2);
  t.write(`${ESC}[3`);
  t.write("1mX");
  t.write(ESC);
  t.write("]0;t");
  t.write("\x07Y");
  assert.equal(row(t, 0), "XY");
  assert.equal(style(t, 0, 0).fg, 1);
  assert.equal(t.title, "t");
});

test("CAN cuts a sequence; DCS is skipped", () => {
  const { t } = make(10, 2);
  t.write(`${ESC}[31\x18a${ESC}Pq#0;1;2${ESC}\\b`);
  assert.equal(row(t, 0), "ab");
  assert.equal(style(t, 0, 0).fg, -1);
});

test("REP and BS", () => {
  const { t } = make(10, 2);
  t.write(`a${ESC}[3b\b\bZ`);
  assert.equal(row(t, 0), "aaZa");
  t.write("\r\b\bQ");
  assert.equal(row(t, 0), "QaZa");
});

test("resize: fewer rows keep the cursor's line; the rest go to the scrollback", () => {
  const { t } = make(10, 4);
  t.write("1\r\n2\r\n3\r\n4");
  t.resize(6, 2);
  assert.equal(t.screenText(), "3\n4");
  assert.equal(t.scrollback.length, 2);
  assert.deepEqual(at(t), [1, 1]);
  t.resize(12, 3);
  assert.equal(t.lines[0].chars.length, 12);
  assert.equal(t.screenText(), "3\n4\n");
});

test("copying joins the lines that go on in the next one", () => {
  const { t } = make(5, 4);
  t.write("abcdefg\r\nhi  ");
  assert.equal(t.textBetween([0, 0], [2, 4]), "abcdefg\nhi");
  assert.equal(t.textBetween([1, 1], [0, 2]), "cdefg");
});

test("a lot of output: lines scroll and the scrollback keeps its size", () => {
  const { t } = make(40, 10);
  let s = "";
  for (let i = 0; i < 6000; i++) s += `línea ${i}\r\n`;
  t.write(s);
  assert.ok(t.scrollback.length >= 5000 && t.scrollback.length <= 5256, `${t.scrollback.length}`); // cut 256 at a time
  assert.equal(row(t, 8), "línea 5999");
  assert.equal(t.pushed - t.dropped, t.scrollback.length);
  assert.equal(Terminal.text(t.scrollback.at(-1)).trim(), "línea 5990");
});
