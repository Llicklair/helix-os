//! A USB stick's file server (docs/ampliacion.md, D8): FAT32, read and written, and exFAT, (E2)
//! ext2, ext3 and ext4, and (E3) NTFS, read, as a task in ring 3, as `fs` is for helixfs. It asks the stick's driver (`xhci`) for sectors
//! with the block protocol (block-protocol.rs) and answers the kernel's requests about files
//! (fs-protocol.rs); it knows nothing of Linux or of USB. What is FAT or exFAT is in fat/: pure
//! logic, tested on the host over images made by mkfs (fat/tests.rs).
//!
//! Slot 0: requests, from the kernel. Slot 1: answers, to the kernel. Slot 2: requests to the
//! driver (ATTACH, then READ, WRITE and FLUSH). Slot 3: the driver's answers, and its READY with
//! its window, shared with this server. At PARAMS_AT (media-protocol.rs) the kernel left the owner,
//! the stick's number and the clock.
//!
//! Everything on the stick is its owner's: folders 0700, files 0600 (0400 with the read-only
//! attribute), as Linux shows a vfat or exfat mounted with fmask=0177 and dmask=0077, and the
//! permissions are Linux's for who is not root, with each request's credentials (U1). On ext4
//! (E2), each file's own mode and links, and still its owner's, as udisks would not make it: the
//! uids written on a stick are another machine's. A confined program (mejora 10) gets CONFINED:
//! no profile names a stick.
#![no_std]
#![no_main]

extern crate alloc;

// Pure logic shared with the host tests (fat/tests.rs): not all of it is used here.
#[allow(dead_code)]
#[path = "fat/disk.rs"]
mod disk;
#[allow(dead_code)]
#[path = "fat/exfat.rs"]
mod exfat;
#[allow(dead_code)]
#[path = "fat/ext4.rs"]
mod ext4;
#[allow(dead_code)]
#[path = "fat/fat32.rs"]
mod fat32;
#[allow(dead_code)]
#[path = "fat/names.rs"]
mod names;
#[allow(dead_code)]
#[path = "fat/ntfs.rs"]
mod ntfs;
#[allow(dead_code)]
#[path = "fat/volume.rs"]
mod volume;

use alloc::string::String;
use alloc::vec::Vec;

use helix_user::block::{self, SECTOR, WINDOW_PAGES, WINDOW_SECTORS};
use helix_user::files::{
    ATTRIBUTES, Answer, Attributes, DATA_OFFSET, KIND_DIRECTORY, KIND_FILE, LAYER_INODES, LOAN_SIZE, NO_SLOT, REQUEST,
    Request, SLOT_DATA, SLOTS, entry_length, error, loan_at, op, slot_at,
};
use helix_user::heap::Heap;
use helix_user::media::{self, Medium, param};
use helix_user::{receive, send, write};

use disk::Device;
use volume::{Entry, Place, Volume};

#[global_allocator]
static HEAP: Heap = Heap::new(0x1000_0000_0000);

const REQUESTS: u64 = 0;
const ANSWERS: u64 = 1;
const TO_DRIVER: u64 = 2;
const FROM_DRIVER: u64 = 3;
const MAX_HANDLES: usize = 1024;

// Unix's open flags, as the kernel passes them in CREATE.
const O_ACCMODE: u64 = 3;
const O_CREAT: u64 = 0o100;
const O_EXCL: u64 = 0o200;
const O_TRUNC: u64 = 0o1000;
const O_APPEND: u64 = 0o2000;
const O_DIRECTORY: u64 = 0o200000;
const O_TMPFILE: u64 = 0o20000000;

fn say(text: &str) {
    write(&alloc::format!("fat: {text}\n"));
}

fn params(i: usize) -> u64 {
    unsafe { core::ptr::read_volatile((media::PARAMS_AT + i as u64 * 8) as *const u64) }
}

/// The stick, through its driver: READ, WRITE and FLUSH by the window it shared.
struct Stick {
    window: u64,
    sectors: u64,
    can: u8,
    tag: u64,
}

