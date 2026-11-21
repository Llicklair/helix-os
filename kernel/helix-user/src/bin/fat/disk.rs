//! The sectors under a FAT32 or exFAT file system (docs/ampliacion.md, D8): a device of 512-byte
//! sectors (the stick, through its driver; an image file, in the host's tests), and a cache of what
//! the file system keeps about itself (its FAT, its folders), read once and changed in memory, and
//! written to the device when the operation that changed it ends (`commit`): every operation leaves
//! the stick as it should be.
//!
//! Pure logic, no system calls: the `fat` server and kernel/helix-user/src/bin/fat/tests.rs both
//! use it.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec;
use alloc::vec::Vec;

pub const SECTOR: usize = 512;

/// The POSIX numbers, negative, as fs-protocol.rs's errors.
pub mod err {
    pub const PERM: i64 = -1;
    pub const NOT_FOUND: i64 = -2;
    pub const IO: i64 = -5;
    pub const ACCESS: i64 = -13;
    pub const BUSY: i64 = -16;
    pub const EXISTS: i64 = -17;
    pub const NOT_DIRECTORY: i64 = -20;
    pub const IS_DIRECTORY: i64 = -21;
    pub const INVALID: i64 = -22;
    pub const TOO_BIG: i64 = -27;
    pub const NO_SPACE: i64 = -28;
    pub const READ_ONLY: i64 = -30;
    pub const NAME_TOO_LONG: i64 = -36;
    pub const NOT_EMPTY: i64 = -39;
}

/// A device of 512-byte sectors.
pub trait Device {
    /// `out.len() / 512` sectors from `sector`.
    fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), i64>;
    /// `data.len() / 512` sectors at `sector`.
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), i64>;
    /// What was written is on the device itself, not in a cache of its own.
    fn flush(&mut self) -> Result<(), i64>;
    fn sectors(&self) -> u64;
}

/// The most sectors read at once to fill the cache (32 KiB).
const AHEAD: u64 = 64;

/// A file system's sectors: `base` is where it starts on the device (its partition).
pub struct Disk<D: Device> {
    pub dev: D,
    pub base: u64,
    /// The sectors it ends at (the file system's own size), from `base`.
    pub size: u64,
    cache: BTreeMap<u64, Box<[u8; SECTOR]>>,
    order: VecDeque<u64>,
    dirty: BTreeSet<u64>,
    /// The most sectors the cache keeps that are not waiting to be written.
    pub most: usize,
    /// Requests to the device so far, and sectors moved.
    pub requests: u64,
    pub moved: u64,
}

impl<D: Device> Disk<D> {
    pub fn new(dev: D, base: u64) -> Disk<D> {
        let size = dev.sectors().saturating_sub(base);
        Disk {
            dev,
            base,
            size,
            cache: BTreeMap::new(),
            order: VecDeque::new(),
            dirty: BTreeSet::new(),
            most: 8192,
            requests: 0,
            moved: 0,
        }
    }

