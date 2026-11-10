//! Pseudo-terminals of the Linux personality (docs/ampliacion.md, Y1), as Linux's devpts and its
//! line discipline (N_TTY) do them: /dev/ptmx makes a pair, /dev/pts/N is its slave, and what is
//! written to the master reaches the slave through the slave's termios (the canonical mode with
//! its editing, the echo, the signals of ^C, ^\ and ^Z to the group in the foreground), and what
//! the slave writes reaches the master through its output processing. A session's leader makes
//! one its terminal of control (/dev/tty), and the jobs of the background that read it, or
//! write it with TOSTOP, get SIGTTIN and SIGTTOU (G1 stops them). Closing the master hangs the
//! slave up.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::Ordering;

use crate::arch::Global;
use crate::linux::{Step, Task};
use crate::syscall::{copy_from_user, copy_to_user};
use crate::trap::TICKS;
use crate::{sched, signals};

/// Pairs at once, at most.
pub const MOST: usize = 16;
/// What a side's queue holds before a writer of the slave waits; a line holds 4095 bytes, as
/// Linux's N_TTY_BUF_SIZE.
const QUEUE_MOST: usize = 64 << 10;
const LINE_MOST: usize = 4095;

const EAGAIN: i64 = 11;
const EIO: i64 = 5;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const ENOTTY: i64 = 25;
const EPERM: i64 = 1;

const SIGHUP: u8 = 1;
const SIGINT: u8 = 2;
const SIGQUIT: u8 = 3;
const SIGCONT: u8 = 18;
const SIGTSTP: u8 = 20;
const SIGTTIN: u8 = 21;
const SIGTTOU: u8 = 22;
const SIGWINCH: u8 = 28;

// struct termios of the kernel (TCGETS): four flags, the line, and 19 characters.
const ISTRIP: u32 = 0x20;
const INLCR: u32 = 0x40;
const IGNCR: u32 = 0x80;
const ICRNL: u32 = 0x100;
const OPOST: u32 = 1;
const ONLCR: u32 = 4;
const OCRNL: u32 = 8;
const ONOCR: u32 = 0x10;
const ONLRET: u32 = 0x20;
const ISIG: u32 = 1;
const ICANON: u32 = 2;
const ECHO: u32 = 8;
const ECHOE: u32 = 0x10;
const ECHOK: u32 = 0x20;
const ECHONL: u32 = 0x40;
const NOFLSH: u32 = 0x80;
const TOSTOP: u32 = 0x100;
const ECHOCTL: u32 = 0x200;
const ECHOKE: u32 = 0x800;
const IEXTEN: u32 = 0x8000;
const VINTR: usize = 0;
const VQUIT: usize = 1;
const VERASE: usize = 2;
const VKILL: usize = 3;
const VEOF: usize = 4;
const VTIME: usize = 5;
const VMIN: usize = 6;
const VSUSP: usize = 10;
const VEOL: usize = 11;
const VWERASE: usize = 14;
const VLNEXT: usize = 15;
const VEOL2: usize = 16;

/// The termios a slave starts with, as Linux's (tty_std_termios, without HUPCL for a pty), and
/// a master's (raw).
const SLAVE_TERMIOS: [u8; 36] = termios(0x500, 0x5, 0xbf, 0x8a3b);
const MASTER_TERMIOS: [u8; 36] = termios(0, 0, 0xbf, 0);
/// INIT_C_CC: ^C ^\ DEL ^U ^D, VTIME 0, VMIN 1, VSWTC, ^Q ^S ^Z, VEOL, ^R ^O ^W ^V, VEOL2.
const INIT_C_CC: [u8; 19] = [3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0];

