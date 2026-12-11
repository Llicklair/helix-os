// How the kernel and `fs`, the file server of hito N5 (docs/nucleo.md), talk: the same on
// both sides, because both include this one file (helix-kernel's storage.rs and
// helix-user's fs). The server knows nothing of Linux: the kernel's Linux personality turns
// these requests and answers into Linux's calls.
//
// A request is a message on the server's channel. Paths go in, and what the server says
// of a file and the bytes it reads come back, in a transfer slot: pages of the kernel's,
// mapped in the server at TRANSFER_AREA. The answer is a message the kernel itself takes.

pub const PAGE: u64 = 4096;
/// Where the server finds the transfer slots, one after another.
pub const TRANSFER_AREA: u64 = 0x0000_3000_0000_0000;
pub const SLOTS: usize = 4;
/// Each slot: a page for the path asked about and the attributes answered, then the data.
pub const SLOT_PAGES: u64 = 17;
/// The most one read or one list of entries moves.
pub const SLOT_DATA: usize = 16 * 4096;
/// Where the data starts in a slot.
pub const DATA_OFFSET: usize = 4096;
/// The longest path a request carries (with its ending 0, it fits the slot's first page).
pub const PATH_MAX: usize = 4095;

pub fn slot_at(slot: usize) -> u64 {
    TRANSFER_AREA + slot as u64 * SLOT_PAGES * PAGE
}

/// Where the pages lent with READ_INTO appear in the server, one area per slot (hito N6).
pub const LOAN_AREA: u64 = 0x0000_3800_0000_0000;
/// The most one READ_INTO fills.
pub const LOAN_SIZE: u64 = 16 << 20;

pub fn loan_at(slot: usize) -> u64 {
    LOAN_AREA + slot as u64 * LOAN_SIZE
}

/// Hito N11: where the server finds the seal the kernel carries (32 bytes, the SHA-256 of the
/// sealed disk's inode table), right after the slots, on a page it may only read. Only when it
/// starts with `start::SEALED`.
pub const SEAL_AT: u64 = TRANSFER_AREA + SLOTS as u64 * SLOT_PAGES * PAGE;

/// What the server's start argument says.
pub mod start {
    /// Hito N11: the kernel carries a seal (at SEAL_AT). The disk has to match it, every disk
    /// content is checked against its inode's SHA-256 the first time it is read, and only the
    /// data places the sealed disk lists (/etc/helix/data) can be written.
    pub const SEALED: u64 = 1;
}

/// What is asked. `handle` is the server's number for an open file or folder.
pub mod op {
    /// The path in the slot: a handle (the result), and its attributes in the slot; after them
    /// (hito N10), the path it is, its links followed, with its ending 0 (the law looks at it).
    pub const OPEN: u8 = 1;
    /// Up to `length` bytes from where the handle is, which moves past them.
    pub const READ: u8 = 2;
    /// Up to `length` bytes from `position`; the handle does not move.
    pub const READ_AT: u8 = 3;
    /// Moves the handle: to `position` from the start (0), from where it is (1) or from the
    /// end (2), as `length` says. The result is the new position.
    pub const SEEK: u8 = 4;
    /// The handle's attributes, in the slot.
    pub const ATTRIBUTES: u8 = 5;
    /// The attributes of the path in the slot, without opening it.
    pub const LOOK_UP: u8 = 6;
    /// The folder's next entries that fit in `length` bytes, as `Entry` records.
    pub const ENTRIES: u8 = 7;
    /// With NO_SLOT for its slot, nobody waits for its answer (hito N7: the kernel closes a
    /// handle when the last process that shared it lets it go).
    pub const CLOSE: u8 = 8;
    /// Closes every handle task `handle` had: it ended. (Since hito N7 every handle is the
    /// kernel's, and the kernel no longer sends it.)
    pub const CLOSE_ALL: u8 = 9;
    /// Reads every file and folder, checks each against the SHA-256 its inode keeps, and
    /// writes a line per file: "<sha256> <path> ok|BAD". With `length` > 0, up to `length`
    /// bytes of lines into the pages the kernel lent (at `loan_at(slot)`, as READ_INTO); with
    /// 0, into the slot (hito N15: the disk's lines no longer fit there).
    pub const VERIFY: u8 = 10;
    /// Up to `length` bytes from `position` straight into the pages the kernel lent for this
    /// request (at `loan_at(slot)`); the handle does not move (hito N6).
    pub const READ_INTO: u8 = 11;

