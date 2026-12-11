//! An installation, in its order (docs/ampliacion.md, I1), onto any disk that can be read and
//! written at byte offsets: on Hélix, /dev/helix/disk/N; on the host, an image file.
//!
//! 1. the ESP (FAT32), with the loader and the boot files, and (docs/nucleo.md, N19) each slot's
//!    kernel, \HELIX\A\KERNEL with the running system's and \HELIX\B\KERNEL empty, each a whole
//!    file of slots::KERNEL_SECTORS in one run; then the slots' state in its sector 2 (slot A, the
//!    good one, with the running system's release);
//! 2. the sealed image, from the running system's volume, to the end of its helixfs, into slot A,
//!    with its SHA-256;
//! 3. the data volume, with the first person's account and home;
//! 4. a flush, and the system's partition read back: its SHA-256 has to be the image's;
//! 5. the partition table, last: its backup at the end of the disk, then the protective MBR, the
//!    primary header and its entries; and a flush. Until then the disk has no table of Hélix's, so
//!    an installation cut short does not leave a disk that looks installed.
//!
//! Every step says where it is (`say`), a line each, as `I1 <step> ...`.

use crate::layout::{self, Layout};
use crate::sha256::Sha256;
use crate::slots::{self, Kernel, State};
use crate::{Fail, fat, gpt, helixfs};

/// The most bytes one read or write moves: the disk driver's window on Hélix.
pub const CHUNK: usize = 128 * 1024;
/// How often the copy of the system says how far it is.
const SAY_EVERY: u64 = 16 << 20;
/// The boot file with which the kernel boots the system (B1's; if B1 names it otherwise, here).
pub const SYSTEM_BOOT: &str = "system.boot";

/// A disk, read and written at byte offsets (multiples of 512, CHUNK at most at a time).
pub trait Disk {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail>;
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail>;
    fn flush(&mut self) -> Result<(), Fail>;
}

/// The running system's volume, read at byte offsets (multiples of 4096, CHUNK at most at a time).
pub trait Source {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize, Fail>;
}

/// The first person: their login name, their full name, their number, and their password's entry
/// (pbkdf2.rs), never the password itself.
pub struct Person {
    pub user: String,
    pub full_name: String,
    pub uid: u32,
    pub entry: String,
    /// The day of the change, in days since 1970 (shadow's third field).
    pub day: u64,
}

/// Whether `user` is a name an account may have: `[a-z_][a-z0-9_-]*`, 32 at most.
pub fn valid_user(user: &str) -> bool {
    let mut chars = user.chars();
    (1..=32).contains(&user.len())
        && chars.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// The first number from 1000 that no line of `passwd` (or of `group`) has.
pub fn free_uid(passwd: &str, group: &str) -> u32 {
    let taken: Vec<u32> =
        passwd.lines().chain(group.lines()).filter_map(|l| l.split(':').nth(2)?.parse().ok()).collect();
    (1000..).find(|n| !taken.contains(n)).unwrap_or(60_000)
}

/// Whether `passwd` has an account called `user`.
pub fn has_user(passwd: &str, user: &str) -> bool {
    passwd.lines().any(|l| l.split(':').next() == Some(user))
}

/// The three files of the data volume's /.helix for `p`, in U1's forms (passwd, group, shadow).
pub fn accounts(p: &Person) -> (String, String, String) {
    let name = p.full_name.replace([':', '\n'], " ");
    (
        format!("{}:x:{}:{}:{}:/home/{}:/bin/sh\n", p.user, p.uid, p.uid, name, p.user),
        format!("{}:x:{}:\n", p.user, p.uid),
        format!("{}:{}:{}:0:99999:7:::\n", p.user, p.entry, p.day),
    )
}

/// The image's size, from its superblock (docs/helixfs.md): blocks × 4096. Versions 2 and 3 keep
/// it in either superblock: the larger of the good ones.
pub fn image_bytes(first_blocks: &[u8]) -> Result<u64, Fail> {
    let blocks_of = |b: &[u8]| -> Option<u64> {
        (b.len() >= 24 && &b[..8] == helixfs::MAGIC).then(|| u64::from_le_bytes(b[16..24].try_into().unwrap()))
    };
    let first = blocks_of(first_blocks);
    let second = first_blocks.get(4096..).and_then(blocks_of);
    match first.max(second) {
        Some(blocks) if blocks > 0 => Ok(blocks * helixfs::BLOCK),
        _ => Err("the running system's volume is not helixfs".to_string()),
    }
}

/// Writes `data` at `offset`, CHUNK at a time.
fn write_all(disk: &mut dyn Disk, offset: u64, data: &[u8]) -> Result<(), Fail> {
    for (i, chunk) in data.chunks(CHUNK).enumerate() {
        disk.write_at(offset + (i * CHUNK) as u64, chunk)?;
    }
    Ok(())
}

/// Hito N19: each slot's kernel, on the ESP.
pub const KERNEL_FILES: [&str; 2] = ["HELIX/A/KERNEL", "HELIX/B/KERNEL"];

/// What the installation needs besides the disk: its size, the system's volume and its size, the
/// loader, the boot files, the first person, and random bytes for the GUIDs and the FAT's serial.
pub struct Plan<'a> {
    pub disk_bytes: u64,
    pub image_bytes: u64,
    pub loader: &'a [u8],
    /// N19: the running system's kernel (its seal is the image's), for slot A, and its release.
    pub kernel: &'a [u8],
    pub release: u64,
    pub boot_files: Vec<(String, Vec<u8>)>,
    /// None: a data volume with nobody (N14.1, the image a person boots: its first boot makes the
    /// first person, N14.2).
    pub person: Option<Person>,
    /// The disk's GUID and its four partitions', then the FAT's serial number.
    pub random: [u8; 84],
}

