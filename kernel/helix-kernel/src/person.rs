//! The person's channel (docs/ampliacion.md, P1): R3, "relaxing needs a person", in the system.
//!
//! Anyone may propose, by writing to the personality's /dev/helix/proposals (an agent does it
//! through helix-api or helix-mcp): a new law, isolating a task, letting one go, or a note. Who
//! proposed is what the kernel saw, not what the writer says. Nothing changes until a person
//! approves it, and only the person's console approves: the kernel opens it when a keyboard
//! says Ctrl+Alt+H, which it sees in what its drivers give it, before any program does. While it
//! is open no Linux program runs (nothing can draw over it or imitate it), its keys reach no
//! program, and the kernel draws it itself, over whatever is on the screen, which it puts back
//! when it closes.
//!
//! This is the only place in the kernel that makes a `HumanAuthorization` (check.sh looks).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use helix_immune::HumanAuthorization;
use helix_policy::Policy;

use crate::arch::{Global, without_interrupts};
use crate::{immune, sched, screen, trap};

const EINVAL: i64 = 22;
const ESRCH: i64 = 3;
const ENOSPC: i64 = 28;

/// The most proposals kept, and the most a proposal's text and reason say.
const MOST: usize = 256;
const TEXT_MOST: usize = 4096;
const WHY_MOST: usize = 512;
const WHO: &str = "the person at the console";

// Linux's key codes (linux/input-event-codes.h).
pub const KEY_ESC: u16 = 1;
pub const KEY_R: u16 = 19;
pub const KEY_A: u16 = 30;
pub const KEY_H: u16 = 35;
pub const KEY_N: u16 = 49;
pub const CTRL: [u16; 2] = [29, 97];
pub const ALT: [u16; 2] = [56, 100];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Law,
    Isolate,
    Release,
    Profile,
    Other,
    /// A1: a file not on the sealed disk, to run: by its SHA-256.
    Program,
    /// ampliacion.md, R1: the network on (target 1) or off (0).
    Network,
    /// ampliacion.md, I1: Hélix installed on disk `target` (disks.rs), by the process proposing.
    Install,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Law => "law",
            Kind::Isolate => "isolate",
            Kind::Release => "release",
            Kind::Profile => "profile",
            Kind::Other => "other",
            Kind::Program => "program",
            Kind::Network => "network",
            Kind::Install => "install",
        }
    }

    fn parse(word: &str) -> Option<Kind> {
        [
            Kind::Law,
            Kind::Isolate,
            Kind::Release,
            Kind::Profile,
            Kind::Other,
            Kind::Program,
            Kind::Network,
            Kind::Install,
        ]
        .into_iter()
        .find(|k| k.name() == word)
    }

    /// Whether it names a task.
    fn on_task(self) -> bool {
        matches!(self, Kind::Isolate | Kind::Release)
    }
}

/// I1: the proposal to install on a disk that is not empty that the console asked to approve
/// again (its id; 0 for none): one A is not enough to erase a disk.
static AGAIN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Pending,
    Approved,
    Rejected,
    /// Approved, and it could not be done.
    Failed(String),
}

pub struct Proposal {
    pub id: u32,
    pub kind: Kind,
    pub target: u64,
    pub why: String,
    pub text: String,
    /// Who proposed: its program and its process, as the kernel saw them.
    pub by: String,
    pub pid: u64,
    pub state: State,
    pub decided_ms: u64,
    /// A1: the program's SHA-256, as the kernel read it when it was proposed.
    pub program: Option<[u8; 32]>,
}

static PROPOSALS: Global<Vec<Proposal>> = Global::new(Vec::new());
static OPEN: AtomicBool = AtomicBool::new(false);
/// When the console last opened and closed, in milliseconds since the kernel started; how many
/// times it has closed.
static OPENED_MS: AtomicU64 = AtomicU64::new(0);
static CLOSED_MS: AtomicU64 = AtomicU64::new(0);
static SESSIONS: AtomicU64 = AtomicU64::new(0);
/// The proposal the console shows, by its place in the list.
static SHOWING: Global<usize> = Global::new(0);

fn proposals() -> &'static mut Vec<Proposal> {
    unsafe { &mut *PROPOSALS.get() }
}