impl Stick {
    fn ask(&mut self, request: &[u8; 32]) -> Result<(), i64> {
        let tag = u64::from_le_bytes(request[8..16].try_into().unwrap());
        if send(TO_DRIVER, request) < 0 {
            return Err(error::IO);
        }
        let mut m = [0u8; 64];
        loop {
            let got = receive(FROM_DRIVER, &mut m);
            if got.len <= 0 {
                continue;
            }
            if let Some((t, status)) = block::read_done(&m[..got.len as usize])
                && t == tag
            {
                return if status == 0 { Ok(()) } else { Err(error::IO) };
            }
        }
    }

    fn next(&mut self) -> u64 {
        self.tag += 1;
        self.tag
    }

    /// The driver's window: `&mut self`, so no two views of it can be alive at once.
    fn window(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.window as *mut u8, (WINDOW_PAGES * 4096) as usize) }
    }
}

impl Device for Stick {
    fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), i64> {
        let mut done = 0;
        while done < out.len() {
            let n = ((out.len() - done) / SECTOR as usize).min(WINDOW_SECTORS as usize);
            let tag = self.next();
            self.ask(&block::read_request(tag, sector + (done / SECTOR as usize) as u64, n as u64))?;
            out[done..done + n * SECTOR as usize].copy_from_slice(&self.window()[..n * SECTOR as usize]);
            done += n * SECTOR as usize;
        }
        Ok(())
    }

    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), i64> {
        if self.can & block::ready::READ_ONLY != 0 {
            return Err(error::READ_ONLY);
        }
        let mut done = 0;
        while done < data.len() {
            let n = ((data.len() - done) / SECTOR as usize).min(WINDOW_SECTORS as usize);
            self.window()[..n * SECTOR as usize].copy_from_slice(&data[done..done + n * SECTOR as usize]);
            let tag = self.next();
            self.ask(&block::write_request(tag, sector + (done / SECTOR as usize) as u64, n as u64))?;
            done += n * SECTOR as usize;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), i64> {
        let tag = self.next();
        self.ask(&block::flush_request(tag))
    }

    fn sectors(&self) -> u64 {
        self.sectors
    }
}

/// A file or folder some handle has open: shared by the handles of the same entry, so that what
/// one writes the others see. `removed`: its name went while it was open; its clusters go when
/// the last handle does.
struct Open {
    entry: Entry,
    runs: Option<Vec<(u32, u32)>>,
    handles: u32,
    removed: bool,
}

#[derive(Clone)]
struct Handle {
    open: usize,
    position: u64,
    writes: bool,
    append: bool,
    /// For a folder: what ENTRIES lists, read when it starts.
    listed: Option<Vec<(u64, u8, Vec<u8>)>>,
}

struct Server {
    volume: Option<Volume<Stick>>,
    /// Why there is no volume (it did not mount, or it was unmounted).
    why: i64,
    opens: Vec<Option<Open>>,
    handles: Vec<Option<Handle>>,
    creds: Vec<Option<(u32, u32, [u32; 4], usize)>>,
    cred: u16,
    uid: u32,
    gid: u32,
    /// When it was mounted: an exFAT root's date, which the volume does not keep (Linux's
    /// exfat_read_root gives it the time of the mount).
    mounted_at: i64,
}

/// The parts of a path from the volume's root ("/" is none).
fn parts(path: &[u8]) -> Result<Vec<&str>, i64> {
    let text = core::str::from_utf8(path).map_err(|_| error::NOT_FOUND)?;
    let out: Vec<&str> = text.split('/').filter(|p| !p.is_empty()).collect();
    if out.iter().any(|p| *p == "." || *p == "..") {
        return Err(error::INVALID);
    }
    Ok(out)
}

/// A file's or folder's number: its place (the root is LAYER_INODES itself). Its pages are never
/// kept by the kernel: they are at or above LAYER_INODES, as the writable layer's.
fn inode_of(at: Option<Place>) -> u64 {
    match at {
        None => LAYER_INODES,
        Some(p) => LAYER_INODES + ((p.dir as u64) << 24 | p.end as u64),
    }
}

impl Server {
    fn volume(&mut self) -> Result<&mut Volume<Stick>, i64> {
        let why = self.why;
        self.volume.as_mut().ok_or(why)
    }

    fn now(&self) -> i64 {
        (params(param::NOW_NS) / 1_000_000_000) as i64
    }

