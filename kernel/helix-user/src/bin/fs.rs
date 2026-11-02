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
#![no_std]
#![no_main]

use core::cell::UnsafeCell;

use helix_user::block::{self, SECTOR, WINDOW_PAGES};
use helix_user::files::{
    ATTRIBUTES, Answer, Attributes, DATA_OFFSET, KIND_DIRECTORY, KIND_FILE, LOAN_SIZE, MODE_DIRECTORY, MODE_FILE,
    NO_SLOT, REQUEST, Request, SLOT_DATA, SLOTS, entry_length, error, loan_at, op, slot_at,
};
use helix_user::sha256::{self, Sha256};
use helix_user::{exit, receive, send, unmap, write};

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const TO_DRIVER: u64 = 2;
const FROM_DRIVER: u64 = 3;

const BLOCK: u64 = 4096;
const INODE: usize = 128;
/// The most inodes this server keeps (version 0 of helixfs keeps them all in memory).
const MAX_INODES: usize = 256;
const HANDLES: usize = 64;
/// The longest path VERIFY writes.
const PATH: usize = 256;
const DIRECTORY: u16 = 2;

#[derive(Clone, Copy)]
struct Handle {
    used: bool,
    /// The task it was opened for.
    owner: u64,
    inode: u32,
    parent: u32,
    /// Where it is: a byte of a file, an entry of a folder.
    position: u64,
}

struct Server {
    /// The driver's window, where it was mapped here.
    window: u64,
    tag: u64,
    blocks: u64,
    inodes: usize,
    table: [u8; MAX_INODES * INODE],
    handles: [Handle; HANDLES],
    /// Each inode's path, for VERIFY.
    paths: [[u8; PATH]; MAX_INODES],
    path_lengths: [usize; MAX_INODES],
}

struct Global(UnsafeCell<Server>);
unsafe impl Sync for Global {}

static SERVER: Global = Global(UnsafeCell::new(Server {
    window: 0,
    tag: 1,
    blocks: 0,
    inodes: 0,
    table: [0; MAX_INODES * INODE],
    handles: [Handle { used: false, owner: 0, inode: 0, parent: 0, position: 0 }; HANDLES],
    paths: [[0; PATH]; MAX_INODES],
    path_lengths: [0; MAX_INODES],
}));

/// A folder's content, read whole (`Server::read_folder`).
struct Folder(UnsafeCell<[u8; 65536]>);
unsafe impl Sync for Folder {}
static FOLDER: Folder = Folder(UnsafeCell::new([0; 65536]));

/// The folder buffer. One user at a time: taken after `read_folder`, never kept across it.
fn folder() -> &'static mut [u8; 65536] {
    unsafe { &mut *FOLDER.0.get() }
}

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

/// An inode, as helixfs keeps it.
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

impl Inode {
    fn attributes(&self) -> Attributes {
        let kind = if self.kind == DIRECTORY { MODE_DIRECTORY } else { MODE_FILE };
        Attributes {
            inode: self.number as u64,
            mode: kind | (self.mode as u32 & 0o7777),
            uid: self.uid,
            gid: self.gid,
            links: self.links,
            size: self.size,
            mtime: self.mtime,
            mtime_ns: self.mtime_ns,
        }
    }
}