fn now_ms() -> u64 {
    trap::TICKS.load(Ordering::Relaxed) * crate::linux::NS_PER_TICK / 1_000_000
}

/// A proposal written to /dev/helix/proposals by process `pid` (`by`): its kind and target on the
/// first line, why on the second, and its text after (for `law`, the whole new law). What the
/// kernel keeps of it, as reading the file says it; or why not: EINVAL (not a proposal, or a
/// law that does not parse), ESRCH (no such task), ENOSPC (too many).
pub fn propose(bytes: &[u8], pid: u64, by: &str) -> Result<Vec<u8>, i64> {
    let all = core::str::from_utf8(bytes).map_err(|_| -EINVAL)?;
    let mut parts = all.splitn(3, '\n');
    let head = parts.next().unwrap_or("");
    let why = parts.next().unwrap_or("").trim();
    let text = parts.next().unwrap_or("").trim_end();
    let mut words = head.split_whitespace();
    let kind = words.next().and_then(Kind::parse).filter(|&k| k != Kind::Program).ok_or(-EINVAL)?;
    let target = match (kind.on_task(), words.next()) {
        (true, Some(n)) => n.parse::<u64>().map_err(|_| -EINVAL)?,
        // R1: `network on` or `network off`.
        (false, Some("on")) if kind == Kind::Network => 1,
        (false, Some("off")) if kind == Kind::Network => 0,
        // I1: `install N`.
        (false, Some(n)) if kind == Kind::Install => n.parse::<u64>().map_err(|_| -EINVAL)?,
        (false, None) if kind != Kind::Network && kind != Kind::Install => 0,
        _ => return Err(-EINVAL),
    };
    if words.next().is_some() || why.is_empty() || why.len() > WHY_MOST || text.len() > TEXT_MOST {
        return Err(-EINVAL);
    }
    // I1: what the kernel knows of the disk, not what the writer says: a free one, or nothing.
    let disk_text;
    let text = if kind == Kind::Install {
        let Some((model, bytes, found, true)) = crate::disks::describe(target as usize) else { return Err(-EINVAL) };
        disk_text = format!("disk {target}\nmodel {model}\nsize {bytes} bytes\nhas {found}");
        disk_text.as_str()
    } else {
        text
    };
    match kind {
        Kind::Law if Policy::parse(text, "/").is_err() => return Err(-EINVAL),
        Kind::Isolate | Kind::Release if !sched::running(target) => return Err(-ESRCH),
        Kind::Profile | Kind::Other if text.is_empty() => return Err(-EINVAL),
        _ => {}
    }
    without_interrupts(|| {
        let list = proposals();
        if list.len() >= MOST {
            return Err(-ENOSPC);
        }
        let p = Proposal {
            id: list.len() as u32 + 1,
            kind,
            target,
            why: why.to_string(),
            text: text.to_string(),
            by: by.to_string(),
            pid,
            state: State::Pending,
            decided_ms: 0,
            program: None,
        };
        kprintln!("HELIX-PERSON: proposal {} ({}) by {} (process {pid}), pending: {}", p.id, title(&p), by, p.why);
        let said = block(&p);
        list.push(p);
        if OPEN.load(Ordering::Relaxed) {
            draw();
        }
        Ok(said.into_bytes())
    })
}

/// The first line of what is written to /dev/helix/proposals, if it proposes a program (A1):
/// its path. linux.rs has the kernel read it first, and then calls `propose_program`.
pub fn program_path(bytes: &[u8]) -> Option<&[u8]> {
    let head = bytes.split(|&c| c == b'\n').next()?;
    let mut words = head.split(|&c| c == b' ').filter(|w| !w.is_empty());
    (words.next()? == b"program").then_some(())?;
    let path = words.next()?;
    words.next().is_none().then_some(path)
}