    /// U1: who asks (its uid, gid and groups); none for the kernel itself.
    fn who(&self) -> Option<(u32, u32, [u32; 4], usize)> {
        const NOBODY: (u32, u32, [u32; 4], usize) = (u32::MAX - 1, u32::MAX - 1, [0; 4], 0);
        let n = (self.cred as usize).checked_sub(1)?;
        Some(self.creds.get(n).copied().flatten().unwrap_or(NOBODY))
    }

    /// Whether the request may do `want` (4 read, 2 write, 1 go through) on what has `mode`, all
    /// of it the owner's.
    fn permits(&self, mode: u32, want: u32) -> Result<(), i64> {
        let Some((uid, gid, groups, n)) = self.who() else { return Ok(()) };
        let bits = if uid == self.uid {
            mode >> 6
        } else if gid == self.gid || groups[..n].contains(&self.gid) {
            mode >> 3
        } else {
            mode
        } & 7;
        if bits & want == want { Ok(()) } else { Err(error::ACCESS) }
    }

    /// The folder and the entry of a path: x on every folder on the way.
    fn find(&mut self, path: &[u8]) -> Result<(Entry, Entry), i64> {
        let parts = parts(path)?;
        let v = self.volume()?;
        let mut parent = v.root();
        let mut here = v.root();
        for part in &parts {
            if !here.folder {
                return Err(error::NOT_DIRECTORY);
            }
            self.permits(volume::mode_of(&here), 1)?;
            let v = self.volume()?;
            let next = v.find(&here, part)?;
            parent = here;
            here = next;
        }
        Ok((parent, here))
    }

