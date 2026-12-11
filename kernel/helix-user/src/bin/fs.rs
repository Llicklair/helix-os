//! The file server (hito N5): helixfs (docs/helixfs.md), read by asking the block driver for
//! sectors, as a task in ring 3. It answers the kernel's requests about files
//! (fs-protocol.rs) and knows nothing of Linux.
//!
//! Slot 0: requests, from the kernel. Slot 1: answers, to the kernel. Slot 2: reads asked of
//! the driver. Slot 3: the driver's answers, and its READY with the window it reads into,
//! shared with this server to read. A driver that starts again sends READY again: the
//! server takes its new window and asks again what the old one never answered.
//!
//! On starting, it checks the inode table against the SHA-256 the superblock keeps; VERIFY
//! checks every file and folder against the SHA-256 its inode keeps.
//!
//! Hito N9: a writable layer, kept in this server's memory, over the disk (as Linux's
//! overlayfs over a read-only one). What is made, written, renamed or removed lives there:
//! a file of the disk that is written is copied up whole first, a name of the disk that is
//! removed is hidden by a whiteout, and the disk itself never changes. Symbolic links (on
//! the disk since helixfs version 1, or made here) are followed here, part by part. A file
//! of the layer keeps its bytes in pages of their own, so that the kernel can map those very
//! pages for MAP_SHARED (PAGES); a node lives while a name or a handle has it.
//!
//! Mejora 7: on a disk in helixfs version 2 that can be written, SYNC keeps the layer on the
//! disk, copy on write, as one commit (commit.rs): the disk is as it was until the commit's
//! last write, its superblock, and as the layer said from then on. VERIFY walks the tree from
//! the root, and CHECK does the same with what a fresh mount would find.
//!
//! Hito N11: with a seal from the kernel (start::SEALED, at SEAL_AT), the disk is the sealed
//! system. Its inode table has to be the seal's, or this server serves nothing; every disk
//! content (file, folder or link) is checked against its inode's SHA-256 the first time it is
//! read, and one that does not match gives IO from then on; and only the data places the disk
//! lists in /etc/helix/data can be written (READ_ONLY anywhere else).
//!
//! U1 (docs/ampliacion.md): every file has an owner and a group, and every request the kernel's
//! credentials (CREDENTIALS, by number; 0 is the kernel itself): the permissions are Linux's for
//! who is not root, as nobody is. x on each folder of a path, r to read, w to write, w and x on
//! a folder to make, remove or rename in it, the sticky bit, and chmod and chown only by the
//! owner (chown only to one of its groups). What is made is the request's uid's and gid's.
//!
//! Mejora 11: the blocks it reads or writes are kept in a cache (cache.rs), and read from
//! there again without the driver; CHECK reads the disk itself. And the paths `resolve` found
//! on the disk are remembered while only requests that change neither the layer nor the disk
//! come; any other forgets them all.
#![no_std]
#![no_main]

extern crate alloc;

// A program's crate root looks for its modules beside it, in src/bin, where every file is a
// program of its own: this one lives in fs/.
#[path = "fs/cache.rs"]
mod cache;
#[path = "fs/commit.rs"]
mod commit;
#[path = "fs/confine.rs"]
mod confine;
#[path = "fs/snapshots.rs"]
mod snapshots;

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use helix_user::block::{self, SECTOR, WINDOW_PAGES};
use helix_user::files::{
    ATTRIBUTES, Answer, Attributes, DATA_OFFSET, KIND_DIRECTORY, KIND_FIFO, KIND_FILE, KIND_SOCKET, KIND_SYMLINK,
    LAYER_INODES, LOAN_SIZE, MODE_DIRECTORY, MODE_FIFO, MODE_FILE, MODE_SOCKET, MODE_SYMLINK, NO_FOLLOW, NO_SLOT,
    NOW_AT, REQUEST, Request, SEAL_AT, SLOT_DATA, SLOTS, TO_CONNECT, UTIME_NOW, UTIME_OMIT, entry_length, error,
    loan_at, op, slot_at, start,
};
use helix_user::heap::Heap;
use helix_user::sha256::Sha256;
use helix_user::{exit, memory, receive, send, unmap, write};

/// This server's own memory (helix-user's heap), and where its files' pages go.
#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);
const PAGES_BASE: u64 = 0x2000_0000_0000;

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const TO_DRIVER: u64 = 2;
const FROM_DRIVER: u64 = 3;

const BLOCK: u64 = 4096;
const PAGE: u64 = 4096;
const INODE: usize = 128;
/// The most inodes this server keeps of the disk (it keeps the table in memory).
const MAX_INODES: usize = 1 << 20;
const MAX_HANDLES: usize = 4096;
const FILE: u16 = 1;
const DIRECTORY: u16 = 2;
const SYMLINK: u16 = 3;
/// The most links followed in one path, as Linux (ELOOP past it).
const MAX_HOPS: u32 = 40;
/// Mejora 11: the most paths `resolve` remembers, of each kind.
const MAX_RESOLVED: usize = 1024;
/// What the layer may hold, in pages (1 GiB): past it, NO_SPACE.
const MAX_LAYER_PAGES: u64 = 1 << 18;
/// The owner and date of what the layer makes: the disk's (helixfs.py).
const OWNER: u32 = 1000;
const MTIME: i64 = 1_793_577_600;
/// T3: which dates change (access, modification, status): what a write does, and what a change of
/// permissions, owner or names does.
const CONTENT: [bool; 3] = [false, true, true];
/// T3: a node's dates, as (seconds, nanoseconds): access, modification, change of status.
type Dates = [(i64, u32); 3];
const STATUS: [bool; 3] = [false, false, true];
const EXDEV: i64 = -18;

// Unix's open flags, as the kernel passes them in CREATE.
const O_ACCMODE: u64 = 3;
const O_CREAT: u64 = 0o100;
const O_EXCL: u64 = 0o200;
const O_TRUNC: u64 = 0o1000;
const O_APPEND: u64 = 0o2000;
const O_DIRECTORY: u64 = 0o200000;
const O_NOFOLLOW: u64 = 0o400000;
/// Linux's __O_TMPFILE (O_TMPFILE is it with O_DIRECTORY).
const O_TMPFILE: u64 = 0o20000000;

fn fail(why: &str) -> ! {
    write(why);
    exit(1)
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// An inode of the disk, as helixfs keeps it.
#[derive(Clone, Copy)]
struct Inode {
    number: u32,
    kind: u16,
    mode: u16,
    uid: u32,
    gid: u32,
    links: u32,
    size: u64,
    mtime: i64,
    mtime_ns: u32,
    first: u64,
    blocks: u64,
    sha256: [u8; 32],
}

/// Inode `n` of `table` (`inodes` of them), if it is there (it may be free: kind 0).
fn record(table: &[u8], inodes: usize, n: u32) -> Option<Inode> {
    if n == 0 || n as usize > inodes {
        return None;
    }
    let b = &table[(n as usize - 1) * INODE..n as usize * INODE];
    Some(Inode {
        number: n,
        kind: u16_at(b, 0),
        mode: u16_at(b, 2),
        uid: u32_at(b, 4),
        gid: u32_at(b, 8),
        links: u32_at(b, 12),
        size: u64_at(b, 16),
        mtime: u64_at(b, 24) as i64,
        mtime_ns: u32_at(b, 32),
        first: u64_at(b, 40),
        blocks: u64_at(b, 48),
        sha256: b[56..88].try_into().unwrap(),
    })
}

/// A folder's content as entries: (inode, kind, name).
fn entries_of(content: &[u8]) -> Vec<(u32, u16, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 10 <= content.len() {
        let (number, kind, len) = (u64_at(content, at) as u32, content[at + 8] as u16, content[at + 9] as usize);
        if at + 10 + len > content.len() {
            break;
        }
        out.push((number, kind, content[at + 10..at + 10 + len].to_vec()));
        at += (10 + len).next_multiple_of(8);
    }
    out
}

fn type_of(kind: u16) -> u32 {
    match kind {
        DIRECTORY => MODE_DIRECTORY,
        SYMLINK => MODE_SYMLINK,
        _ => MODE_FILE,
    }
}

impl Inode {
    fn attributes(&self) -> Attributes {
        Attributes {
            inode: self.number as u64,
            mode: type_of(self.kind) | (self.mode as u32 & 0o7777),
            uid: self.uid,
            gid: self.gid,
            links: self.links,
            size: self.size,
            mtime: self.mtime,
            mtime_ns: self.mtime_ns,
            blocks: 0,
            atime: self.mtime,
            atime_ns: self.mtime_ns,
            ctime: self.mtime,
            ctime_ns: self.mtime_ns,
        }
    }
}

/// What a node of the writable layer is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Symlink,
    Socket,
    /// F2: a named pipe (mkfifo): what goes through it is the kernel's.
    Fifo,
}

/// A node of the writable layer.
struct Upper {
    kind: Kind,
    mode: u16,
    /// U1: its owner and group.
    uid: u32,
    gid: u32,
    size: u64,
    /// Each page of a file's bytes: its address here, or 0 for one never written (zeros).
    pages: Vec<u64>,
    /// A link's target.
    target: Vec<u8>,
    /// How many names have it (L2: more than one, hard links), and how many handles.
    names: u32,
    open: u32,
    /// Mejora 7: the disk inode it came from or was last kept as, whose number it keeps; and
    /// whether it changed since. A node the kernel maps (PAGES) may change at any moment.
    disk: Option<u32>,
    dirty: bool,
    mapped: bool,
    /// T3: its dates: last access, last modification, last change of its status.
    times: Dates,
}

/// A file or folder, of the disk or of the layer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Node {
    Lower(u32),
    Upper(usize),
}

/// What a path came to: its node, its path (links followed), and the disk's folder at that
/// path, if there is one (a folder of the layer can have the disk's under it, merged).
#[derive(Clone)]
struct Found {
    node: Node,
    path: Vec<u8>,
    lower_dir: Option<u32>,
}

#[derive(Clone)]
struct Handle {
    node: Node,
    path: Vec<u8>,
    lower_dir: Option<u32>,
    /// Where it is: a byte of a file, an entry of a folder.
    position: u64,
    append: bool,
}