/// A1: a proposal to run the program at `path`, whose content the kernel read, as process `pid`
/// (`by`) could: `size` bytes with SHA-256 `sha`. Why is the second line of `bytes`.
pub fn propose_program(
    bytes: &[u8],
    path: &[u8],
    sha: [u8; 32],
    size: u64,
    pid: u64,
    by: &str,
) -> Result<Vec<u8>, i64> {
    let all = core::str::from_utf8(bytes).map_err(|_| -EINVAL)?;
    let why = all.splitn(3, '\n').nth(1).unwrap_or("").trim();
    if why.is_empty() || why.len() > WHY_MOST {
        return Err(-EINVAL);
    }
    let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
    let text = format!("path {}\nsize {size}\nsha256 {hex}", String::from_utf8_lossy(path));
    without_interrupts(|| {
        let list = proposals();
        if list.len() >= MOST {
            return Err(-ENOSPC);
        }
        let p = Proposal {
            id: list.len() as u32 + 1,
            kind: Kind::Program,
            target: 0,
            why: why.to_string(),
            text,
            by: by.to_string(),
            pid,
            state: State::Pending,
            decided_ms: 0,
            program: Some(sha),
        };
        kprintln!("HELIX-PERSON: proposal {} ({}) by {} (process {pid}), pending: {}", p.id, title(&p), by, p.why);
        let said = block(&p);
        list.push(p);
        if OPEN.load(Ordering::Relaxed) {
            draw();
        }
        Ok(said.into_bytes())
    })
}

fn title(p: &Proposal) -> String {
    if p.kind.on_task() || p.kind == Kind::Install {
        format!("{} {}", p.kind.name(), p.target)
    } else if p.kind == Kind::Network {
        format!("network {}", if p.target == 1 { "on" } else { "off" })
    } else {
        p.kind.name().to_string()
    }
}

fn state_word(s: &State) -> String {
    match s {
        State::Pending => "pending".to_string(),
        State::Approved => "approved".to_string(),
        State::Rejected => "rejected".to_string(),
        State::Failed(why) => format!("failed: {why}"),
    }
}

/// A proposal, as /dev/helix/proposals says it: a line each thing, then "end".
fn block(p: &Proposal) -> String {
    let mut out =
        format!("proposal {} {} {}\nby {} {}\nwhy {}\n", p.id, title(p), state_word(&p.state), p.by, p.pid, p.why);
    for line in p.text.lines() {
        out += &format!("text {line}\n");
    }
    if p.state != State::Pending {
        out += &format!("decided {} by {WHO}\n", p.decided_ms);
    }
    out + "end\n"
}

/// Every proposal, the oldest first, as reading /dev/helix/proposals says them.
pub fn listing() -> Vec<u8> {
    without_interrupts(|| proposals().iter().map(block).collect::<String>().into_bytes())
}

/// How many times the console has closed, and when it last opened and closed (milliseconds
/// since the kernel started, as CLOCK_MONOTONIC says them to Linux programs).
pub fn sessions() -> (u64, u64, u64) {
    (SESSIONS.load(Ordering::Relaxed), OPENED_MS.load(Ordering::Relaxed), CLOSED_MS.load(Ordering::Relaxed))
}

/// Each proposal's state, by its number.
pub fn states() -> Vec<(u32, State)> {
    without_interrupts(|| proposals().iter().map(|p| (p.id, p.state.clone())).collect())
}

/// Whether the person's console is open: then every key goes to it (input.rs). In line, on the
/// way of every input event.
#[inline(always)]
pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Ctrl+Alt+H on a keyboard: the console opens, and no Linux program runs until it closes.
pub fn open() {
    if OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    sched::PERSON.store(true, Ordering::Relaxed);
    OPENED_MS.store(now_ms(), Ordering::Relaxed);
    without_interrupts(|| unsafe { *SHOWING.get() = first_pending(0).unwrap_or(0) });
    kprintln!("HELIX-PERSON: the console is open; no program runs while it is");
    draw();
}

/// A key pressed while the console is open: A approves what it shows, R rejects it, N shows the
/// next, Esc closes. True if it closed.
pub fn key(code: u16) -> bool {
    // I1: only an A right after the warning approves erasing a disk that is not empty.
    if code != KEY_A {
        AGAIN.store(0, Ordering::Relaxed);
    }
    match code {
        KEY_A => decide(true),
        KEY_R => decide(false),
        KEY_N => without_interrupts(|| {
            let at = unsafe { *SHOWING.get() };
            unsafe { *SHOWING.get() = first_pending(at + 1).or_else(|| first_pending(0)).unwrap_or(0) };
        }),
        KEY_ESC => {
            screen::console_close();
            CLOSED_MS.store(now_ms(), Ordering::Relaxed);
            SESSIONS.fetch_add(1, Ordering::Relaxed);
            OPEN.store(false, Ordering::Relaxed);
            sched::PERSON.store(false, Ordering::Relaxed);
            kprintln!("HELIX-PERSON: the console is closed; programs run again");
            return true;
        }
        _ => return false,
    }
    draw();
    false
}

