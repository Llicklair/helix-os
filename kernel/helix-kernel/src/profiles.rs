//! Mejora 10 (docs/nucleo.md): profiles of what each program may do, as macOS's sandbox. The
//! sealed disk says them in /etc/helix/profiles (kernel/profiles.txt): a program's path, and
//! below it, indented, one permission a line (`read`, `write`, `exec` or `connect`, and a
//! path). Whatever a profile does not let, it denies.
//!
//! - The kernel reads the file before the first program of the disk starts, and applies a
//!   program's profile when it loads it (`on_exec`): from then on its process, and all that
//!   comes from it (fork, clone, execve), carry it. A program with a profile of its own adds
//!   it: what each act needs, every profile has to let. Nothing takes a profile away.
//! - What a process may do is its confinement: what all its profiles let (`meet`). The file
//!   server is given each one with a number (CONFINE), and every request of the process goes
//!   with it: fs looks at the very path it reaches, its links followed (fs/confine.rs).
//!   Running a program, and signals, the kernel looks at here.
//! - A file that does not parse applies to nobody by halves: no program it names starts.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::Global;
use crate::sched;
use crate::storage::{self, protocol};

/// Where the sealed disk says them.
pub const PATH: &str = "/etc/helix/profiles";

/// One program's profile: the places each permission names.
pub struct Profile {
    program: Vec<u8>,
    read: Vec<Vec<u8>>,
    write: Vec<Vec<u8>>,
    exec: Vec<Vec<u8>>,
    connect: Vec<Vec<u8>>,
}

/// What a process may do: its number for the file server, the programs whose profiles it
/// carries (sorted), and what they all let, each list sorted (read counts what write does).
pub struct Confinement {
    pub id: u16,
    programs: Vec<Vec<u8>>,
    read: Vec<Vec<u8>>,
    write: Vec<Vec<u8>>,
    exec: Vec<Vec<u8>>,
    connect: Vec<Vec<u8>>,
}

impl Confinement {
    fn same(&self, other: &Confinement) -> bool {
        self.programs == other.programs
            && self.read == other.read
            && self.write == other.write
            && self.exec == other.exec
            && self.connect == other.connect
    }

    /// Whose profiles these are, for what is told.
    fn whose(&self) -> String {
        let names: Vec<&str> = self.programs.iter().map(|p| core::str::from_utf8(p).unwrap_or("?")).collect();
        names.join(", ")
    }
}

enum Table {
    /// Not read yet.
    Unread,
    Loaded(Vec<Profile>),
    /// It does not parse: the programs it names, which do not start.
    Broken(Vec<Vec<u8>>),
}

static TABLE: Global<Table> = Global::new(Table::Unread);
/// Every confinement given to the file server, by number less 1: one is given again only
/// for what none of them already is.
static GIVEN: Global<Vec<Rc<Confinement>>> = Global::new(Vec::new());
/// One kernel thread at a time reads the file and gives confinements.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Acts a profile denied, told on the serial port.
pub static DENIED: AtomicU64 = AtomicU64::new(0);

/// Whether `path` (absolute) is one of `places` or below one.
fn covers(places: &[Vec<u8>], path: &[u8]) -> bool {
    places
        .iter()
        .any(|p| path.starts_with(p) && (path.len() == p.len() || p.as_slice() == b"/" || path[p.len()] == b'/'))
}

/// What both lists let: the places of each that the other covers.
fn meet(a: &[Vec<u8>], b: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = a.iter().filter(|x| covers(b, x)).cloned().collect();
    out.extend(b.iter().filter(|y| covers(a, y)).cloned());
    out.sort();
    out.dedup();
    out
}

/// A path as profiles name it: absolute, with no ending "/" (but "/"), and no "." or ".." or
/// empty part, as the file server says paths.
fn place(word: &str) -> Option<Vec<u8>> {
    let b = word.as_bytes();
    if b.first() != Some(&b'/') {
        return None;
    }
    if b == b"/" {
        return Some(b.to_vec());
    }
    let parts_ok = b[1..].split(|&c| c == b'/').all(|p| !p.is_empty() && p != b"." && p != b"..");
    parts_ok.then(|| b.to_vec())
}