const fn termios(i: u32, o: u32, c: u32, l: u32) -> [u8; 36] {
    let mut t = [0u8; 36];
    let words = [i, o, c, l];
    let mut k = 0;
    while k < 4 {
        let b = words[k].to_le_bytes();
        t[k * 4] = b[0];
        t[k * 4 + 1] = b[1];
        t[k * 4 + 2] = b[2];
        t[k * 4 + 3] = b[3];
        k += 1;
    }
    let mut c = 0;
    while c < 19 {
        t[17 + c] = INIT_C_CC[c];
        c += 1;
    }
    t
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Erase {
    Letter,
    Word,
    Line,
}

/// A pair: its number, its slave's termios and the master's, the window's size, what the
/// slave has to read (lines in the canonical mode, bytes otherwise) and what the master has to
/// read, and its session and group in the foreground.
pub struct Pty {
    pub number: u32,
    locked: bool,
    termios: [u8; 36],
    master_termios: [u8; 36],
    winsize: [u8; 8],
    lines: VecDeque<Vec<u8>>,
    line: Vec<u8>,
    raw: VecDeque<u8>,
    lnext: bool,
    column: u32,
    output: VecDeque<u8>,
    masters: u32,
    slaves: u32,
    /// Every slave it had closed: the master's reads give EIO.
    slave_gone: bool,
    hung_up: bool,
    session: u64,
    pgrp: u64,
    waiting: Vec<u64>,
    /// Raw reads with VTIME that wait: until when, by task.
    until: BTreeMap<u64, u64>,
}

static TABLE: Global<[Option<Rc<RefCell<Pty>>>; MOST]> = Global::new([const { None }; MOST]);

fn table() -> &'static mut [Option<Rc<RefCell<Pty>>>; MOST] {
    unsafe { &mut *TABLE.get() }
}

impl Pty {
    fn flag(&self, k: usize) -> u32 {
        u32::from_le_bytes(self.termios[k * 4..k * 4 + 4].try_into().unwrap())
    }
    fn iflag(&self) -> u32 {
        self.flag(0)
    }
    fn oflag(&self) -> u32 {
        self.flag(1)
    }
    fn lflag(&self) -> u32 {
        self.flag(3)
    }
    fn cc(&self, k: usize) -> u8 {
        self.termios[17 + k]
    }
    /// Whether `c` is control character `k` (0 is none: _POSIX_VDISABLE).
    fn is(&self, k: usize, c: u8) -> bool {
        let v = self.cc(k);
        v != 0 && v == c
    }

    fn changed(&mut self) {
        for id in self.waiting.drain(..) {
            sched::wake_task(id);
        }
    }

    pub fn wait(&mut self, id: u64) {
        if !self.waiting.contains(&id) {
            self.waiting.push(id);
        }
    }

    /// A byte for the master to read, through the output processing (OPOST), as Linux's
    /// do_output_char.
    fn output_char(&mut self, mut c: u8) {
        let o = self.oflag();
        if o & OPOST == 0 {
            self.output.push_back(c);
            return;
        }
        match c {
            b'\n' => {
                if o & ONLRET != 0 {
                    self.column = 0;
                }
                if o & ONLCR != 0 {
                    self.column = 0;
                    self.output.push_back(b'\r');
                }
            }
            b'\r' => {
                if o & ONOCR != 0 && self.column == 0 {
                    return;
                }
                if o & OCRNL != 0 {
                    c = b'\n';
                    if o & ONLRET != 0 {
                        self.column = 0;
                    }
                } else {
                    self.column = 0;
                }
            }
            b'\t' => self.column = (self.column | 7) + 1,
            8 => self.column = self.column.saturating_sub(1),
            c if !(c < 0x20 || c == 0x7f) => self.column += 1,
            _ => {}
        }
        self.output.push_back(c);
    }

    /// The echo of `c`: a control character as ^X with ECHOCTL (not a tab, nor a new line).
    fn echo(&mut self, c: u8) {
        if (c < 0x20 || c == 0x7f) && c != b'\t' && c != b'\n' && self.lflag() & ECHOCTL != 0 {
            self.output_char(b'^');
            self.output_char(c ^ 0x40);
        } else {
            self.output_char(c);
        }
    }

