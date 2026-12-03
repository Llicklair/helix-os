//! U2 (docs/ampliacion.md): passwords and new accounts, on the data volume. The accounts of the
//! sealed system (U1) are joined with those of /home/.helix/passwd, group and shadow, which only
//! the kernel reads and writes (user 0; the folder 0700), as accounts_text.rs says:
//!
//! - entering (login.rs) looks at what is joined;
//! - while the data volume has accounts, opening /etc/passwd or /etc/group gives what is joined
//!   (procfs.rs asks `open`), so that `id`, `ls -l` and the greeter (L1) see the new ones;
//! - /dev/helix/passwd (linux.rs): a process writes its current password and a new one, and the
//!   kernel's thread changes its own account's (its real uid's): EACCES after 2 s if the current
//!   one is wrong, EINVAL if the new one is not 4 to 128 bytes, EROFS with no data volume;
//! - a proposal `account NAME FULL NAME` (person.rs): when the person approves it, the person's
//!   console asks for the new account's password, twice, with no echo, and only then the thread
//!   makes the account, its group and its home (theirs, 0700).
//!
//! - /dev/helix/first (N14.2, docs/nucleo.md): the first person, at the first boot. Only the system's
//!   account (999, the greeter's) may write it, "name\nfull name\npassword\n", and only while the
//!   accounts have no person: there is nobody yet to approve it, and whoever is at the machine
//!   makes it, as in any system's first setup. Then EEXIST.
//!
//! A password lives in the kernel only until the thread has turned it into its key; then it is
//! wiped.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::accounts_text as text;
use crate::arch::{Global, without_interrupts};
use crate::linux::What;
use crate::storage::protocol::{Request, op};
use crate::{memory, sched, screen, storage};

const EINVAL: i64 = 22;
const EACCES: i64 = 13;
const EROFS: i64 = 30;
const EIO: i64 = 5;
const EEXIST: i64 = 17;
/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// PBKDF2's rounds for a new password, as U1's.
const ROUNDS: u32 = 100_000;
const FOLDER: &[u8] = b"/home/.helix";
const PASSWD: &[u8] = b"/home/.helix/passwd";
const GROUP: &[u8] = b"/home/.helix/group";
const SHADOW: &[u8] = b"/home/.helix/shadow";
// Linux's open flags, as CREATE takes them.
const O_WRONLY: u64 = 1;
const O_CREAT: u64 = 0o100;
const O_TRUNC: u64 = 0o1000;

/// What the kernel keeps in memory: the sealed passwd and group and the data volume's, as the
/// thread last read them.
struct Cache {
    sealed_passwd: Vec<u8>,
    sealed_group: Vec<u8>,
    data_passwd: Vec<u8>,
    data_group: Vec<u8>,
}

static CACHE: Global<Option<Cache>> = Global::new(None);
static THREAD: AtomicU64 = AtomicU64::new(0);

/// A change of a process's own password (/dev/helix/passwd), and its answer.
struct Change {
    task: u64,
    uid: u32,
    current: Vec<u8>,
    new: Vec<u8>,
    answer: Option<i64>,
}

/// An account the person approved, to be made.
struct Make {
    proposal: u32,
    name: Vec<u8>,
    full: Vec<u8>,
    password: Vec<u8>,
}

/// N14.2: the first person, asked by the greeter, and its answer.
struct First {
    task: u64,
    name: Vec<u8>,
    full: Vec<u8>,
    password: Vec<u8>,
    answer: Option<i64>,
}

static CHANGES: Global<Vec<Change>> = Global::new(Vec::new());
static FIRSTS: Global<Vec<First>> = Global::new(Vec::new());
static MAKES: Global<Vec<Make>> = Global::new(Vec::new());
/// The thread should read the files again.
static RELOAD: AtomicU64 = AtomicU64::new(1);

fn changes() -> &'static mut Vec<Change> {
    unsafe { &mut *CHANGES.get() }
}

fn makes() -> &'static mut Vec<Make> {
    unsafe { &mut *MAKES.get() }
}

fn firsts() -> &'static mut Vec<First> {
    unsafe { &mut *FIRSTS.get() }
}

/// Starts the thread (once), which reads the accounts into memory. From a kernel thread, once
/// the disk is there.
pub fn start() {
    wake();
}