    // Hito N9: writing, in a layer the server keeps in memory over the disk. Paths are
    // absolute, as for OPEN; links are followed but in the last part where it says so.

    /// Opens the path in the slot to write (and read), as `length` says with Unix's open
    /// flags (O_ACCMODE, O_CREAT, O_EXCL, O_TRUNC, O_APPEND, O_DIRECTORY, O_NOFOLLOW), making
    /// it with `position` as its permissions if O_CREAT asks: a handle, and its attributes, and
    /// after them the path it is, as OPEN; and (I2) after the path's ending 0, a byte: 1 if this
    /// made the file. With O_TMPFILE (hito N12), the path is a folder, and the file made in it has
    /// no name: it is there while a handle has it.
    pub const CREATE: u8 = 12;
    /// Writes the slot's first `length` data bytes where the handle is (at the end with
    /// O_APPEND), which moves past them: how many.
    pub const WRITE: u8 = 13;
    /// The same at `position`; the handle does not move.
    pub const WRITE_AT: u8 = 14;
    /// The file is `position` bytes long from now on: the handle's (with no path) or the
    /// path's. With `length` 1, only if that is longer (hito N12, fallocate).
    pub const TRUNCATE: u8 = 15;
    /// Removes the path's name: a file's (or a link's, or a socket's), or with `length` 1 an
    /// empty folder's.
    pub const UNLINK: u8 = 16;
    /// A new folder at the path, with `position` as its permissions.
    pub const MKDIR: u8 = 17;
    /// The slot has two paths, each with its ending 0: the first's name becomes the second
    /// (and what the second named goes).
    pub const RENAME: u8 = 18;
    /// The slot has the link's target and its path, each with its ending 0.
    pub const SYMLINK: u8 = 19;
    /// Where the link at the path points: in the slot's data; its length.
    pub const READLINK: u8 = 20;
    /// The permissions become `position`: the handle's (with no path) or the path's (C3: with
    /// `length` 1, its last link not followed: NOT_SUPPORTED if it is one, as Linux's).
    pub const CHMOD: u8 = 21;
    /// A socket's name at the path (bind of an AF_UNIX socket), with `position` as its
    /// permissions; its attributes, at the slot's start. With `length` 1 (F2), a named pipe's
    /// (mkfifo) instead.
    pub const MKSOCK: u8 = 22;
    /// The pages of the file the handle has open, `length` of them from page `position`,
    /// made if missing (a mapping past the end gets zeros): where they are in the server, a
    /// u64 each, in the slot's data. The kernel maps those very pages (MAP_SHARED), so that
    /// whoever writes them is seen by all. Only for files of the writable layer.
    pub const PAGES: u8 = 23;
    /// What the writable layer holds, as u64s in the slot's data: its pages, its nodes, the
    /// handles open, its names and its whiteouts (hito N9.4).
    pub const STATS: u8 = 24;
    /// Hito N11: what the seal says, as u64s in the slot's data: 1 if the disk is sealed (it
    /// matched), the disk contents checked so far, their bytes, how many did not match, and the
    /// bytes of every content of the disk; then the data places, one per line.
    pub const SEAL: u8 = 25;

    // Mejora 7 (docs/helixfs.md): what is written is kept on the disk.

    /// Keeps the writable layer on the disk, as one commit: 0, or an error (IO if the commit
    /// could not be finished, and the disk is as it was; NO_SPACE). On a disk that cannot be
    /// written it is 0, and nothing happens, as fsync on a tmpfs. In the slot's data, the disk
    /// inodes the commit changed or freed: how many (a u64; u64::MAX for "all of them"), then
    /// each (a u64). The kernel forgets the pages it keeps of them.
    pub const SYNC: u8 = 32;
    /// What a fresh mount would find, read cold from the disk (both superblocks, the table and
    /// every content, every SHA-256 checked from the superblock down), as a `Check` in the
    /// slot's data; what the server has mounted does not change.
    pub const CHECK: u8 = 33;
    /// What the disk is now, as a `DiskInfo` in the slot's data.
    pub const DISK: u8 = 34;

    // Mejora 8 (docs/helixfs.md): snapshots, on a disk of helixfs version 3.

