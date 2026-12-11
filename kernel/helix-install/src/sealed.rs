//! Hito N21 (docs/nucleo.md): a slot, checked without starting it, for the rescue to say what is
//! wrong with it. Two things:
//! - **the seal its kernel carries**: every kernel has it after a mark (helix-kernel/src/seal.rs,
//!   SEAL_MARK), so that it is read from the slot's kernel file as bytes, not run;
//! - **its sealed image against that seal**, as the file server would find it over time, all of it
//!   at once: the inode table's SHA-256 is the seal, and each inode reached from the root has the
//!   content its inode says (docs/helixfs.md, version 1, the sealed system's). The first content
//!   that does not is said by its path.
//!
//! Nothing here writes, and the image is read through a function, so that the rescue reads a slot
//! of the disk and the tests an image in memory.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::Fail;
use crate::sha256::{Sha256, hash};

/// What comes right before a kernel's seal (helix-kernel/src/seal.rs, SEAL_MARK).
pub const MARK: &[u8; 16] = b"HELIX-SEAL-MARK1";
const BLOCK: u64 = 4096;
const INODE: usize = 128;
const DIRECTORY: u16 = 2;
/// How much of a content is read at a time.
const READ: u64 = 1 << 20;

/// The seal in a kernel's file: None if it has no mark (a kernel from before N21), Some(None) if it
/// is a kernel built without a seal, which serves any disk.
pub fn seal_of_kernel(kernel: &[u8]) -> Option<Option<[u8; 32]>> {
    let at = kernel.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let seal: [u8; 32] = kernel.get(at..at + 32)?.try_into().ok()?;
    Some((seal != [0; 32]).then_some(seal))
}

/// What a slot's image is, against a seal.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Not a sealed system's image at all: why.
    NotAnImage(String),
    /// Its inode table is not the seal's: another system's, or a byte of the table changed.
    NotTheSeal,
    /// The first content that does not match its inode (`path`, inode `inode`).
    Changed { path: String, inode: u64 },
    /// All of it matches: as many inodes reached, and bytes of content read.
    Good { inodes: u64, bytes: u64 },
}

/// How an image is read: whole blocks, at a byte offset.
pub type Read<'a> = dyn FnMut(u64, &mut [u8]) -> Result<(), Fail> + 'a;

fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// A sealed image, opened: where things are, and its inode table, which is the seal's.
struct Image {
    blocks: u64,
    inodes: u64,
    contents_from: u64,
    root: u64,
    table: Vec<u8>,
}

impl Image {
    /// The image read by `read`, if its table is `seal`'s; otherwise what it is (the verdict).
    fn open(read: &mut Read, seal: &[u8; 32]) -> Result<Result<Image, Verdict>, Fail> {
        let mut block = vec![0u8; BLOCK as usize];
        read(0, &mut block)?;
        let half = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        if &block[..8] != b"HELIXFS\0" {
            return Ok(Err(Verdict::NotAnImage("no helixfs superblock".into())));
        }
        let (version, size) = (half(&block, 8), half(&block, 12));
        if version > 1 || size as u64 != BLOCK {
            return Ok(Err(Verdict::NotAnImage(format!(
                "helixfs version {version} with blocks of {size}: not a sealed system"
            ))));
        }
        let (blocks, inodes, table_first, table_blocks, root) =
            (word(&block, 16), word(&block, 24), word(&block, 32), word(&block, 40), word(&block, 48));
        let table_bytes = inodes.checked_mul(INODE as u64).filter(|&b| b <= table_blocks * BLOCK);
        let Some(table_bytes) = table_bytes.filter(|_| table_first + table_blocks <= blocks && inodes > 0) else {
            return Ok(Err(Verdict::NotAnImage("its inode table does not fit the image".into())));
        };
        let mut table = vec![0u8; (table_blocks * BLOCK) as usize];
        read(table_first * BLOCK, &mut table)?;
        table.truncate(table_bytes as usize);
        if hash(&table) != *seal {
            return Ok(Err(Verdict::NotTheSeal));
        }
        Ok(Ok(Image { blocks, inodes, contents_from: table_first + table_blocks, root, table }))
    }

    /// Inode `number`'s 128 bytes, if the table has it.
    fn inode(&self, number: u64) -> Option<&[u8]> {
        let i = number.checked_sub(1).filter(|&i| i < self.inodes)?;
        Some(&self.table[i as usize * INODE..][..INODE])
    }

    /// An inode's content, against its SHA-256: whether it matches, and the bytes if `keep`. None if
    /// its blocks are not inside the image (the table, which is the seal's, would not say so).
    fn content(&self, read: &mut Read, inode: &[u8], keep: bool) -> Result<Option<(bool, Vec<u8>)>, Fail> {
        let (length, first, count) = (word(inode, 16), word(inode, 40), word(inode, 48));
        if length > count * BLOCK || (count > 0 && (first < self.contents_from || first + count > self.blocks)) {
            return Ok(None);
        }
        let mut sha = Sha256::new();
        let mut kept = Vec::new();
        let mut buffer = vec![0u8; READ.min(length.div_ceil(BLOCK) * BLOCK).max(BLOCK) as usize];
        let mut done = 0u64;
        while done < length {
            let n = (length - done).min(READ);
            let whole = n.div_ceil(BLOCK) * BLOCK;
            read(first * BLOCK + done, &mut buffer[..whole as usize])?;
            sha.update(&buffer[..n as usize]);
            if keep {
                kept.extend_from_slice(&buffer[..n as usize]);
            }
            done += n;
        }
        Ok(Some((sha.finish() == inode[56..88], kept)))
    }
}