/// The profiles of `text`, or why not, with the programs it names.
fn parse(text: &str) -> Result<Vec<Profile>, (String, Vec<Vec<u8>>)> {
    let mut out: Vec<Profile> = Vec::new();
    let mut why = None;
    let mut named = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let bad = |what: &str| alloc::format!("line {}: {what}", i + 1);
        if !line.starts_with([' ', '\t']) {
            match place(line) {
                Some(program) if out.iter().any(|p| p.program == program) => {
                    why.get_or_insert(bad("a program with two profiles"));
                }
                Some(program) => {
                    named.push(program.clone());
                    out.push(Profile {
                        program,
                        read: Vec::new(),
                        write: Vec::new(),
                        exec: Vec::new(),
                        connect: Vec::new(),
                    });
                }
                None => {
                    why.get_or_insert(bad("a program is an absolute path"));
                }
            }
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(profile) = out.last_mut() else {
            why.get_or_insert(bad("a permission before any program"));
            continue;
        };
        let (kind, path) = match words.as_slice() {
            [kind, path] => (*kind, place(path)),
            _ => {
                why.get_or_insert(bad("expected `read`, `write`, `exec` or `connect`, and a path"));
                continue;
            }
        };
        let Some(path) = path else {
            why.get_or_insert(bad("a place is an absolute path, with no `.`, `..` or ending `/`"));
            continue;
        };
        match kind {
            "read" => profile.read.push(path),
            "write" => profile.write.push(path),
            "exec" => profile.exec.push(path),
            "connect" => profile.connect.push(path),
            _ => {
                why.get_or_insert(bad("expected `read`, `write`, `exec` or `connect`"));
            }
        }
    }
    match why {
        Some(why) => Err((why, named)),
        None => Ok(out),
    }
}

/// From now on, the profiles of `text` (the boot test sets some of its own, as it does the
/// law): how many, or why not, and then none of the programs it names starts.
pub fn set(text: &str) -> Result<usize, String> {
    let table = parse(text);
    let result = table.as_ref().map(Vec::len).map_err(|(why, _)| why.clone());
    let table = match table {
        Ok(profiles) => Table::Loaded(profiles),
        Err((_, named)) => Table::Broken(named),
    };
    crate::arch::without_interrupts(|| unsafe { *TABLE.get() = table });
    result
}

/// The programs with a profile now (a file that does not parse: none).
pub fn programs() -> Vec<Vec<u8>> {
    crate::arch::without_interrupts(|| match unsafe { &*TABLE.get() } {
        Table::Loaded(profiles) => profiles.iter().map(|p| p.program.clone()).collect(),
        _ => Vec::new(),
    })
}

fn request(op: u8, handle: u64, position: u64, length: u64) -> protocol::Request {
    protocol::Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 }
}

/// The file's text from the disk, through the file server's slot (not the pages the kernel
/// keeps of programs): None if it is not there.
fn read_text() -> Result<Option<String>, &'static str> {
    let (handle, slot) = storage::call(request(protocol::op::OPEN, 0, 0, 0), Some(PATH.as_bytes()))?;
    storage::free(slot);
    if handle == protocol::error::NOT_FOUND {
        return Ok(None);
    }
    if handle < 0 {
        return Err("it cannot be opened");
    }
    let wanted = protocol::SLOT_DATA as u64;
    let read = storage::call(request(protocol::op::READ_AT, handle as u64, 0, wanted), None);
    let text = read.map(|(n, slot)| {
        let mut bytes = alloc::vec![0u8; n.max(0) as usize];
        storage::data(slot, 0, &mut bytes);
        storage::free(slot);
        (n, bytes)
    });
    if let Ok((_, slot)) = storage::call(request(protocol::op::CLOSE, handle as u64, 0, 0), None) {
        storage::free(slot);
    }
    let (n, bytes) = text?;
    if n < 0 || n as u64 >= wanted {
        return Err("it cannot be read whole");
    }
    String::from_utf8(bytes).map(Some).map_err(|_| "it is not UTF-8")
}