/// What it did: where everything went, and the image's SHA-256.
pub struct Done {
    pub layout: Layout,
    pub image_sha256: [u8; 32],
    pub disk_guid: gpt::Guid,
}

pub fn install(
    plan: &Plan,
    disk: &mut dyn Disk,
    system: &mut dyn Source,
    say: &mut dyn FnMut(&str),
) -> Result<Done, Fail> {
    let l = layout::plan(plan.disk_bytes, plan.image_bytes)?;
    let r = &plan.random;
    let guid = |i: usize| crate::guid_v4(r[i * 16..i * 16 + 16].try_into().unwrap());
    let (disk_guid, unique) = (guid(0), [guid(1), guid(2), guid(3), guid(4)]);
    let serial = u32::from_le_bytes(r[80..84].try_into().unwrap());

    // 1. The ESP, with each slot's kernel (N19), each its whole room.
    let room = (slots::KERNEL_SECTORS * layout::SECTOR) as usize;
    if plan.kernel.is_empty() || plan.kernel.len() > room {
        return Err(format!("the kernel is {} bytes; a slot has room for {room}", plan.kernel.len()));
    }
    let mut kernel_a = plan.kernel.to_vec();
    kernel_a.resize(room, 0);
    let kernel_b = vec![0u8; room];
    let mut files: Vec<(String, &[u8])> = vec![("EFI/BOOT/BOOTX64.EFI".to_string(), plan.loader)];
    files.push((KERNEL_FILES[0].to_string(), &kernel_a));
    files.push((KERNEL_FILES[1].to_string(), &kernel_b));
    for (name, data) in &plan.boot_files {
        files.push((format!("HELIX/PROGRAMS/{name}"), data));
    }
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (n.as_str(), *d)).collect();
    let esp = fat::build(l.esp.sectors as u32, l.esp.first as u32, serial, &named)?;
    let mut esp_bytes = 0;
    for (at, bytes) in &esp.regions {
        write_all(disk, l.esp.offset() + at, bytes)?;
        esp_bytes += bytes.len();
    }
    // N19: the slots' state, in the ESP's sector 2 (FAT32 does not use it): slot A, the good one.
    let first = |path: &str| esp.files.iter().find(|(p, _)| p == path).map(|(_, f)| *f);
    let (Some(a), Some(b)) = (first(KERNEL_FILES[0]), first(KERNEL_FILES[1])) else {
        return Err("the slots' kernels are not on the boot partition".to_string());
    };
    let kernels = [
        Kernel { first: a, sectors: slots::KERNEL_SECTORS, bytes: plan.kernel.len() as u64 },
        Kernel { first: b, sectors: slots::KERNEL_SECTORS, bytes: 0 },
    ];
    let state = State::installed(plan.release, kernels);
    write_all(disk, l.esp.offset() + slots::STATE_SECTOR * layout::SECTOR, &state.encode())?;
    say(&format!("I1 esp {esp_bytes}"));

    // 2. The sealed image, byte for byte, with its SHA-256.
    let mut sha = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    let mut done = 0u64;
    let mut told = 0u64;
    say(&format!("I1 system 0 {}", plan.image_bytes));
    while done < plan.image_bytes {
        let n = (plan.image_bytes - done).min(CHUNK as u64) as usize;
        let got = system.read_at(done, &mut buffer[..n])?;
        if got != n {
            return Err(format!(
                "the system's volume ended at {} bytes, before its image's {}",
                done + got as u64,
                plan.image_bytes
            ));
        }
        sha.update(&buffer[..n]);
        disk.write_at(l.system.offset() + done, &buffer[..n])?;
        done += n as u64;
        if done - told >= SAY_EVERY || done == plan.image_bytes {
            say(&format!("I1 system {done} {}", plan.image_bytes));
            told = done;
        }
    }
    let image_sha256 = sha.finish();

    // 3. The data volume.
    let blocks = l.data.bytes() / helixfs::BLOCK;
    let data = match &plan.person {
        Some(person) => {
            let (passwd, group, shadow) = accounts(person);
            helixfs::data_volume(
                &person.user,
                person.uid,
                passwd.as_bytes(),
                group.as_bytes(),
                shadow.as_bytes(),
                blocks,
            )?
        }
        None => helixfs::empty_data_volume(blocks)?,
    };
    let mut data_bytes = 0;
    for (block, bytes) in &data.regions {
        write_all(disk, l.data.offset() + block * helixfs::BLOCK, bytes)?;
        data_bytes += bytes.len();
    }
    say(&format!("I1 data {data_bytes}"));

    // 4. Flushed, and the system read back.
    disk.flush()?;
    let mut again = Sha256::new();
    let mut done = 0u64;
    let mut told = 0u64;
    while done < plan.image_bytes {
        let n = (plan.image_bytes - done).min(CHUNK as u64) as usize;
        disk.read_at(l.system.offset() + done, &mut buffer[..n])?;
        again.update(&buffer[..n]);
        done += n as u64;
        if done - told >= SAY_EVERY || done == plan.image_bytes {
            say(&format!("I1 verify {done} {}", plan.image_bytes));
            told = done;
        }
    }
    if again.finish() != image_sha256 {
        return Err("the system's partition, read back, is not the image that was written".to_string());
    }

    // 5. The table, last; and flushed.
    let mut primary = vec![0u8; gpt::PROBE_SECTORS as usize * gpt::SECTOR];
    let mut backup = vec![0u8; (gpt::ENTRY_SECTORS as usize + 1) * gpt::SECTOR];
    gpt::write_table(l.sectors, disk_guid, &l.entries(unique), &mut primary, &mut backup);
    write_all(disk, (l.sectors - 1 - gpt::ENTRY_SECTORS) * layout::SECTOR, &backup)?;
    write_all(disk, 0, &primary)?;
    disk.flush()?;
    say("I1 table");
    Ok(Done { layout: l, image_sha256, disk_guid })
}