    /// An ordinary byte the slave will read: echoed, and in the line or the raw bytes.
    fn put(&mut self, c: u8) {
        let l = self.lflag();
        if l & ECHO != 0 {
            self.echo(c);
        }
        if l & ICANON != 0 {
            if self.line.len() < LINE_MOST {
                self.line.push(c);
            }
        } else if self.raw.len() < QUEUE_MOST {
            self.raw.push_back(c);
        }
    }

    fn end_line(&mut self) {
        let line = core::mem::take(&mut self.line);
        self.lines.push_back(line);
    }

    fn flush_input(&mut self) {
        self.lines.clear();
        self.line.clear();
        self.raw.clear();
    }

    /// ERASE, KILL and WERASE, as Linux's eraser: with ECHOE (and ECHOKE for KILL) each byte
    /// erased is "\b \b" on the master's screen, two of them for a control character echoed
    /// as ^X.
    fn erase(&mut self, kind: Erase) {
        let l = self.lflag();
        if self.line.is_empty() {
            return;
        }
        if kind == Erase::Line {
            if l & ECHO == 0 {
                self.line.clear();
                return;
            }
            if l & ECHOK == 0 || l & ECHOKE == 0 || l & ECHOE == 0 {
                self.line.clear();
                self.echo(self.cc(VKILL));
                if l & ECHOK != 0 {
                    self.output_char(b'\n');
                }
                return;
            }
        }
        let mut seen = 0;
        while let Some(&c) = self.line.last() {
            if kind == Erase::Word {
                if c.is_ascii_alphanumeric() || c == b'_' {
                    seen += 1;
                } else if seen > 0 {
                    break;
                }
            }
            self.line.pop();
            if l & ECHO != 0 {
                if kind == Erase::Letter && l & ECHOE == 0 {
                    self.echo(self.cc(VERASE));
                } else {
                    let control = (c < 0x20 || c == 0x7f) && c != b'\t' && l & ECHOCTL != 0;
                    for _ in 0..if control { 2 } else { 1 } {
                        self.output_char(8);
                        self.output_char(b' ');
                        self.output_char(8);
                    }
                }
            }
            if kind == Erase::Letter {
                break;
            }
        }
    }

    /// One byte the master wrote, through the line discipline, as Linux's n_tty_receive_buf:
    /// the signals it sends go in `signals`.
    fn receive(&mut self, mut c: u8, signals: &mut Vec<u8>) {
        let (i, l) = (self.iflag(), self.lflag());
        if i & ISTRIP != 0 {
            c &= 0x7f;
        }
        if self.lnext {
            self.lnext = false;
            self.put(c);
            return;
        }
        if l & ISIG != 0 {
            let sig = if self.is(VINTR, c) {
                Some(SIGINT)
            } else if self.is(VQUIT, c) {
                Some(SIGQUIT)
            } else if self.is(VSUSP, c) {
                Some(SIGTSTP)
            } else {
                None
            };
            if let Some(sig) = sig {
                // What the slave had to read goes; what the master has to read stays (a pty's
                // flush_buffer drops nothing of it).
                if l & NOFLSH == 0 {
                    self.flush_input();
                }
                signals.push(sig);
                if l & ECHO != 0 {
                    self.echo(c);
                }
                return;
            }
        }
        if c == b'\r' {
            if i & IGNCR != 0 {
                return;
            }
            if i & ICRNL != 0 {
                c = b'\n';
            }
        } else if c == b'\n' && i & INLCR != 0 {
            c = b'\r';
        }
        if l & ICANON != 0 {
            if self.is(VERASE, c) {
                return self.erase(Erase::Letter);
            }
            if self.is(VKILL, c) {
                return self.erase(Erase::Line);
            }
            if l & IEXTEN != 0 && self.is(VWERASE, c) {
                return self.erase(Erase::Word);
            }
            if l & IEXTEN != 0 && self.is(VLNEXT, c) {
                self.lnext = true;
                if l & ECHO != 0 && l & ECHOCTL != 0 {
                    self.output_char(b'^');
                    self.output_char(8);
                }
                return;
            }
            if c == b'\n' {
                if l & (ECHO | ECHONL) != 0 {
                    self.output_char(b'\n');
                }
                self.line.push(c);
                return self.end_line();
            }
            // EOF ends the line, and is neither kept nor echoed.
            if self.is(VEOF, c) {
                return self.end_line();
            }
            if self.is(VEOL, c) || (l & IEXTEN != 0 && self.is(VEOL2, c)) {
                if l & ECHO != 0 {
                    self.echo(c);
                }
                self.line.push(c);
                return self.end_line();
            }
        }
        self.put(c);
    }

