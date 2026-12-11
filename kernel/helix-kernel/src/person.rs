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
const EEXIST: i64 = 17;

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
    /// ampliacion.md, S2: `clock sync on` (target 1) or `off` (0), the network may put the clock in
    /// time (clock.rs).
    Clock,
    /// ampliacion.md, U2: a new account (its name and full name in the text), whose password the
    /// person types at this console when approving it (accounts.rs).
    Account,
    /// ampliacion.md, I1: Hélix installed on disk `target` (disks.rs), by the process proposing.
    Install,
    /// ampliacion.md, A3: a whole package that user `target` installs: every program and library
    /// of it (and of what it brings), by their SHA-256, approved at once (approvals.rs).
    Package,
    /// ampliacion.md, A3: user `target` removed a package: its approvals go, at once. Taking away
    /// needs no person (R3 asks one only to relax), and the listing keeps it said.
    Forget,
    /// Hito N19: Hélix updated from disk `target` (disks.rs), by the process proposing: it reads
    /// that disk, and writes the slot not in use, its kernel and the slots' state (slots.rs).
    Update,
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
            Kind::Clock => "clock",
            Kind::Account => "account",
            Kind::Install => "install",
            Kind::Package => "package",
            Kind::Forget => "forget",
            Kind::Update => "update",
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
            Kind::Clock,
            Kind::Account,
            Kind::Install,
            Kind::Package,
            Kind::Forget,
            Kind::Update,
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
    // A1's programs and A3's packages and forgetting have their own ways in (linux.rs).
    let kind = words
        .next()
        .and_then(Kind::parse)
        .filter(|&k| !matches!(k, Kind::Program | Kind::Package | Kind::Forget))
        .ok_or(-EINVAL)?;
    // U2: `account NAME FULL NAME...`; what it is goes in the text, which it does not take.
    let account = if kind == Kind::Account { Some(account_text(&mut words)?) } else { None };
    let text = account.as_deref().unwrap_or(text);
    let target = match (kind.on_task(), words.next()) {
        (true, Some(n)) => n.parse::<u64>().map_err(|_| -EINVAL)?,
        // R1: `network on` or `network off`.
        (false, Some("on")) if kind == Kind::Network => 1,
        (false, Some("off")) if kind == Kind::Network => 0,
        // S2: `clock sync on` or `clock sync off`.
        (false, Some("sync")) if kind == Kind::Clock => match words.next() {
            Some("on") => 1,
            Some("off") => 0,
            _ => return Err(-EINVAL),
        },
        // I1: `install N`; N19: `update N`.
        (false, Some(n)) if matches!(kind, Kind::Install | Kind::Update) => n.parse::<u64>().map_err(|_| -EINVAL)?,
        (false, None) if !matches!(kind, Kind::Network | Kind::Clock | Kind::Install | Kind::Update) => 0,
        _ => return Err(-EINVAL),
    };
    if words.next().is_some() || why.is_empty() || why.len() > WHY_MOST || text.len() > TEXT_MOST {
        return Err(-EINVAL);
    }
    // I1: what the kernel knows of the disk, not what the writer says: a free one, or nothing.
    let disk_text;
    let text = if matches!(kind, Kind::Install | Kind::Update) {
        let Some((model, bytes, found, true)) = crate::disks::describe(target as usize) else { return Err(-EINVAL) };
        // N19: an update is of a system with two slots, into the one not in use. Which version the
        // disk brings is read only once approved (nobody reads it before): it has to be newer than
        // the one that runs, which helix-update checks before it writes anything.
        if kind == Kind::Update && crate::slots::free_part().is_none() {
            return Err(-EINVAL);
        }
        disk_text = if kind == Kind::Update && crate::slots::rescue() {
            // N21: the rescue's, into the slot it said.
            let into = crate::slots::describe().lines().find_map(|l| l.strip_prefix("into ").map(String::from));
            format!(
                "disk {target}\nmodel {model}\nsize {bytes} bytes\nthe rescue, into slot {}",
                into.unwrap_or_default()
            )
        } else if kind == Kind::Update {
            format!("disk {target}\nmodel {model}\nsize {bytes} bytes")
        } else {
            format!("disk {target}\nmodel {model}\nsize {bytes} bytes\nhas {found}")
        };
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
    if kind == Kind::Account && crate::accounts::exists(account_field(text, "name ").as_bytes()) {
        return Err(-EEXIST);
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

/// U2: the rest of `account NAME FULL NAME...` (after its kind), checked: its text, `name NAME`
/// and `full FULL NAME` on two lines; EINVAL if the name or the full name will not do.
fn account_text<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<String, i64> {
    let name = words.next().ok_or(-EINVAL)?;
    let full = words.by_ref().collect::<Vec<_>>().join(" ");
    if !crate::accounts_text::valid_name(name.as_bytes()) || !crate::accounts_text::valid_full_name(full.as_bytes()) {
        return Err(-EINVAL);
    }
    Ok(format!("name {name}\nfull {full}"))
}

/// A field of an account proposal's text (`name ` or `full `).
fn account_field<'a>(text: &'a str, field: &str) -> &'a str {
    text.lines().find_map(|l| l.strip_prefix(field)).unwrap_or("")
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

/// A3: the most a package's text says, and the most files it has.
const PACKAGE_TEXT_MOST: usize = 64 * 1024;
const PACKAGE_FILES_MOST: usize = 512;

/// A3: whether `s` is a Debian package's name (Debian Policy 5.6.1).
fn package_name(s: &str) -> bool {
    s.len() >= 2
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+-.".contains(&c))
}

/// A3: whether `s` is a version as Debian writes them (Debian Policy 5.6.12).
fn package_version(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-~:".contains(&c))
}

/// A3: if what is written to /dev/helix/proposals proposes a package, the path of each of its
/// files (the lines `file <package> <path>`), for the kernel to read first (linux.rs).
pub fn package_paths(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let text = core::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    lines.next()?.strip_prefix("package ")?;
    Some(
        lines
            .skip(1)
            .filter_map(|l| l.strip_prefix("file "))
            .filter_map(|rest| rest.split_once(' ').map(|(_, path)| path.as_bytes().to_vec()))
            .collect(),
    )
}

/// A3: a proposal of a whole package, `package <name> <version>`, by process `pid` (`by`) of user
/// `uid`, each of whose files the kernel read as that process could (`hashed`, in the order of
/// the `file` lines). Its text: `name`, `version`, then helix-get's `from` and `with` lines as they
/// came, and each `file <package> <size> <sha256> <path>` as the kernel found it. EINVAL if it is
/// not one; a file that could not be read is its error.
pub fn propose_package(
    bytes: &[u8],
    hashed: &[crate::approvals::Hashed],
    pid: u64,
    uid: u32,
    by: &str,
) -> Result<Vec<u8>, i64> {
    let all = core::str::from_utf8(bytes).map_err(|_| -EINVAL)?;
    let mut lines = all.lines();
    let head = lines.next().unwrap_or("");
    let why = lines.next().unwrap_or("").trim();
    let words: Vec<&str> = head.split_whitespace().collect();
    let (name, version) = match words.as_slice() {
        ["package", n, v] if package_name(n) && package_version(v) => (*n, *v),
        _ => return Err(-EINVAL),
    };
    if why.is_empty() || why.len() > WHY_MOST {
        return Err(-EINVAL);
    }
    let mut text = format!("name {name}\nversion {version}\n");
    let mut files = 0;
    for line in lines.filter(|l| !l.is_empty()) {
        if line.starts_with("from ") {
            text += line;
        } else if let Some(with) = line.strip_prefix("with ") {
            match with.split_whitespace().collect::<Vec<_>>().as_slice() {
                [n, v] if package_name(n) && package_version(v) => text += line,
                _ => return Err(-EINVAL),
            }
        } else if let Some(rest) = line.strip_prefix("file ") {
            let Some((package, path)) = rest.split_once(' ') else { return Err(-EINVAL) };
            if !package_name(package) || !path.starts_with('/') {
                return Err(-EINVAL);
            }
            let (sha, size) = (*hashed.get(files).ok_or(-EINVAL)?)?;
            let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
            text += &format!("file {package} {size} {hex} {path}");
            files += 1;
        } else {
            return Err(-EINVAL);
        }
        text.push('\n');
    }
    if files != hashed.len() || files > PACKAGE_FILES_MOST || text.len() > PACKAGE_TEXT_MOST {
        return Err(-EINVAL);
    }
    without_interrupts(|| {
        let list = proposals();
        if list.len() >= MOST {
            return Err(-ENOSPC);
        }
        let p = Proposal {
            id: list.len() as u32 + 1,
            kind: Kind::Package,
            target: uid as u64,
            why: why.to_string(),
            text: text.trim_end().to_string(),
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

/// A3: `forget <name>`, by process `pid` (`by`) of user `uid`: that user's package's approvals go,
/// at once (taking away needs no person), and the listing says so; or EINVAL if it is not one.
pub fn forget(bytes: &[u8], pid: u64, uid: u32, by: &str) -> Option<Result<Vec<u8>, i64>> {
    let all = core::str::from_utf8(bytes).ok()?;
    let mut lines = all.lines();
    let name = lines.next()?.strip_prefix("forget ")?.trim();
    let why = lines.next().unwrap_or("").trim();
    if !package_name(name) || why.is_empty() || why.len() > WHY_MOST {
        return Some(Err(-EINVAL));
    }
    let n = crate::approvals::forget(uid, name);
    Some(without_interrupts(|| {
        let list = proposals();
        if list.len() >= MOST {
            return Err(-ENOSPC);
        }
        let p = Proposal {
            id: list.len() as u32 + 1,
            kind: Kind::Forget,
            target: uid as u64,
            why: why.to_string(),
            text: format!("name {name}\nforgot {n} approval(s) of user {uid}'s package {name}"),
            by: by.to_string(),
            pid,
            state: State::Approved,
            decided_ms: now_ms(),
            program: None,
        };
        kprintln!(
            "HELIX-PERSON: proposal {} ({}) by {} (process {pid}), done: {n} approval(s) forgotten",
            p.id,
            title(&p),
            by
        );
        let said = block(&p);
        list.push(p);
        Ok(said.into_bytes())
    }))
}

/// A field of a text (`name `, `version `...).
fn field<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines().find_map(|l| l.strip_prefix(name)).unwrap_or("")
}

fn title(p: &Proposal) -> String {
    if p.kind == Kind::Package {
        return format!("package {} {}", field(&p.text, "name "), field(&p.text, "version "));
    }
    if p.kind == Kind::Forget {
        return format!("forget {}", field(&p.text, "name "));
    }
    if p.kind.on_task() || matches!(p.kind, Kind::Install | Kind::Update) {
        format!("{} {}", p.kind.name(), p.target)
    } else if p.kind == Kind::Network {
        format!("network {}", if p.target == 1 { "on" } else { "off" })
    } else if p.kind == Kind::Clock {
        format!("clock sync {}", if p.target == 1 { "on" } else { "off" })
    } else if p.kind == Kind::Account {
        format!("account {}", account_field(&p.text, "name "))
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
        // A3: forgetting is the kernel's, at once.
        let who = if p.kind == Kind::Forget { "the kernel: taking away needs no person" } else { WHO };
        out += &format!("decided {} by {who}\n", p.decided_ms);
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

/// Whether the person approved, at their console, a proposal of task `pid` that licenses what
/// that task is doing: installing Hélix on a disk (I1) or installing a package (A3), the two
/// whose approval is permission for the task that proposed it to go on. The engine registers
/// what such a task does and takes no measure on it (immune.rs): the person already decided,
/// and R3 asks for a person only to relax a measure, never to add one. It does not touch the
/// law, which keeps blocking in the kernel. Task numbers are never reused (sched.rs,
/// `next_id`), so this holds for the task that proposed it and for no other.
pub fn vouched(pid: u64) -> bool {
    without_interrupts(|| {
        proposals().iter().any(|p| {
            p.pid == pid && p.state == State::Approved && matches!(p.kind, Kind::Install | Kind::Package | Kind::Update)
        })
    })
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
    without_interrupts(sched::person_holds); // mejora 13: and on the other CPUs, now
    OPENED_MS.store(now_ms(), Ordering::Relaxed);
    without_interrupts(|| unsafe { *SHOWING.get() = first_pending(0).unwrap_or(0) });
    kprintln!("HELIX-PERSON: the console is open; no program runs while it is");
    draw();
}

/// Any key event while the console is open (`value` 1 pressed, 2 repeated, 0 let go): while it
/// asks for a new account's password (U2), they all go there; otherwise `key` takes the presses.
/// True if it closed.
pub fn key_event(code: u16, value: i32) -> bool {
    if crate::accounts::entering() {
        crate::accounts::entry_key(code, value);
        return false;
    }
    value == 1 && key(code)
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
    let mut asks = None;
    without_interrupts(|| {
        let at = unsafe { *SHOWING.get() };
        let Some(p) = proposals().get_mut(at).filter(|p| p.state == State::Pending) else { return };
        // U2: an account is approved once its password is typed (accounts.rs settles it).
        if approve && p.kind == Kind::Account {
            asks =
                Some((p.id, account_field(&p.text, "name ").to_string(), account_field(&p.text, "full ").to_string()));
            return;
        }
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
    });
    if let Some((id, name, full)) = asks {
        kprintln!("HELIX-PERSON: proposal {id} (account {name}): its password, at the console");
        crate::accounts::begin_entry(id, name.as_bytes(), full.as_bytes());
    }
}

/// U2: proposal `id` is now `state` (an account approved with its password, or one that could not
/// be made); the console goes on to the next one pending.
pub fn settle(id: u32, state: State) {
    without_interrupts(|| {
        let list = proposals();
        let Some(at) = list.iter().position(|p| p.id == id) else { return };
        let p = &mut list[at];
        p.state = state;
        p.decided_ms = now_ms();
        kprintln!("HELIX-PERSON: proposal {} ({}) {} by {WHO}", p.id, title(p), state_word(&p.state));
        unsafe { *SHOWING.get() = first_pending(at + 1).or_else(|| first_pending(0)).unwrap_or(at) };
    });
    redraw();
}

/// The console drawn again as it is, if it is open (U2: after asking for a password).
pub fn redraw() {
    if OPEN.load(Ordering::Relaxed) && !crate::accounts::entering() {
        draw();
    }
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
        // U2: only with its password (`decide` asks for it): never here.
        Kind::Account => State::Failed("no password was typed".to_string()),
        // R1: the network's thread does it, and remembers it.
        Kind::Network => {
            crate::net::want(p.target == 1);
            State::Approved
        }
        // S2: from now on (clock.rs), and remembered.
        Kind::Clock => {
            crate::clock::want(p.target == 1);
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
        // N19: that process, and no other, may read that disk and write the slot not in use.
        Kind::Update if crate::disks::allow_update(p.target as usize, p.pid) => State::Approved,
        Kind::Update => State::Failed("the disk is not there, or this system has no slot to update".to_string()),
        // A3: every file's SHA-256, with its package and the user who installs it.
        Kind::Package => {
            let files = package_files(&p.text);
            let approved: Vec<([u8; 32], String)> = files.iter().map(|f| (f.3, f.0.to_string())).collect();
            crate::approvals::approve_package(p.target as u32, &approved);
            kprintln!("HELIX-PERSON: proposal {}: {} file(s) may run", p.id, approved.len());
            State::Approved
        }
        // Done when it was made: never pending.
        Kind::Forget => State::Approved,
    }
}

/// A3: a package proposal's files, as the kernel wrote them: (package, path, size, SHA-256).
fn package_files(text: &str) -> Vec<(&str, &str, u64, [u8; 32])> {
    let mut out = Vec::new();
    for rest in text.lines().filter_map(|l| l.strip_prefix("file ")) {
        let mut w = rest.splitn(4, ' ');
        let (Some(package), Some(size), Some(hex), Some(path)) = (w.next(), w.next(), w.next(), w.next()) else {
            continue;
        };
        let mut sha = [0u8; 32];
        if hex.len() != 64 {
            continue;
        }
        for (i, b) in sha.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0);
        }
        out.push((package, path, size.parse().unwrap_or(0), sha));
    }
    out
}

/// A3: what approving a package would do, for the console.
fn package_change(p: &Proposal) -> Vec<String> {
    let files = package_files(&p.text);
    let mut out = alloc::vec![
        format!(
            "Package {} {}, that user {} installs: {} program(s) and librar(ies) of it could run,",
            field(&p.text, "name "),
            field(&p.text, "version "),
            p.target,
            files.len()
        ),
        "with the seal: this content, and no other, for anyone who has it. Rejected, nothing of it stays.".to_string(),
    ];
    for l in p.text.lines() {
        if let Some(from) = l.strip_prefix("from ") {
            out.push(format!("helix-get says it comes from {from}"));
        } else if let Some(with) = l.strip_prefix("with ") {
            out.push(format!("It brings {with}."));
        }
    }
    const SHOWN: usize = 16;
    for (package, path, size, sha) in files.iter().take(SHOWN) {
        let hex: String = sha.iter().take(8).map(|b| format!("{b:02x}")).collect();
        out.push(format!("  {package}: {path} ({size} bytes, SHA-256 {hex}...)"));
    }
    if files.len() > SHOWN {
        out.push(format!("  ... and {} more (/dev/helix/proposals lists them all)", files.len() - SHOWN));
    }
    out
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
        Kind::Clock if p.target == 1 => alloc::vec![
            "The clock would be put in time by the network: helix-time asks a time server outside (SNTP),".to_string(),
            "every hour, and only while the network is on. It stays so in the next boots.".to_string(),
        ],
        Kind::Clock => {
            alloc::vec!["The clock would no longer be put in time by the network: nothing more is asked.".to_string()]
        }
        Kind::Account => alloc::vec![
            format!(
                "A new account would be made: {} ({}), with its own group and its home /home/{}, theirs.",
                account_field(&p.text, "name "),
                account_field(&p.text, "full "),
                account_field(&p.text, "name ")
            ),
            "If you approve it, you type its password here: no program sees it.".to_string(),
        ],
        Kind::Program => {
            let mut out = alloc::vec!["This program could run, with the seal: this content, and no other.".to_string()];
            out.extend(p.text.lines().map(|l| format!("  {l}")));
            out
        }
        Kind::Install => install_change(p),
        Kind::Update => update_change(p),
        Kind::Package => package_change(p),
        Kind::Forget => p.text.lines().map(|l| format!("  {l}")).collect(),
    }
}

/// N19: what updating from the disk would do: which disk, the version it brings, and into which
/// slot, the one in use untouched.
fn update_change(p: &Proposal) -> Vec<String> {
    let field = |name: &str| {
        p.text.lines().find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string())).unwrap_or_default()
    };
    let running = crate::slots::booted().map_or('-', crate::slots::protocol::letter);
    let into = crate::slots::booted().map_or('-', |s| crate::slots::protocol::letter(1 - s));
    alloc::vec![
        format!("Helix would be updated from disk {}: {}.", p.target, field("model ")),
        "What it brings is checked first: it has to be newer than the version that runs, and".to_string(),
        format!("whole; only then is it written into slot {into}, with 3 tries. Slot {running}, the one"),
        "running now, is not touched: if the new version does not come up well, the machine".to_string(),
        "goes back to this one by itself.".to_string(),
    ]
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