    /// A path's folder (x on the way, and it is a folder) and its last name.
    fn parent_of<'a>(&mut self, path: &'a [u8]) -> Result<(Entry, &'a str), i64> {
        let text = core::str::from_utf8(path).map_err(|_| error::INVALID)?;
        let text = text.trim_end_matches('/');
        let at = text.rfind('/').ok_or(error::INVALID)?;
        let name = &text[at + 1..];
        if name.is_empty() || name == "." || name == ".." {
            return Err(error::INVALID);
        }
        let (_, dir) = self.find(text[..at].as_bytes())?;
        if !dir.folder {
            return Err(error::NOT_DIRECTORY);
        }
        self.permits(volume::mode_of(&dir), 1)?;
        Ok((dir, name))
    }

    fn attributes(&mut self, e: &Entry) -> Result<Attributes, i64> {
        let (uid, gid) = (self.uid, self.gid);
        let root_date =
            (e.at.is_none() && self.volume.as_ref().is_some_and(|v| v.kind() == "exFAT")).then_some(self.mounted_at);
        let v = self.volume()?;
        let size = v.size_of(e)?;
        let cb = v.cluster_bytes();
        Ok(Attributes {
            inode: inode_of(e.at),
            mode: volume::mode_of(e),
            uid,
            gid,
            links: v.links_of(e)?,
            size,
            mtime: root_date.unwrap_or(e.mtime),
            mtime_ns: e.mtime_ns,
            atime: 0,
            atime_ns: 0,
            ctime: 0,
            ctime_ns: 0,
            blocks: (size.div_ceil(cb) * cb / 512).min(u32::MAX as u64) as u32,
        })
    }

    /// The open file of entry `e`, shared if some handle has it already.
    fn open_of(&mut self, e: Entry) -> usize {
        if let Some(i) = self.opens.iter().position(|o| o.as_ref().is_some_and(|o| !o.removed && o.entry.at == e.at)) {
            return i;
        }
        let o = Open { entry: e, runs: None, handles: 0, removed: false };
        match self.opens.iter().position(|o| o.is_none()) {
            Some(i) => {
                self.opens[i] = Some(o);
                i
            }
            None => {
                self.opens.push(Some(o));
                self.opens.len() - 1
            }
        }
    }

    fn new_handle(&mut self, e: Entry, writes: bool, append: bool) -> Result<i64, i64> {
        if self.handles.iter().filter(|h| h.is_some()).count() >= MAX_HANDLES {
            return Err(error::TOO_MANY_OPEN);
        }
        let open = self.open_of(e);
        self.opens[open].as_mut().unwrap().handles += 1;
        let h = Handle { open, position: 0, writes, append, listed: None };
        match self.handles.iter().position(|h| h.is_none()) {
            Some(i) => {
                self.handles[i] = Some(h);
                Ok(i as i64)
            }
            None => {
                self.handles.push(Some(h));
                Ok(self.handles.len() as i64 - 1)
            }
        }
    }

    fn handle(&self, n: u64) -> Result<Handle, i64> {
        self.handles.get(n as usize).and_then(|h| h.clone()).ok_or(error::BAD_HANDLE)
    }

    fn entry(&self, h: &Handle) -> Entry {
        self.opens[h.open].as_ref().unwrap().entry.clone()
    }

    fn close(&mut self, n: u64) -> Result<(), i64> {
        let h = self.handles.get_mut(n as usize).and_then(|h| h.take()).ok_or(error::BAD_HANDLE)?;
        let o = self.opens[h.open].as_mut().unwrap();
        o.handles -= 1;
        if o.handles == 0 {
            let o = self.opens[h.open].take().unwrap();
            if o.removed && o.entry.first != 0 {
                let v = self.volume()?;
                let r = v.free_clusters(o.entry.first);
                v.finish(r.is_ok())?;
            }
        }
        Ok(())
    }

    /// The runs of an open file, read once.
    fn runs(&mut self, open: usize) -> Result<Vec<(u32, u32)>, i64> {
        if let Some(r) = self.opens[open].as_ref().unwrap().runs.clone() {
            return Ok(r);
        }
        let e = self.opens[open].as_ref().unwrap().entry.clone();
        let r = self.volume()?.runs(&e)?;
        self.opens[open].as_mut().unwrap().runs = Some(r.clone());
        Ok(r)
    }

    /// An entry renamed or removed: the open files that had its place follow it.
    fn moved(&mut self, from: Option<Place>, to: Option<&Entry>) {
        for o in self.opens.iter_mut().flatten() {
            if o.entry.at == from && !o.removed {
                match to {
                    Some(e) => {
                        o.entry.at = e.at;
                        o.entry.name = e.name.clone();
                    }
                    None => o.removed = true,
                }
            }
        }
    }

    /// Whether an open file has the clusters of `e` (it is not to free them).
    fn is_open(&self, e: &Entry) -> bool {
        self.opens.iter().flatten().any(|o| o.entry.at == e.at && !o.removed)
    }

    fn open(&mut self, path: &[u8], folder: bool, page: &mut [u8]) -> Result<i64, i64> {
        let (_, e) = self.find(path)?;
        let a = self.attributes(&e)?;
        self.permits(a.mode, 4)?;
        if folder && !e.folder {
            return Err(error::NOT_DIRECTORY);
        }
        page[..ATTRIBUTES].copy_from_slice(&a.encode());
        put_path(page, path);
        self.new_handle(e, false, false)
    }

    fn create(&mut self, path: &[u8], flags: u64, page: &mut [u8]) -> Result<i64, i64> {
        if flags & O_TMPFILE == O_TMPFILE {
            return Err(error::INVALID);
        }
        let writes = flags & O_ACCMODE != 0;
        let now = self.now();
        let e = match self.find(path) {
            Ok((_, e)) => {
                if flags & O_CREAT != 0 && flags & O_EXCL != 0 {
                    return Err(error::EXISTS);
                }
                if e.folder && writes {
                    return Err(error::IS_DIRECTORY);
                }
                if flags & O_DIRECTORY != 0 && !e.folder {
                    return Err(error::NOT_DIRECTORY);
                }
                let mode = volume::mode_of(&e);
                self.permits(mode, if writes { 2 } else { 0 } | if flags & O_ACCMODE != 1 { 4 } else { 0 })?;
                if writes && self.volume()?.read_only {
                    return Err(error::READ_ONLY);
                }
                if flags & O_TRUNC != 0 && writes && e.size > 0 {
                    let open = self.open_of(e);
                    let mut entry = self.opens[open].as_ref().unwrap().entry.clone();
                    let mut runs = self.runs(open)?;
                    let v = self.volume()?;
                    let r = v.truncate(&mut entry, &mut runs, 0, now);
                    v.finish(r.is_ok())?;
                    r?;
                    let o = self.opens[open].as_mut().unwrap();
                    o.entry = entry.clone();
                    o.runs = Some(runs);
                    if o.handles == 0 {
                        self.opens[open] = None;
                    }
                    entry
                } else {
                    e
                }
            }
            Err(error::NOT_FOUND) if flags & O_CREAT != 0 => {
                let (dir, name) = self.parent_of(path)?;
                self.permits(volume::mode_of(&dir), 3)?;
                let v = self.volume()?;
                let r = v.create(&dir, name, false, now);
                v.finish(r.is_ok())?;
                r?
            }
            Err(e) => return Err(e),
        };
        let a = self.attributes(&e)?;
        page[..ATTRIBUTES].copy_from_slice(&a.encode());
        put_path(page, path);
        self.new_handle(e, writes, flags & O_APPEND != 0)
    }

    fn read(&mut self, r: &Request, out: &mut [u8]) -> Result<i64, i64> {
        let h = self.handle(r.handle)?;
        let e = self.entry(&h);
        if e.folder {
            return Err(error::IS_DIRECTORY);
        }
        let position = if r.op == op::READ { h.position } else { r.position };
        let runs = self.runs(h.open)?;
        let n = self.volume()?.read(&e, &runs, position, out)?;
        if r.op == op::READ
            && let Some(Some(h)) = self.handles.get_mut(r.handle as usize)
        {
            h.position += n as u64;
        }
        Ok(n as i64)
    }

    fn write_to(&mut self, r: &Request, data: &[u8]) -> Result<i64, i64> {
        let h = self.handle(r.handle)?;
        if !h.writes {
            return Err(error::BAD_HANDLE);
        }
        let mut e = self.entry(&h);
        if e.folder {
            return Err(error::IS_DIRECTORY);
        }
        let position = match r.op {
            op::WRITE_AT => r.position,
            _ if h.append => e.size,
            _ => h.position,
        };
        let mut runs = self.runs(h.open)?;
        let now = self.now();
        let v = self.volume()?;
        let result = v.write(&mut e, &mut runs, position, data, now);
        v.finish(result.is_ok())?;
        let n = result?;
        let o = self.opens[h.open].as_mut().unwrap();
        o.entry = e;
        o.runs = Some(runs);
        if r.op == op::WRITE
            && let Some(Some(h)) = self.handles.get_mut(r.handle as usize)
        {
            h.position = position + n as u64;
        }
        Ok(n as i64)
    }

    fn truncate(&mut self, r: &Request, path: &[u8]) -> Result<i64, i64> {
        let (open, temporary) = if r.path == 0 {
            let h = self.handle(r.handle)?;
            if !h.writes {
                return Err(error::INVALID);
            }
            (h.open, false)
        } else {
            let (_, e) = self.find(path)?;
            if e.folder {
                return Err(error::IS_DIRECTORY);
            }
            self.permits(volume::mode_of(&e), 2)?;
            let had = self.opens.iter().any(|o| o.as_ref().is_some_and(|o| o.entry.at == e.at && !o.removed));
            (self.open_of(e), !had)
        };
        let mut e = self.opens[open].as_ref().unwrap().entry.clone();
        let mut runs = self.runs(open)?;
        let now = self.now();
        let v = self.volume()?;
        let result =
            if r.position > e.size || r.length != 1 { v.truncate(&mut e, &mut runs, r.position, now) } else { Ok(()) };
        v.finish(result.is_ok())?;
        let o = self.opens[open].as_mut().unwrap();
        o.entry = e;
        o.runs = Some(runs);
        if temporary {
            self.opens[open] = None;
        }
        result.map(|_| 0)
    }

    fn entries(&mut self, n: u64, out: &mut [u8]) -> Result<i64, i64> {
        let h = self.handle(n)?;
        let e = self.entry(&h);
        if !e.folder {
            return Err(error::NOT_DIRECTORY);
        }
        let list = match h.listed.clone() {
            Some(l) => l,
            None => {
                let own = inode_of(e.at);
                let mut l = alloc::vec![(own, KIND_DIRECTORY, b".".to_vec()), (own, KIND_DIRECTORY, b"..".to_vec())];
                for c in self.volume()?.list(&e)? {
                    l.push((inode_of(c.at), if c.folder { KIND_DIRECTORY } else { KIND_FILE }, c.name.into_bytes()));
                }
                if let Some(Some(h)) = self.handles.get_mut(n as usize) {
                    h.listed = Some(l.clone());
                }
                l
            }
        };
        let mut written = 0;
        let mut index = h.position as usize;
        while index < list.len() {
            let (number, kind, name) = &list[index];
            let length = entry_length(name.len());
            if written + length > out.len() {
                if written == 0 {
                    return Err(error::INVALID);
                }
                break;
            }
            let rec = &mut out[written..written + length];
            rec.fill(0);
            rec[0..8].copy_from_slice(&number.to_le_bytes());
            rec[8..16].copy_from_slice(&(index as u64 + 1).to_le_bytes());
            rec[16..18].copy_from_slice(&(length as u16).to_le_bytes());
            rec[18] = *kind;
            rec[19..19 + name.len()].copy_from_slice(name);
            written += length;
            index += 1;
        }
        if let Some(Some(h)) = self.handles.get_mut(n as usize) {
            h.position = index as u64;
        }
        Ok(written as i64)
    }

    fn mkdir(&mut self, path: &[u8]) -> Result<i64, i64> {
        let (dir, name) = self.parent_of(path)?;
        self.permits(volume::mode_of(&dir), 3)?;
        let now = self.now();
        let v = self.volume()?;
        let r = v.create(&dir, name, true, now);
        v.finish(r.is_ok())?;
        r.map(|_| 0)
    }

    fn unlink(&mut self, path: &[u8], folder: bool) -> Result<i64, i64> {
        let (dir, e) = self.find(path)?;
        if e.at.is_none() {
            return Err(error::BUSY);
        }
        self.permits(volume::mode_of(&dir), 3)?;
        match (folder, e.folder) {
            (false, true) => return Err(error::IS_DIRECTORY),
            (true, false) => return Err(error::NOT_DIRECTORY),
            (true, true) if !self.volume()?.list(&e)?.is_empty() => return Err(error::NOT_EMPTY),
            _ => {}
        }
        let open = self.is_open(&e);
        let now = self.now();
        let v = self.volume()?;
        let r = v.remove(&dir, &e, !open, now);
        v.finish(r.is_ok())?;
        r?;
        self.moved(e.at, None);
        Ok(0)
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<i64, i64> {
        let (fdir, e) = self.find(from)?;
        if e.at.is_none() {
            return Err(error::BUSY);
        }
        let (tdir, name) = self.parent_of(to)?;
        self.permits(volume::mode_of(&fdir), 3)?;
        self.permits(volume::mode_of(&tdir), 3)?;
        // A folder may not go inside itself.
        let (f, t) = (core::str::from_utf8(from).unwrap_or(""), core::str::from_utf8(to).unwrap_or(""));
        if e.folder && t.len() > f.len() && t.starts_with(f) && t.as_bytes()[f.len()] == b'/' {
            return Err(error::INVALID);
        }
        let now = self.now();
        let v = self.volume()?;
        let r = v.rename(&fdir, &e, &tdir, name, now);
        let (new, replaced) = match r {
            Ok(x) => x,
            Err(err) => {
                v.finish(false)?;
                return Err(err);
            }
        };
        let mut freed = Ok(());
        if let Some(old) = &replaced {
            let busy = self.opens.iter().flatten().any(|o| o.entry.at == old.at && !o.removed);
            if !busy && old.first != 0 {
                freed = self.volume()?.free_clusters(old.first);
            }
            self.moved(old.at, None);
        }
        self.volume()?.finish(freed.is_ok())?;
        freed?;
        self.moved(e.at, Some(&new));
        Ok(0)
    }

    fn chmod(&mut self, r: &Request, path: &[u8]) -> Result<i64, i64> {
        let (open, e) = if r.path == 0 {
            let h = self.handle(r.handle)?;
            (Some(h.open), self.entry(&h))
        } else {
            (None, self.find(path)?.1)
        };
        if let Some((uid, ..)) = self.who()
            && uid != self.uid
        {
            return Err(error::NOT_PERMITTED);
        }
        // As vfat's fat_sanitize_mode with fmask 0177 and dmask 0077: r and x as they are, and w
        // all or (a file's, its read-only attribute) none.
        let mode = (r.position & 0o777) as u32;
        let want_ro = match (e.folder, mode) {
            (true, 0o700) => return Ok(0),
            (false, 0o600) => false,
            (false, 0o400) => true,
            _ => return Err(error::NOT_PERMITTED),
        };
        if want_ro == e.read_only {
            return Ok(0);
        }
        let mut changed = e.clone();
        changed.read_only = want_ro;
        let v = self.volume()?;
        let fat = match &mut v.fs {
            volume::Fs::Fat32(f) if !v.read_only => f,
            _ => return Err(error::READ_ONLY),
        };
        let result = fat.begin(&mut v.disk).and_then(|_| fat.store(&mut v.disk, &changed, None));
        v.finish(result.is_ok())?;
        result?;
        match open {
            Some(o) => self.opens[o].as_mut().unwrap().entry.read_only = want_ro,
            None => {
                for o in self.opens.iter_mut().flatten() {
                    if o.entry.at == e.at {
                        o.entry.read_only = want_ro;
                    }
                }
            }
        }
        Ok(0)
    }

    fn medium(&mut self, data: &mut [u8]) -> Result<i64, i64> {
        let v = self.volume()?;
        let label = v.label();
        let serial = v.serial();
        let mut m = Medium {
            kind: media::medium_kind(v.kind()),
            read_only: v.read_only,
            label: [0; 64],
            label_len: label.len().min(64),
            serial: [0; 36],
            serial_len: serial.len().min(36),
        };
        m.label[..m.label_len].copy_from_slice(&label.as_bytes()[..m.label_len]);
        m.serial[..m.serial_len].copy_from_slice(&serial.as_bytes()[..m.serial_len]);
        Ok(m.encode(data) as i64)
    }

    fn unmount(&mut self, force: bool) -> Result<i64, i64> {
        if !force && self.handles.iter().any(|h| h.is_some()) {
            return Err(error::BUSY);
        }
        let v = self.volume()?;
        let result = v.unmount();
        self.volume = None;
        self.why = error::IO;
        say(&alloc::format!("unmounted{}", if result.is_ok() { ", clean" } else { ": it could not be written" }));
        result.map(|_| 0)
    }

    fn serve(&mut self, r: &Request) -> i64 {
        if r.op == op::CLOSE_ALL {
            return 0;
        }
        if r.op == op::CLOSE {
            return self.close(r.handle).map_or_else(|e| e, |_| 0);
        }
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
        // Mejora 10: no profile names a stick.
        if r.confined != 0 {
            return error::CONFINED;
        }
        self.cred = r.cred;
        let slot = slot_at(r.slot as usize);
        let page = unsafe { core::slice::from_raw_parts_mut(slot as *mut u8, 4096) };
        let data = unsafe { core::slice::from_raw_parts_mut((slot + DATA_OFFSET as u64) as *mut u8, SLOT_DATA) };
        let len = (r.path as usize).min(4095);
        let path: Vec<u8> = page[..len].to_vec();
        let two = || -> Result<(Vec<u8>, Vec<u8>), i64> {
            let mut halves = path.splitn(2, |&c| c == 0);
            let first = halves.next().ok_or(error::INVALID)?.to_vec();
            let second = halves.next().ok_or(error::INVALID)?;
            let second = second.split(|&c| c == 0).next().unwrap_or(&[]).to_vec();
            if first.is_empty() || second.is_empty() { Err(error::NOT_FOUND) } else { Ok((first, second)) }
        };
        let result = match r.op {
            op::MEDIUM => self.medium(data),
            op::UNMOUNT => self.unmount(r.length == 1),
            op::OPEN => self.open(&path, r.length != 0, page),
            op::LOOK_UP => self.find(&path).and_then(|(_, e)| {
                page[..ATTRIBUTES].copy_from_slice(&self.attributes(&e)?.encode());
                Ok(0)
            }),
            op::READ | op::READ_AT => {
                let n = (r.length as usize).min(SLOT_DATA);
                self.read(r, &mut data[..n])
            }
            op::READ_INTO => {
                let length = r.length.min(LOAN_SIZE) as usize;
                let out = unsafe { core::slice::from_raw_parts_mut(loan_at(r.slot as usize) as *mut u8, length) };
                self.read(r, out)
            }
            op::SEEK => self.handle(r.handle).and_then(|h| {
                let e = self.entry(&h);
                let size = self.volume()?.size_of(&e)?;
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
            op::ATTRIBUTES => self.handle(r.handle).and_then(|h| {
                let e = self.entry(&h);
                page[..ATTRIBUTES].copy_from_slice(&self.attributes(&e)?.encode());
                Ok(0)
            }),
            op::ENTRIES => {
                let room = (r.length as usize).min(SLOT_DATA);
                self.entries(r.handle, &mut data[..room])
            }
            op::CREATE => self.create(&path, r.length, page),
            op::WRITE | op::WRITE_AT => {
                let n = (r.length as usize).min(SLOT_DATA);
                let bytes = data[..n].to_vec();
                self.write_to(r, &bytes)
            }
            op::TRUNCATE => self.truncate(r, &path),
            op::UNLINK => self.unlink(&path, r.length == 1),
            op::MKDIR => self.mkdir(&path),
            op::RENAME => two().and_then(|(from, to)| self.rename(&from, &to)),
            op::CHMOD => self.chmod(r, &path),
            op::CHOWN => {
                // Another owner or group: EPERM, as vfat; the same: nothing to do.
                let same = |v: u64, now: u32| v as u32 == u32::MAX || v as u32 == now;
                if same(r.position, self.uid) && same(r.length, self.gid) { Ok(0) } else { Err(error::NOT_PERMITTED) }
            }
            op::SYMLINK | op::MKSOCK => Err(error::NOT_PERMITTED),
            op::READLINK => Err(error::INVALID),
            op::SYNC => {
                data[..8].fill(0); // nothing the kernel keeps to forget
                self.volume().and_then(|v| {
                    let r = v.disk.commit().and_then(|_| v.disk.flush());
                    r.map(|_| 0)
                })
            }
            _ => Err(error::INVALID),
        };
        result.unwrap_or_else(|e| e)
    }
}

fn put_path(page: &mut [u8], path: &[u8]) {
    let n = path.len().min(page.len() - ATTRIBUTES - 1);
    page[ATTRIBUTES..ATTRIBUTES + n].copy_from_slice(&path[..n]);
    page[ATTRIBUTES + n] = 0;
}

/// Asks the driver for the stick's READY: its window, its size and what it can do.
fn attach(number: u32) -> Option<Stick> {
    send(TO_DRIVER, &media::about(media::kind::ATTACH, number));
    let mut m = [0u8; 64];
    loop {
        let got = receive(FROM_DRIVER, &mut m);
        if got.len <= 0 {
            continue;
        }
        let m = &m[..got.len as usize];
        if let Some((sectors, n, can)) = block::read_ready(m) {
            let (at, pages) = got.pages?;
            if n != number as u64 || pages != WINDOW_PAGES {
                continue;
            }
            return Some(Stick { window: at, sectors, can, tag: (number as u64) << 32 });
        }
        if block::read_done(m).is_some_and(|(tag, _)| tag == 0) {
            return None;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let number = params(param::NUMBER) as u32;
    let mut server = Server {
        volume: None,
        why: error::IO,
        opens: Vec::new(),
        handles: Vec::new(),
        creds: Vec::new(),
        cred: 0,
        uid: params(param::UID) as u32,
        gid: params(param::GID) as u32,
        mounted_at: (params(param::NOW_NS) / 1_000_000_000) as i64,
    };
    match attach(number) {
        None => say(&alloc::format!("stick {number} is not there")),
        Some(stick) => {
            let read_only = stick.can & block::ready::READ_ONLY != 0 || params(param::READ_ONLY) != 0;
            let sectors = stick.sectors;
            match Volume::mount(stick, read_only) {
                Ok(v) => {
                    let label: String = v.label();
                    say(&alloc::format!(
                        "stick {number}: {} \"{label}\" ({}), {} MiB, clusters of {} bytes{}",
                        v.kind(),
                        v.serial(),
                        sectors >> 11,
                        v.cluster_bytes(),
                        if v.read_only { ", read only" } else { "" }
                    ));
                    server.volume = Some(v);
                }
                Err(e) => {
                    say(&alloc::format!("stick {number}: no FAT32 or exFAT on it ({e})"));
                    server.why = error::INVALID;
                }
            }
        }
    }
    let mut m = [0u8; 64];
    loop {
        let got = receive(REQUESTS, &mut m);
        if got.len < REQUEST as i64 {
            continue;
        }
        let Some(request) = Request::decode(&m[..got.len as usize]) else { continue };
        let result = server.serve(&request);
        let slot = if request.op == op::CLOSE_ALL { NO_SLOT } else { request.slot };
        send(ANSWERS, &Answer { tag: request.tag, slot, result }.encode());
    }
}
