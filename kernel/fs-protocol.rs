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

/// What is asked. `handle` is the server's number for an open file or folder.
pub mod op {
    /// The path in the slot: a handle (the result), and its attributes in the slot.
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
    /// writes a line per file in the slot: "<sha256> <path> ok|BAD".
    pub const VERIFY: u8 = 10;
    /// Up to `length` bytes from `position` straight into the pages the kernel lent for this
    /// request (at `loan_at(slot)`); the handle does not move (hito N6).
    pub const READ_INTO: u8 = 11;
}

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
}

pub const REQUEST: usize = 48;

impl Request {
    pub fn encode(&self) -> [u8; REQUEST] {
        let mut b = [0u8; REQUEST];
        b[0] = self.op;
        b[1] = self.slot;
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
        Some(Request { op: b[0], slot: b[1], tag: word(0), handle: word(1), position: word(2), length: word(3), path: word(4) })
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
}

pub const ATTRIBUTES: usize = 48;

impl Attributes {
    pub fn is_directory(&self) -> bool {
        self.mode & 0o170000 == MODE_DIRECTORY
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

pub fn entry_length(name: usize) -> usize {
    (19 + name + 1).next_multiple_of(8)
}