    fn device_read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), i64> {
        let count = (out.len() / SECTOR) as u64;
        if sector.checked_add(count).is_none_or(|end| end > self.size) {
            return Err(err::IO);
        }
        self.requests += 1;
        self.moved += count;
        self.dev.read(self.base + sector, out)
    }

    fn device_write(&mut self, sector: u64, data: &[u8]) -> Result<(), i64> {
        let count = (data.len() / SECTOR) as u64;
        if sector.checked_add(count).is_none_or(|end| end > self.size) {
            return Err(err::IO);
        }
        self.requests += 1;
        self.moved += count;
        self.dev.write(self.base + sector, data)
    }

    /// Sector `s` in the cache, read with the ones after it if it was not.
    fn load(&mut self, s: u64) -> Result<(), i64> {
        if self.cache.contains_key(&s) {
            return Ok(());
        }
        let mut count = 1;
        while count < AHEAD && s + count < self.size && !self.cache.contains_key(&(s + count)) {
            count += 1;
        }
        let mut buf = vec![0u8; count as usize * SECTOR];
        self.device_read(s, &mut buf)?;
        for i in 0..count {
            let mut sector = Box::new([0u8; SECTOR]);
            sector.copy_from_slice(&buf[i as usize * SECTOR..(i as usize + 1) * SECTOR]);
            self.cache.insert(s + i, sector);
            self.order.push_back(s + i);
        }
        self.trim();
        Ok(())
    }

    /// Lets the oldest clean sectors go, past `most`.
    fn trim(&mut self) {
        while self.cache.len() > self.most + self.dirty.len() {
            let Some(old) = self.order.pop_front() else { break };
            if self.dirty.contains(&old) {
                self.order.push_back(old);
                continue;
            }
            self.cache.remove(&old);
        }
    }

    /// `out.len()` bytes from byte `offset` of the file system, through the cache.
    pub fn get(&mut self, offset: u64, out: &mut [u8]) -> Result<(), i64> {
        let mut done = 0;
        while done < out.len() {
            let at = offset + done as u64;
            let (s, within) = (at / SECTOR as u64, (at % SECTOR as u64) as usize);
            self.load(s)?;
            let n = (SECTOR - within).min(out.len() - done);
            out[done..done + n].copy_from_slice(&self.cache[&s][within..within + n]);
            done += n;
        }
        Ok(())
    }

    pub fn u32_at(&mut self, offset: u64) -> Result<u32, i64> {
        let mut b = [0u8; 4];
        self.get(offset, &mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    /// `data` at byte `offset`, in the cache, to be written at the next `commit`.
    pub fn put(&mut self, offset: u64, data: &[u8]) -> Result<(), i64> {
        let mut done = 0;
        while done < data.len() {
            let at = offset + done as u64;
            let (s, within) = (at / SECTOR as u64, (at % SECTOR as u64) as usize);
            let n = (SECTOR - within).min(data.len() - done);
            if n == SECTOR && !self.cache.contains_key(&s) {
                if s >= self.size {
                    return Err(err::IO);
                }
                self.cache.insert(s, Box::new([0u8; SECTOR]));
                self.order.push_back(s);
            } else {
                self.load(s)?;
            }
            self.cache.get_mut(&s).unwrap()[within..within + n].copy_from_slice(&data[done..done + n]);
            self.dirty.insert(s);
            done += n;
        }
        Ok(())
    }

    /// Whether something waits to be written.
    pub fn changed(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// Writes every changed sector, runs of them at once.
    pub fn commit(&mut self) -> Result<(), i64> {
        let dirty: Vec<u64> = self.dirty.iter().copied().collect();
        let mut i = 0;
        while i < dirty.len() {
            let mut j = i + 1;
            while j < dirty.len() && dirty[j] == dirty[j - 1] + 1 && j - i < 256 {
                j += 1;
            }
            let mut buf = vec![0u8; (j - i) * SECTOR];
            for (k, s) in dirty[i..j].iter().enumerate() {
                buf[k * SECTOR..(k + 1) * SECTOR].copy_from_slice(&self.cache[s][..]);
            }
            self.device_write(dirty[i], &buf)?;
            for s in &dirty[i..j] {
                self.dirty.remove(s);
            }
            i = j;
        }
        self.trim();
        Ok(())
    }

    /// What was changed and not written is forgotten (an operation that failed half way): the
    /// device says what is true.
    pub fn forget(&mut self) {
        for s in core::mem::take(&mut self.dirty) {
            self.cache.remove(&s);
        }
        self.order.retain(|s| self.cache.contains_key(s));
    }

    /// File data, `out.len()` bytes (whole sectors) from sector `s`, from the device; what the
    /// cache has of it counts first.
    pub fn read_data(&mut self, s: u64, out: &mut [u8]) -> Result<(), i64> {
        self.device_read(s, out)?;
        let count = (out.len() / SECTOR) as u64;
        for (&k, sector) in self.cache.range(s..s + count) {
            let at = (k - s) as usize * SECTOR;
            out[at..at + SECTOR].copy_from_slice(&sector[..]);
        }
        Ok(())
    }

    /// File data, whole sectors at sector `s`, to the device at once; the cache's copies of
    /// them, if it has any, change too.
    pub fn write_data(&mut self, s: u64, data: &[u8]) -> Result<(), i64> {
        let count = (data.len() / SECTOR) as u64;
        let had: Vec<u64> = self.cache.range(s..s + count).map(|(&k, _)| k).collect();
        for k in had {
            let at = (k - s) as usize * SECTOR;
            self.cache.get_mut(&k).unwrap().copy_from_slice(&data[at..at + SECTOR]);
            self.dirty.remove(&k);
        }
        self.device_write(s, data)
    }

    /// `count` sectors of zeros from sector `s`, to the device.
    pub fn zero(&mut self, s: u64, count: u64) -> Result<(), i64> {
        let chunk = 256u64;
        let zeros = vec![0u8; chunk as usize * SECTOR];
        let mut done = 0;
        while done < count {
            let n = (count - done).min(chunk);
            self.write_data(s + done, &zeros[..n as usize * SECTOR])?;
            done += n;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), i64> {
        self.dev.flush()
    }
}