    /// A snapshot named as the slot's path (at most 64 bytes, no "/" or 0): first a commit of
    /// the layer, as SYNC (and its answer says what to forget, as SYNC's), then the live inode
    /// table kept in the disk's list under that name. EXISTS, NO_SPACE (32 already), INVALID
    /// (not a disk of version 3 that can be written, or a bad name), IO (the disk is as it was).
    pub const SNAPSHOT: u8 = 35;
    /// The disk goes back to the snapshot named as the slot's path, which stays in the list:
    /// NOT_FOUND, BUSY (something in the layer, or a handle open), IO. In the slot's data, as
    /// SYNC's: u64::MAX, every inode (the kernel forgets every page it keeps of the disk).
    pub const ROLLBACK: u8 = 36;
    /// The snapshot named as the slot's path leaves the list, and what only it used is free.
    pub const FORGET: u8 = 37;
    /// The list of snapshots, in the slot's data: each as the disk keeps it (SNAPSHOT_ENTRY
    /// bytes: its name, 0-padded to 64, then its generation, the first block and the blocks of
    /// its table, its inodes, and its table's SHA-256). The result is how many.
    pub const SNAPSHOTS: u8 = 38;

    // Mejora 10 (docs/nucleo.md): profiles.

    /// Confinement `handle` (1 or more) is, from now on, what the slot's data says, a line each:
    /// `r PATH` (may read there), `w PATH` (may change there) and `c PATH` (may connect to a
    /// socket there); a PATH counts for itself and all below it. A request with that number in
    /// `confined` that reads, changes or connects anywhere else, its links followed, is
    /// CONFINED. The kernel's own requests carry 0, and nothing confines them.
    pub const CONFINE: u8 = 39;
    /// Mejora 11: what the server's block cache says, as u64s in the slot's data: blocks found
    /// in it, blocks not found, blocks put in it, times it was emptied, requests asked of the
    /// driver, blocks it holds now, and the most it holds. With length 1, the cache is emptied
    /// first: what is read next comes from the disk (N5.5 and N5.6, which are about the driver).
    pub const CACHE: u8 = 40;
    /// U1: credentials number `handle` from now on: the uid in `position`'s low half and the gid
    /// in its high one; up to four supplementary groups in `length` and `path` (two in each, low
    /// half first); how many, in `confined`. With NO_SLOT: nobody waits for it, and the kernel
    /// sends it before the first request that carries that number.
    pub const CREDENTIALS: u8 = 41;
    /// U1: the owner becomes `position` and the group `length` (u32::MAX for either: as it is),
    /// of the path in the slot or, with no path, of the handle's.
    pub const CHOWN: u8 = 42;
    /// ampliacion.md, I1: the volume itself, byte for byte: its blocks from `position` (a
    /// multiple of 4096), `length` bytes at most, into the pages lent with it, as READ_INTO's,
    /// read from the disk and not from the cache. The bytes read (0 past the end). Only the
    /// kernel's own (its credentials 0): what the installer copies.
    pub const RAW: u8 = 43;
    /// ampliacion.md, D8: what the volume is (a USB stick's `fat` server): a `Medium` of
    /// media-protocol.rs in the slot's data, its file system, label and serial number.
    pub const MEDIUM: u8 = 44;
    /// D8: everything written is on the stick and it is marked clean; from then on the server
    /// answers IO to everything. BUSY if something is open, unless `length` is 1.
    pub const UNMOUNT: u8 = 45;
    /// L2: another name for a file (link, linkat): the slot has its path and the new one, each
    /// with its ending 0, as RENAME, and with `length` 1 the first's last link is followed
    /// (AT_SYMLINK_FOLLOW); or, with `position` 1, the new one alone, for the file `handle` has
    /// open (an O_TMPFILE's). NOT_PERMITTED for a folder, or for who may not read and write it;
    /// EXISTS if the name is taken.
    pub const LINK: u8 = 46;
    /// T3: the dates of the handle's file (no path) or the path's (its last link followed but
    /// with `length` 1): the slot's data has two timespecs, access and modification (seconds and
    /// nanoseconds, i64 each), with UTIME_NOW or UTIME_OMIT in the nanoseconds as Linux's. Only
    /// its owner sets them; who may write it, only to now.
    pub const SETTIMES: u8 = 47;
}

/// One snapshot in SNAPSHOTS's answer (and in the disk's list, docs/helixfs.md).
pub const SNAPSHOT_ENTRY: usize = 128;