/// Reads the file the first time a program of the disk starts, and says what it read.
fn ensure_read() {
    if !matches!(unsafe { &*TABLE.get() }, Table::Unread) {
        return;
    }
    match read_text() {
        Ok(None) => {
            kprintln!("HELIX-KERNEL: profiles: none ({PATH} is not on the disk)");
            let _ = set("");
        }
        Ok(Some(text)) => match set(&text) {
            Ok(n) => {
                let names: Vec<String> =
                    programs().iter().map(|p| String::from(core::str::from_utf8(p).unwrap_or("?"))).collect();
                kprintln!("HELIX-KERNEL: profiles: {n} read from {PATH}: {}", names.join(", "));
            }
            Err(why) => kprintln!("HELIX-KERNEL: profiles: {PATH} does not parse ({why}): no program it names starts"),
        },
        Err(why) => {
            kprintln!("HELIX-KERNEL: profiles: {PATH}: {why}: no program with a profile starts");
            crate::arch::without_interrupts(|| unsafe { *TABLE.get() = Table::Broken(Vec::new()) });
        }
    }
}

/// The confinement a process under `now` has once `runs` (the files that run, their links
/// followed) start in it, or why it may not run them. From a kernel thread.
pub fn on_exec(now: Option<&Rc<Confinement>>, runs: &[Vec<u8>]) -> Result<Option<Rc<Confinement>>, &'static str> {
    while BUSY.swap(true, Ordering::Acquire) {
        sched::sleep(1);
    }
    let result = on_exec_alone(now, runs);
    BUSY.store(false, Ordering::Release);
    result
}

fn on_exec_alone(now: Option<&Rc<Confinement>>, runs: &[Vec<u8>]) -> Result<Option<Rc<Confinement>>, &'static str> {
    ensure_read();
    let text = |p: &[u8]| String::from(core::str::from_utf8(p).unwrap_or("?"));
    if let Some(c) = now
        && let Some(r) = runs.iter().find(|r| !covers(&c.exec, r))
    {
        DENIED.fetch_add(1, Ordering::Relaxed);
        kprintln!("HELIX-KERNEL: profile: running {} DENIED by the profile of {}", text(r), c.whose());
        return Err("its profile does not let it run that");
    }
    let table = unsafe { &*TABLE.get() };
    let theirs: Vec<&Profile> = match table {
        Table::Loaded(profiles) => runs.iter().filter_map(|r| profiles.iter().find(|p| &p.program == r)).collect(),
        Table::Broken(named) => {
            if let Some(r) = runs.iter().find(|r| named.contains(r)) {
                kprintln!("HELIX-KERNEL: profile: {} not started: {PATH} does not parse", text(r));
                return Err("its profile does not parse");
            }
            Vec::new()
        }
        Table::Unread => Vec::new(),
    };
    let new: Vec<&Profile> =
        theirs.into_iter().filter(|p| now.is_none_or(|c| !c.programs.contains(&p.program))).collect();
    if new.is_empty() {
        return Ok(now.cloned());
    }
    // What it carries, and each new profile, all at once.
    let mut c = match now {
        Some(c) => Confinement {
            id: 0,
            programs: c.programs.clone(),
            read: c.read.clone(),
            write: c.write.clone(),
            exec: c.exec.clone(),
            connect: c.connect.clone(),
        },
        None => {
            let first = new[0];
            let mut read: Vec<Vec<u8>> = first.read.iter().chain(&first.write).cloned().collect();
            read.sort();
            read.dedup();
            let sorted = |l: &[Vec<u8>]| {
                let mut l = l.to_vec();
                l.sort();
                l.dedup();
                l
            };
            Confinement {
                id: 0,
                programs: Vec::new(),
                read,
                write: sorted(&first.write),
                exec: sorted(&first.exec),
                connect: sorted(&first.connect),
            }
        }
    };
    for p in &new {
        let read: Vec<Vec<u8>> = p.read.iter().chain(&p.write).cloned().collect();
        c.read = meet(&c.read, &read);
        c.write = meet(&c.write, &p.write);
        c.exec = meet(&c.exec, &p.exec);
        c.connect = meet(&c.connect, &p.connect);
        c.programs.push(p.program.clone());
    }
    c.programs.sort();
    let given = unsafe { &mut *GIVEN.get() };
    if let Some(same) = given.iter().find(|g| g.same(&c)) {
        return Ok(Some(same.clone()));
    }
    // A new one, for the file server.
    if given.len() >= u16::MAX as usize {
        return Err("too many confinements");
    }
    c.id = given.len() as u16 + 1;
    let mut lines = Vec::new();
    for (kind, places) in [(b'r', &c.read), (b'w', &c.write), (b'c', &c.connect)] {
        for place in places.iter() {
            lines.extend_from_slice(&[kind, b' ']);
            lines.extend_from_slice(place);
            lines.push(b'\n');
        }
    }
    let asked = request(protocol::op::CONFINE, c.id as u64, 0, lines.len() as u64);
    match storage::call_with(asked, None, &lines) {
        Ok((0, slot)) => storage::free(slot),
        Ok((_, slot)) => {
            storage::free(slot);
            return Err("the file server did not take its confinement");
        }
        Err(why) => return Err(why),
    }
    let c = Rc::new(c);
    given.push(c.clone());
    Ok(Some(c))
}