fn wake() -> bool {
    let mut thread = THREAD.load(Ordering::Relaxed);
    if thread == 0 {
        let Some(t) = sched::spawn_kernel("accounts", worker, 0, false) else { return false };
        thread = t;
        THREAD.store(t, Ordering::Relaxed);
    }
    sched::wake_thread(thread);
    true
}

/// A whole small file, as the kernel reads it (with no permissions looked at); empty if it is
/// not there.
fn read(path: &[u8]) -> Vec<u8> {
    let Ok((frames, attributes, _)) = storage::read_file(path) else { return Vec::new() };
    let mut bytes = Vec::with_capacity(attributes.size as usize);
    for (i, &frame) in frames.iter().enumerate() {
        let n = (attributes.size as usize).saturating_sub(i * 4096).min(4096);
        bytes.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(frame), n) });
    }
    storage::drop_file(frames);
    bytes
}

/// The data volume's files, empty with no data volume.
fn data(path: &[u8]) -> Vec<u8> {
    if storage::data_volume() { read(path) } else { Vec::new() }
}

/// passwd, shadow and group as entering sees them: the sealed ones joined with the data volume's.
/// None if the sealed ones are not there. From a kernel thread (login.rs).
pub fn read_merged() -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let (passwd, shadow, group) = (read(b"/etc/passwd"), read(b"/etc/shadow"), read(b"/etc/group"));
    if passwd.is_empty() || shadow.is_empty() || group.is_empty() {
        return None;
    }
    Some((
        text::merge_named(&passwd, &data(PASSWD)),
        text::merge_shadow(&shadow, &data(SHADOW)),
        text::merge_named(&group, &data(GROUP)),
    ))
}

/// Reads the files the kernel keeps in memory.
fn load() {
    let cache = Cache {
        sealed_passwd: read(b"/etc/passwd"),
        sealed_group: read(b"/etc/group"),
        data_passwd: data(PASSWD),
        data_group: data(GROUP),
    };
    let accounts = text::records(&cache.data_passwd).count();
    without_interrupts(|| unsafe { *CACHE.get() = Some(cache) });
    kprintln!("HELIX-KERNEL: accounts: {accounts} account(s) of the data volume");
}

/// /etc/passwd or /etc/group as programs see them, while the data volume has accounts (procfs.rs):
/// the file, or EACCES to write; none for any other path, or with no accounts there.
pub fn open(path: &[u8], writes: bool) -> Option<Result<What, i64>> {
    let made = merged_view(path)?;
    Some(if writes { Err(-EACCES) } else { Ok(What::Made(core::cell::RefCell::new((made, 0)), path.to_vec())) })
}

/// The mode stat says of /etc/passwd and /etc/group while `open` gives them.
pub fn mode(path: &[u8]) -> Option<u32> {
    merged_view(path).map(|_| 0o100644)
}

fn merged_view(path: &[u8]) -> Option<Vec<u8>> {
    if path != b"/etc/passwd" && path != b"/etc/group" {
        return None;
    }
    without_interrupts(|| {
        let c = unsafe { &*CACHE.get() }.as_ref()?;
        if path == b"/etc/passwd" {
            (!c.data_passwd.is_empty()).then(|| text::merge_named(&c.sealed_passwd, &c.data_passwd))
        } else {
            (!c.data_group.is_empty()).then(|| text::merge_named(&c.sealed_group, &c.data_group))
        }
    })
}

/// Whether an account named `name` is there, as the kernel has them in memory (false if it has
/// not read them yet: the thread looks again when it makes the account).
pub fn exists(name: &[u8]) -> bool {
    without_interrupts(|| {
        let Some(c) = (unsafe { &*CACHE.get() }).as_ref() else { return false };
        text::line_of(&c.sealed_passwd, name).is_some() || text::line_of(&c.data_passwd, name).is_some()
    })
}

// --- /dev/helix/passwd ------------------------------------------------------------------------