/// What CHECK found. `good` is 1 when every SHA-256 matched and every inode in use was reached
/// from the root once, and 0 otherwise.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Check {
    pub generation: u64,
    pub slot: u64,
    pub inodes: u64,
    pub free_blocks: u64,
    pub files: u64,
    pub folders: u64,
    pub links: u64,
    pub good: u64,
    pub table_sha256: [u8; 32],
    /// Mejora 8: the snapshots in the list (their trees are checked too), and the list's SHA-256.
    pub snapshots: u64,
    pub list_sha256: [u8; 32],
}

/// What DISK says: the disk's format, the commit it is at, its size and what is free, and
/// what the last commit sent the driver.
#[derive(Clone, Copy, Default)]
pub struct DiskInfo {
    pub version: u64,
    pub writable: u64,
    pub generation: u64,
    pub blocks: u64,
    pub free_blocks: u64,
    pub inodes: u64,
    pub in_use: u64,
    pub commits: u64,
    pub last_requests: u64,
    pub last_blocks: u64,
    pub table_sha256: [u8; 32],
    /// Mejora 8: the snapshots in the list, and the list's SHA-256.
    pub snapshots: u64,
    pub list_sha256: [u8; 32],
}

fn words<const N: usize>(values: [u64; N], sha: &[u8; 32], out: &mut [u8]) -> usize {
    for (i, v) in values.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    out[N * 8..N * 8 + 32].copy_from_slice(sha);
    N * 8 + 32
}

fn unwords<const N: usize>(b: &[u8]) -> ([u64; N], [u8; 32]) {
    let mut values = [0u64; N];
    for (i, v) in values.iter_mut().enumerate() {
        *v = u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    }
    (values, b[N * 8..N * 8 + 32].try_into().unwrap())
}

impl Check {
    pub const SIZE: usize = 8 * 8 + 32 + 8 + 32;

    pub fn encode(&self, out: &mut [u8]) -> usize {
        let v = [self.generation, self.slot, self.inodes, self.free_blocks, self.files, self.folders, self.links, self.good];
        let n = words(v, &self.table_sha256, out);
        n + words([self.snapshots], &self.list_sha256, &mut out[n..])
    }

    pub fn decode(b: &[u8]) -> Check {
        let ([generation, slot, inodes, free_blocks, files, folders, links, good], table_sha256) = unwords::<8>(b);
        let ([snapshots], list_sha256) = unwords::<1>(&b[8 * 8 + 32..]);
        Check { generation, slot, inodes, free_blocks, files, folders, links, good, table_sha256, snapshots, list_sha256 }
    }
}

impl DiskInfo {
    pub const SIZE: usize = 10 * 8 + 32 + 8 + 32;

    pub fn encode(&self, out: &mut [u8]) -> usize {
        let v = [
            self.version,
            self.writable,
            self.generation,
            self.blocks,
            self.free_blocks,
            self.inodes,
            self.in_use,
            self.commits,
            self.last_requests,
            self.last_blocks,
        ];
        let n = words(v, &self.table_sha256, out);
        n + words([self.snapshots], &self.list_sha256, &mut out[n..])
    }

    pub fn decode(b: &[u8]) -> DiskInfo {
        let (v, table_sha256) = unwords::<10>(b);
        DiskInfo {
            version: v[0],
            writable: v[1],
            generation: v[2],
            blocks: v[3],
            free_blocks: v[4],
            inodes: v[5],
            in_use: v[6],
            commits: v[7],
            last_requests: v[8],
            last_blocks: v[9],
            table_sha256,
            snapshots: unwords::<1>(&b[10 * 8 + 32..]).0[0],
            list_sha256: unwords::<1>(&b[10 * 8 + 32..]).1,
        }
    }
}

/// LOOK_UP with this in `position`: the last part is not followed if it is a link (lstat).
pub const NO_FOLLOW: u64 = 1;
/// LOOK_UP with this in `position` (mejora 10): to connect to the socket there, so its
/// confinement looks at its `c` lines, not its `r` ones.
pub const TO_CONNECT: u64 = 2;
/// Inode numbers of the writable layer start here (the disk's are below).
pub const LAYER_INODES: u64 = 1 << 32;
/// ampliacion.md, V1: the kernel marks the inodes of the data volume (/home) with this bit, so
/// that they are not taken for the system's; a file server never sees it.
pub const VOLUME_INODES: u64 = 1 << 60;

/// No slot: an answer nobody waits for.
pub const NO_SLOT: u8 = 0xff;