    /// What the slave may read now.
    fn readable(&self) -> usize {
        if self.lflag() & ICANON != 0 { self.lines.iter().map(|l| l.len()).sum() } else { self.raw.len() }
    }

    fn has_input(&self) -> bool {
        if self.lflag() & ICANON != 0 { !self.lines.is_empty() } else { !self.raw.is_empty() }
    }

    /// A new termios for the slave: between the canonical and the raw mode, what was waiting
    /// goes along.
    fn set_termios(&mut self, t: [u8; 36]) {
        let was = self.lflag() & ICANON != 0;
        self.termios = t;
        let now = self.lflag() & ICANON != 0;
        if was && !now {
            for line in self.lines.drain(..) {
                self.raw.extend(line);
            }
            let line = core::mem::take(&mut self.line);
            self.raw.extend(line);
        } else if !was && now {
            self.line.extend(self.raw.drain(..));
        }
        self.changed();
    }
}

/// The device number of /dev/ptmx (5:2), /dev/tty (5:0) and a slave that is there (136:N),
/// for stat.
pub fn device_number(path: &[u8]) -> Option<u64> {
    match path {
        b"/dev/ptmx" => Some(5 << 8 | 2),
        b"/dev/tty" => Some(5 << 8),
        _ => {
            let n: usize = core::str::from_utf8(path.strip_prefix(b"/dev/pts/")?).ok()?.parse().ok()?;
            table().get(n)?.as_ref().filter(|t| t.borrow().masters > 0).map(|_| 136 << 8 | n as u64)
        }
    }
}

/// A new pair (opening /dev/ptmx): its master, the smallest number free, the slave locked.
pub fn open_master() -> Option<Rc<RefCell<Pty>>> {
    let free = table().iter().position(|p| p.is_none())?;
    let pty = Rc::new(RefCell::new(Pty {
        number: free as u32,
        locked: true,
        termios: SLAVE_TERMIOS,
        master_termios: MASTER_TERMIOS,
        winsize: [0; 8],
        lines: VecDeque::new(),
        line: Vec::new(),
        raw: VecDeque::new(),
        lnext: false,
        column: 0,
        output: VecDeque::new(),
        masters: 1,
        slaves: 0,
        slave_gone: false,
        hung_up: false,
        session: 0,
        pgrp: 0,
        waiting: Vec::new(),
        until: BTreeMap::new(),
    }));
    table()[free] = Some(pty.clone());
    Some(pty)
}

/// Opening /dev/pts/`n` by `p`: the pair, or an error (ENOENT: there is none; EIO: locked or
/// hung up). A session's leader with no terminal of control makes it its own, unless
/// `noctty`.
pub fn open_slave(p: &Task, n: usize, noctty: bool) -> Result<Rc<RefCell<Pty>>, i64> {
    let pty = table().get(n).and_then(|t| t.clone()).ok_or(-2)?;
    {
        let mut t = pty.borrow_mut();
        if t.masters == 0 {
            return Err(-2);
        }
        if t.locked || t.hung_up {
            return Err(-EIO);
        }
        t.slaves += 1;
        t.slave_gone = false;
    }
    if !noctty {
        acquire(p, &pty);
    }
    Ok(pty)
}