/// Task `task` (real uid `uid`) wrote `bytes` to /dev/helix/passwd: "current\nnew\n". False if
/// it is not that, or the thread could not start (EINVAL then).
pub fn ask_change(task: u64, uid: u32, bytes: &[u8]) -> bool {
    let mut lines = bytes.split(|&c| c == b'\n');
    let (Some(current), Some(new)) = (lines.next(), lines.next()) else { return false };
    if current.is_empty() || lines.any(|l| !l.is_empty()) {
        return false;
    }
    without_interrupts(|| {
        changes().retain(|c| c.task != task);
        changes().push(Change { task, uid, current: current.to_vec(), new: new.to_vec(), answer: None });
    });
    wake()
}

/// Whether task `task` asked to change its password, and the answer has not come yet.
pub fn waiting(task: u64) -> bool {
    without_interrupts(|| changes().iter().any(|c| c.task == task && c.answer.is_none()))
}

/// The answer to task `task`: 0, or an error.
pub fn answer(task: u64) -> Option<i64> {
    without_interrupts(|| {
        let i = changes().iter().position(|c| c.task == task && c.answer.is_some())?;
        changes().remove(i).answer
    })
}

// --- /dev/helix/first (N14.2) ------------------------------------------------------------------

/// Task `task` wrote `bytes` to /dev/helix/first: "name\nfull name\npassword\n". False if it is
/// not that (each as an account proposal asks), or the thread could not start (EINVAL then).
/// Who may write it is linux.rs's to check (the system's account).
pub fn ask_first(task: u64, bytes: &[u8]) -> bool {
    let mut lines = bytes.split(|&c| c == b'\n');
    let (Some(name), Some(full), Some(password)) = (lines.next(), lines.next(), lines.next()) else { return false };
    if lines.any(|l| !l.is_empty())
        || !text::valid_name(name)
        || !text::valid_full_name(full)
        || !text::valid_password(password)
    {
        return false;
    }
    without_interrupts(|| {
        firsts().retain(|f| f.task != task);
        firsts().push(First {
            task,
            name: name.to_vec(),
            full: full.to_vec(),
            password: password.to_vec(),
            answer: None,
        });
    });
    wake()
}

/// Whether task `task` asked for the first person and the answer has not come yet.
pub fn first_waiting(task: u64) -> bool {
    without_interrupts(|| firsts().iter().any(|f| f.task == task && f.answer.is_none()))
}

/// The answer to task `task`'s first person: 0, or an error.
pub fn first_answer(task: u64) -> Option<i64> {
    without_interrupts(|| {
        let i = firsts().iter().position(|f| f.task == task && f.answer.is_some())?;
        firsts().remove(i).answer
    })
}

/// Whether the accounts, the sealed ones and the data volume's, have a person (1000 to 59999).
fn has_person() -> bool {
    let (passwd, _, _) = read_merged().unwrap_or_default();
    text::records(&passwd).any(|f| {
        f.len() > 2 && text::number(f[2]).is_some_and(|n| (text::FIRST_PERSON..=text::LAST_PERSON).contains(&n))
    })
}

fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 }
}

/// Asks the file server as the kernel, and lets the slot go: the result.
fn call(r: Request, path: Option<&[u8]>, data: &[u8]) -> i64 {
    match storage::call_with(r, path, data) {
        Ok((n, slot)) => {
            storage::free(slot);
            n
        }
        Err(_) => -EIO,
    }
}

/// The folder /home/.helix, user 0's and 0700, as A1 and R1 make it.
fn folder() {
    call(request(op::MKDIR, 0, 0o700, 0), Some(FOLDER), &[]);
    call(request(op::CHOWN, 0, 0, 0), Some(FOLDER), &[]);
    call(request(op::CHMOD, 0, 0o700, 0), Some(FOLDER), &[]);
}

/// The file at `path` is `bytes` from now on, user 0's, with `mode`.
fn put(path: &[u8], bytes: &[u8], mode: u64) -> bool {
    let handle = call(request(op::CREATE, 0, mode, O_WRONLY | O_CREAT | O_TRUNC), Some(path), &[]);
    if handle < 0 {
        return false;
    }
    let wrote = call(request(op::WRITE, handle as u64, 0, bytes.len() as u64), None, bytes);
    call(request(op::CLOSE, handle as u64, 0, 0), None, &[]);
    call(request(op::CHOWN, 0, 0, 0), Some(path), &[]);
    call(request(op::CHMOD, 0, mode, 0), Some(path), &[]);
    wrote == bytes.len() as i64
}