/// A folder's entries (docs/helixfs.md): each inode and name; None if they do not read.
fn entries(content: &[u8]) -> Option<Vec<(u64, String)>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 10 <= content.len() {
        let len = content[at + 9] as usize;
        let name = content.get(at + 10..at + 10 + len)?;
        out.push((word(content, at), String::from_utf8_lossy(name).into_owned()));
        at += (10 + len).div_ceil(8) * 8;
    }
    Some(out)
}

fn kind(inode: &[u8]) -> u16 {
    u16::from_le_bytes([inode[0], inode[1]])
}

/// The image read by `read`, checked against `seal`. Err only if it could not be read; what is
/// wrong with it is the verdict.
pub fn check(read: &mut Read, seal: &[u8; 32]) -> Result<Verdict, Fail> {
    let image = match Image::open(read, seal)? {
        Ok(image) => image,
        Err(verdict) => return Ok(verdict),
    };
    // From the root, each inode once, its content against its SHA-256. A content two inodes share
    // (the same blocks, the same length) is read once.
    let mut queue = VecDeque::from([(image.root, String::from("/"))]);
    let mut seen = HashSet::from([image.root]);
    let mut checked: HashMap<(u64, u64), bool> = HashMap::new();
    let (mut reached, mut bytes) = (0u64, 0u64);
    while let Some((number, path)) = queue.pop_front() {
        reached += 1;
        let Some(inode) = image.inode(number) else {
            return Ok(Verdict::NotAnImage(format!("{path} names inode {number}, which the table does not have")));
        };
        let folder = kind(inode) == DIRECTORY;
        let key = (word(inode, 40), word(inode, 16));
        let (good, kept) = match checked.get(&key) {
            Some(&good) if !folder => (good, Vec::new()),
            _ => match image.content(read, inode, folder)? {
                Some((good, kept)) => {
                    bytes += key.1;
                    checked.insert(key, good);
                    (good, kept)
                }
                None => (false, Vec::new()),
            },
        };
        if !good {
            return Ok(Verdict::Changed { path, inode: number });
        }
        if folder {
            let Some(children) = entries(&kept) else { return Ok(Verdict::Changed { path, inode: number }) };
            for (child, name) in children {
                if seen.insert(child) {
                    let prefix = if path.ends_with('/') { path.clone() } else { format!("{path}/") };
                    queue.push_back((child, format!("{prefix}{name}")));
                }
            }
        }
    }
    Ok(Verdict::Good { inodes: reached, bytes })
}