/// /dev/tty: `p`'s terminal of control, or ENXIO.
pub fn open_control(p: &Task) -> Result<Rc<RefCell<Pty>>, i64> {
    let pty = control_of(p.sid).ok_or(-6)?;
    pty.borrow_mut().slaves += 1;
    Ok(pty)
}

/// Session `sid`'s terminal of control, if it has one.
fn control_of(sid: u64) -> Option<Rc<RefCell<Pty>>> {
    table().iter().flatten().find(|t| t.borrow().session == sid && !t.borrow().hung_up).cloned()
}

/// `p` makes `pty` its session's terminal of control, if it leads a session that has none and
/// nobody has it: true if it did.
fn acquire(p: &Task, pty: &Rc<RefCell<Pty>>) -> bool {
    if p.sid != p.pid || control_of(p.sid).is_some() {
        return false;
    }
    let mut t = pty.borrow_mut();
    if t.session != 0 {
        return false;
    }
    (t.session, t.pgrp) = (p.sid, p.pgid);
    true
}

/// A descriptor of the master closed, the last of them: the slave hangs up. SIGHUP and SIGCONT
/// to its session's leader, SIGHUP to the group in the foreground.
pub fn close_master(pty: &Rc<RefCell<Pty>>) {
    let (session, pgrp, number) = {
        let mut t = pty.borrow_mut();
        t.masters -= 1;
        if t.masters > 0 {
            return;
        }
        t.hung_up = true;
        t.changed();
        let said = (t.session, t.pgrp, t.number);
        (t.session, t.pgrp) = (0, 0);
        said
    };
    if session != 0 {
        signals::send_kernel(session, SIGHUP);
        signals::send_kernel(session, SIGCONT);
        if pgrp != 0 {
            signals::send_group(pgrp, SIGHUP);
        }
    }
    forget(pty, number);
}

/// Session `sid`'s leader ended: its terminal of control is nobody's, and its group in the
/// foreground gets SIGHUP, as Linux's disassociate_ctty does on exit.
pub fn leader_ended(sid: u64) {
    let Some(pty) = control_of(sid) else { return };
    let pgrp = {
        let mut t = pty.borrow_mut();
        let pgrp = t.pgrp;
        (t.session, t.pgrp) = (0, 0);
        pgrp
    };
    if pgrp != 0 {
        signals::send_group(pgrp, SIGHUP);
    }
}

/// Whether session `sid` has a terminal of control (K1's test asks).
pub fn has_control(sid: u64) -> bool {
    control_of(sid).is_some()
}

/// A descriptor of the slave (or /dev/tty) closed.
pub fn close_slave(pty: &Rc<RefCell<Pty>>) {
    let number = {
        let mut t = pty.borrow_mut();
        t.slaves -= 1;
        if t.slaves == 0 {
            t.slave_gone = true;
        }
        t.changed();
        t.number
    };
    forget(pty, number);
}

/// A pair nobody has open any more is gone, and its number free.
fn forget(pty: &Rc<RefCell<Pty>>, number: u32) {
    let t = pty.borrow();
    if t.masters == 0 && t.slaves == 0 {
        table()[number as usize] = None;
    }
}

/// `buffers`' bytes, written by the task.
fn gather(buffers: &[(u64, u64)]) -> Result<Vec<u8>, i64> {
    let total: u64 = buffers.iter().map(|b| b.1).sum();
    if total > 1 << 20 {
        return Err(-EINVAL);
    }
    let mut data = alloc::vec![0u8; total as usize];
    let mut at = 0;
    for &(ptr, len) in buffers {
        if !copy_from_user(ptr, &mut data[at..at + len as usize]) {
            return Err(-EFAULT);
        }
        at += len as usize;
    }
    Ok(data)
}