fn sync() -> bool {
    call(request(op::SYNC, 0, 0, 0), None, &[]) >= 0
}

/// A new password's form for shadow: a new salt (RDRAND), and PBKDF2 of it.
fn hash_of(password: &[u8]) -> Vec<u8> {
    let mut salt = [0u8; 16];
    salt[..8].copy_from_slice(&crate::arch::random().to_le_bytes());
    salt[8..].copy_from_slice(&crate::arch::random().to_le_bytes());
    let key = crate::login::pbkdf2(password, &salt, ROUNDS);
    text::hash_text(ROUNDS, &salt, &key)
}

/// The account whose uid is `uid`, as joined.
fn name_of(passwd: &[u8], uid: u32) -> Option<Vec<u8>> {
    text::records(passwd).find(|f| f.len() >= 7 && text::number(f[2]) == Some(uid)).map(|f| f[0].to_vec())
}

/// Changes uid `uid`'s password from `current` to `new`: 0, or an error.
fn change(uid: u32, current: &[u8], new: &[u8]) -> i64 {
    if !text::valid_password(new) {
        return -EINVAL;
    }
    let Some((passwd, _, _)) = read_merged() else { return -EIO };
    let Some(name) = name_of(&passwd, uid) else { return -EACCES };
    if crate::login::check(&name, current).is_err() {
        sched::sleep(2 * SECOND);
        return -EACCES;
    }
    if !storage::data_volume() {
        return -EROFS;
    }
    let hash = hash_of(new);
    folder();
    let shadow = text::with_shadow(&read(SHADOW), &name, &hash);
    if !put(SHADOW, &shadow, 0o600) || !sync() {
        return -EIO;
    }
    kprintln!("HELIX-KERNEL: accounts: {}'s password changed, on the data volume", String::from_utf8_lossy(&name));
    0
}

/// Makes the account the person approved: its lines, its home (theirs, 0700) and a commit. Why
/// not, if it could not.
fn make(name: &[u8], full: &[u8], password: &[u8]) -> Result<u32, String> {
    if !storage::data_volume() {
        return Err("there is no data volume".to_string());
    }
    let (sealed_passwd, sealed_group) = (read(b"/etc/passwd"), read(b"/etc/group"));
    let (data_passwd, data_group, data_shadow) = (read(PASSWD), read(GROUP), read(SHADOW));
    if text::line_of(&sealed_passwd, name).is_some()
        || text::line_of(&data_passwd, name).is_some()
        || text::line_of(&sealed_group, name).is_some()
        || text::line_of(&data_group, name).is_some()
    {
        return Err("an account of that name is there already".to_string());
    }
    let id = text::next_id(&[&sealed_passwd, &data_passwd], &[&sealed_group, &data_group]);
    if id > text::LAST_PERSON {
        return Err("no number left for another account".to_string());
    }
    let (passwd_line, group_line) = text::account_lines(name, id, full);
    let hash = hash_of(password);
    folder();
    let wrote = put(PASSWD, &text::with_line(&data_passwd, &passwd_line), 0o644)
        && put(GROUP, &text::with_line(&data_group, &group_line), 0o644)
        && put(SHADOW, &text::with_shadow(&data_shadow, name, &hash), 0o600);
    if !wrote {
        return Err("its files could not be written".to_string());
    }
    let mut home = b"/home/".to_vec();
    home.extend_from_slice(name);
    let made = call(request(op::MKDIR, 0, 0o700, 0), Some(&home), &[]);
    if made < 0 && made != -17 {
        return Err("its home could not be made".to_string());
    }
    call(request(op::CHOWN, 0, id as u64, id as u64), Some(&home), &[]);
    call(request(op::CHMOD, 0, 0o700, 0), Some(&home), &[]);
    if !sync() {
        return Err("the data volume could not keep it".to_string());
    }
    Ok(id)
}