/// The first pending proposal from place `from` on.
fn first_pending(from: usize) -> Option<usize> {
    proposals().iter().enumerate().skip(from).find(|(_, p)| p.state == State::Pending).map(|(i, _)| i)
}

/// The person approves (or rejects) what the console shows: it is done, and the console goes on
/// to the next one pending.
fn decide(approve: bool) {
    without_interrupts(|| {
        let at = unsafe { *SHOWING.get() };
        let Some(p) = proposals().get_mut(at).filter(|p| p.state == State::Pending) else { return };
        // I1: a disk that is not empty is erased only with A twice: the first shows the warning.
        if approve && p.kind == Kind::Install && !p.text.ends_with("has empty") && AGAIN.load(Ordering::Relaxed) != p.id
        {
            AGAIN.store(p.id, Ordering::Relaxed);
            kprintln!("HELIX-PERSON: proposal {} ({}): the disk is not empty; A again to erase it", p.id, title(p));
            return;
        }
        AGAIN.store(0, Ordering::Relaxed);
        p.state = if approve { carry_out(p) } else { State::Rejected };
        p.decided_ms = now_ms();
        kprintln!("HELIX-PERSON: proposal {} ({}) {} by {WHO}", p.id, title(p), state_word(&p.state));
        unsafe { *SHOWING.get() = first_pending(at + 1).or_else(|| first_pending(0)).unwrap_or(at) };
    })
}

/// Does what an approved proposal says.
fn carry_out(p: &Proposal) -> State {
    match p.kind {
        Kind::Law => match immune::set_law(&p.text) {
            Ok(rules) => {
                kprintln!("HELIX-PERSON: the law is now proposal {}'s, {rules} rule(s)", p.id);
                State::Approved
            }
            Err(why) => State::Failed(why.to_string()),
        },
        Kind::Isolate | Kind::Release if !sched::running(p.target) => {
            State::Failed("the task is not there".to_string())
        }
        Kind::Isolate => {
            immune::isolate(p.target);
            State::Approved
        }
        Kind::Release => {
            immune::release(p.target, &HumanAuthorization::from_person(WHO, p.why.clone()));
            State::Approved
        }
        // Noted: nothing in the kernel changes them yet.
        Kind::Profile | Kind::Other => State::Approved,
        // R1: the network's thread does it, and remembers it.
        Kind::Network => {
            crate::net::want(p.target == 1);
            State::Approved
        }
        // A1: its SHA-256, in the list of what may run.
        Kind::Program => match p.program {
            Some(sha) => {
                crate::approvals::approve(sha);
                State::Approved
            }
            None => State::Failed("no SHA-256".to_string()),
        },
        // I1: that process, and no other, may write that disk whole.
        Kind::Install if crate::disks::allow(p.target as usize, p.pid) => State::Approved,
        Kind::Install => State::Failed("the disk is not there, or the system uses it".to_string()),
    }
}

