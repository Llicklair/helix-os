// How a block driver and whoever it serves talk (hito N5, docs/nucleo.md): the same for
// helix-user's `virtio-blk` and `fs`, and for the kernel, which starts the driver and reads
// its report. All three include this one file. Messages are 64 bytes at most.
//
// Mejora 7 (docs/helixfs.md): the driver writes too, from its window, and flushes; its READY
// says whether the disk can be written.

/// The driver's window: pages it reads into for DMA, and writes from, shared with the one it
/// serves to read and write (with its READY message). A read or a write is at most this much.
pub const WINDOW_PAGES: u64 = 32;
pub const SECTOR: u64 = 512;
pub const WINDOW_SECTORS: u64 = WINDOW_PAGES * 4096 / SECTOR;
/// Mejora 14, P2: where `xhci` finds the kernel's log, lent read only (log.rs): a page that
/// says how much is kept and whether the end has come, then the bytes.
pub const LOG_AT: u64 = 0x70_0000_0000;
/// Mejora 14, P2's test: a WRITE the kernel itself asks of `xhci`, at a block of the whole
/// stick, has this bit in its tag; the driver answers it on the kernel's report channel.
pub const KERNEL_TAG: u64 = 1 << 63;

/// What the driver is started with, as its argument: bits, and its start number in the rest.
pub mod start {
    /// Before serving, read the whole disk: its SHA-256 and what reading it cost, as a
    /// REPORT on its fourth capability (the kernel's).
    pub const SELF_TEST: u64 = 1 << 62;
    /// Touch the first byte after its device's registers, which is nobody's: it must be
    /// stopped there (N5.1).
    pub const ROGUE: u64 = 1 << 61;
    /// ampliacion.md, I1: before anything else, read the disk's first sectors and say what is
    /// there (PROBED, on the fourth capability); with a partition of Hélix's system on it, wait
    /// for the kernel's LAYOUT before serving.
    pub const PROBE: u64 = 1 << 59;
    /// I1: wait for the kernel's LAYOUT before serving (a driver started again on a disk with
    /// Hélix's partitions).
    pub const LAYOUT: u64 = 1 << 58;
    /// `xhci` only (mejora 14): besides its input devices, the USB stick, whose second
    /// partition it serves as the disk (its slots: xhci/stick.rs).
    pub const STICK: u64 = 1 << 60;
    pub const NUMBER: u64 = (1 << 32) - 1;
}

pub mod kind {
    /// Driver to served: it is ready, with the disk's size, its start number and what the
    /// disk can do (`ready`); its window comes with it.
    pub const READY: u8 = 1;
    /// Served to driver: read `sectors` sectors from `sector` into the window.
    pub const READ: u8 = 2;
    /// Driver to served: that request is done (status 0) or failed.
    pub const DONE: u8 = 3;
    /// Driver to the kernel: what the self-test found.
    pub const REPORT: u8 = 4;
    /// The kernel to the driver: stop at the `count`th request from now (a read, a write or
    /// a flush), after the device has been told to do it (N5.5: a driver stopped in the
    /// middle of a read; mejora 7: in the middle of a commit). A count of 0 takes it back.
    pub const FAIL_AFTER: u8 = 5;
    /// Served to driver (mejora 7): write `sectors` sectors at `sector` from the window.
    pub const WRITE: u8 = 6;
    /// Served to driver (mejora 7): what was written is on the disk itself, not in a cache
    /// of the device's, once this is done.
    pub const FLUSH: u8 = 7;
    /// `xhci` to the kernel (mejora 14, P2): what the kernel said, up to its end, is on the
    /// stick's third partition: so many bytes of it.
    pub const LOG_SAVED: u8 = 8;
    /// Driver to the kernel (ampliacion.md, I1): what its probe found at the start of the disk.
    pub const PROBED: u8 = 9;
    /// The kernel to the driver (I1): whom it serves, each in its part of the disk.
    pub const LAYOUT: u8 = 10;
    /// Driver to the kernel (N19), right after a PROBED that says `found::MORE`: the second
    /// partition of Hélix's system type (slot B) and the boot partition.
    pub const PROBED_MORE: u8 = 11;
}

/// What a PROBED says of the disk (its second byte).
pub mod found {
    /// Its first 34 sectors are all zeros.
    pub const EMPTY: u8 = 1;
    /// A good GPT (gpt.rs).
    pub const GPT: u8 = 2;
    /// helixfs's mark in block 0 or 1.
    pub const HELIXFS: u8 = 4;
    /// The device cannot be written.
    pub const READ_ONLY: u8 = 8;
    /// N19: a PROBED_MORE follows, with a second system partition and the boot partition.
    pub const MORE: u8 = 16;
}

/// What a probe found (I1): what the disk has (`found`), the device's serial number as it says
/// it (VIRTIO_BLK_T_GET_ID; zeros if none), its size in sectors, and the first partition of
/// Hélix's system type and of its data type: (first sector, sectors), (0, 0) for none.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Probed {
    pub found: u8,
    pub serial: [u8; 20],
    pub sectors: u64,
    pub system: (u64, u64),
    pub data: (u64, u64),
}

pub fn probed(p: &Probed) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[0] = kind::PROBED;
    b[1] = p.found;
    b[2..22].copy_from_slice(&p.serial);
    put(&mut b, 24, p.sectors);
    put(&mut b, 32, p.system.0);
    put(&mut b, 40, p.system.1);
    put(&mut b, 48, p.data.0);
    put(&mut b, 56, p.data.1);
    b
}