extern "sysv64" fn worker(_: u64) -> ! {
    loop {
        if RELOAD.swap(0, Ordering::SeqCst) != 0 && storage::started() {
            load();
        }
        let next = without_interrupts(|| {
            let c = changes().iter_mut().find(|c| c.answer.is_none())?;
            Some((c.task, c.uid, core::mem::take(&mut c.current), core::mem::take(&mut c.new)))
        });
        if let Some((task, uid, mut current, mut new)) = next {
            let result = change(uid, &current, &new);
            current.fill(0);
            new.fill(0);
            if result == 0 {
                RELOAD.store(1, Ordering::SeqCst);
            }
            without_interrupts(|| {
                if let Some(c) = changes().iter_mut().find(|c| c.task == task && c.answer.is_none()) {
                    c.answer = Some(result);
                }
            });
            sched::wake_task(task);
            continue;
        }
        let first = without_interrupts(|| {
            let f = firsts().iter_mut().find(|f| f.answer.is_none())?;
            Some((f.task, f.name.clone(), f.full.clone(), core::mem::take(&mut f.password)))
        });
        if let Some((task, name, full, mut password)) = first {
            let shown = String::from_utf8_lossy(&name).into_owned();
            let result = if has_person() {
                kprintln!("HELIX-KERNEL: accounts: the first person asked for, but there is one already");
                -EEXIST
            } else {
                match make(&name, &full, &password) {
                    Ok(id) => {
                        kprintln!(
                            "HELIX-KERNEL: accounts: the first person, {shown}, made at the first boot, number {id}"
                        );
                        0
                    }
                    Err(why) => {
                        kprintln!("HELIX-KERNEL: accounts: the first person, {shown}, could not be made: {why}");
                        -EIO
                    }
                }
            };
            password.fill(0);
            load();
            without_interrupts(|| {
                if let Some(f) = firsts().iter_mut().find(|f| f.task == task && f.answer.is_none()) {
                    f.answer = Some(result);
                }
            });
            sched::wake_task(task);
            continue;
        }
        let job = without_interrupts(|| (!makes().is_empty()).then(|| makes().remove(0)));
        if let Some(mut job) = job {
            let result = make(&job.name, &job.full, &job.password);
            job.password.fill(0);
            let name = String::from_utf8_lossy(&job.name).into_owned();
            match result {
                Ok(id) => {
                    kprintln!("HELIX-KERNEL: accounts: {name} made, number {id}, with its home /home/{name}");
                }
                Err(why) => {
                    kprintln!("HELIX-KERNEL: accounts: {name} could not be made: {why}");
                    crate::person::settle(job.proposal, crate::person::State::Failed(why));
                }
            }
            load();
            continue;
        }
        sched::nap(10 * SECOND, || {
            RELOAD.load(Ordering::SeqCst) != 0
                || without_interrupts(|| {
                    !makes().is_empty()
                        || changes().iter().any(|c| c.answer.is_none())
                        || firsts().iter().any(|f| f.answer.is_none())
                })
        });
    }
}

// --- The person's console: the new account's password ---------------------------------------

/// The password being typed at the person's console for an account the person approves.
struct Entry {
    proposal: u32,
    name: Vec<u8>,
    full: Vec<u8>,
    typed: Vec<u8>,
    first: Option<Vec<u8>>,
    shift: bool,
    said: &'static str,
}

static ENTRY: Global<Option<Entry>> = Global::new(None);

fn entry() -> &'static mut Option<Entry> {
    unsafe { &mut *ENTRY.get() }
}

/// Whether the person's console is asking for a new account's password: then its keys come here.
pub fn entering() -> bool {
    without_interrupts(|| entry().is_some())
}

/// The person pressed A on proposal `proposal` (`account NAME FULL`): the console asks for its
/// password.
pub fn begin_entry(proposal: u32, name: &[u8], full: &[u8]) {
    without_interrupts(|| {
        *entry() = Some(Entry {
            proposal,
            name: name.to_vec(),
            full: full.to_vec(),
            typed: Vec::new(),
            first: None,
            shift: false,
            said: "",
        });
    });
    draw();
}

