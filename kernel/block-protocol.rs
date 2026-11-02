// How a block driver and whoever it serves talk (hito N5, docs/nucleo.md): the same for
// helix-user's `virtio-blk` and `fs`, and for the kernel, which starts the driver and reads
// its report. All three include this one file. Messages are 64 bytes at most.

/// The driver's window: pages it reads into for DMA, shared read-only with the one it serves
/// (with its READY message). A read is at most this much.
pub const WINDOW_PAGES: u64 = 32;
pub const SECTOR: u64 = 512;
pub const WINDOW_SECTORS: u64 = WINDOW_PAGES * 4096 / SECTOR;

/// What the driver is started with, as its argument: bits, and its start number in the rest.
pub mod start {
    /// Before serving, read the whole disk: its SHA-256 and what reading it cost, as a
    /// REPORT on its fourth capability (the kernel's).
    pub const SELF_TEST: u64 = 1 << 62;
    /// Touch the first byte after its device's registers, which is nobody's: it must be
    /// stopped there (N5.1).
    pub const ROGUE: u64 = 1 << 61;
    pub const NUMBER: u64 = (1 << 32) - 1;
}

pub mod kind {
    /// Driver to served: it is ready, with the disk's size and its start number; its window
    /// comes with it.
    pub const READY: u8 = 1;
    /// Served to driver: read `sectors` sectors from `sector` into the window.
    pub const READ: u8 = 2;
    /// Driver to served: that read is done (status 0) or failed.
    pub const DONE: u8 = 3;
    /// Driver to the kernel: what the self-test found.
    pub const REPORT: u8 = 4;
    /// The kernel to the driver: stop at the `count`th read from now, after the device has
    /// been told to do it (N5.5: a driver stopped in the middle of a read).
    pub const FAIL_AFTER: u8 = 5;
}

fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

fn put(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn ready(capacity: u64, number: u64) -> [u8; 24] {
    let mut b = [0u8; 24];
    b[0] = kind::READY;
    put(&mut b, 8, capacity);
    put(&mut b, 16, number);
    b
}

/// (sectors on the disk, start number) of a READY message.
pub fn read_ready(b: &[u8]) -> Option<(u64, u64)> {
    (b.len() >= 24 && b[0] == kind::READY).then(|| (word(b, 8), word(b, 16)))
}

pub fn read_request(tag: u64, sector: u64, sectors: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0] = kind::READ;
    put(&mut b, 8, tag);
    put(&mut b, 16, sector);
    put(&mut b, 24, sectors);
    b
}

/// (tag, sector, sectors) of a READ message.
pub fn read_read(b: &[u8]) -> Option<(u64, u64, u64)> {
    (b.len() >= 32 && b[0] == kind::READ).then(|| (word(b, 8), word(b, 16), word(b, 24)))
}

pub fn done(tag: u64, status: u8) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0] = kind::DONE;
    b[1] = status;
    put(&mut b, 8, tag);
    b
}

/// (tag, status) of a DONE message.
pub fn read_done(b: &[u8]) -> Option<(u64, u8)> {
    (b.len() >= 16 && b[0] == kind::DONE).then(|| (word(b, 8), b[1]))
}

pub fn fail_after(count: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0] = kind::FAIL_AFTER;
    put(&mut b, 8, count);
    b
}

pub fn read_fail_after(b: &[u8]) -> Option<u64> {
    (b.len() >= 16 && b[0] == kind::FAIL_AFTER).then(|| word(b, 8))
}

/// The self-test's report: the SHA-256 of the whole disk, its size in bytes, the cycles it
/// took to read it all, and those of reading its first 8 MiB alone (N5.6).
pub struct Report {
    pub sha256: [u8; 32],
    pub bytes: u64,
    pub cycles: u64,
    pub cycles_8mib: u64,
}

pub fn report(r: &Report) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[0] = kind::REPORT;
    b[8..40].copy_from_slice(&r.sha256);
    put(&mut b, 40, r.bytes);
    put(&mut b, 48, r.cycles);
    put(&mut b, 56, r.cycles_8mib);
    b
}

pub fn read_report(b: &[u8]) -> Option<Report> {
    (b.len() >= 64 && b[0] == kind::REPORT).then(|| Report {
        sha256: b[8..40].try_into().unwrap(),
        bytes: word(b, 40),
        cycles: word(b, 48),
        cycles_8mib: word(b, 56),
    })
}