struct Server {
    /// The driver's window, where it was mapped here.
    window: u64,
    tag: u64,
    blocks: u64,
    inodes: usize,
    table: Vec<u8>,
    handles: Vec<Option<Handle>>,
    // The writable layer.
    nodes: Vec<Option<Upper>>,
    free_nodes: Vec<usize>,
    names: BTreeMap<Vec<u8>, usize>,
    /// T3: the time, as the kernel's last request said it; and the dates of folders of the disk
    /// that changed (things made or removed in them), by inode, with their path for the commit.
    now: (i64, u32),
    dir_times: BTreeMap<u32, (Dates, Vec<u8>)>,
    whiteouts: BTreeSet<Vec<u8>>,
    next_page: u64,
    /// Addresses of pages the layer let go, to take again (and the page tables under them).
    free_pages: Vec<u64>,
    layer_pages: u64,
    /// The device's size in blocks, and what its driver's READY says it can do.
    device_blocks: u64,
    device_can: u8,
    // Mejora 7: the disk as mounted, and its commits.
    version: u32,
    generation: u64,
    /// Which superblock (0 or 1) holds the generation mounted.
    slot: u64,
    table_first: u64,
    table_blocks: u64,
    table_sha256: [u8; 32],
    /// The disk's free blocks, as runs (first, count) in order: what neither the superblocks,
    /// the table nor any inode's content uses.
    free: Vec<(u64, u64)>,
    /// Something may have changed since the last commit.
    changed: bool,
    /// A commit is under way: a driver that starts again stops it, and is not asked again.
    committing: bool,
    /// The commit under way has stopped (its driver started again, or a request failed):
    /// nothing more of it goes to the disk, not even what a new driver would do well.
    stopped: bool,
    /// The disk folders read during a commit, so that each is read once.
    memo: Option<BTreeMap<u32, Vec<(u32, u16, Vec<u8>)>>>,
    /// Disk inodes freed while a handle had them open: never given to another file while this
    /// server runs, because the kernel may still name the old one by that number.
    retired: BTreeSet<u32>,
    commits: u64,
    requests: u64,
    blocks_written: u64,
    last_requests: u64,
    last_blocks: u64,
    // Mejora 8: the snapshots of a disk of version 3, and where their list is.
    snapshots: Vec<commit::Snapshot>,
    list_first: u64,
    list_sha256: [u8; 32],
    // Hito N11: the seal, and what has been checked against it.
    seal: Option<[u8; 32]>,
    /// One bit per disk inode: its content matched its SHA-256 (`checked`), or did not (`bad`).
    checked: Vec<u64>,
    bad: Vec<u64>,
    checked_contents: u64,
    checked_bytes: u64,
    bad_contents: u64,
    /// The places of the sealed system that can be written (/etc/helix/data), without their
    /// ending "/"; None without a seal (everything can).
    data_places: Option<Vec<Vec<u8>>>,
    // Mejora 10: the confinements the kernel gave (CONFINE), by number less 1, and the one of
    // the request being served (0: none).
    confinements: Vec<Option<confine::Confinement>>,
    confined: u16,
    /// U1: the credentials the kernel gave (CREDENTIALS), by number less 1: uid, gid and the
    /// supplementary groups; and those of the request being served (0: the kernel's).
    creds: Vec<Option<(u32, u32, [u32; 4], usize)>>,
    cred: u16,
    /// Mejora 11: reads go to the disk itself, not through the cache (CHECK, what a fresh mount
    /// would find).
    cold: bool,
    /// Mejora 11: what `resolve` found, by path (with the last link followed, and without), for
    /// the paths that came to a node of the disk; kept only while no request may change the
    /// layer or the disk (`serve`).
    resolved: [BTreeMap<u16, BTreeMap<Vec<u8>, Found>>; 2],
    /// Whether the request being served changes neither the layer nor the disk (mejora 11).
    reading: bool,
}

fn bit(bits: &[u64], n: u32) -> bool {
    bits.get(n as usize / 64).is_some_and(|w| w & (1 << (n % 64)) != 0)
}

fn set_bit(bits: &mut [u64], n: u32) {
    if let Some(w) = bits.get_mut(n as usize / 64) {
        *w |= 1 << (n % 64);
    }
}

struct Global(UnsafeCell<Option<Server>>);
unsafe impl Sync for Global {}
static SERVER: Global = Global(UnsafeCell::new(None));

/// A path's parts, without empty ones and ".".
fn parts(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&c| c == b'/').filter(|p| !p.is_empty() && *p != b".")
}

/// `path` with ".." taken lexically, absolute, no trailing slash ("/" for the root).
fn normalize(path: &[u8]) -> Vec<u8> {
    let mut stack: Vec<&[u8]> = Vec::new();
    for part in parts(path) {
        if part == b".." {
            stack.pop();
        } else {
            stack.push(part);
        }
    }
    let mut out = Vec::with_capacity(path.len() + 1);
    for part in stack {
        out.push(b'/');
        out.extend_from_slice(part);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    out
}

/// The path a file is, its links followed, after its attributes in the slot's first page, with
/// its ending 0 (OPEN and CREATE: the kernel's law looks at it, hito N10).
fn put_path(page: &mut [u8], path: &[u8]) {
    let n = path.len().min(page.len() - ATTRIBUTES - 1);
    page[ATTRIBUTES..ATTRIBUTES + n].copy_from_slice(&path[..n]);
    page[ATTRIBUTES + n] = 0;
}

fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(dir.len() + 1 + name.len());
    out.extend_from_slice(dir);
    if dir != b"/" {
        out.push(b'/');
    }
    out.extend_from_slice(name);
    out
}

/// The folder a path is in, and its last part.
fn split_last(path: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let path = normalize(path);
    match path.iter().rposition(|&c| c == b'/') {
        Some(0) => (b"/".to_vec(), path[1..].to_vec()),
        Some(i) => (path[..i].to_vec(), path[i + 1..].to_vec()),
        None => (b"/".to_vec(), path),
    }
}

impl Server {
    fn new() -> Self {
        Server {
            window: 0,
            tag: 1,
            blocks: 0,
            inodes: 0,
            table: Vec::new(),
            handles: Vec::new(),
            nodes: Vec::new(),
            free_nodes: Vec::new(),
            names: BTreeMap::new(),
            now: (MTIME, 0),
            dir_times: BTreeMap::new(),
            whiteouts: BTreeSet::new(),
            next_page: PAGES_BASE,
            free_pages: Vec::new(),
            layer_pages: 0,
            device_blocks: 0,
            device_can: 0,
            version: 0,
            generation: 0,
            slot: 0,
            table_first: 0,
            table_blocks: 0,
            table_sha256: [0; 32],
            free: Vec::new(),
            changed: false,
            committing: false,
            stopped: false,
            memo: None,
            retired: BTreeSet::new(),
            commits: 0,
            requests: 0,
            blocks_written: 0,
            last_requests: 0,
            last_blocks: 0,
            snapshots: Vec::new(),
            list_first: 0,
            list_sha256: [0; 32],
            seal: None,
            checked: Vec::new(),
            bad: Vec::new(),
            checked_contents: 0,
            checked_bytes: 0,
            bad_contents: 0,
            data_places: None,
            confinements: Vec::new(),
            confined: 0,
            creds: Vec::new(),
            cred: 0,
            cold: false,
            resolved: [BTreeMap::new(), BTreeMap::new()],
            reading: false,
        }
    }

    // --- The disk ------------------------------------------------------------------------------

    fn inode(&self, n: u32) -> Option<Inode> {
        record(&self.table, self.inodes, n)
    }