/// The server's errors, as negative results: the POSIX numbers.
pub mod error {
    pub const NOT_FOUND: i64 = -2;
    pub const IO: i64 = -5;
    pub const BAD_HANDLE: i64 = -9;
    pub const NOT_DIRECTORY: i64 = -20;
    pub const IS_DIRECTORY: i64 = -21;
    pub const INVALID: i64 = -22;
    pub const TOO_MANY_OPEN: i64 = -24;
    pub const NAME_TOO_LONG: i64 = -36;
    pub const EXISTS: i64 = -17;
    pub const NO_SPACE: i64 = -28;
    pub const NOT_EMPTY: i64 = -39;
    pub const LOOP: i64 = -40;
    pub const ACCESS: i64 = -13;
    pub const BUSY: i64 = -16;
    /// Hito N11: not a data place of the sealed system.
    pub const READ_ONLY: i64 = -30;
    /// Mejora 10: outside the request's confinement. The kernel says EACCES to the program.
    pub const CONFINED: i64 = -1013;
    /// U1: what only root could do (EPERM), which nobody is.
    pub const NOT_PERMITTED: i64 = -1;
    /// C3: what the file system does not do (fchmodat2 of a link).
    pub const NOT_SUPPORTED: i64 = -95;
}

#[derive(Clone, Copy)]
pub struct Request {
    pub op: u8,
    pub slot: u8,
    /// Which request this is: the answer says it back.
    pub tag: u64,
    pub handle: u64,
    pub position: u64,
    pub length: u64,
    /// The path's length in the slot (OPEN, LOOK_UP).
    pub path: u64,
    /// Mejora 10: the confinement the request is under (CONFINE), 0 for none.
    pub confined: u16,
    /// U1: the credentials the request is under (CREDENTIALS), 0 for the kernel's own, which
    /// nothing is denied.
    pub cred: u16,
}

pub const REQUEST: usize = 48;