/// `data` into `buffers`, in order.
fn scatter(buffers: &[(u64, u64)], data: &[u8]) -> bool {
    let mut at = 0;
    for &(ptr, len) in buffers {
        let n = (len as usize).min(data.len() - at);
        if n == 0 {
            break;
        }
        if !copy_to_user(ptr, &data[at..at + n]) {
            return false;
        }
        at += n;
    }
    true
}

/// The master writes: each byte through the line discipline; the signals it makes go to the
/// group in the foreground.
pub fn write_master(pty: &Rc<RefCell<Pty>>, buffers: &[(u64, u64)]) -> Step {
    let data = match gather(buffers) {
        Ok(d) => d,
        Err(e) => return Step::Done(e),
    };
    let mut signals = Vec::new();
    let pgrp = {
        let mut t = pty.borrow_mut();
        for &c in &data {
            t.receive(c, &mut signals);
        }
        t.changed();
        t.pgrp
    };
    if pgrp != 0 {
        for sig in signals {
            signals::send_group(pgrp, sig);
        }
    }
    Step::Done(data.len() as i64)
}

/// The master reads what the slave wrote and the echo: EIO once every slave closed, or it waits.
pub fn read_master(pty: &Rc<RefCell<Pty>>, id: u64, buffers: &[(u64, u64)], nonblocking: bool) -> Step {
    let mut t = pty.borrow_mut();
    let wanted: u64 = buffers.iter().map(|b| b.1).sum();
    if t.output.is_empty() {
        if t.slave_gone {
            return Step::Done(-EIO);
        }
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        t.wait(id);
        return Step::Block;
    }
    let n = (wanted as usize).min(t.output.len());
    let out: Vec<u8> = t.output.drain(..n).collect();
    t.changed();
    if scatter(buffers, &out) { Step::Done(n as i64) } else { Step::Done(-EFAULT) }
}

/// Whether `p` reads or writes `pty` from a group in the background of its terminal of control.
fn in_background(p: &Task, t: &Pty) -> bool {
    t.session == p.sid && t.pgrp != 0 && p.pgid != t.pgrp
}

/// A job in the background touches its terminal (G1): with `sig` (SIGTTIN, SIGTTOU) its group
/// stops and the call is made again once it goes on; or EIO, if its group is orphaned or, for
/// SIGTTIN, it ignores or blocks it. None: it may go on.
fn job_control(p: &Task, t: &Pty, sig: u8) -> Option<Step> {
    if !in_background(p, t) {
        return None;
    }
    let ignores = signals::ignores_or_blocks(p, sig);
    if sig == SIGTTOU && ignores {
        return None;
    }
    if ignores || signals::orphaned(p.pgid) {
        return Some(Step::Done(-EIO));
    }
    signals::send_group(p.pgid, sig);
    Some(Step::Block)
}

/// The slave reads: a line in the canonical mode (0 bytes for an EOF on its own), the bytes
/// there are otherwise, as VMIN and VTIME say; 0 once it hung up.
pub fn read_slave(p: &Task, pty: &Rc<RefCell<Pty>>, id: u64, buffers: &[(u64, u64)], nonblocking: bool) -> Step {
    let mut t = pty.borrow_mut();
    if let Some(step) = job_control(p, &t, SIGTTIN) {
        return step;
    }
    if t.hung_up {
        return Step::Done(0);
    }
    let wanted = buffers.iter().map(|b| b.1).sum::<u64>() as usize;
    if wanted == 0 {
        return Step::Done(0);
    }
    let out: Vec<u8> = if t.lflag() & ICANON != 0 {
        let Some(line) = t.lines.front_mut() else {
            if nonblocking {
                return Step::Done(-EAGAIN);
            }
            t.wait(id);
            return Step::Block;
        };
        let n = wanted.min(line.len());
        let out: Vec<u8> = line.drain(..n).collect();
        if line.is_empty() {
            t.lines.pop_front();
        }
        out
    } else {
        let (vmin, vtime) = (t.cc(VMIN) as usize, t.cc(VTIME) as u64);
        let now = TICKS.load(Ordering::Relaxed);
        let enough = wanted.min(vmin.max(1));
        if t.raw.len() < enough || (vmin == 0 && t.raw.is_empty()) {
            if vmin == 0 && vtime == 0 {
                return Step::Done(0);
            }
            if nonblocking {
                return Step::Done(-EAGAIN);
            }
            if vtime > 0 && (vmin == 0 || !t.raw.is_empty()) {
                // VTIME tenths of a second: from now, or from the first byte.
                let until = *t.until.entry(id).or_insert(now + vtime * 1_907 / 10);
                if now >= until {
                    t.until.remove(&id);
                } else {
                    t.wait(id);
                    return Step::BlockUntil(until);
                }
            } else {
                t.wait(id);
                return Step::Block;
            }
        }
        t.until.remove(&id);
        let n = wanted.min(t.raw.len());
        t.raw.drain(..n).collect()
    };
    t.changed();
    if scatter(buffers, &out) { Step::Done(out.len() as i64) } else { Step::Done(-EFAULT) }
}