/// What a request of op `op` (with `position`) did, said for what is told.
fn verb(op: u8, position: u64) -> &'static str {
    match op {
        protocol::op::LOOK_UP if position & protocol::TO_CONNECT != 0 => "connecting to",
        protocol::op::OPEN | protocol::op::LOOK_UP | protocol::op::READLINK => "reading",
        _ => "changing",
    }
}

/// The file server said a request of the running process was outside its confinement:
/// told on the serial port, and counted.
pub fn denied(c: Option<&Rc<Confinement>>, op: u8, position: u64, path: Option<&[u8]>) {
    DENIED.fetch_add(1, Ordering::Relaxed);
    let path: String = path.map_or(String::new(), |p| {
        p.split(|&b| b == 0).map(|part| core::str::from_utf8(part).unwrap_or("?")).collect::<Vec<_>>().join(" -> ")
    });
    let whose = c.map_or(String::from("?"), |c| c.whose());
    kprintln!(
        "HELIX-KERNEL: profile: `{}` {} {path} DENIED by the profile of {whose}",
        sched::current_task().1,
        verb(op, position)
    );
}

/// A connection to a name of the abstract namespace, denied: no profile names one.
pub fn denied_abstract(c: Option<&Rc<Confinement>>, name: &[u8]) {
    DENIED.fetch_add(1, Ordering::Relaxed);
    let whose = c.map_or(String::from("?"), |c| c.whose());
    kprintln!(
        "HELIX-KERNEL: profile: `{}` connecting to the abstract name {:?} DENIED by the profile of {whose}",
        sched::current_task().1,
        String::from_utf8_lossy(name)
    );
}

/// Whether a process under `from` may send signal `sig` to process `pid`, under `to`: with
/// profiles, only to one that carries them all. A denial is told.
pub fn may_signal(from: Option<&Rc<Confinement>>, to: Option<&Rc<Confinement>>, pid: u64, sig: u64) -> bool {
    let Some(from) = from else { return true };
    let carries = to.is_some_and(|to| from.programs.iter().all(|p| to.programs.contains(p)));
    if !carries {
        DENIED.fetch_add(1, Ordering::Relaxed);
        kprintln!(
            "HELIX-KERNEL: profile: `{}` sending signal {sig} to process {pid} DENIED by the profile of {}",
            sched::current_task().1,
            from.whose()
        );
    }
    carries
}