/// A disk and a system's volume in memory, for the tests.
#[cfg(test)]
pub mod tests_support {
    use super::*;

    pub struct Memory(pub Vec<u8>);

    impl Disk for Memory {
        fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail> {
            let at = offset as usize;
            out.copy_from_slice(self.0.get(at..at + out.len()).ok_or("past the end")?);
            Ok(())
        }
        fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
            assert!(offset % 512 == 0 && data.len() % 512 == 0 && data.len() <= CHUNK);
            let at = offset as usize;
            self.0.get_mut(at..at + data.len()).ok_or("past the end")?.copy_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), Fail> {
            Ok(())
        }
    }

    pub struct Image(pub Vec<u8>);

    impl Source for Image {
        fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize, Fail> {
            assert!(offset % 4096 == 0 && out.len() <= CHUNK);
            let at = (offset as usize).min(self.0.len());
            let n = out.len().min(self.0.len() - at);
            out[..n].copy_from_slice(&self.0[at..at + n]);
            Ok(n)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::{Image, Memory};
    use super::*;

    #[test]
    fn names_and_numbers() {
        assert!(valid_user("marcos") && valid_user("_a-1"));
        assert!(!valid_user("Marcos") && !valid_user("1a") && !valid_user("") && !valid_user("a:b"));
        let passwd = "helix:x:1000:1000:Hélix:/wine:/bin/sh\nana:x:1001:1001:Ana:/home/ana:/bin/sh\n";
        assert_eq!(free_uid(passwd, ""), 1002);
        assert!(has_user(passwd, "ana") && !has_user(passwd, "an"));
    }

    #[test]
    fn whole_install_in_memory() {
        // A small image of helixfs (version 1's superblock: 3 blocks), and a disk of 300 MiB.
        let mut image = vec![0u8; 3 * 4096];
        image[..8].copy_from_slice(helixfs::MAGIC);
        image[16..24].copy_from_slice(&3u64.to_le_bytes());
        image[5000] = 7;
        assert_eq!(image_bytes(&image[..8192]).unwrap(), 3 * 4096);
        let person =
            Person { user: "marcos".into(), full_name: "Marcos".into(), uid: 1002, entry: "$x$".into(), day: 20_406 };
        let plan = Plan {
            disk_bytes: 300 << 20,
            image_bytes: image.len() as u64,
            loader: b"MZ loader",
            kernel: b"\x7fELF the kernel",
            release: 1,
            boot_files: vec![(SYSTEM_BOOT.to_string(), b"installed\n".to_vec())],
            person: Some(person),
            random: [0x5a; 84],
        };
        let mut disk = Memory(vec![0u8; 300 << 20]);
        let mut said = Vec::new();
        let done = install(&plan, &mut disk, &mut Image(image.clone()), &mut |s| said.push(s.to_string())).unwrap();
        assert!(said.iter().any(|s| s.starts_with("I1 esp ")) && said.last().unwrap() == "I1 table");
        let l = done.layout;
        assert_eq!(&disk.0[l.system.offset() as usize..l.system.offset() as usize + image.len()], &image[..]);
        let found = gpt::probe(&disk.0[..34 * 512], l.sectors);
        assert!(found.gpt && !found.empty);
        assert_eq!(found.system, Some((l.system.first, l.system.sectors)));
        assert_eq!(found.data, Some((l.data.first, l.data.sectors)));
        assert!(gpt::is_protective_mbr(&disk.0[..512]));
    }
}