    /// The driver's window, as bytes.
    fn window(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.window as *const u8, (WINDOW_PAGES * 4096) as usize) }
    }

    /// The driver's window, to put there what it is to write (mejora 7).
    fn window_mut(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.window as *mut u8, (WINDOW_PAGES * 4096) as usize) }
    }

    /// Takes a driver's READY: its window, mapped here (the old one let go), the disk's size
    /// and what it can do.
    fn ready(&mut self, pages: Option<(u64, u64)>, sectors: u64, can: u8) {
        let Some((at, _)) = pages.filter(|&(_, n)| n == WINDOW_PAGES) else {
            fail("fs: the driver's READY came without its window");
        };
        if self.window != 0 {
            unmap(self.window, WINDOW_PAGES);
        }
        // Mejora 11: a driver that starts again may have left anything half done: the disk is
        // what counts.
        cache::empty();
        self.resolved = [BTreeMap::new(), BTreeMap::new()];
        self.window = at;
        self.device_blocks = sectors * SECTOR / BLOCK;
        self.device_can = can;
    }

    /// Waits for the first driver.
    fn wait_for_driver(&mut self) {
        let mut m = [0u8; 64];
        loop {
            let got = receive(FROM_DRIVER, &mut m);
            if got.len > 0
                && let Some((sectors, _, can)) = block::read_ready(&m[..got.len as usize])
            {
                self.ready(got.pages, sectors, can);
                return;
            }
        }
    }

    /// Sends `request` (tagged `tag`) to the driver and waits until it is done. If the driver
    /// ends meanwhile, the one that starts after it is asked again; but in the middle of a
    /// commit, the commit stops there (mejora 7): what is on the disk then is what a cut
    /// leaves.
    fn ask_driver(&mut self, request: &[u8; 32], tag: u64) -> Result<(), i64> {
        if self.committing {
            if self.stopped {
                return Err(error::IO);
            }
            self.requests += 1;
        }
        cache::asked();
        send(TO_DRIVER, request);
        let mut m = [0u8; 64];
        loop {
            let got = receive(FROM_DRIVER, &mut m);
            if got.len <= 0 {
                continue;
            }
            let m = &m[..got.len as usize];
            if let Some((sectors, _, can)) = block::read_ready(m) {
                self.ready(got.pages, sectors, can);
                if self.committing {
                    self.stopped = true;
                    return Err(error::IO);
                }
                cache::asked();
                send(TO_DRIVER, request);
                continue;
            }
            if let Some((t, status)) = block::read_done(m)
                && t == tag
            {
                if status != 0 && self.committing {
                    self.stopped = true;
                }
                return if status == 0 { Ok(()) } else { Err(error::IO) };
            }
        }
    }

    fn next_tag(&mut self) -> u64 {
        self.tag += 1;
        self.tag
    }

    /// Reads `count` blocks from `first` into the window (at most the window).
    fn read_blocks(&mut self, first: u64, count: u64) -> Result<(), i64> {
        if count == 0 || count > WINDOW_PAGES || first.checked_add(count).is_none_or(|e| e > self.device_blocks) {
            return Err(error::IO);
        }
        // Mejora 11: from the cache, if every block is there.
        if !self.cold && cache::read(first, count, self.window_mut()) {
            return Ok(());
        }
        let tag = self.next_tag();
        self.ask_driver(&block::read_request(tag, first * BLOCK / SECTOR, count * BLOCK / SECTOR), tag)?;
        if !self.cold {
            cache::store(first, count, self.window());
        }
        Ok(())
    }

    /// Writes `count` blocks at `first` from the window (mejora 7).
    fn write_blocks(&mut self, first: u64, count: u64) -> Result<(), i64> {
        if count == 0 || count > WINDOW_PAGES || first.checked_add(count).is_none_or(|e| e > self.device_blocks) {
            return Err(error::IO);
        }
        let tag = self.next_tag();
        if let Err(e) = self.ask_driver(&block::write_request(tag, first * BLOCK / SECTOR, count * BLOCK / SECTOR), tag)
        {
            // Mejora 11: what is on the disk now is not known: it is read from the disk again.
            cache::empty();
            return Err(e);
        }
        cache::store(first, count, self.window());
        self.blocks_written += count;
        Ok(())
    }

    /// What was written is on the disk itself once this is done, not in the device's cache.
    fn flush(&mut self) -> Result<(), i64> {
        if self.device_can & block::ready::FLUSH == 0 {
            return Ok(()); // the device has no cache to empty
        }
        let tag = self.next_tag();
        self.ask_driver(&block::flush_request(tag), tag)
    }

    /// Copies the content of `inode` from `position` into `out`: how many bytes.
    /// Bytes of a disk inode, from `position`; with a seal, only once its content is checked.
    fn read(&mut self, inode: &Inode, position: u64, out: &mut [u8]) -> Result<usize, i64> {
        if self.seal.is_some() {
            self.check_content(inode)?;
        }
        self.read_raw(inode, position, out)
    }

    /// Hito N11: the content of disk inode `inode`, read whole once and compared with the
    /// SHA-256 it keeps. One that does not match is IO from then on.
    fn check_content(&mut self, inode: &Inode) -> Result<(), i64> {
        let n = inode.number;
        if bit(&self.bad, n) {
            return Err(error::IO);
        }
        if bit(&self.checked, n) {
            return Ok(());
        }
        let mut hash = Sha256::new();
        let mut block = 0;
        while block < inode.blocks {
            let count = (inode.blocks - block).min(WINDOW_PAGES);
            self.read_blocks(inode.first + block, count)?;
            let len = ((count * BLOCK).min(inode.size - block * BLOCK)) as usize;
            hash.update(&self.window()[..len]);
            block += count;
        }
        self.checked_bytes += inode.size;
        if hash.finish() != inode.sha256 {
            set_bit(&mut self.bad, n);
            self.bad_contents += 1;
            return Err(error::IO);
        }
        set_bit(&mut self.checked, n);
        self.checked_contents += 1;
        Ok(())
    }

    /// U1: who the request is from: its uid, gid and groups; none for the kernel itself. A number
    /// the kernel never gave is nobody's.
    fn who(&self) -> Option<(u32, u32, [u32; 4], usize)> {
        const NOBODY: (u32, u32, [u32; 4], usize) = (u32::MAX - 1, u32::MAX - 1, [0; 4], 0);
        let n = (self.cred as usize).checked_sub(1)?;
        Some(self.creds.get(n).copied().flatten().unwrap_or(NOBODY))
    }

    /// U1: whether the request may do `want` (4 read, 2 write, 1 run or go through) on `node`, by
    /// Linux's rules for who is not root: the owner's bits, else the group's, else the others'.
    fn permits(&mut self, node: Node, want: u32) -> Result<(), i64> {
        if self.cred == 0 {
            return Ok(());
        }
        let a = self.attributes(node)?;
        self.permits_of(&a, want)
    }

    /// `permits`, with the node's attributes already read.
    fn permits_of(&self, a: &Attributes, want: u32) -> Result<(), i64> {
        let Some((uid, gid, groups, n)) = self.who() else { return Ok(()) };
        let bits = if a.uid == uid {
            a.mode >> 6
        } else if a.gid == gid || groups[..n].contains(&a.gid) {
            a.mode >> 3
        } else {
            a.mode
        } & 7;
        if bits & want == want { Ok(()) } else { Err(error::ACCESS) }
    }

    /// U1: whether it may make, remove or rename a name in folder `dir` (w and x on it); with
    /// the sticky bit, removing or renaming `node` only if it or the folder is its own (EPERM).
    fn may_change_in(&mut self, dir: Node, node: Option<Node>) -> Result<(), i64> {
        self.permits(dir, 3)?;
        let (Some((uid, ..)), Some(node)) = (self.who(), node) else { return Ok(()) };
        let d = self.attributes(dir)?;
        if d.mode & 0o1000 != 0 && d.uid != uid && self.attributes(node)?.uid != uid {
            return Err(error::NOT_PERMITTED);
        }
        Ok(())
    }

    /// U1: whether it may change `node`'s permissions or group: only its owner.
    fn may_own(&mut self, node: Node) -> Result<(), i64> {
        let Some((uid, ..)) = self.who() else { return Ok(()) };
        if self.attributes(node)?.uid == uid { Ok(()) } else { Err(error::NOT_PERMITTED) }
    }

    /// U1: a new node of the layer, in folder `dir`, is the request's (the kernel's own: OWNER),
    /// with the folder's group if the folder has setgid.
    fn own(&mut self, id: usize, dir: Node) -> Result<(), i64> {
        let (uid, mut gid) = self.who().map_or((OWNER, OWNER), |(uid, gid, ..)| (uid, gid));
        let d = self.attributes(dir)?;
        if d.mode & 0o2000 != 0 {
            gid = d.gid;
        }
        let u = self.upper_mut(id);
        (u.uid, u.gid) = (uid, gid);
        Ok(())
    }

    /// Hito N11: whether `path` (absolute, its links followed) may change: always without a
    /// seal; with one, only inside a data place.
    /// Mejora 10: and only inside the request's confinement, if it has one.
    fn may_change(&self, path: &[u8]) -> Result<(), i64> {
        if let Some(places) = &self.data_places {
            let inside = places.iter().any(|place| path.starts_with(place) && path.get(place.len()) == Some(&b'/'));
            if !inside {
                return Err(error::READ_ONLY);
            }
        }
        self.may_write(path)
    }

    /// Bytes of a disk inode, from `position`, as the disk has them.
    fn read_raw(&mut self, inode: &Inode, position: u64, out: &mut [u8]) -> Result<usize, i64> {
        if position >= inode.size {
            return Ok(0);
        }
        let wanted = (out.len() as u64).min(inode.size - position);
        let mut done = 0u64;
        while done < wanted {
            let at = position + done;
            let block = at / BLOCK;
            let within = (at % BLOCK) as usize;
            // Mejora 11: a block the cache has is copied from it, not through the window.
            if !self.cold
                && let Some(kept) = cache::block(inode.first + block)
            {
                let n = (BLOCK as usize - within).min((wanted - done) as usize);
                out[done as usize..done as usize + n].copy_from_slice(&kept[within..within + n]);
                done += n as u64;
                continue;
            }
            let count = (wanted - done + within as u64).div_ceil(BLOCK).min(WINDOW_PAGES).min(inode.blocks - block);
            self.read_blocks(inode.first + block, count)?;
            let n = ((count * BLOCK) as usize - within).min((wanted - done) as usize);
            out[done as usize..done as usize + n].copy_from_slice(&self.window()[within..within + n]);
            done += n as u64;
        }
        Ok(done as usize)
    }

    /// ampliacion.md, I1: the volume's own blocks from `position` (a multiple of BLOCK), as many
    /// as `out` holds and the volume has, read from the disk itself (not through the cache, which
    /// they would only push out): what the installer copies, byte for byte.
    fn read_volume(&mut self, position: u64, out: &mut [u8]) -> Result<usize, i64> {
        if !position.is_multiple_of(BLOCK) {
            return Err(error::INVALID);
        }
        let first = position / BLOCK;
        let blocks = (out.len() as u64 / BLOCK).min(self.device_blocks.saturating_sub(first));
        let cold = core::mem::replace(&mut self.cold, true);
        let mut done = 0;
        let mut result = Ok(());
        while done < blocks {
            let n = (blocks - done).min(WINDOW_PAGES);
            result = self.read_blocks(first + done, n);
            if result.is_err() {
                break;
            }
            let at = (done * BLOCK) as usize;
            out[at..at + (n * BLOCK) as usize].copy_from_slice(&self.window()[..(n * BLOCK) as usize]);
            done += n;
        }
        self.cold = cold;
        result.map(|_| (blocks * BLOCK) as usize)
    }

    /// The whole content of a disk inode.
    fn read_all(&mut self, inode: &Inode) -> Result<Vec<u8>, i64> {
        let mut out = vec![0u8; inode.size as usize];
        let n = self.read(inode, 0, &mut out)?;
        out.truncate(n);
        Ok(out)
    }

    /// A disk folder's entries: (inode, kind of the disk, name).
    fn lower_entries(&mut self, dir: u32) -> Result<Vec<(u32, u16, Vec<u8>)>, i64> {
        if let Some(entries) = self.memo.as_ref().and_then(|m| m.get(&dir)) {
            return Ok(entries.clone());
        }
        let inode = self.inode(dir).ok_or(error::IO)?;
        let out = entries_of(&self.read_all(&inode)?);
        if let Some(memo) = self.memo.as_mut() {
            memo.insert(dir, out.clone());
        }
        Ok(out)
    }

    /// The entry called `name` in the disk folder `dir`: its inode.
    fn find(&mut self, dir: u32, name: &[u8]) -> Result<u32, i64> {
        self.lower_entries(dir)?.into_iter().find(|(_, _, n)| n == name).map(|(i, _, _)| i).ok_or(error::NOT_FOUND)
    }

    // --- The layer, and both together ----------------------------------------------------------

    fn upper(&self, id: usize) -> &Upper {
        self.nodes[id].as_ref().expect("a node that is there")
    }

    fn upper_mut(&mut self, id: usize) -> &mut Upper {
        self.nodes[id].as_mut().expect("a node that is there")
    }

    fn is_dir(&self, node: Node) -> bool {
        match node {
            Node::Lower(n) => self.inode(n).is_some_and(|i| i.kind == DIRECTORY),
            Node::Upper(id) => self.upper(id).kind == Kind::Directory,
        }
    }

    fn is_symlink(&self, node: Node) -> bool {
        match node {
            Node::Lower(n) => self.inode(n).is_some_and(|i| i.kind == SYMLINK),
            Node::Upper(id) => self.upper(id).kind == Kind::Symlink,
        }
    }

    fn target(&mut self, node: Node) -> Result<Vec<u8>, i64> {
        match node {
            Node::Lower(n) => {
                let inode = self.inode(n).ok_or(error::IO)?;
                self.read_all(&inode)
            }
            Node::Upper(id) => Ok(self.upper(id).target.clone()),
        }
    }

    /// The entry `name` in the folder found as `dir`: the layer's first, then the disk's,
    /// unless a whiteout hides it.
    fn child(&mut self, dir: &Found, name: &[u8]) -> Result<(Node, Vec<u8>, Option<u32>), i64> {
        let path = join(&dir.path, name);
        let lower = if self.whiteouts.contains(&path) {
            None
        } else {
            match dir.lower_dir {
                Some(d) => self.find(d, name).ok(),
                None => None,
            }
        };
        let lower_dir = lower.filter(|&n| self.inode(n).is_some_and(|i| i.kind == DIRECTORY));
        match self.names.get(&path) {
            Some(&id) => {
                let below = if self.upper(id).kind == Kind::Directory { lower_dir } else { None };
                Ok((Node::Upper(id), path, below))
            }
            None => match lower {
                Some(n) => Ok((Node::Lower(n), path, lower_dir)),
                None => Err(error::NOT_FOUND),
            },
        }
    }

    /// What `path` (absolute) names, its links followed (the last one too, if `follow`).
    /// Mejora 11: what it found before, if nothing that may change it was served since.
    fn resolve(&mut self, path: &[u8], follow: bool) -> Result<Found, i64> {
        // U1: by credentials too, as what one may go through another may not.
        let cred = self.cred;
        if let Some(found) = self.resolved[follow as usize].get(&cred).and_then(|m| m.get(path)) {
            return Ok(found.clone());
        }
        let found = self.trace(path, follow)?;
        if self.reading && matches!(found.node, Node::Lower(_)) {
            let remembered = self.resolved[follow as usize].entry(cred).or_default();
            if remembered.len() >= MAX_RESOLVED {
                remembered.clear();
            }
            remembered.insert(path.to_vec(), found.clone());
        }
        Ok(found)
    }

    /// `resolve`, folder by folder.
    fn trace(&mut self, path: &[u8], follow: bool) -> Result<Found, i64> {
        let mut todo: VecDeque<Vec<u8>> =
            normalize(path).split(|&c| c == b'/').filter(|p| !p.is_empty()).map(|p| p.to_vec()).collect();
        let mut here = Found { node: Node::Lower(1), path: b"/".to_vec(), lower_dir: Some(1) };
        let mut hops = 0;
        while let Some(part) = todo.pop_front() {
            if part.len() > 255 {
                return Err(error::NAME_TOO_LONG);
            }
            if !self.is_dir(here.node) {
                return Err(error::NOT_DIRECTORY);
            }
            self.permits(here.node, 1)?; // U1: going through it
            let (node, next, lower_dir) = self.child(&here, &part)?;
            if self.is_symlink(node) && (follow || !todo.is_empty()) {
                hops += 1;
                if hops > MAX_HOPS {
                    return Err(error::LOOP);
                }
                let target = self.target(node)?;
                let mut whole = if target.first() == Some(&b'/') { target } else { join(&here.path, &target) };
                for rest in &todo {
                    whole.push(b'/');
                    whole.extend_from_slice(rest);
                }
                todo = normalize(&whole).split(|&c| c == b'/').filter(|p| !p.is_empty()).map(|p| p.to_vec()).collect();
                here = Found { node: Node::Lower(1), path: b"/".to_vec(), lower_dir: Some(1) };
                continue;
            }
            here = Found { node, path: next, lower_dir };
        }
        Ok(here)
    }

    /// The folder `path` is in (followed), and `path`'s own last part.
    fn parent_of(&mut self, path: &[u8]) -> Result<(Found, Vec<u8>), i64> {
        let (dir, name) = split_last(path);
        if name.is_empty() {
            return Err(error::EXISTS); // the root
        }
        let found = self.resolve(&dir, true)?;
        if !self.is_dir(found.node) {
            return Err(error::NOT_DIRECTORY);
        }
        Ok((found, name))
    }

    fn attributes(&mut self, node: Node) -> Result<Attributes, i64> {
        match node {
            Node::Lower(n) => {
                let mut a = self.inode(n).ok_or(error::IO)?.attributes();
                // T3: a folder of the disk that changed since.
                if let Some((t, _)) = self.dir_times.get(&n) {
                    (a.atime, a.atime_ns, a.mtime, a.mtime_ns, a.ctime, a.ctime_ns) =
                        (t[0].0, t[0].1, t[1].0, t[1].1, t[2].0, t[2].1);
                }
                Ok(a)
            }
            Node::Upper(id) => {
                let u = self.upper(id);
                let kind = match u.kind {
                    Kind::File => MODE_FILE,
                    Kind::Directory => MODE_DIRECTORY,
                    Kind::Symlink => MODE_SYMLINK,
                    Kind::Socket => MODE_SOCKET,
                    Kind::Fifo => MODE_FIFO,
                };
                let size = match u.kind {
                    Kind::File => u.size,
                    Kind::Symlink => u.target.len() as u64,
                    Kind::Directory => 4096,
                    Kind::Socket | Kind::Fifo => 0,
                };
                Ok(Attributes {
                    inode: LAYER_INODES + id as u64,
                    mode: kind | (u.mode as u32 & 0o7777),
                    uid: u.uid,
                    gid: u.gid,
                    links: if u.kind == Kind::Directory { 2 } else { u.names.max(1) },
                    size,
                    mtime: u.times[1].0,
                    mtime_ns: u.times[1].1,
                    atime: u.times[0].0,
                    atime_ns: u.times[0].1,
                    ctime: u.times[2].0,
                    ctime_ns: u.times[2].1,
                    blocks: 0,
                })
            }
        }
    }

    /// T3: dates of `node` (at `path`) become now: access, modification and change of status, as
    /// `which` says. A file of the disk is copied up before it changes, so only a folder of the
    /// disk keeps its dates here (`dir_times`).
    fn stamp(&mut self, node: Node, path: &[u8], which: [bool; 3]) {
        let now = self.now;
        let times = match node {
            Node::Upper(id) => &mut self.upper_mut(id).times,
            Node::Lower(n) => {
                let Some(inode) = self.inode(n).filter(|i| i.kind == DIRECTORY) else { return };
                let base = [(inode.mtime, inode.mtime_ns); 3];
                &mut self.dir_times.entry(n).or_insert((base, path.to_vec())).0
            }
        };
        for (t, &w) in times.iter_mut().zip(which.iter()) {
            if w {
                *t = now;
            }
        }
    }

    fn new_node(&mut self, kind: Kind, mode: u16) -> usize {
        let node = Upper {
            kind,
            mode,
            uid: OWNER,
            gid: OWNER,
            size: 0,
            pages: Vec::new(),
            target: Vec::new(),
            names: 1,
            open: 0,
            disk: None,
            dirty: true,
            mapped: false,
            times: [self.now; 3],
        };
        match self.free_nodes.pop() {
            Some(id) => {
                self.nodes[id] = Some(node);
                id
            }
            None => {
                self.nodes.push(Some(node));
                self.nodes.len() - 1
            }
        }
    }

    /// A node with no name and no handle goes, with its pages.
    fn maybe_free(&mut self, id: usize) {
        let u = self.upper(id);
        if u.names > 0 || u.open > 0 {
            return;
        }
        let pages = core::mem::take(&mut self.upper_mut(id).pages);
        for at in pages.into_iter().filter(|&a| a != 0) {
            self.let_go_page(at);
        }
        self.nodes[id] = None;
        self.free_nodes.push(id);
    }

    /// A fresh page of the layer, zeroed: its address here.
    fn fresh_page(&mut self) -> Result<u64, i64> {
        if self.layer_pages >= MAX_LAYER_PAGES {
            return Err(error::NO_SPACE);
        }
        let (at, reused) = match self.free_pages.pop() {
            Some(at) => (at, true),
            None => (self.next_page, false),
        };
        if memory(at, 1) != 0 {
            if reused {
                self.free_pages.push(at);
            }
            return Err(error::NO_SPACE);
        }
        if !reused {
            self.next_page += PAGE;
        }
        self.layer_pages += 1;
        Ok(at)
    }

    fn let_go_page(&mut self, at: u64) {
        unmap(at, 1);
        self.free_pages.push(at);
        self.layer_pages -= 1;
    }

    /// The layer file `id` has its pages up to `count`, made where missing (zeros).
    fn ensure_pages(&mut self, id: usize, count: usize) -> Result<(), i64> {
        if self.upper(id).pages.len() < count {
            self.upper_mut(id).pages.resize(count, 0);
        }
        for i in 0..count {
            if self.upper(id).pages[i] == 0 {
                let at = self.fresh_page()?;
                self.upper_mut(id).pages[i] = at;
            }
        }
        Ok(())
    }

    fn write_upper(&mut self, id: usize, position: u64, data: &[u8]) -> Result<usize, i64> {
        let end = position.checked_add(data.len() as u64).ok_or(error::INVALID)?;
        let first = (position / PAGE) as usize;
        let last = end.div_ceil(PAGE) as usize;
        if last > self.upper(id).pages.len() {
            self.upper_mut(id).pages.resize(last, 0);
        }
        for i in first..last {
            if self.upper(id).pages[i] == 0 {
                let at = self.fresh_page()?;
                self.upper_mut(id).pages[i] = at;
            }
        }
        let mut done = 0;
        while done < data.len() {
            let at = position + done as u64;
            let page = self.upper(id).pages[(at / PAGE) as usize];
            let within = (at % PAGE) as usize;
            let n = (PAGE as usize - within).min(data.len() - done);
            unsafe { core::ptr::copy_nonoverlapping(data[done..].as_ptr(), (page as *mut u8).add(within), n) };
            done += n;
        }
        let u = self.upper_mut(id);
        u.size = u.size.max(end);
        u.dirty = true;
        Ok(data.len())
    }

    fn read_upper(&self, id: usize, position: u64, out: &mut [u8]) -> usize {
        let u = self.upper(id);
        if position >= u.size {
            return 0;
        }
        let wanted = (out.len() as u64).min(u.size - position) as usize;
        let mut done = 0;
        while done < wanted {
            let at = position + done as u64;
            let within = (at % PAGE) as usize;
            let n = (PAGE as usize - within).min(wanted - done);
            match u.pages.get((at / PAGE) as usize).copied().unwrap_or(0) {
                0 => out[done..done + n].fill(0),
                page => unsafe {
                    core::ptr::copy_nonoverlapping((page as *const u8).add(within), out[done..].as_mut_ptr(), n)
                },
            }
            done += n;
        }
        wanted
    }

    fn truncate_upper(&mut self, id: usize, size: u64) {
        let keep = size.div_ceil(PAGE) as usize;
        let u = self.upper_mut(id);
        let gone: Vec<u64> = if u.pages.len() > keep { u.pages.split_off(keep) } else { Vec::new() };
        // What is left of the last page past the end reads as zeros from now on.
        if !size.is_multiple_of(PAGE)
            && let Some(&page) = u.pages.get(keep - 1)
            && page != 0
        {
            unsafe {
                core::ptr::write_bytes((page as *mut u8).add((size % PAGE) as usize), 0, (PAGE - size % PAGE) as usize)
            };
        }
        u.size = size;
        u.dirty = true;
        for at in gone.into_iter().filter(|&a| a != 0) {
            self.let_go_page(at);
        }
    }

    /// A disk file, link or folder at `path` becomes the layer's (its bytes copied up). It
    /// keeps its disk inode's number when it is kept (mejora 7).
    fn copy_up(&mut self, path: &[u8], n: u32) -> Result<usize, i64> {
        self.may_change(path)?;
        let id = self.copy_of(n)?;
        let u = self.upper_mut(id);
        u.disk = Some(n);
        u.names += 1;
        self.names.insert(path.to_vec(), id);
        Ok(id)
    }

    /// A node of the layer with the bytes of disk inode `n` (a folder's, empty), and no name.
    fn copy_of(&mut self, n: u32) -> Result<usize, i64> {
        let inode = self.inode(n).ok_or(error::IO)?;
        let kind = match inode.kind {
            DIRECTORY => Kind::Directory,
            SYMLINK => Kind::Symlink,
            _ => Kind::File,
        };
        let id = self.new_node(kind, inode.mode);
        self.upper_mut(id).names = 0;
        self.upper_mut(id).times = [(inode.mtime, inode.mtime_ns); 3]; // T3: the disk's date
        (self.upper_mut(id).uid, self.upper_mut(id).gid) = (inode.uid, inode.gid);
        let copied = match kind {
            Kind::File => {
                let mut position = 0;
                let mut chunk = vec![0u8; 65536];
                let mut result = Ok(());
                while position < inode.size {
                    let got = match self.read(&inode, position, &mut chunk) {
                        Ok(0) => break,
                        Ok(got) => got,
                        Err(e) => {
                            result = Err(e);
                            break;
                        }
                    };
                    if let Err(e) = self.write_upper(id, position, &chunk[..got]) {
                        result = Err(e);
                        break;
                    }
                    position += got as u64;
                }
                result
            }
            Kind::Symlink => self.read_all(&inode).map(|target| self.upper_mut(id).target = target),
            _ => Ok(()),
        };
        if let Err(e) = copied {
            self.maybe_free(id); // no name and no handle: it goes, with its pages
            return Err(e);
        }
        Ok(id)
    }

    /// The folder found as `dir`, merged: each name with its node, the layer's over the
    /// disk's, the whiteouts hidden, in name order; and the disk folder's own entries, as read.
    #[allow(clippy::type_complexity)]
    fn merged(&mut self, dir: &Found) -> Result<(Vec<(Vec<u8>, Node)>, Vec<(u32, u16, Vec<u8>)>), i64> {
        let lower = match dir.lower_dir {
            Some(d) => self.lower_entries(d)?,
            None => Vec::new(),
        };
        let mut all: BTreeMap<Vec<u8>, Node> = BTreeMap::new();
        for (n, _, name) in &lower {
            if !self.whiteouts.contains(&join(&dir.path, name)) {
                all.insert(name.clone(), Node::Lower(*n));
            }
        }
        let prefix = join(&dir.path, b"");
        for (path, &id) in self.names.range(prefix.clone()..) {
            if !path.starts_with(&prefix) {
                break;
            }
            let name = &path[prefix.len()..];
            if name.is_empty() || name.contains(&b'/') {
                continue;
            }
            all.insert(name.to_vec(), Node::Upper(id));
        }
        Ok((all.into_iter().collect(), lower))
    }

    /// The folder found as `dir`, its entries merged: (inode, kind of the dirent, name), the
    /// layer's over the disk's, the whiteouts hidden, in name order.
    fn merged_entries(&mut self, dir: &Found) -> Result<Vec<(u64, u8, Vec<u8>)>, i64> {
        let (all, _) = self.merged(dir)?;
        let mut out = Vec::with_capacity(all.len());
        for (name, node) in all {
            let (n, k) = match node {
                Node::Lower(n) => {
                    let k = match self.inode(n).map(|i| i.kind) {
                        Some(DIRECTORY) => KIND_DIRECTORY,
                        Some(SYMLINK) => KIND_SYMLINK,
                        _ => KIND_FILE,
                    };
                    (n as u64, k)
                }
                Node::Upper(id) => {
                    let k = match self.upper(id).kind {
                        Kind::File => KIND_FILE,
                        Kind::Directory => KIND_DIRECTORY,
                        Kind::Symlink => KIND_SYMLINK,
                        Kind::Socket => KIND_SOCKET,
                        Kind::Fifo => KIND_FIFO,
                    };
                    (LAYER_INODES + id as u64, k)
                }
            };
            out.push((n, k, name));
        }
        Ok(out)
    }

    /// Removes the name `path` (found as `node`): the layer's name goes, and the disk's is
    /// hidden by a whiteout.
    fn remove_name(&mut self, path: &[u8], node: Node) {
        if let Node::Upper(id) = node {
            self.names.remove(path);
            let u = self.upper_mut(id);
            u.names = u.names.saturating_sub(1);
            self.maybe_free(id);
        }
        // A disk entry there (whether or not the layer had it above): hidden from now on.
        let (dir, name) = split_last(path);
        if let Ok(parent) = self.resolve(&dir, true)
            && let Some(d) = parent.lower_dir
            && self.find(d, &name).is_ok()
        {
            self.whiteouts.insert(path.to_vec());
        }
    }

    fn new_handle(&mut self, h: Handle) -> Result<i64, i64> {
        if let Node::Upper(id) = h.node {
            self.upper_mut(id).open += 1;
        }
        if let Some(i) = self.handles.iter().position(|h| h.is_none()) {
            self.handles[i] = Some(h);
            return Ok(i as i64);
        }
        if self.handles.len() >= MAX_HANDLES {
            if let Node::Upper(id) = h.node {
                self.upper_mut(id).open -= 1;
            }
            return Err(error::TOO_MANY_OPEN);
        }
        self.handles.push(Some(h));
        Ok(self.handles.len() as i64 - 1)
    }

    fn handle(&self, n: u64) -> Result<&Handle, i64> {
        self.handles.get(n as usize).and_then(|h| h.as_ref()).ok_or(error::BAD_HANDLE)
    }

    fn close(&mut self, n: u64) -> Result<(), i64> {
        let h = self.handles.get_mut(n as usize).and_then(|h| h.take()).ok_or(error::BAD_HANDLE)?;
        if let Node::Upper(id) = h.node {
            self.upper_mut(id).open -= 1;
            self.let_go_kept(id, &h.path);
            self.maybe_free(id);
        }
        Ok(())
    }

    /// Mejora 7: a file a commit kept while it was open, unchanged since and open no more,
    /// leaves the layer: the disk has it, with the same number, under the same name.
    fn let_go_kept(&mut self, id: usize, path: &[u8]) {
        let u = self.upper(id);
        let Some(n) = u.disk else { return };
        // L2: only one with this name alone (a file with others stays the layer's).
        if u.open > 0 || u.dirty || u.mapped || u.names != 1 || u.kind != Kind::File {
            return;
        }
        if self.names.get(path) != Some(&id) || self.whiteouts.contains(path) {
            return; // renamed since, or its name was the disk's to hide
        }
        let (dir, name) = split_last(path);
        let Ok(parent) = self.resolve(&dir, true) else { return };
        let Some(d) = parent.lower_dir else { return };
        if self.find(d, &name) != Ok(n) {
            return;
        }
        self.names.remove(path);
        let u = self.upper_mut(id);
        u.names = u.names.saturating_sub(1);
    }

    /// Writes the entries of the folder open as handle `h`, from where it is, as records that
    /// fit in `out`: how many bytes. "." and "..", then the folder's own.
    fn entries(&mut self, h: u64, out: &mut [u8]) -> Result<usize, i64> {
        let handle = self.handle(h)?.clone();
        let found = Found { node: handle.node, path: handle.path.clone(), lower_dir: handle.lower_dir };
        let own = match found.node {
            Node::Lower(n) => n as u64,
            Node::Upper(id) => LAYER_INODES + id as u64,
        };
        let parent = {
            let (dir, _) = split_last(&found.path);
            match self.resolve(&dir, true) {
                Ok(p) => self.attributes(p.node).map(|a| a.inode).unwrap_or(own),
                Err(_) => own,
            }
        };
        let mut list = vec![(own, KIND_DIRECTORY, b".".to_vec()), (parent, KIND_DIRECTORY, b"..".to_vec())];
        list.extend(self.merged_entries(&found)?);
        let mut written = 0;
        let mut index = handle.position as usize;
        while index < list.len() {
            let (number, kind, name) = &list[index];
            let length = entry_length(name.len());
            if written + length > out.len() {
                if written == 0 {
                    return Err(error::INVALID);
                }
                break;
            }
            let r = &mut out[written..written + length];
            r.fill(0);
            r[0..8].copy_from_slice(&number.to_le_bytes());
            r[8..16].copy_from_slice(&(index as u64 + 1).to_le_bytes());
            r[16..18].copy_from_slice(&(length as u16).to_le_bytes());
            r[18] = *kind;
            r[19..19 + name.len()].copy_from_slice(name);
            written += length;
            index += 1;
        }
        if let Some(Some(h)) = self.handles.get_mut(h as usize) {
            h.position = index as u64;
        }
        Ok(written)
    }

    /// Every file of the disk checked against the SHA-256 its inode keeps, and one line per
    /// file written to `out`: "<sha256> <path> ok|BAD". Folders and links are checked too,
    /// without a line; a bad folder makes the answer an error.
    /// Since mejora 7 it walks the tree from the root (commit.rs), so that an inode may come
    /// before the folder it is in, and an inode in use that no folder reaches is an error too.
    fn verify(&mut self, out: &mut [u8]) -> Result<usize, i64> {
        let table = core::mem::take(&mut self.table);
        let walked = self.walk(&table, self.inodes, self.blocks, self.superblocks(), Some(out));
        self.table = table;
        let walked = walked?;
        if walked.whole { Ok(walked.written) } else { Err(error::IO) }
    }

    /// Reads the superblock that counts and the inode table, and checks the table (commit.rs).
    /// With a seal (hito N11), the table has to be the seal's, and the data places come from
    /// the sealed disk itself.
    fn mount(&mut self) {
        match self.load() {
            Ok(mounted) => self.take(mounted),
            Err(why) => fail(why),
        }
        let Some(seal) = self.seal else { return };
        if self.table_sha256 != seal {
            fail("fs: this disk does not match the seal the kernel carries: it is not the sealed system");
        }
        let words = self.inodes / 64 + 1;
        self.checked = vec![0; words];
        self.bad = vec![0; words];
        let places = match self.resolve(b"/etc/helix/data", true) {
            Ok(Found { node: Node::Lower(n), .. }) => match self.inode(n) {
                Some(inode) => self.read_all(&inode).unwrap_or_default(),
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        let places: Vec<Vec<u8>> = places
            .split(|&c| c == b'\n')
            .map(|l| normalize(l.trim_ascii()))
            .filter(|p| p.len() > 1 && p.first() == Some(&b'/'))
            .collect();
        let mut said = Vec::from(&b"fs: the disk matches the seal the kernel carries; data places:"[..]);
        for place in &places {
            said.push(b' ');
            said.extend_from_slice(place);
        }
        write(core::str::from_utf8(&said).unwrap_or("fs: the disk matches the seal the kernel carries"));
        self.data_places = Some(places);
    }

    /// SEAL: what the seal says (fs-protocol.rs).
    fn seal_state(&self, out: &mut [u8]) -> usize {
        let all: u64 = (1..=self.inodes as u32).filter_map(|n| self.inode(n)).map(|i| i.size).sum();
        let values = [self.seal.is_some() as u64, self.checked_contents, self.checked_bytes, self.bad_contents, all];
        for (i, v) in values.iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        let mut at = values.len() * 8;
        for place in self.data_places.iter().flatten() {
            if at + place.len() + 1 > out.len() {
                break;
            }
            out[at..at + place.len()].copy_from_slice(place);
            out[at + place.len()] = b'\n';
            at += place.len() + 1;
        }
        at
    }

    // --- Requests ------------------------------------------------------------------------------

    fn open(&mut self, path: &[u8], must_be_folder: bool, page: &mut [u8]) -> Result<i64, i64> {
        // Nothing resolved yet: a refusal on the way (a folder it may not search) says no path,
        // and the kernel never reads what is left of the request there as one.
        put_path(page, b"");
        let found = self.resolve(path, true)?;
        // The path it is, before anything may refuse it: when a profile or the permissions do,
        // the kernel's law still sees what was asked for (N18: Wine's /etc/shadow through
        // dosdevices/z:, refused by its permissions before the law ever looked).
        put_path(page, &found.path);
        self.may_read(&found.path)?;
        let a = self.attributes(found.node)?;
        self.permits_of(&a, 4)?; // U1
        page[..ATTRIBUTES].copy_from_slice(&a.encode());
        if must_be_folder && !self.is_dir(found.node) {
            return Err(error::NOT_DIRECTORY);
        }
        self.new_handle(Handle {
            node: found.node,
            path: found.path,
            lower_dir: found.lower_dir,
            position: 0,
            append: false,
        })
    }

    /// CREATE: open to write, made if asked, emptied if asked; a disk file copied up first.
    fn create(&mut self, path: &[u8], flags: u64, mode: u64, page: &mut [u8], hops: u32) -> Result<i64, i64> {
        if flags & O_TMPFILE != 0 {
            return self.unnamed(path, mode, page);
        }
        let (dir, name) = self.parent_of(path)?;
        let follow = flags & O_NOFOLLOW == 0;
        let existing = match self.child(&dir, &name) {
            Ok((node, _, _)) if self.is_symlink(node) && follow => {
                // Through the link: what it names (which may not be there yet, if O_CREAT).
                if hops >= MAX_HOPS {
                    return Err(error::LOOP);
                }
                let target = self.target(node)?;
                let whole = if target.first() == Some(&b'/') { target } else { join(&dir.path, &target) };
                return self.create(&normalize(&whole), flags, mode, page, hops + 1);
            }
            Ok((node, at, lower_dir)) => Some((node, at, lower_dir)),
            Err(e) if e == error::NOT_FOUND => None,
            Err(e) => return Err(e),
        };
        let writes = flags & O_ACCMODE != 0;
        let made = existing.is_none();
        let (node, at, lower_dir) = match existing {
            Some(_) if flags & O_CREAT != 0 && flags & O_EXCL != 0 => return Err(error::EXISTS),
            Some((node, at, lower_dir)) => {
                if writes || flags & O_TRUNC != 0 {
                    self.may_write(&at)?;
                } else {
                    self.may_read(&at)?;
                }
                // U1: r to read it, w to write or empty it.
                let want = match flags & O_ACCMODE {
                    0 => 4,
                    1 => 2,
                    _ => 6,
                } | if flags & O_TRUNC != 0 { 2 } else { 0 };
                if !self.is_symlink(node) {
                    self.permits(node, want)?;
                }
                if self.is_dir(node) {
                    if writes || flags & O_TRUNC != 0 {
                        return Err(error::IS_DIRECTORY);
                    }
                } else if flags & O_DIRECTORY != 0 {
                    return Err(error::NOT_DIRECTORY);
                }
                if self.is_symlink(node) {
                    return Err(error::LOOP); // O_NOFOLLOW on a link, as Linux
                }
                let node = match node {
                    Node::Lower(n) if !self.is_dir(node) && (writes || flags & O_TRUNC != 0) => {
                        self.may_change(&at)?;
                        if flags & O_TRUNC != 0 {
                            let inode = self.inode(n).ok_or(error::IO)?;
                            let id = self.new_node(Kind::File, inode.mode);
                            (self.upper_mut(id).uid, self.upper_mut(id).gid) = (inode.uid, inode.gid);
                            self.upper_mut(id).disk = Some(n); // the same file, emptied
                            self.names.insert(at.clone(), id);
                            Node::Upper(id)
                        } else {
                            Node::Upper(self.copy_up(&at, n)?)
                        }
                    }
                    other => other,
                };
                if let Node::Upper(id) = node
                    && flags & O_TRUNC != 0
                    && self.upper(id).kind == Kind::File
                {
                    self.truncate_upper(id, 0);
                    self.stamp(node, b"", CONTENT); // T3
                }
                (node, at, lower_dir)
            }
            None if flags & O_CREAT != 0 => {
                if !self.is_dir(dir.node) {
                    return Err(error::NOT_DIRECTORY);
                }
                let at = join(&dir.path, &name);
                self.may_change(&at)?;
                self.may_change_in(dir.node, None)?; // U1
                let id = self.new_node(Kind::File, (mode & 0o7777) as u16);
                self.own(id, dir.node)?;
                self.names.insert(at.clone(), id);
                self.stamp(dir.node, &dir.path, CONTENT); // T3: its folder changed
                (Node::Upper(id), at, None)
            }
            None => return Err(error::NOT_FOUND),
        };
        page[..ATTRIBUTES].copy_from_slice(&self.attributes(node)?.encode());
        put_path(page, &at);
        // I2: after the path's ending 0, whether this made the file (inotify's IN_CREATE).
        let end = ATTRIBUTES + at.len().min(page.len() - ATTRIBUTES - 1) + 1;
        if end < page.len() {
            page[end] = made as u8;
        }
        self.new_handle(Handle { node, path: at, lower_dir, position: 0, append: flags & O_APPEND != 0 })
    }

    /// O_TMPFILE (hito N12, the kernel's memfd_create): a file of the layer with no name, in the
    /// folder `path`, there while a handle has it.
    fn unnamed(&mut self, path: &[u8], mode: u64, page: &mut [u8]) -> Result<i64, i64> {
        let found = self.resolve(path, true)?;
        if !self.is_dir(found.node) {
            return Err(error::NOT_DIRECTORY);
        }
        // Its handle's path, which no name in the folder leads to.
        let at = join(&found.path, b"#unnamed");
        self.may_change(&at)?;
        self.may_change_in(found.node, None)?; // U1
        let id = self.new_node(Kind::File, (mode & 0o7777) as u16);
        self.own(id, found.node)?;
        self.upper_mut(id).names = 0;
        let node = Node::Upper(id);
        page[..ATTRIBUTES].copy_from_slice(&self.attributes(node)?.encode());
        put_path(page, &at);
        self.new_handle(Handle { node, path: at, lower_dir: None, position: 0, append: false })
    }

    fn mkdir(&mut self, path: &[u8], mode: u64) -> Result<i64, i64> {
        let (dir, name) = self.parent_of(path)?;
        if self.child(&dir, &name).is_ok() {
            return Err(error::EXISTS);
        }
        let at = join(&dir.path, &name);
        self.may_change(&at)?;
        self.may_change_in(dir.node, None)?; // U1
        let id = self.new_node(Kind::Directory, (mode & 0o7777) as u16);
        self.own(id, dir.node)?;
        // A folder in a setgid one is setgid too, as on Linux.
        if self.attributes(dir.node)?.mode & 0o2000 != 0 {
            self.upper_mut(id).mode |= 0o2000;
        }
        self.names.insert(at, id);
        self.stamp(dir.node, &dir.path, CONTENT); // T3: its folder changed
        Ok(0)
    }

    /// A socket's name, or (F2, `fifo`) a named pipe, at `path`.
    fn mksock(&mut self, path: &[u8], mode: u64, fifo: bool, page: &mut [u8]) -> Result<i64, i64> {
        let (dir, name) = self.parent_of(path)?;
        if self.child(&dir, &name).is_ok() {
            return Err(error::EXISTS);
        }
        self.may_change(&join(&dir.path, &name))?;
        self.may_change_in(dir.node, None)?; // U1
        let kind = if fifo { Kind::Fifo } else { Kind::Socket };
        let id = self.new_node(kind, (mode & 0o7777) as u16);
        self.own(id, dir.node)?;
        self.names.insert(join(&dir.path, &name), id);
        self.stamp(dir.node, &dir.path, CONTENT); // T3: its folder changed
        page[..ATTRIBUTES].copy_from_slice(&self.attributes(Node::Upper(id))?.encode());
        Ok(0)
    }

    /// STATS: what the layer holds.
    fn stats(&self, out: &mut [u8]) -> usize {
        let nodes = self.nodes.len() - self.free_nodes.len();
        let handles = self.handles.iter().filter(|h| h.is_some()).count();
        let values =
            [self.layer_pages, nodes as u64, handles as u64, self.names.len() as u64, self.whiteouts.len() as u64];
        for (i, v) in values.iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        values.len() * 8
    }

    /// L2: another name, `to`, for the file at `from` (its last link followed if `follow`) or that
    /// handle `h` has open (an O_TMPFILE's): a node of the layer (copied up if it was the disk's)
    /// with one more name. A folder cannot have two (NOT_PERMITTED), as on Linux; and, as Linux's
    /// protected_hardlinks, only who may read and write the file gives it another.
    fn link(&mut self, from: Option<&[u8]>, h: Option<u64>, to: &[u8], follow: bool) -> Result<i64, i64> {
        let (node, source) = match (from, h) {
            (Some(from), _) => {
                let found = self.resolve(from, follow)?;
                (found.node, found.path)
            }
            (None, Some(h)) => {
                let handle = self.handle(h)?;
                (handle.node, handle.path.clone())
            }
            _ => return Err(error::INVALID),
        };
        if self.is_dir(node) {
            return Err(error::NOT_PERMITTED);
        }
        self.permits(node, 6).map_err(|_| error::NOT_PERMITTED)?;
        let (dir, name) = self.parent_of(to)?;
        if self.child(&dir, &name).is_ok() {
            return Err(error::EXISTS);
        }
        let at = join(&dir.path, &name);
        self.may_change(&at)?;
        self.may_change_in(dir.node, None)?; // U1
        let id = match node {
            Node::Upper(id) => id,
            Node::Lower(n) => {
                let id = self.copy_up(&source, n)?;
                // The handles that had the disk's file by that name have the layer's now.
                let mut moved = 0;
                for open in self.handles.iter_mut().flatten() {
                    if open.node == Node::Lower(n) && open.path == source {
                        open.node = Node::Upper(id);
                        moved += 1;
                    }
                }
                self.upper_mut(id).open += moved;
                id
            }
        };
        self.names.insert(at, id);
        self.upper_mut(id).names += 1;
        self.stamp(Node::Upper(id), b"", STATUS); // T3: one name more
        self.stamp(dir.node, &dir.path, CONTENT);
        Ok(0)
    }

    /// T3: SETTIMES: the access and modification dates of the handle's file or the path's (the
    /// slot's data: two timespecs, UTIME_NOW or UTIME_OMIT in their nanoseconds); its change of
    /// status, now. Explicit dates are its owner's to set; now, also whoever may write it.
    fn set_times(&mut self, r: &Request, path: &[u8], data: &[u8]) -> Result<i64, i64> {
        let (node, at) = if r.path == 0 {
            let h = self.handle(r.handle)?;
            (h.node, h.path.clone())
        } else {
            let found = self.resolve(path, r.length != 1)?;
            (found.node, found.path)
        };
        let word = |i: usize| i64::from_le_bytes(data[i..i + 8].try_into().unwrap());
        let asked = [(word(0), word(8)), (word(16), word(24))];
        let explicit = asked.iter().any(|&(_, ns)| ns != UTIME_NOW && ns != UTIME_OMIT);
        if explicit {
            self.may_own(node)?;
        } else if self.may_own(node).is_err() {
            self.permits(node, 2)?;
        }
        self.may_change(&at)?;
        let node = match node {
            Node::Lower(n) if !self.is_dir(node) => Node::Upper(self.copy_up(&at, n)?),
            other => other,
        };
        self.stamp(node, &at, STATUS);
        let now = self.now;
        let times = match node {
            Node::Upper(id) => {
                self.upper_mut(id).dirty = true;
                &mut self.upper_mut(id).times
            }
            Node::Lower(n) => &mut self.dir_times.get_mut(&n).ok_or(error::IO)?.0,
        };
        for (t, &(s, ns)) in times.iter_mut().zip(asked.iter()) {
            match ns {
                UTIME_OMIT => {}
                UTIME_NOW => *t = now,
                _ => *t = (s, ns as u32),
            }
        }
        Ok(0)
    }

    fn symlink(&mut self, target: &[u8], path: &[u8]) -> Result<i64, i64> {
        let (dir, name) = self.parent_of(path)?;
        if self.child(&dir, &name).is_ok() {
            return Err(error::EXISTS);
        }
        self.may_change(&join(&dir.path, &name))?;
        self.may_change_in(dir.node, None)?; // U1
        let id = self.new_node(Kind::Symlink, 0o777);
        self.own(id, dir.node)?;
        self.upper_mut(id).target = target.to_vec();
        self.names.insert(join(&dir.path, &name), id);
        self.stamp(dir.node, &dir.path, CONTENT); // T3: its folder changed
        Ok(0)
    }

    fn unlink(&mut self, path: &[u8], folder: bool) -> Result<i64, i64> {
        let (dir, name) = self.parent_of(path)?;
        let (node, at, lower_dir) = self.child(&dir, &name)?;
        if folder {
            if !self.is_dir(node) {
                return Err(error::NOT_DIRECTORY);
            }
            let found = Found { node, path: at.clone(), lower_dir };
            if !self.merged_entries(&found)?.is_empty() {
                return Err(error::NOT_EMPTY);
            }
        } else if self.is_dir(node) {
            return Err(error::IS_DIRECTORY);
        }
        self.may_change(&at)?;
        self.may_change_in(dir.node, Some(node))?; // U1
        self.remove_name(&at, node);
        self.stamp(dir.node, &dir.path, CONTENT); // T3: its folder changed
        Ok(0)
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<i64, i64> {
        let (from_dir, from_name) = self.parent_of(from)?;
        let (node, from_at, from_lower) = self.child(&from_dir, &from_name)?;
        let (to_dir, to_name) = self.parent_of(to)?;
        let to_at = join(&to_dir.path, &to_name);
        if from_at == to_at {
            return Ok(0);
        }
        self.may_change(&from_at)?;
        self.may_change(&to_at)?;
        // U1: w and x on both folders, and the sticky bit for what goes and what it replaces.
        self.may_change_in(from_dir.node, Some(node))?;
        let replaced = self.child(&to_dir, &to_name).ok().map(|(old, _, _)| old);
        self.may_change_in(to_dir.node, replaced)?;
        if to_at.starts_with(&from_at) && to_at.get(from_at.len()) == Some(&b'/') {
            return Err(error::INVALID); // a folder into itself
        }
        let is_dir = self.is_dir(node);
        if let Ok((old, _, old_lower)) = self.child(&to_dir, &to_name) {
            // L2: two names of one file: nothing to do, as POSIX says.
            if old == node {
                return Ok(0);
            }
            match (is_dir, self.is_dir(old)) {
                (false, true) => return Err(error::IS_DIRECTORY),
                (true, false) => return Err(error::NOT_DIRECTORY),
                (true, true) => {
                    let found = Found { node: old, path: to_at.clone(), lower_dir: old_lower };
                    if !self.merged_entries(&found)?.is_empty() {
                        return Err(error::NOT_EMPTY);
                    }
                }
                _ => {}
            }
            self.remove_name(&to_at, old);
        }
        let id = match node {
            Node::Upper(id) => {
                if is_dir && from_lower.is_some() {
                    return Err(EXDEV); // a folder with the disk's under it, as overlayfs
                }
                self.names.remove(&from_at);
                id
            }
            Node::Lower(n) => {
                if is_dir {
                    return Err(EXDEV);
                }
                let id = self.copy_up(&from_at, n)?;
                self.names.remove(&from_at);
                id
            }
        };
        // A folder of the layer takes what is under it, names and whiteouts.
        if is_dir {
            let prefix = join(&from_at, b"");
            let under: Vec<(Vec<u8>, usize)> = self
                .names
                .range(prefix.clone()..)
                .take_while(|(p, _)| p.starts_with(&prefix))
                .map(|(p, &i)| (p.clone(), i))
                .collect();
            for (path, child) in under {
                self.names.remove(&path);
                let mut moved = join(&to_at, b"");
                moved.extend_from_slice(&path[prefix.len()..]);
                self.names.insert(moved, child);
            }
            let hidden: Vec<Vec<u8>> =
                self.whiteouts.range(prefix.clone()..).take_while(|p| p.starts_with(&prefix)).cloned().collect();
            for path in hidden {
                self.whiteouts.remove(&path);
                let mut moved = join(&to_at, b"");
                moved.extend_from_slice(&path[prefix.len()..]);
                self.whiteouts.insert(moved);
            }
        }
        self.names.insert(to_at, id);
        // The disk's entry it came from, if any, is hidden now.
        if let Some(d) = from_dir.lower_dir
            && self.find(d, &from_name).is_ok()
        {
            self.whiteouts.insert(from_at);
        }
        // T3: both folders changed, and what moved (its status).
        self.stamp(Node::Upper(id), b"", STATUS);
        self.stamp(from_dir.node, &from_dir.path, CONTENT);
        self.stamp(to_dir.node, &to_dir.path, CONTENT);
        Ok(0)
    }

    /// The layer node of `path` (followed), copied up from the disk if it was there.
    fn upper_of_path(&mut self, path: &[u8]) -> Result<usize, i64> {
        let found = self.resolve(path, true)?;
        self.may_write(&found.path)?;
        match found.node {
            Node::Upper(id) => Ok(id),
            Node::Lower(n) => {
                let id = self.copy_up(&found.path, n)?;
                Ok(id)
            }
        }
    }

    /// One request: its result, with whatever it writes in its slot.
    fn serve(&mut self, r: &Request) -> i64 {
        // Mejora 11: what resolve found stays only through requests that change neither the
        // layer nor the disk (a close of a disk file's handle changes nothing); any other
        // empties it first, and adds nothing to it.
        self.reading = match r.op {
            op::OPEN
            | op::LOOK_UP
            | op::READ
            | op::READ_AT
            | op::READ_INTO
            | op::ATTRIBUTES
            | op::ENTRIES
            | op::READLINK
            | op::SEEK
            | op::STATS
            | op::DISK
            | op::CACHE
            | op::RAW
            | op::CLOSE_ALL => true,
            op::CLOSE => matches!(self.handle(r.handle).map(|h| h.node), Ok(Node::Lower(_))),
            _ => false,
        };
        if !self.reading {
            self.resolved = [BTreeMap::new(), BTreeMap::new()];
        }
        if r.op == op::CLOSE_ALL {
            return 0; // every handle is the kernel's (hito N7): nothing goes with a task
        }
        // A close needs no slot: the kernel may send it without waiting (hito N7).
        if r.op == op::CLOSE {
            return self.close(r.handle).map_or_else(|e| e, |_| 0);
        }
        // U1: a set of credentials, from now on; no slot either.
        if r.op == op::CREDENTIALS {
            let n = (r.handle as usize).wrapping_sub(1);
            if n >= u16::MAX as usize {
                return error::INVALID;
            }
            let halves = |w: u64| [w as u32, (w >> 32) as u32];
            let [g0, g1] = halves(r.length);
            let [g2, g3] = halves(r.path);
            let [uid, gid] = halves(r.position);
            if self.creds.len() <= n {
                self.creds.resize(n + 1, None);
            }
            self.creds[n] = Some((uid, gid, [g0, g1, g2, g3], (r.confined as usize).min(4)));
            return 0;
        }
        if r.slot as usize >= SLOTS {
            return error::INVALID;
        }
        self.confined = r.confined;
        // U1: the permissions are of what a program asks; what the server does on its own (a
        // commit, VERIFY, CHECK...) is the kernel's.
        self.cred = match r.op {
            op::OPEN
            | op::LOOK_UP
            | op::CREATE
            | op::TRUNCATE
            | op::UNLINK
            | op::MKDIR
            | op::MKSOCK
            | op::RENAME
            | op::SYMLINK
            | op::LINK
            | op::SETTIMES
            | op::READLINK
            | op::CHMOD
            | op::CHOWN => r.cred,
            _ => 0,
        };
        let slot = slot_at(r.slot as usize);
        let page = unsafe { core::slice::from_raw_parts_mut(slot as *mut u8, 4096) };
        let data = unsafe { core::slice::from_raw_parts_mut((slot + DATA_OFFSET as u64) as *mut u8, SLOT_DATA) };
        let len = (r.path as usize).min(4095);
        let path: Vec<u8> = page[..len].to_vec();
        // Two paths in the slot, each with its ending 0 (RENAME, SYMLINK).
        let two = || -> Result<(Vec<u8>, Vec<u8>), i64> {
            let mut halves = path.splitn(2, |&c| c == 0);
            let first = halves.next().ok_or(error::INVALID)?.to_vec();
            let second = halves.next().ok_or(error::INVALID)?;
            let second = second.split(|&c| c == 0).next().unwrap_or(&[]).to_vec();
            if first.is_empty() || second.is_empty() { Err(error::NOT_FOUND) } else { Ok((first, second)) }
        };
        let result = match r.op {
            // ampliacion.md, I1: the volume's own blocks, for the kernel alone.
            op::RAW if r.cred != 0 => Err(error::ACCESS),
            op::RAW => {
                let length = (r.length.min(LOAN_SIZE) / BLOCK * BLOCK) as usize;
                let out = unsafe { core::slice::from_raw_parts_mut(loan_at(r.slot as usize) as *mut u8, length) };
                self.read_volume(r.position, out).map(|n| n as i64)
            }
            op::OPEN => self.open(&path, r.length != 0, page),
            op::LOOK_UP => self.resolve(&path, r.position & NO_FOLLOW == 0).and_then(|found| {
                if r.position & TO_CONNECT != 0 {
                    self.may_connect(&found.path)?;
                } else {
                    self.may_read(&found.path)?;
                }
                page[..ATTRIBUTES].copy_from_slice(&self.attributes(found.node)?.encode());
                Ok(0)
            }),
            op::READ | op::READ_AT | op::READ_INTO => self.handle(r.handle).cloned().and_then(|h| {
                if self.is_dir(h.node) {
                    return Err(error::IS_DIRECTORY);
                }
                let position = if r.op == op::READ { h.position } else { r.position };
                let out = if r.op == op::READ_INTO {
                    let length = r.length.min(LOAN_SIZE) as usize;
                    unsafe { core::slice::from_raw_parts_mut(loan_at(r.slot as usize) as *mut u8, length) }
                } else {
                    &mut data[..(r.length as usize).min(SLOT_DATA)]
                };
                let n = match h.node {
                    Node::Lower(n) => {
                        let inode = self.inode(n).ok_or(error::IO)?;
                        self.read(&inode, position, out)?
                    }
                    Node::Upper(id) => self.read_upper(id, position, out),
                };
                if r.op == op::READ
                    && let Some(Some(h)) = self.handles.get_mut(r.handle as usize)
                {
                    h.position += n as u64;
                }
                Ok(n as i64)
            }),
            op::WRITE | op::WRITE_AT => self.handle(r.handle).cloned().and_then(|h| {
                let Node::Upper(id) = h.node else { return Err(error::ACCESS) };
                if self.upper(id).kind != Kind::File {
                    return Err(error::IS_DIRECTORY);
                }
                let position = match r.op {
                    op::WRITE_AT => r.position,
                    _ if h.append => self.upper(id).size,
                    _ => h.position,
                };
                let n = (r.length as usize).min(SLOT_DATA);
                let wrote = self.write_upper(id, position, &data[..n])?;
                if wrote > 0 {
                    self.stamp(Node::Upper(id), b"", CONTENT); // T3
                }
                if r.op == op::WRITE
                    && let Some(Some(h)) = self.handles.get_mut(r.handle as usize)
                {
                    h.position = position + wrote as u64;
                }
                Ok(wrote as i64)
            }),
            op::SEEK => self.handle(r.handle).cloned().and_then(|h| {
                let size = self.attributes(h.node)?.size;
                let base = match r.length {
                    0 => 0,
                    1 => h.position as i64,
                    _ => size as i64,
                };
                let to = base.checked_add(r.position as i64).filter(|&t| t >= 0).ok_or(error::INVALID)?;
                if let Some(Some(h)) = self.handles.get_mut(r.handle as usize) {
                    h.position = to as u64;
                }
                Ok(to)
            }),
            op::ATTRIBUTES => self.handle(r.handle).map(|h| h.node).and_then(|node| {
                page[..ATTRIBUTES].copy_from_slice(&self.attributes(node)?.encode());
                Ok(0)
            }),
            op::ENTRIES => self.handle(r.handle).map(|h| h.node).and_then(|node| {
                if !self.is_dir(node) {
                    return Err(error::NOT_DIRECTORY);
                }
                let room = (r.length as usize).min(SLOT_DATA);
                self.entries(r.handle, &mut data[..room]).map(|n| n as i64)
            }),
            op::VERIFY => {
                // The lines go into the pages lent with the request, if any (the disk has had
                // more files than the slot's data holds since hito N15), or into the slot.
                let out = if r.length > 0 {
                    let length = r.length.min(LOAN_SIZE) as usize;
                    unsafe { core::slice::from_raw_parts_mut(loan_at(r.slot as usize) as *mut u8, length) }
                } else {
                    &mut data[..]
                };
                self.verify(out).map(|n| n as i64)
            }
            op::CREATE => self.create(&path, r.length, r.position, page, 0),
            op::TRUNCATE => {
                let id = if r.path == 0 {
                    match self.handle(r.handle).map(|h| h.node) {
                        Ok(Node::Upper(id)) => Ok(id),
                        Ok(Node::Lower(_)) => Err(error::ACCESS),
                        Err(e) => Err(e),
                    }
                } else {
                    // U1: w on it.
                    self.resolve(&path, true)
                        .and_then(|found| self.permits(found.node, 2))
                        .and_then(|_| self.upper_of_path(&path))
                };
                id.and_then(|id| {
                    if self.upper(id).kind != Kind::File {
                        return Err(error::IS_DIRECTORY);
                    }
                    if r.position > self.upper(id).size {
                        // Growing: the new bytes are zeros (pages made only when written).
                        self.upper_mut(id).size = r.position;
                        self.upper_mut(id).dirty = true;
                    } else if r.length != 1 {
                        self.truncate_upper(id, r.position);
                    }
                    self.stamp(Node::Upper(id), b"", CONTENT); // T3
                    Ok(0)
                })
            }
            op::UNLINK => self.unlink(&path, r.length == 1),
            op::MKDIR => self.mkdir(&path, r.position),
            op::MKSOCK => self.mksock(&path, r.position, r.length == 1, page),
            op::STATS => Ok(self.stats(data) as i64),
            op::SEAL => Ok(self.seal_state(data) as i64),
            op::RENAME => two().and_then(|(from, to)| self.rename(&from, &to)),
            op::SYMLINK => two().and_then(|(target, at)| self.symlink(&target, &at)),
            op::SETTIMES => self.set_times(r, &path, data),
            // L2: by a handle (position 1), the new name alone; otherwise both paths.
            op::LINK if r.position == 1 => self.link(None, Some(r.handle), &path, false),
            op::LINK => two().and_then(|(from, to)| self.link(Some(&from), None, &to, r.length == 1)),
            op::READLINK => self.resolve(&path, false).and_then(|found| {
                self.may_read(&found.path)?;
                if !self.is_symlink(found.node) {
                    return Err(error::INVALID);
                }
                let target = self.target(found.node)?;
                let n = target.len().min(SLOT_DATA);
                data[..n].copy_from_slice(&target[..n]);
                Ok(n as i64)
            }),
            op::CHMOD | op::CHOWN => {
                // U1: only its owner.
                let id = if r.path == 0 {
                    match self.handle(r.handle).map(|h| (h.node, h.path.clone())) {
                        Ok((node, at)) => self.may_own(node).and_then(|_| match node {
                            Node::Upper(id) => Ok(id),
                            Node::Lower(n) => self.copy_up(&at, n),
                        }),
                        Err(e) => Err(e),
                    }
                } else {
                    // C3: fchmodat2's AT_SYMLINK_NOFOLLOW (length 1): a link's permissions, never.
                    let nofollow = r.op == op::CHMOD && r.length == 1;
                    self.resolve(&path, !nofollow)
                        .and_then(|found| {
                            if nofollow && self.is_symlink(found.node) {
                                return Err(error::NOT_SUPPORTED);
                            }
                            self.may_own(found.node)
                        })
                        .and_then(|_| self.upper_of_path(&path))
                };
                id.and_then(|id| {
                    self.stamp(Node::Upper(id), b"", STATUS); // T3
                    if r.op == op::CHMOD {
                        let u = self.upper_mut(id);
                        u.mode = (r.position & 0o7777) as u16;
                        u.dirty = true;
                        return Ok(0);
                    }
                    // U1: chown: another owner, never (only root may, on Linux); a group, one of
                    // its own.
                    let (uid, gid) = (r.position as u32, r.length as u32);
                    let had = (self.upper(id).uid, self.upper(id).gid);
                    if let Some((me, my_gid, groups, n)) = self.who() {
                        if uid != u32::MAX && uid != had.0 {
                            return Err(error::NOT_PERMITTED);
                        }
                        if gid != u32::MAX && gid != had.1 && gid != my_gid && !groups[..n].contains(&gid) {
                            return Err(error::NOT_PERMITTED);
                        }
                        let _ = me;
                    }
                    let u = self.upper_mut(id);
                    if uid != u32::MAX {
                        u.uid = uid;
                    }
                    if gid != u32::MAX {
                        u.gid = gid;
                    }
                    u.dirty = true;
                    Ok(0)
                })
            }
            op::PAGES => self.handle(r.handle).map(|h| h.node).and_then(|node| {
                let Node::Upper(id) = node else { return Err(error::INVALID) };
                if self.upper(id).kind != Kind::File {
                    return Err(error::INVALID);
                }
                let (first, count) = (r.position as usize, (r.length as usize).min(SLOT_DATA / 8));
                // From now on whoever maps them may write them at any moment: every commit
                // writes this file, and it stays in the layer (mejora 7).
                self.upper_mut(id).mapped = true;
                self.ensure_pages(id, first + count)?;
                for i in 0..count {
                    let at = self.upper(id).pages[first + i];
                    data[i * 8..i * 8 + 8].copy_from_slice(&at.to_le_bytes());
                }
                Ok(count as i64)
            }),
            op::SYNC => self.sync(data),
            op::CHECK => {
                // What a fresh mount would find: the disk itself, not the cache.
                self.cold = true;
                let n = self.check(data);
                self.cold = false;
                Ok(n as i64)
            }
            op::CACHE => {
                if r.length == 1 {
                    cache::empty();
                }
                Ok(cache::report(data) as i64)
            }
            op::DISK => Ok(self.disk_info().encode(data) as i64),
            op::SNAPSHOT => self.snapshot(&path, data),
            op::ROLLBACK => self.rollback(&path, data),
            op::FORGET => self.forget(&path),
            op::SNAPSHOTS => Ok(self.list_snapshots(data) as i64),
            // Only the kernel's own requests, which nothing confines, say what a confinement is.
            op::CONFINE if r.confined == 0 => {
                let n = (r.length as usize).min(SLOT_DATA);
                self.confine(r.handle, &data[..n])
            }
            _ => Err(error::INVALID),
        };
        // What may change what a commit would write (mejora 7).
        if result.is_ok()
            && matches!(
                r.op,
                op::CREATE
                    | op::WRITE
                    | op::WRITE_AT
                    | op::TRUNCATE
                    | op::UNLINK
                    | op::MKDIR
                    | op::MKSOCK
                    | op::RENAME
                    | op::SYMLINK
                    | op::LINK
                    | op::SETTIMES
                    | op::CHMOD
                    | op::PAGES
            )
        {
            self.changed = true;
        }
        result.unwrap_or_else(|e| e)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(arg: u64) -> ! {
    let server = unsafe { &mut *SERVER.0.get() };
    *server = Some(Server::new());
    let server = server.as_mut().unwrap();
    if arg & start::SEALED != 0 {
        server.seal = Some(unsafe { core::ptr::read(SEAL_AT as *const [u8; 32]) });
    }
    server.wait_for_driver();
    server.mount();
    let mut m = [0u8; 64];
    loop {
        let got = receive(REQUESTS, &mut m);
        if got.len < REQUEST as i64 {
            continue;
        }
        let Some(request) = Request::decode(&m[..got.len as usize]) else { continue };
        // T3: the time the kernel gave with it.
        if got.len as usize >= NOW_AT + 8 {
            let ns = i64::from_le_bytes(m[NOW_AT..NOW_AT + 8].try_into().unwrap());
            server.now = (ns.div_euclid(1_000_000_000), ns.rem_euclid(1_000_000_000) as u32);
        }
        let result = server.serve(&request);
        let slot = if request.op == op::CLOSE_ALL { NO_SLOT } else { request.slot };
        send(ANSWERS, &Answer { tag: request.tag, slot, result }.encode());
    }
}