/// What it would change: the law's rules that go and those that come; the task and how it is.
fn change(p: &Proposal) -> Vec<String> {
    match p.kind {
        Kind::Law => {
            let now = immune::law_rules();
            let new: Vec<String> = Policy::parse(&p.text, "/")
                .map(|l| l.rules().iter().map(|r| r.text.clone()).collect())
                .unwrap_or_default();
            let mut out = alloc::vec![format!("The law would go from {} rule(s) to {}:", now.len(), new.len())];
            out.extend(now.iter().filter(|r| !new.contains(r)).map(|r| format!("  - {r}")));
            out.extend(new.iter().filter(|r| !now.contains(r)).map(|r| format!("  + {r}")));
            if out.len() == 1 {
                out.push("  (the same rules)".to_string());
            }
            out
        }
        Kind::Isolate | Kind::Release => {
            let task = sched::tasks().into_iter().find(|t| t.id == p.target);
            let how = match &task {
                Some(t) if t.frozen => "isolated",
                Some(t) if t.limited => "limited",
                Some(_) => "running",
                None => "not there",
            };
            alloc::vec![format!(
                "Task {} ({}): {how}; the immune system has it at {:?}.",
                p.target,
                task.map_or("?", |t| t.name),
                immune::level(p.target)
            )]
        }
        Kind::Profile | Kind::Other => p.text.lines().map(|l| format!("  {l}")).collect(),
        Kind::Network if p.target == 1 => alloc::vec![
            "The network would be on: DHCP asks for an address, and programs may reach the network.".to_string(),
            "It stays on in the next boots, until it is turned off.".to_string(),
        ],
        Kind::Network => {
            alloc::vec!["The network would be off: nothing more is sent, and the address goes.".to_string()]
        }
        Kind::Program => {
            let mut out = alloc::vec!["This program could run, with the seal: this content, and no other.".to_string()];
            out.extend(p.text.lines().map(|l| format!("  {l}")));
            out
        }
        Kind::Install => install_change(p),
    }
}

/// I1: what installing on the disk would do: which disk (its model and size, as the kernel knows
/// them), that everything on it goes, and, if it is not empty, the warning and A again.
fn install_change(p: &Proposal) -> Vec<String> {
    let field = |name: &str| {
        p.text.lines().find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string())).unwrap_or_default()
    };
    let bytes: u64 = field("size ").trim_end_matches(" bytes").parse().unwrap_or(0);
    let size = if bytes >= 1 << 30 {
        format!("{}.{} GiB", bytes >> 30, (bytes % (1 << 30)) * 10 >> 30)
    } else {
        format!("{} MiB", bytes >> 20)
    };
    let found = field("has ");
    let mut out = alloc::vec![
        format!("Helix would be installed on disk {}: {}, {size} ({bytes} bytes).", p.target, field("model ")),
        "Its partition table, the boot partition, the sealed system and an empty data volume".to_string(),
        "are written over the whole disk: nothing that is on it now stays.".to_string(),
    ];
    if found == "empty" {
        out.push("The disk is empty: it has no partition table.".to_string());
    } else {
        out.push(format!("!! THE DISK IS NOT EMPTY (it has: {found}). EVERYTHING ON IT WOULD BE ERASED. !!"));
        if AGAIN.load(Ordering::Relaxed) == p.id {
            out.push("Press A AGAIN to erase it and install. R rejects, Esc leaves.".to_string());
        } else {
            out.push("A asks you once more before erasing it.".to_string());
        }
    }
    out
}

/// `line`, cut into pieces of `columns` letters.
fn wrap(line: &str, columns: usize, out: &mut Vec<String>) {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        out.push(String::new());
    }
    for piece in chars.chunks(columns.max(1)) {
        out.push(piece.iter().collect());
    }
}

/// Draws the console as it is now, and says it on the serial port.
fn draw() {
    let columns = screen::console_columns().max(40);
    let mut said = alloc::vec![
        "HELIX - the person's console. No program runs while it is open, and only you see it.".to_string(),
        String::new(),
    ];
    without_interrupts(|| {
        let list = proposals();
        let pending = list.iter().filter(|p| p.state == State::Pending).count();
        let at = unsafe { *SHOWING.get() };
        match list.get(at).filter(|p| p.state == State::Pending) {
            None => {
                said.push("No proposal waits for you.".to_string());
                said.push(String::new());
                said.push("[Esc] leave".to_string());
            }
            Some(p) => {
                said.push(format!("Proposal {} ({pending} pending): {}", p.id, title(p)));
                said.push(format!("By: {}, process {}", p.by, p.pid));
                said.push(format!("Why: {}", p.why));
                said.extend(change(p));
                said.push(String::new());
                said.push("[A] approve   [R] reject   [N] next   [Esc] leave".to_string());
            }
        }
    });
    let mut lines = Vec::new();
    for line in &said {
        wrap(line, columns, &mut lines);
    }
    for line in &lines {
        kprintln!("HELIX-PERSON: | {line}");
    }
    screen::console(&lines);
}