impl Server {
    fn inode(&self, n: u32) -> Option<Inode> {
        if n == 0 || n as usize > self.inodes {
            return None;
        }
        let b = &self.table[(n as usize - 1) * INODE..n as usize * INODE];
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

    /// The driver's window, as bytes.
    fn window(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.window as *const u8, (WINDOW_PAGES * 4096) as usize) }
    }

    /// Takes a driver's READY: its window, mapped here (the old one let go).
    fn ready(&mut self, pages: Option<(u64, u64)>) {
        let Some((at, _)) = pages.filter(|&(_, n)| n == WINDOW_PAGES) else {
            fail("fs: the driver's READY came without its window");
        };
        if self.window != 0 {
            unmap(self.window, WINDOW_PAGES);
        }
        self.window = at;
    }

    /// Waits for the first driver.
    fn wait_for_driver(&mut self) {
        let mut m = [0u8; 64];
        loop {
            let got = receive(FROM_DRIVER, &mut m);
            if got.len > 0 && block::read_ready(&m[..got.len as usize]).is_some() {
                self.ready(got.pages);
                return;
            }
        }
    }

    /// Reads `count` blocks from `first` into the window (at most the window). If the driver
    /// ends meanwhile, the one that starts after it is asked again.
    fn read_blocks(&mut self, first: u64, count: u64) -> Result<(), i64> {
        if count == 0 || count > WINDOW_PAGES || first.checked_add(count).is_none_or(|e| e > self.blocks) {
            return Err(error::IO);
        }
        let tag = self.tag;
        self.tag += 1;
        let request = block::read_request(tag, first * BLOCK / SECTOR, count * BLOCK / SECTOR);
        send(TO_DRIVER, &request);
        let mut m = [0u8; 64];
        loop {
            let got = receive(FROM_DRIVER, &mut m);
            if got.len <= 0 {
                continue;
            }
            let m = &m[..got.len as usize];
            if block::read_ready(m).is_some() {
                self.ready(got.pages);
                send(TO_DRIVER, &request);
                continue;
            }
            if let Some((t, status)) = block::read_done(m)
                && t == tag
            {
                return if status == 0 { Ok(()) } else { Err(error::IO) };
            }
        }
    }

    /// Copies the content of `inode` from `position` into `out`: how many bytes.
    fn read(&mut self, inode: &Inode, position: u64, out: &mut [u8]) -> Result<usize, i64> {
        if position >= inode.size {
            return Ok(0);
        }
        let wanted = (out.len() as u64).min(inode.size - position);
        let mut done = 0u64;
        while done < wanted {
            let at = position + done;
            let block = at / BLOCK;
            let within = (at % BLOCK) as usize;
            let count = (wanted - done + within as u64).div_ceil(BLOCK).min(WINDOW_PAGES).min(inode.blocks - block);
            self.read_blocks(inode.first + block, count)?;
            let n = ((count * BLOCK) as usize - within).min((wanted - done) as usize);
            out[done as usize..done as usize + n].copy_from_slice(&self.window()[within..within + n]);
            done += n as u64;
        }
        Ok(done as usize)
    }

    /// A folder's whole content, in `folder()`: its length.
    fn read_folder(&mut self, inode: &Inode) -> Result<usize, i64> {
        let buffer = folder();
        if inode.size as usize > buffer.len() {
            return Err(error::IO);
        }
        self.read(inode, 0, &mut buffer[..inode.size as usize])
    }

    /// The entry called `name` in the folder `dir`: its inode.
    fn find(&mut self, dir: &Inode, name: &[u8]) -> Result<u32, i64> {
        let size = self.read_folder(dir)?;
        let content = &folder()[..size];
        let mut at = 0;
        while at + 10 <= size {
            let (number, len) = (u64_at(content, at), content[at + 9] as usize);
            if &content[at + 10..at + 10 + len] == name {
                return Ok(number as u32);
            }
            at += (10 + len).next_multiple_of(8);
        }
        Err(error::NOT_FOUND)
    }

    /// The inode a path names, and its parent's.
    fn look_up(&mut self, path: &[u8]) -> Result<(Inode, u32), i64> {
        let mut here = self.inode(1).ok_or(error::IO)?;
        let mut parent = 1;
        for part in path.split(|&c| c == b'/').filter(|p| !p.is_empty()) {
            if part.len() > 255 {
                return Err(error::NAME_TOO_LONG);
            }
            if here.kind != DIRECTORY {
                return Err(error::NOT_DIRECTORY);
            }
            let next = self.find(&here, part)?;
            parent = here.number;
            here = self.inode(next).ok_or(error::IO)?;
        }
        Ok((here, parent))
    }

    fn handle(&mut self, n: u64, owner: u64) -> Result<&mut Handle, i64> {
        self.handles.get_mut(n as usize).filter(|h| h.used && h.owner == owner).ok_or(error::BAD_HANDLE)
    }

    /// Writes the entries of the folder open as `h`, from where it is, as records that fit
    /// in `room` bytes at `out`: how many bytes.
    fn entries(&mut self, h: usize, out: &mut [u8]) -> Result<usize, i64> {
        let Handle { inode, parent, position, .. } = self.handles[h];
        let dir = self.inode(inode).ok_or(error::IO)?;
        let size = self.read_folder(&dir)?;
        let content = &folder()[..size];
        let (mut index, mut at, mut written) = (0u64, 0usize, 0usize);
        // "." and "..", then the folder's own.
        loop {
            let (number, kind, name): (u64, u8, &[u8]) = match index {
                0 => (inode as u64, KIND_DIRECTORY, b"."),
                1 => (parent as u64, KIND_DIRECTORY, b".."),
                _ => {
                    if at + 10 > size {
                        break;
                    }
                    let len = content[at + 9] as usize;
                    let kind = if content[at + 8] == DIRECTORY as u8 { KIND_DIRECTORY } else { KIND_FILE };
                    let entry = (u64_at(content, at), kind, &content[at + 10..at + 10 + len]);
                    at += (10 + len).next_multiple_of(8);
                    entry
                }
            };
            if index >= position {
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
                r[8..16].copy_from_slice(&(index + 1).to_le_bytes());
                r[16..18].copy_from_slice(&(length as u16).to_le_bytes());
                r[18] = kind;
                r[19..19 + name.len()].copy_from_slice(name);
                written += length;
                self.handles[h].position = index + 1;
            }
            index += 1;
        }
        Ok(written)
    }

    /// Every inode's SHA-256 checked against its content, and one line per file written to
    /// `out`: "<sha256> <path> ok|BAD". Every folder is checked too; a bad one makes the
    /// answer an error.
    fn verify(&mut self, out: &mut [u8]) -> Result<usize, i64> {
        let mut written = 0;
        self.path_lengths[0] = 0;
        let mut folders_ok = true;
        for n in 1..=self.inodes as u32 {
            let inode = self.inode(n).ok_or(error::IO)?;
            let mut sha = Sha256::new();
            let mut position = 0;
            let mut chunk = [0u8; 4096];
            while position < inode.size {
                let got = self.read(&inode, position, &mut chunk)?;
                sha.update(&chunk[..got]);
                position += got as u64;
            }
            let digest = sha.finish();
            let good = digest == inode.sha256;
            if inode.kind == DIRECTORY {
                folders_ok &= good;
                // Its children's paths: its own, a slash and their names.
                let size = self.read_folder(&inode)?;
                let content = &folder()[..size];
                let mut at = 0;
                while at + 10 <= size {
                    let (child, len) = (u64_at(content, at) as usize, content[at + 9] as usize);
                    let base = self.path_lengths[n as usize - 1];
                    if (1..=self.inodes).contains(&child) && base + 1 + len <= PATH {
                        let mut path = self.paths[n as usize - 1];
                        path[base] = b'/';
                        path[base + 1..base + 1 + len].copy_from_slice(&content[at + 10..at + 10 + len]);
                        self.paths[child - 1] = path;
                        self.path_lengths[child - 1] = base + 1 + len;
                    }
                    at += (10 + len).next_multiple_of(8);
                }
                continue;
            }
            let path = &self.paths[n as usize - 1][..self.path_lengths[n as usize - 1]];
            let verdict: &[u8] = if good { b" ok\n" } else { b" BAD\n" };
            let line = 64 + 1 + path.len() + verdict.len();
            if written + line > out.len() {
                return Err(error::INVALID);
            }
            out[written..written + 64].copy_from_slice(&sha256::hex(&digest));
            out[written + 64] = b' ';
            out[written + 65..written + 65 + path.len()].copy_from_slice(path);
            out[written + 65 + path.len()..written + line].copy_from_slice(verdict);
            written += line;
        }
        if folders_ok { Ok(written) } else { Err(error::IO) }
    }

    /// Reads the superblock and the inode table, and checks the table.
    fn mount(&mut self) {
        self.blocks = 1;
        if self.read_blocks(0, 1).is_err() {
            fail("fs: cannot read the superblock");
        }
        let sb: [u8; 88] = self.window()[..88].try_into().unwrap();
        if &sb[0..8] != b"HELIXFS\0" || u32_at(&sb, 8) != 0 || u32_at(&sb, 12) != BLOCK as u32 {
            fail("fs: not helixfs version 0 with 4 KiB blocks");
        }
        let (blocks, inodes, first, table_blocks) =
            (u64_at(&sb, 16), u64_at(&sb, 24) as usize, u64_at(&sb, 32), u64_at(&sb, 40));
        if inodes == 0 || inodes > MAX_INODES || table_blocks * BLOCK < (inodes * INODE) as u64 || u64_at(&sb, 48) != 1
        {
            fail("fs: an inode table this server cannot keep");
        }
        self.blocks = blocks;
        let mut done = 0;
        while done < table_blocks {
            let count = (table_blocks - done).min(WINDOW_PAGES);
            if self.read_blocks(first + done, count).is_err() {
                fail("fs: cannot read the inode table");
            }
            let from = (done * BLOCK) as usize;
            let n = ((count * BLOCK) as usize).min(inodes * INODE - from.min(inodes * INODE));
            let window: &[u8] = unsafe { core::slice::from_raw_parts(self.window as *const u8, n) };
            self.table[from..from + n].copy_from_slice(window);
            done += count;
        }
        self.inodes = inodes;
        if sha256::hash(&self.table[..inodes * INODE]) != sb[56..88] {
            fail("fs: the inode table does not match the SHA-256 its superblock keeps");
        }
    }

    /// One request: its result, with whatever it writes in its slot.
    fn serve(&mut self, r: &Request, from: u64) -> i64 {
        if r.op == op::CLOSE_ALL {
            for h in self.handles.iter_mut().filter(|h| h.used && h.owner == r.handle) {
                h.used = false;
            }
            return 0;
        }
        // A close needs no slot: the kernel may send it without waiting (hito N7).
        if r.op == op::CLOSE {
            return self.handle(r.handle, from).map_or_else(
                |e| e,
                |h| {
                    h.used = false;
                    0
                },
            );
        }
        if r.slot as usize >= SLOTS {
            return error::INVALID;
        }
        let slot = slot_at(r.slot as usize);
        let page = unsafe { core::slice::from_raw_parts_mut(slot as *mut u8, 4096) };
        let data = unsafe { core::slice::from_raw_parts_mut((slot + DATA_OFFSET as u64) as *mut u8, SLOT_DATA) };
        let result = match r.op {
            op::OPEN | op::LOOK_UP => {
                let len = (r.path as usize).min(4095);
                let mut path = [0u8; 4096];
                path[..len].copy_from_slice(&page[..len]);
                self.look_up(&path[..len]).and_then(|(inode, parent)| {
                    page[..ATTRIBUTES].copy_from_slice(&inode.attributes().encode());
                    if r.op == op::LOOK_UP {
                        return Ok(0);
                    }
                    if r.length != 0 && inode.kind != DIRECTORY {
                        return Err(error::NOT_DIRECTORY);
                    }
                    let h = self.handles.iter().position(|h| !h.used).ok_or(error::TOO_MANY_OPEN)?;
                    self.handles[h] = Handle { used: true, owner: from, inode: inode.number, parent, position: 0 };
                    Ok(h as i64)
                })
            }
            op::READ | op::READ_AT => self.handle(r.handle, from).map(|h| *h).and_then(|h| {
                let inode = self.inode(h.inode).ok_or(error::IO)?;
                if inode.kind == DIRECTORY {
                    return Err(error::IS_DIRECTORY);
                }
                let position = if r.op == op::READ { h.position } else { r.position };
                let n = self.read(&inode, position, &mut data[..(r.length as usize).min(SLOT_DATA)])?;
                if r.op == op::READ {
                    self.handles[r.handle as usize].position += n as u64;
                }
                Ok(n as i64)
            }),
            // Straight into the pages the kernel lent for this request: no copy through the
            // slot (hito N6, mmap of files and programs loaded from the disk).
            op::READ_INTO => self.handle(r.handle, from).map(|h| *h).and_then(|h| {
                let inode = self.inode(h.inode).ok_or(error::IO)?;
                if inode.kind == DIRECTORY {
                    return Err(error::IS_DIRECTORY);
                }
                let length = r.length.min(LOAN_SIZE) as usize;
                let loan = unsafe { core::slice::from_raw_parts_mut(loan_at(r.slot as usize) as *mut u8, length) };
                self.read(&inode, r.position, loan).map(|n| n as i64)
            }),
            op::SEEK => self.handle(r.handle, from).map(|h| *h).and_then(|h| {
                let inode = self.inode(h.inode).ok_or(error::IO)?;
                let base = match r.length {
                    0 => 0,
                    1 => h.position as i64,
                    _ => inode.size as i64,
                };
                let to = base.checked_add(r.position as i64).filter(|&t| t >= 0).ok_or(error::INVALID)?;
                self.handles[r.handle as usize].position = to as u64;
                Ok(to)
            }),
            op::ATTRIBUTES => self.handle(r.handle, from).map(|h| h.inode).and_then(|n| {
                let inode = self.inode(n).ok_or(error::IO)?;
                page[..ATTRIBUTES].copy_from_slice(&inode.attributes().encode());
                Ok(0)
            }),
            op::ENTRIES => self.handle(r.handle, from).map(|h| h.inode).and_then(|n| {
                if self.inode(n).is_none_or(|i| i.kind != DIRECTORY) {
                    return Err(error::NOT_DIRECTORY);
                }
                let room = (r.length as usize).min(SLOT_DATA);
                self.entries(r.handle as usize, &mut data[..room]).map(|n| n as i64)
            }),
            op::VERIFY => self.verify(data).map(|n| n as i64),
            _ => Err(error::INVALID),
        };
        result.unwrap_or_else(|e| e)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let server = unsafe { &mut *SERVER.0.get() };
    server.wait_for_driver();
    server.mount();
    let mut m = [0u8; 64];
    loop {
        let got = receive(REQUESTS, &mut m);
        if got.len < REQUEST as i64 {
            continue;
        }
        let Some(request) = Request::decode(&m[..got.len as usize]) else { continue };
        // Whose request it is: the task the kernel asks for, as it set the sender.
        let result = server.serve(&request, got.from);
        let slot = if request.op == op::CLOSE_ALL { NO_SLOT } else { request.slot };
        send(ANSWERS, &Answer { tag: request.tag, slot, result }.encode());
    }
}