/// File `path` of the image read by `read`, if its table is `seal`'s and the file and every folder
/// on the way match their inodes: what the rescue trusts of a slot (the person's keys), even if
/// some other byte of it changed. Err(why not) in the inner result.
pub fn read_file(read: &mut Read, seal: &[u8; 32], path: &str) -> Result<Result<Vec<u8>, String>, Fail> {
    let image = match Image::open(read, seal)? {
        Ok(image) => image,
        Err(Verdict::NotTheSeal) => return Ok(Err("its inode table is not the seal's".into())),
        Err(other) => return Ok(Err(format!("{other:?}"))),
    };
    let mut number = image.root;
    let names: Vec<&str> = path.split('/').filter(|n| !n.is_empty()).collect();
    for (i, name) in names.iter().enumerate() {
        let Some(inode) = image.inode(number).filter(|i| kind(i) == DIRECTORY) else {
            return Ok(Err(format!("{path}: a folder on the way is not one")));
        };
        let Some((true, kept)) = image.content(read, inode, true)? else {
            return Ok(Err(format!("{path}: a folder on the way does not match its inode")));
        };
        let Some(child) = entries(&kept).and_then(|e| e.into_iter().find(|(_, n)| n == name)) else {
            return Ok(Err(format!("{path}: not there ({} of {} names found)", i, names.len())));
        };
        number = child.0;
    }
    let Some(inode) = image.inode(number).filter(|i| kind(i) == 1 && word(i, 16) <= READ) else {
        return Ok(Err(format!("{path}: not a file of at most {READ} bytes")));
    };
    match image.content(read, inode, true)? {
        Some((true, bytes)) => Ok(Ok(bytes)),
        _ => Ok(Err(format!("{path}: does not match its inode"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sealed image as kernel/helixfs.py makes one (version 1): / with `a`, and /d with `b`.
    fn sealed_image() -> (Vec<u8>, [u8; 32]) {
        let contents: [&[u8]; 2] = [b"the file a\n", b"the file b, in d\n"];
        let entry = |number: u64, kind: u8, name: &[u8]| {
            let mut e = number.to_le_bytes().to_vec();
            e.extend_from_slice(&[kind, name.len() as u8]);
            e.extend_from_slice(name);
            e.resize(e.len().div_ceil(8) * 8, 0);
            e
        };
        // Inodes: 1 /, 2 /a, 3 /d, 4 /d/b. The table in block 1, the contents from block 2.
        let root = [entry(2, 1, b"a"), entry(3, 2, b"d")].concat();
        let d = entry(4, 1, b"b");
        let datas: [(u16, &[u8]); 4] = [(2, &root), (1, contents[0]), (2, &d), (1, contents[1])];
        let mut table = Vec::new();
        let mut image = vec![0u8; 6 * BLOCK as usize];
        for (i, (kind, data)) in datas.iter().enumerate() {
            let mut inode = vec![0u8; INODE];
            inode[..2].copy_from_slice(&kind.to_le_bytes());
            inode[16..24].copy_from_slice(&(data.len() as u64).to_le_bytes());
            inode[40..48].copy_from_slice(&(2 + i as u64).to_le_bytes());
            inode[48..56].copy_from_slice(&1u64.to_le_bytes());
            inode[56..88].copy_from_slice(&hash(data));
            table.extend_from_slice(&inode);
            let at = (2 + i) * BLOCK as usize;
            image[at..at + data.len()].copy_from_slice(data);
        }
        let seal = hash(&table);
        image[BLOCK as usize..BLOCK as usize + table.len()].copy_from_slice(&table);
        let mut sb = b"HELIXFS\0".to_vec();
        sb.extend_from_slice(&1u32.to_le_bytes());
        sb.extend_from_slice(&4096u32.to_le_bytes());
        for v in [6u64, 4, 1, 1, 1] {
            sb.extend_from_slice(&v.to_le_bytes());
        }
        sb.extend_from_slice(&seal);
        image[..sb.len()].copy_from_slice(&sb);
        (image, seal)
    }

    fn verdict(image: &[u8], seal: &[u8; 32]) -> Verdict {
        let mut read = |at: u64, out: &mut [u8]| {
            out.copy_from_slice(&image[at as usize..at as usize + out.len()]);
            Ok(())
        };
        check(&mut read, seal).unwrap()
    }

    #[test]
    fn an_image_as_sealed_is_good() {
        let (image, seal) = sealed_image();
        assert_eq!(verdict(&image, &seal), Verdict::Good { inodes: 4, bytes: 32 + 11 + 16 + 17 });
    }

    #[test]
    fn a_changed_byte_is_found_by_its_path() {
        let (mut image, seal) = sealed_image();
        image[5 * BLOCK as usize + 3] ^= 1; // /d/b
        assert_eq!(verdict(&image, &seal), Verdict::Changed { path: "/d/b".into(), inode: 4 });
        let (mut image, seal) = sealed_image();
        image[BLOCK as usize + 3 * INODE + 16] ^= 1; // the table: /d/b's length
        assert_eq!(verdict(&image, &seal), Verdict::NotTheSeal);
        let (image, _) = sealed_image();
        assert_eq!(verdict(&image, &[7; 32]), Verdict::NotTheSeal, "another system's seal");
        assert!(matches!(verdict(&[0u8; 8192], &[0; 32]), Verdict::NotAnImage(_)));
    }

    #[test]
    fn a_file_is_read_by_its_path_checked() {
        let (mut image, seal) = sealed_image();
        let read = |img: &[u8]| {
            let img = img.to_vec();
            move |at: u64, out: &mut [u8]| {
                out.copy_from_slice(&img[at as usize..at as usize + out.len()]);
                Ok(())
            }
        };
        assert_eq!(read_file(&mut read(&image), &seal, "/d/b").unwrap(), Ok(b"the file b, in d\n".to_vec()));
        assert!(read_file(&mut read(&image), &seal, "/d/c").unwrap().is_err());
        assert!(read_file(&mut read(&image), &seal, "/d").unwrap().is_err(), "a folder is not a file");
        // Another file changed: /d/b still reads; /a does not.
        image[3 * BLOCK as usize] ^= 1;
        assert!(read_file(&mut read(&image), &seal, "/d/b").unwrap().is_ok());
        assert!(read_file(&mut read(&image), &seal, "/a").unwrap().is_err());
        assert!(read_file(&mut read(&image), &[1; 32], "/d/b").unwrap().is_err(), "another seal");
    }

    #[test]
    fn the_seal_is_read_from_a_kernel() {
        let mut kernel = b"\x7fELF ... ".to_vec();
        kernel.extend_from_slice(MARK);
        kernel.extend_from_slice(&[9; 32]);
        kernel.extend_from_slice(b" and the rest");
        assert_eq!(seal_of_kernel(&kernel), Some(Some([9; 32])));
        let mut unsealed = MARK.to_vec();
        unsealed.extend_from_slice(&[0; 32]);
        assert_eq!(seal_of_kernel(&unsealed), Some(None));
        assert_eq!(seal_of_kernel(b"\x7fELF with no mark"), None);
    }
}