/// Linux's key codes of a US keyboard, and what each gives, without and with Shift.
fn letter(code: u16, shift: bool) -> Option<u8> {
    const ROWS: [(u16, &[u8], &[u8]); 4] = [
        (2, b"1234567890-=", b"!@#$%^&*()_+"),
        (16, b"qwertyuiop[]", b"QWERTYUIOP{}"),
        (30, b"asdfghjkl;'`", b"ASDFGHJKL:\"~"),
        (43, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
    ];
    if code == 57 {
        return Some(b' ');
    }
    ROWS.iter().find_map(|&(first, plain, shifted)| {
        let i = code.checked_sub(first)? as usize;
        (if shift { shifted } else { plain }).get(i).copied()
    })
}

const KEY_ESC: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_ENTER: u16 = 28;
const KEY_KPENTER: u16 = 96;
const SHIFTS: [u16; 2] = [42, 54];

/// A key of the person's console while it asks for a password: `value` 1 pressed, 2 repeated,
/// 0 let go.
pub fn entry_key(code: u16, value: i32) {
    if SHIFTS.contains(&code) {
        without_interrupts(|| {
            if let Some(e) = entry().as_mut() {
                e.shift = value != 0;
            }
        });
        return;
    }
    if value == 0 {
        return;
    }
    // What to do once the entry is left: back to the proposal, or the account made.
    let mut back = false;
    let mut approved: Option<Make> = None;
    without_interrupts(|| {
        let Some(e) = entry().as_mut() else { return };
        match code {
            KEY_ESC => back = true,
            KEY_BACKSPACE => {
                e.typed.pop();
            }
            KEY_ENTER | KEY_KPENTER => {
                if !text::valid_password(&e.typed) {
                    e.typed.fill(0);
                    e.typed.clear();
                    e.said = "At least 4 characters, at most 128: type it again.";
                    return;
                }
                match e.first.take() {
                    None => {
                        e.first = Some(core::mem::take(&mut e.typed));
                        e.said = "";
                    }
                    Some(mut first) if first == e.typed => {
                        first.fill(0);
                        approved = Some(Make {
                            proposal: e.proposal,
                            name: e.name.clone(),
                            full: e.full.clone(),
                            password: core::mem::take(&mut e.typed),
                        });
                    }
                    Some(mut first) => {
                        first.fill(0);
                        e.typed.fill(0);
                        e.typed.clear();
                        e.said = "The two were not the same: type it again.";
                    }
                }
            }
            _ => {
                if let Some(c) = letter(code, e.shift)
                    && e.typed.len() < 128
                {
                    e.typed.push(c);
                }
            }
        }
    });
    if back || approved.is_some() {
        without_interrupts(|| {
            if let Some(mut e) = entry().take() {
                e.typed.fill(0);
                if let Some(mut f) = e.first.take() {
                    f.fill(0);
                }
            }
        });
    }
    if let Some(job) = approved {
        let id = job.proposal;
        without_interrupts(|| makes().push(job));
        crate::person::settle(id, crate::person::State::Approved);
        wake();
    } else if back {
        crate::person::redraw();
    } else {
        draw();
    }
}

/// The console while it asks for the password; the serial port says the same, but the dots.
fn draw() {
    let Some((name, full, again, n, message)) = without_interrupts(|| {
        entry().as_ref().map(|e| (e.name.clone(), e.full.clone(), e.first.is_some(), e.typed.len(), e.said))
    }) else {
        return;
    };
    let columns = screen::console_columns().max(40);
    let name = String::from_utf8_lossy(&name).into_owned();
    let full = String::from_utf8_lossy(&full).into_owned();
    let mut shown = alloc::vec![
        "HELIX - the person's console. No program runs while it is open, and only you see it.".to_string(),
        String::new(),
        alloc::format!("New account: {name} ({full}), with its home /home/{name}."),
        if again {
            "Type the same password again, then Enter.".to_string()
        } else {
            "Type its password, then Enter. It is not shown, and no program sees it.".to_string()
        },
        String::new(),
    ];
    let dots_at = shown.len();
    shown.push(alloc::format!("Password: {}", "*".repeat(n)));
    shown.push(message.to_string());
    shown.push(String::new());
    shown.push("[Enter] next   [Esc] back to the proposal".to_string());
    let mut lines = Vec::new();
    for (i, line) in shown.iter().enumerate() {
        if line.chars().count() <= columns {
            lines.push(line.clone());
        } else {
            let chars: Vec<char> = line.chars().collect();
            for piece in chars.chunks(columns) {
                lines.push(piece.iter().collect());
            }
        }
        if i != dots_at {
            kprintln!("HELIX-PERSON: | {line}");
        }
    }
    screen::console(&lines);
}