impl Request {
    pub fn encode(&self) -> [u8; REQUEST] {
        let mut b = [0u8; REQUEST];
        b[0] = self.op;
        b[1] = self.slot;
        b[2..4].copy_from_slice(&self.confined.to_le_bytes());
        b[4..6].copy_from_slice(&self.cred.to_le_bytes());
        for (i, v) in [self.tag, self.handle, self.position, self.length, self.path].iter().enumerate() {
            b[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    pub fn decode(b: &[u8]) -> Option<Request> {
        if b.len() < REQUEST {
            return None;
        }
        let word = |i: usize| u64::from_le_bytes(b[8 + i * 8..16 + i * 8].try_into().unwrap());
        Some(Request {
            op: b[0],
            slot: b[1],
            tag: word(0),
            handle: word(1),
            position: word(2),
            length: word(3),
            path: word(4),
            confined: u16::from_le_bytes([b[2], b[3]]),
            cred: u16::from_le_bytes([b[4], b[5]]),
        })
    }
}

pub struct Answer {
    pub tag: u64,
    pub slot: u8,
    /// Zero or more on success, an `error` otherwise.
    pub result: i64,
}

pub const ANSWER: usize = 24;

impl Answer {
    pub fn encode(&self) -> [u8; ANSWER] {
        let mut b = [0u8; ANSWER];
        b[0..8].copy_from_slice(&self.tag.to_le_bytes());
        b[8..16].copy_from_slice(&self.result.to_le_bytes());
        b[16] = self.slot;
        b
    }

    pub fn decode(b: &[u8]) -> Option<Answer> {
        if b.len() < ANSWER {
            return None;
        }
        Some(Answer {
            tag: u64::from_le_bytes(b[0..8].try_into().unwrap()),
            result: i64::from_le_bytes(b[8..16].try_into().unwrap()),
            slot: b[16],
        })
    }
}

/// The type bits of a mode, as Unix has them.
pub const MODE_FILE: u32 = 0o100000;
pub const MODE_DIRECTORY: u32 = 0o040000;
/// Hito N9: a symbolic link, and a socket's name.
pub const MODE_SYMLINK: u32 = 0o120000;
pub const MODE_SOCKET: u32 = 0o140000;
/// F2: a named pipe.
pub const MODE_FIFO: u32 = 0o010000;

/// What the server says of a file, at the start of the slot.
#[derive(Clone, Copy, Default)]
pub struct Attributes {
    pub inode: u64,
    /// Type and permissions, as Unix has them.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub links: u32,
    pub size: u64,
    pub mtime: i64,
    pub mtime_ns: u32,
    /// ampliacion.md, D8: the 512-byte blocks it takes (st_blocks), for a server whose files take
    /// more than their size rounded up to pages (FAT: to clusters); 0, that rounding.
    pub blocks: u32,
    /// T3: its last access and the last change of its status (its permissions, owner, names,
    /// dates); 0 from a server that does not keep them: the same as `mtime`.
    pub atime: i64,
    pub atime_ns: u32,
    pub ctime: i64,
    pub ctime_ns: u32,
}

pub const ATTRIBUTES: usize = 72;

/// T3: where in a request's message the kernel puts the time (CLOCK_REALTIME, in nanoseconds
/// since 1970, an i64), after the request's own bytes: what the file server dates files with.
pub const NOW_AT: usize = REQUEST;

/// T3: utimensat's "now" and "leave it as it is", in a timespec's nanoseconds.
pub const UTIME_NOW: i64 = (1 << 30) - 1;
pub const UTIME_OMIT: i64 = (1 << 30) - 2;

impl Attributes {
    pub fn is_directory(&self) -> bool {
        self.mode & 0o170000 == MODE_DIRECTORY
    }

    pub fn is_symlink(&self) -> bool {
        self.mode & 0o170000 == MODE_SYMLINK
    }

    pub fn is_socket(&self) -> bool {
        self.mode & 0o170000 == MODE_SOCKET
    }

    /// F2: a named pipe.
    pub fn is_fifo(&self) -> bool {
        self.mode & 0o170000 == MODE_FIFO
    }

    /// Of the writable layer, so its pages can change (hito N9); of either volume (V1).
    pub fn writable(&self) -> bool {
        self.inode & !VOLUME_INODES >= LAYER_INODES
    }

    /// On the sealed disk itself (hito N11): neither the writable layer's nor (V1) the data
    /// volume's.
    pub fn on_system_disk(&self) -> bool {
        self.inode < LAYER_INODES
    }

    pub fn encode(&self) -> [u8; ATTRIBUTES] {
        let mut b = [0u8; ATTRIBUTES];
        b[0..8].copy_from_slice(&self.inode.to_le_bytes());
        b[8..12].copy_from_slice(&self.mode.to_le_bytes());
        b[12..16].copy_from_slice(&self.uid.to_le_bytes());
        b[16..20].copy_from_slice(&self.gid.to_le_bytes());
        b[20..24].copy_from_slice(&self.links.to_le_bytes());
        b[24..32].copy_from_slice(&self.size.to_le_bytes());
        b[32..40].copy_from_slice(&self.mtime.to_le_bytes());
        b[40..44].copy_from_slice(&self.mtime_ns.to_le_bytes());
        b[44..48].copy_from_slice(&self.blocks.to_le_bytes());
        b[48..56].copy_from_slice(&self.atime.to_le_bytes());
        b[56..60].copy_from_slice(&self.atime_ns.to_le_bytes());
        b[60..68].copy_from_slice(&self.ctime.to_le_bytes());
        b[68..72].copy_from_slice(&self.ctime_ns.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Attributes {
        let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        Attributes {
            inode: u64_at(0),
            mode: u32_at(8),
            uid: u32_at(12),
            gid: u32_at(16),
            links: u32_at(20),
            size: u64_at(24),
            mtime: u64_at(32) as i64,
            mtime_ns: u32_at(40),
            blocks: u32_at(44),
            atime: u64_at(48) as i64,
            atime_ns: u32_at(56),
            ctime: u64_at(60) as i64,
            ctime_ns: u32_at(68),
        }
    }
}

// An entry of a folder, as ENTRIES writes them one after another: the inode (u64), the
// position of the next entry (u64), the record's length (u16), the kind (u8: 4 a folder, 8
// a file, as Unix's d_type), the name and a 0, padded to 8 bytes. It is the layout Unix
// systems give their directory records, so a personality can pass it on as it is. "." and
// ".." come first, as on Unix.
pub const KIND_DIRECTORY: u8 = 4;
pub const KIND_FILE: u8 = 8;
pub const KIND_SYMLINK: u8 = 10;
pub const KIND_SOCKET: u8 = 12;
/// F2: a named pipe (DT_FIFO).
pub const KIND_FIFO: u8 = 1;

pub fn entry_length(name: usize) -> usize {
    (19 + name + 1).next_multiple_of(8)
}