/// The slave writes, through the output processing: EIO once it hung up. A job in the
/// background with TOSTOP gets SIGTTOU.
pub fn write_slave(p: &Task, pty: &Rc<RefCell<Pty>>, id: u64, buffers: &[(u64, u64)]) -> Step {
    let mut t = pty.borrow_mut();
    if t.hung_up {
        return Step::Done(-EIO);
    }
    if t.lflag() & TOSTOP != 0
        && let Some(step) = job_control(p, &t, SIGTTOU)
    {
        return step;
    }
    if t.output.len() >= QUEUE_MOST {
        t.wait(id);
        return Step::Block;
    }
    let data = match gather(buffers) {
        Ok(d) => d,
        Err(e) => return Step::Done(e),
    };
    for &c in &data {
        t.output_char(c);
    }
    t.changed();
    Step::Done(data.len() as i64)
}

/// What poll says of a side: POLLIN, POLLOUT and POLLHUP.
pub fn poll(pty: &Rc<RefCell<Pty>>, master: bool, events: u16) -> u16 {
    let t = pty.borrow();
    if master {
        let hup = if t.slave_gone { 0x10 } else { 0 };
        (if !t.output.is_empty() { events & 1 } else { 0 }) | (events & 4) | hup
    } else if t.hung_up {
        (events & 1) | 0x10
    } else {
        (if t.has_input() { events & 1 } else { 0 }) | (events & 4)
    }
}