pub fn read_probed(b: &[u8]) -> Option<Probed> {
    (b.len() >= 64 && b[0] == kind::PROBED).then(|| Probed {
        found: b[1],
        serial: b[2..22].try_into().unwrap(),
        sectors: word(b, 24),
        system: (word(b, 32), word(b, 40)),
        data: (word(b, 48), word(b, 56)),
    })
}

/// N19: what a PROBED_MORE says: slot B's partition and the boot partition, (first sector,
/// sectors), (0, 0) for none.
pub fn probed_more(system2: (u64, u64), esp: (u64, u64)) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[0] = kind::PROBED_MORE;
    put(&mut b, 8, system2.0);
    put(&mut b, 16, system2.1);
    put(&mut b, 24, esp.0);
    put(&mut b, 32, esp.1);
    b
}

pub fn read_probed_more(b: &[u8]) -> Option<((u64, u64), (u64, u64))> {
    (b.len() >= 64 && b[0] == kind::PROBED_MORE).then(|| ((word(b, 8), word(b, 16)), (word(b, 24), word(b, 32))))
}

/// One of the driver's clients in a LAYOUT (I1): the task it is (as the kernel sets every
/// message's sender; 0 is the kernel itself), its part of the disk (first sector, sectors) and
/// whether it may only read. The first answers on the driver's second capability; the second, on
/// the capability granted with the LAYOUT.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Client {
    pub task: u64,
    pub first: u64,
    pub sectors: u64,
    pub read_only: bool,
}

/// A LAYOUT of one or two clients.
pub fn layout(clients: &[Client]) -> [u8; 64] {
    layout_with(clients, false)
}

/// N19: a LAYOUT, and with `kernel` the kernel too (its third client: the whole disk, its sender
/// 0, its requests tagged KERNEL_TAG, answered and its window shared on the report channel). The
/// kernel itself keeps to the slots' state, the slots' kernels and the slot not in use.
pub fn layout_with(clients: &[Client], kernel: bool) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[0] = kind::LAYOUT;
    b[4] = kernel as u8;
    b[1] = clients.len().min(2) as u8;
    for (i, c) in clients.iter().take(2).enumerate() {
        b[2 + i] = c.read_only as u8;
        put(&mut b, 8 + i * 24, c.task);
        put(&mut b, 16 + i * 24, c.first);
        put(&mut b, 24 + i * 24, c.sectors);
    }
    b
}

/// Whether a LAYOUT has the kernel as a client too (N19).
pub fn layout_has_kernel(b: &[u8]) -> bool {
    b.len() >= 64 && b[0] == kind::LAYOUT && b[4] != 0
}

/// The clients of a LAYOUT, and how many.
pub fn read_layout(b: &[u8]) -> Option<([Client; 2], usize)> {
    // N21: none but the kernel, in the rescue.
    if b.len() < 64 || b[0] != kind::LAYOUT || b[1] > 2 || (b[1] == 0 && b[4] == 0) {
        return None;
    }
    let mut clients = [Client::default(); 2];
    for (i, c) in clients.iter_mut().enumerate().take(b[1] as usize) {
        *c = Client { task: word(b, 8 + i * 24), first: word(b, 16 + i * 24), sectors: word(b, 24 + i * 24), read_only: b[2 + i] != 0 };
    }
    Some((clients, b[1] as usize))
}

/// A DONE's status besides 0 (done) and the device's own (as the drivers say them).
pub mod status {
    /// Out of the disk, or more than the window.
    pub const BAD_REQUEST: u8 = 0xfe;
    /// A write, and the driver does not write there.
    pub const READ_ONLY: u8 = 0xfd;
}

/// What a READY says the disk can do (its second byte).
pub mod ready {
    /// The device cannot be written (VIRTIO_BLK_F_RO).
    pub const READ_ONLY: u8 = 1;
    /// The device has a cache that FLUSH empties (VIRTIO_BLK_F_FLUSH).
    pub const FLUSH: u8 = 2;
}

fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

fn put(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn ready(capacity: u64, number: u64, can: u8) -> [u8; 24] {
    let mut b = [0u8; 24];
    b[0] = kind::READY;
    b[1] = can;
    put(&mut b, 8, capacity);
    put(&mut b, 16, number);
    b
}

/// (sectors on the disk, start number, what it can do) of a READY message.
pub fn read_ready(b: &[u8]) -> Option<(u64, u64, u8)> {
    (b.len() >= 24 && b[0] == kind::READY).then(|| (word(b, 8), word(b, 16), b[1]))
}

fn io(kind: u8, tag: u64, sector: u64, sectors: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0] = kind;
    put(&mut b, 8, tag);
    put(&mut b, 16, sector);
    put(&mut b, 24, sectors);
    b
}

pub fn read_request(tag: u64, sector: u64, sectors: u64) -> [u8; 32] {
    io(kind::READ, tag, sector, sectors)
}

pub fn write_request(tag: u64, sector: u64, sectors: u64) -> [u8; 32] {
    io(kind::WRITE, tag, sector, sectors)
}

pub fn flush_request(tag: u64) -> [u8; 32] {
    io(kind::FLUSH, tag, 0, 0)
}

/// (kind, tag, sector, sectors) of a READ, WRITE or FLUSH message.
pub fn read_io(b: &[u8]) -> Option<(u8, u64, u64, u64)> {
    (b.len() >= 32 && matches!(b[0], kind::READ | kind::WRITE | kind::FLUSH))
        .then(|| (b[0], word(b, 8), word(b, 16), word(b, 24)))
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

pub fn log_saved(bytes: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0] = kind::LOG_SAVED;
    put(&mut b, 8, bytes);
    b
}

pub fn read_log_saved(b: &[u8]) -> Option<u64> {
    (b.len() >= 16 && b[0] == kind::LOG_SAVED).then(|| word(b, 8))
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