/// The ioctls of a side (asm-generic/ioctls.h), by `p`. TIOCGPTPEER is linux.rs's: it makes a
/// descriptor.
pub fn ioctl(p: &Task, pty: &Rc<RefCell<Pty>>, master: bool, request: u64, at: u64) -> Step {
    let int = |v: u32| Step::Done(if copy_to_user(at, &v.to_le_bytes()) { 0 } else { -EFAULT });
    let read_int = || -> Option<i32> {
        let mut b = [0u8; 4];
        copy_from_user(at, &mut b).then(|| i32::from_le_bytes(b))
    };
    match request {
        // TCGETS, TCSETS, TCSETSW, TCSETSF.
        0x5401 => {
            let t = pty.borrow();
            let termios = if master { t.master_termios } else { t.termios };
            Step::Done(if copy_to_user(at, &termios) { 0 } else { -EFAULT })
        }
        0x5402..=0x5404 => {
            let mut new = [0u8; 36];
            if !copy_from_user(at, &mut new) {
                return Step::Done(-EFAULT);
            }
            let mut t = pty.borrow_mut();
            if master {
                t.master_termios = new;
                return Step::Done(0);
            }
            if let Some(step) = job_control(p, &t, SIGTTOU) {
                return step;
            }
            if request == 0x5404 {
                t.flush_input();
            }
            t.set_termios(new);
            Step::Done(0)
        }
        // TIOCGWINSZ, TIOCSWINSZ: the same size for both sides; a new one, SIGWINCH.
        0x5413 => Step::Done(if copy_to_user(at, &pty.borrow().winsize) { 0 } else { -EFAULT }),
        0x5414 => {
            let mut size = [0u8; 8];
            if !copy_from_user(at, &mut size) {
                return Step::Done(-EFAULT);
            }
            let pgrp = {
                let mut t = pty.borrow_mut();
                if t.winsize == size {
                    return Step::Done(0);
                }
                t.winsize = size;
                t.pgrp
            };
            if pgrp != 0 {
                signals::send_group(pgrp, SIGWINCH);
            }
            Step::Done(0)
        }
        // FIONREAD: complete lines only, in the canonical mode.
        0x541b => {
            let t = pty.borrow();
            int(if master { t.output.len() } else { t.readable() } as u32)
        }
        // TCFLSH: 0 what is to be read, 1 what is to be written, 2 both.
        0x540b => {
            let mut t = pty.borrow_mut();
            match at {
                0 | 2 if !master => t.flush_input(),
                _ => {}
            }
            if at == 1 || at == 2 {
                t.output.clear();
            }
            t.changed();
            Step::Done(if at > 2 { -EINVAL } else { 0 })
        }
        // TIOCOUTQ, TCSBRK, TCXONC: nothing waits to go out; no breaks, no flow control.
        0x5411 => int(0),
        0x5409 | 0x540a => Step::Done(0),
        // TIOCGPTN, TIOCSPTLCK, TIOCGPTLCK: the master's.
        0x8004_5430 if master => int(pty.borrow().number),
        0x4004_5431 if master => match read_int() {
            Some(v) => {
                pty.borrow_mut().locked = v != 0;
                Step::Done(0)
            }
            None => Step::Done(-EFAULT),
        },
        0x8004_5439 if master => int(pty.borrow().locked as u32),
        // TIOCSCTTY: a session's leader makes it its terminal of control.
        0x540e if !master => {
            if pty.borrow().session == p.sid {
                return Step::Done(0);
            }
            Step::Done(if acquire(p, pty) { 0 } else { -EPERM })
        }
        // TIOCNOTTY: the leader lets it go, and its group in the foreground hears it.
        0x5422 if !master => {
            let (session, pgrp) = (pty.borrow().session, pty.borrow().pgrp);
            if session != p.sid {
                return Step::Done(-ENOTTY);
            }
            if p.sid == p.pid {
                {
                    let mut t = pty.borrow_mut();
                    (t.session, t.pgrp) = (0, 0);
                }
                if pgrp != 0 {
                    signals::send_group(pgrp, SIGHUP);
                    signals::send_group(pgrp, SIGCONT);
                }
            }
            Step::Done(0)
        }
        // TIOCGPGRP, TIOCSPGRP, TIOCGSID.
        0x540f => {
            let t = pty.borrow();
            if !master && t.session != p.sid {
                return Step::Done(-ENOTTY);
            }
            int(t.pgrp as u32)
        }
        0x5410 => {
            let Some(pgrp) = read_int() else { return Step::Done(-EFAULT) };
            let t = pty.borrow();
            if master || t.session != p.sid || t.session == 0 {
                return Step::Done(-ENOTTY);
            }
            if pgrp < 0 {
                return Step::Done(-EINVAL);
            }
            if let Some(step) = job_control(p, &t, SIGTTOU) {
                return step;
            }
            drop(t);
            if !signals::group_in_session(pgrp as u64, p.sid) {
                return Step::Done(-EPERM);
            }
            pty.borrow_mut().pgrp = pgrp as u64;
            Step::Done(0)
        }
        0x5429 => {
            let t = pty.borrow();
            if t.session == 0 || (!master && t.session != p.sid) {
                return Step::Done(-ENOTTY);
            }
            int(t.session as u32)
        }
        _ => Step::Done(-ENOTTY),
    }
}
