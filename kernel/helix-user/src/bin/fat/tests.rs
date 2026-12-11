//! The host's tests of the `fat` server's pure part (docs/ampliacion.md, D8), with the standard
//! library, over the sticks kernel/d8-images.sh makes with mkfs.vfat, mkfs.exfat, mtools and
//! exfat-fuse (in kernel/out/d8):
//!
//!   rustc --edition 2024 --test kernel/helix-user/src/bin/fat/tests.rs -o target/fat-tests && target/fat-tests
//!
//! Reading: every file and folder of both, as the server shows them, against what a Linux of the
//! development machine said of them mounted (d8.py listing): the FAT32 one by Linux's vfat, mode,
//! links, size, blocks, date and SHA-256; the exFAT one by exfat-fuse, sizes, dates and SHA-256.
//! Writing (FAT32): what D8.2 does and more, on a copy, read back, and left in
//! kernel/out/d8/test-written.img with what it should have (test-written.expect), for
//! kernel/d8-check.sh (fsck.fat -n and mtools).
//!
//! E2: the ext2, ext3 and ext4 sticks of kernel/e2-images.sh (in kernel/out/e2), every file and
//! folder against the tree mke2fs made them from (tree.list). Only those: `target/fat-tests e2_`.

extern crate alloc;

#[path = "disk.rs"]
#[allow(dead_code)]
mod disk;
#[path = "exfat.rs"]
#[allow(dead_code)]
mod exfat;
#[path = "ext4.rs"]
#[allow(dead_code)]
mod ext4;
#[path = "ntfs.rs"]
#[allow(dead_code)]
mod ntfs;
#[path = "fat32.rs"]
#[allow(dead_code)]
mod fat32;
#[path = "names.rs"]
#[allow(dead_code)]
mod names;
#[path = "../../sha256.rs"]
#[allow(dead_code)]
mod sha256;
#[path = "volume.rs"]
#[allow(dead_code)]
mod volume;

use std::collections::BTreeMap;
use std::path::PathBuf;

use disk::{Device, SECTOR};
use volume::{Entry, Volume};

/// An image in memory, as the stick.
struct Image {
    bytes: Vec<u8>,
}

impl Device for Image {
    fn read(&mut self, sector: u64, out: &mut [u8]) -> Result<(), i64> {
        let at = sector as usize * SECTOR;
        out.copy_from_slice(self.bytes.get(at..at + out.len()).ok_or(disk::err::IO)?);
        Ok(())
    }
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), i64> {
        let at = sector as usize * SECTOR;
        self.bytes.get_mut(at..at + data.len()).ok_or(disk::err::IO)?.copy_from_slice(data);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), i64> {
        Ok(())
    }
    fn sectors(&self) -> u64 {
        (self.bytes.len() / SECTOR) as u64
    }
}

fn folder() -> PathBuf {
    for f in ["kernel/out/d8", "out/d8", "../out/d8"] {
        let p = PathBuf::from(f);
        if p.join("d8-fat32.img").exists() {
            return p;
        }
    }
    panic!("no kernel/out/d8/d8-fat32.img: make the sticks first with kernel/d8-images.sh");
}

fn mount(name: &str) -> Volume<Image> {
    let bytes = std::fs::read(folder().join(name)).unwrap();
    Volume::mount(Image { bytes }, false).unwrap()
}

fn hex(d: &[u8; 32]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// What the server shows of a file or folder, as d8.py listing writes it.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    path: String,
    mode: u32,
    nlink: u32,
    size: u64,
    blocks: u64,
    mtime: i64,
    mtime_ns: u32,
    sha256: Option<String>,
}

fn row_of(v: &mut Volume<Image>, path: &str, e: &Entry) -> Row {
    let size = v.size_of(e).unwrap();
    let cb = v.cluster_bytes();
    let sha256 = (!e.folder).then(|| {
        let runs = v.runs(e).unwrap();
        let mut h = sha256::Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut pos = 0;
        loop {
            let n = v.read(e, &runs, pos, &mut buf).unwrap();
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            pos += n as u64;
        }
        assert_eq!(pos, e.size, "{path}: read all of it");
        hex(&h.finish())
    });
    Row {
        path: path.to_string(),
        mode: volume::mode_of(e),
        nlink: v.links_of(e).unwrap(),
        size,
        blocks: size.div_ceil(cb) * cb / 512,
        mtime: e.mtime,
        mtime_ns: e.mtime_ns,
        sha256,
    }
}

/// Every file and folder from the root, sorted by path, the root as "".
fn walk(v: &mut Volume<Image>) -> Vec<Row> {
    let root = v.root();
    let mut rows = vec![row_of(v, "", &root)];
    let mut todo = vec![(String::new(), root)];
    while let Some((path, dir)) = todo.pop() {
        for e in v.list(&dir).unwrap() {
            let p = if path.is_empty() { e.name.clone() } else { format!("{path}/{}", e.name) };
            rows.push(row_of(v, &p, &e));
            if e.folder {
                todo.push((p, e));
            }
        }
    }
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    rows
}

/// A field of a line of d8.py listing (flat JSON: strings and numbers).
fn field(line: &str, key: &str) -> Option<String> {
    let at = line.find(&format!("\"{key}\": "))? + key.len() + 4;
    let rest = &line[at..];
    if let Some(s) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'u' => {
                        let code: String = chars.by_ref().take(4).collect();
                        out.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
                    }
                    'n' => out.push('\n'),
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
        None
    } else {
        Some(rest.chars().take_while(|c| *c != ',' && *c != '}').collect::<String>().trim().to_string())
    }
}

fn listing(name: &str) -> Vec<Row> {
    let text = std::fs::read_to_string(folder().join(name)).unwrap();
    text.lines()
        .map(|l| {
            let n = |k: &str| field(l, k).unwrap().parse::<i64>().unwrap();
            Row {
                path: field(l, "path").unwrap(),
                mode: n("mode") as u32,
                nlink: n("nlink") as u32,
                size: n("size") as u64,
                blocks: n("blocks") as u64,
                mtime: n("mtime"),
                mtime_ns: n("mtime_ns") as u32,
                sha256: field(l, "sha256"),
            }
        })
        .collect()
}

#[test]
fn fat32_reads_as_linux_vfat_shows_it() {
    let mut v = mount("d8-fat32.img");
    assert_eq!(v.kind(), "FAT32");
    assert_eq!(v.label(), "HELIXFAT");
    assert_eq!(v.serial(), "4845-4C58");
    let ours = walk(&mut v);
    let linux = listing("d8-fat32.list");
    for (a, b) in ours.iter().zip(linux.iter()) {
        assert_eq!(a, b, "the server and Linux's vfat differ");
    }
    assert_eq!(ours.len(), linux.len());
}

#[test]
fn exfat_reads_as_exfat_fuse_shows_it() {
    let mut v = mount("d8-exfat.img");
    assert_eq!(v.kind(), "exFAT");
    assert_eq!(v.label(), "Memoria");
    let ours = walk(&mut v);
    let fuse = listing("d8-exfat.list");
    let strip = |r: &Row| (r.path.clone(), if r.mode & 0o040000 != 0 { None } else { Some(r.size) }, r.mtime, r.mtime_ns, r.sha256.clone());
    let a: Vec<_> = ours.iter().filter(|r| !r.path.is_empty()).map(strip).collect();
    let b: Vec<_> = fuse.iter().filter(|r| !r.path.is_empty()).map(strip).collect();
    assert_eq!(a, b);
    // The file in two pieces goes by the FAT.
    let root = v.root();
    let split = v.find(&root, "partido.bin").unwrap();
    assert!(!split.contiguous && v.runs(&split).unwrap().len() >= 2, "partido.bin is in pieces: {split:?}");
    // Writing: EROFS.
    assert_eq!(v.create(&root, "nuevo.txt", false, 0).unwrap_err(), disk::err::READ_ONLY);
}

#[test]
fn names_as_vfat_makes_them() {
    assert_eq!(names::exact_short("LEEME.TXT"), Some(*b"LEEME   TXT"));
    assert_eq!(names::exact_short("notas.txt"), None);
    let (b, e, lost) = names::basis("Canción de cuna.txt");
    assert_eq!((b.as_slice(), e.as_slice(), lost), (&b"CANCI_ND"[..], &b"TXT"[..], true));
    assert_eq!(&names::with_number(&b, &e, 1), b"CANCI_~1TXT");
    assert_eq!(names::checksum(b"LEEME   TXT"), names::checksum(b"LEEME   TXT"));
    assert_eq!(names::long_name("a.txt..").unwrap(), "a.txt");
    assert_eq!(names::long_name("a:b").unwrap_err(), disk::err::INVALID);
    assert!(names::same("ÑANDÚ.TXT", "ñandú.txt"));
    let (d, t) = fat32::dos_of(1_795_168_800);
    assert_eq!(fat32::unix_of(d, t), 1_795_168_800);
}

const NOW: i64 = 1_795_200_000;

fn whole(v: &mut Volume<Image>, e: &Entry) -> Vec<u8> {
    let runs = v.runs(e).unwrap();
    let mut out = vec![0u8; e.size as usize];
    assert_eq!(v.read(e, &runs, 0, &mut out).unwrap(), e.size as usize);
    out
}

fn at(v: &mut Volume<Image>, path: &str) -> (Entry, Entry) {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    v.lookup(&parts).unwrap()
}

#[test]
fn fat32_writes_and_stays_good() {
    let mut v = mount("d8-fat32.img");
    let root = v.root();
    let e = v.find(&root, "grande.bin").unwrap();
    let grande = whole(&mut v, &e);
    let e = v.find(&root, "Canción de cuna.txt").unwrap();
    let cancion = whole(&mut v, &e);
    let mut expect: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();

    // D8.2: a folder, a copy of 5 MiB in pieces of 64 KiB as the kernel sends them, a rename, a
    // move to another folder, removing a file and a folder with what it has.
    let nueva = v.create(&root, "Carpeta nueva", true, NOW).unwrap();
    v.finish(true).unwrap();
    let mut copy = v.create(&nueva, "copia de grande.bin", false, NOW).unwrap();
    v.finish(true).unwrap();
    let mut runs = Vec::new();
    for (i, chunk) in grande.chunks(64 * 1024).enumerate() {
        assert_eq!(v.write(&mut copy, &mut runs, (i * 64 * 1024) as u64, chunk, NOW).unwrap(), chunk.len());
        v.finish(true).unwrap();
    }
    let (_, notas) = at(&mut v, "notas.txt");
    v.rename(&root, &notas, &root, "Notas renombradas.txt", NOW).unwrap();
    v.finish(true).unwrap();
    let (carpeta, otra) = at(&mut v, "Carpeta/otra.txt");
    let nueva = v.find(&root, "Carpeta nueva").unwrap();
    v.rename(&carpeta, &otra, &nueva, "otra (movida).txt", NOW).unwrap();
    v.finish(true).unwrap();
    let (_, leeme) = at(&mut v, "LEEME.TXT");
    v.remove(&root, &leeme, true, NOW).unwrap();
    v.finish(true).unwrap();
    let (_, fotos) = at(&mut v, "Fotos del verano");
    for e in v.list(&fotos).unwrap() {
        v.remove(&fotos, &e, true, NOW).unwrap();
    }
    v.remove(&root, &fotos, true, NOW).unwrap();
    v.finish(true).unwrap();

    // More: shorter and longer, many names (the folder grows), a folder to another parent, a
    // name that only changes case, a file over another, and removing what is not empty.
    let (_, mut c) = at(&mut v, "Canción de cuna.txt");
    let mut r = v.runs(&c).unwrap();
    v.truncate(&mut c, &mut r, 10, NOW).unwrap();
    v.finish(true).unwrap();
    let (_, mut vacio) = at(&mut v, "vac\u{2553}o.txt");
    let mut r = v.runs(&vacio).unwrap();
    v.truncate(&mut vacio, &mut r, 5000, NOW).unwrap();
    v.finish(true).unwrap();
    let nueva = v.find(&root, "Carpeta nueva").unwrap();
    for i in 0..40 {
        let mut f = v.create(&nueva, &format!("fichero número {i} con un nombre largo.txt"), false, NOW).unwrap();
        let mut r = Vec::new();
        v.write(&mut f, &mut r, 0, format!("contenido {i}\n").as_bytes(), NOW).unwrap();
        v.finish(true).unwrap();
        expect.insert(format!("Carpeta nueva/fichero número {i} con un nombre largo.txt"), Some(format!("contenido {i}\n").into_bytes()));
    }
    let (carpeta, adentro) = at(&mut v, "Carpeta/Más adentro");
    let nueva = v.find(&root, "Carpeta nueva").unwrap();
    v.rename(&carpeta, &adentro, &nueva, "Más adentro (movida)", NOW).unwrap();
    v.finish(true).unwrap();
    let (nueva, copia) = at(&mut v, "Carpeta nueva/copia de grande.bin");
    v.rename(&nueva, &copia, &nueva, "Copia de grande.bin", NOW).unwrap();
    v.finish(true).unwrap();
    let (_, solo) = at(&mut v, "solo-lectura.txt");
    let (_, over) = at(&mut v, "Notas renombradas.txt");
    let (_, replaced) = v.rename(&root, &over, &root, "solo-lectura.txt", NOW).unwrap();
    assert_eq!(replaced.map(|r| r.first), Some(solo.first));
    v.free_clusters(solo.first).unwrap();
    v.finish(true).unwrap();
    assert_eq!(v.create(&root, "Carpeta nueva", true, NOW).unwrap_err(), disk::err::EXISTS);
    v.finish(false).unwrap();
    v.unmount().unwrap();

    expect.insert("Carpeta nueva/Copia de grande.bin".into(), Some(grande.clone()));
    expect.insert("Carpeta nueva/otra (movida).txt".into(), Some(b"Otra m\xc3\xa1s.\n".to_vec()));
    expect.insert("Carpeta nueva/Más adentro (movida)/hoja.txt".into(), Some("Una hoja, dos carpetas más abajo.\n".as_bytes().to_vec()));
    expect.insert("Carpeta nueva/Más adentro (movida)".into(), None);
    expect.insert("Carpeta nueva".into(), None);
    expect.insert("Carpeta".into(), None);
    expect.insert("solo-lectura.txt".into(), Some(b"una nota\n".to_vec()));
    expect.insert("Canción de cuna.txt".into(), Some(cancion[..10].to_vec()));
    expect.insert("vac\u{2553}o.txt".into(), Some(vec![0u8; 5000]));
    for keep in ["Ñandú y pingüino — 日本語.txt", "datos64.bin", "grande.bin",
        "Un nombre de fichero muy largo, de más de cien caracteres, para que ocupe varias entradas de nombre largo seguidas.txt"] {
        let (_, e) = at(&mut v, keep);
        let bytes = whole(&mut v, &e);
        expect.insert(keep.into(), Some(bytes));
    }

    // Read back from the bytes alone, mounted again.
    let bytes = std::mem::take(&mut v.disk.dev.bytes);
    assert_eq!(bytes[0x41] & 1, 0, "clean after unmount");
    let mut w = Volume::mount(Image { bytes }, false).unwrap();
    let mut found: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
    let root = w.root();
    let mut todo = vec![(String::new(), root)];
    while let Some((path, dir)) = todo.pop() {
        for e in w.list(&dir).unwrap() {
            let p = if path.is_empty() { e.name.clone() } else { format!("{path}/{}", e.name) };
            if e.folder {
                found.insert(p.clone(), None);
                todo.push((p, e));
            } else {
                found.insert(p, Some(whole(&mut w, &e)));
            }
        }
    }
    let names_of = |m: &BTreeMap<String, Option<Vec<u8>>>| m.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names_of(&found), names_of(&expect));
    for (k, v) in &expect {
        assert!(found[k] == *v, "{k}: not what it should have");
    }
    // The moved folder's `..` is its new parent's cluster.
    let (nueva, moved) = {
        let parts = ["Carpeta nueva", "Más adentro (movida)"];
        w.lookup(&parts).unwrap()
    };
    let fat32 = match &w.fs { volume::Fs::Fat32(f) => f.offset(moved.first), _ => unreachable!() };
    let mut dotdot = [0u8; 32];
    w.disk.get(fat32 + 32, &mut dotdot).unwrap();
    assert_eq!(&dotdot[..2], b"..");
    assert_eq!(u16::from_le_bytes([dotdot[26], dotdot[27]]) as u32 | (u16::from_le_bytes([dotdot[20], dotdot[21]]) as u32) << 16, nueva.first);

    // For kernel/d8-check.sh: the image, and what it should have.
    let out = folder();
    std::fs::write(out.join("test-written.img"), &w.disk.dev.bytes).unwrap();
    let mut text = String::new();
    for (k, v) in &expect {
        match v {
            None => text += &format!("{k}/\n"),
            Some(b) => text += &format!("{k}\t{}\n", hex(&sha256::hash(b))),
        }
    }
    std::fs::write(out.join("test-written.expect"), text).unwrap();
}

// E2: ext2, ext3 and ext4, read only.

fn e2_folder() -> PathBuf {
    for f in ["kernel/out/e2", "out/e2", "../out/e2"] {
        let p = PathBuf::from(f);
        if p.join("e2-ext4.img").exists() {
            return p;
        }
    }
    panic!("no kernel/out/e2/e2-ext4.img: make the sticks first with kernel/e2-images.sh");
}

fn e2_mount(name: &str) -> Volume<Image> {
    let bytes = std::fs::read(e2_folder().join(name)).unwrap();
    Volume::mount(Image { bytes }, false).unwrap()
}

/// What the tree should be on a stick: tree.list, without blocks (sparse files) nor folders' sizes
/// (the host's own: on ext, whole blocks); on ext2's 128-byte inodes, the dates as mke2fs leaves
/// them (seconds, up to 2038).
fn e2_expected(small_inodes: bool) -> Vec<Row> {
    let text = std::fs::read_to_string(e2_folder().join("tree.list")).unwrap();
    text.lines()
        .map(|l| {
            let n = |k: &str| field(l, k).unwrap().parse::<i64>().unwrap();
            let (mtime, mtime_ns) =
                if small_inodes { (n("mtime").min(0x7fff_ffff), 0) } else { (n("mtime"), n("mtime_ns") as u32) };
            let mode = n("mode") as u32;
            Row {
                path: field(l, "path").unwrap(),
                mode,
                nlink: n("nlink") as u32,
                size: if mode & 0o040000 != 0 { 0 } else { n("size") as u64 },
                blocks: 0,
                mtime,
                mtime_ns,
                sha256: field(l, "sha256"),
            }
        })
        .collect()
}

/// What the server shows, but for the root, lost+found and what debugfs added (docs/reservado);
/// folders' sizes are whole blocks.
fn e2_walk(v: &mut Volume<Image>) -> Vec<Row> {
    let block = v.cluster_bytes();
    walk(v)
        .into_iter()
        .filter(|r| !r.path.is_empty() && r.path != "lost+found" && r.path != "docs/reservado")
        .map(|r| {
            let folder = r.mode & 0o040000 != 0;
            assert!(!folder || (r.size > 0 && r.size % block == 0), "{}: {} bytes", r.path, r.size);
            Row { blocks: 0, size: if folder { 0 } else { r.size }, ..r }
        })
        .collect()
}

fn e2_same(name: &str, kind: &str, label: &str, uuid: &str, small_inodes: bool) {
    let mut v = e2_mount(name);
    assert_eq!((v.kind(), v.label().as_str(), v.serial().as_str()), (kind, label, uuid), "{name}");
    assert!(v.read_only, "{name}: ext is read only");
    let ours = e2_walk(&mut v);
    let tree = e2_expected(small_inodes);
    for (a, b) in ours.iter().zip(tree.iter()) {
        assert_eq!(a, b, "{name}: the server and the tree differ");
    }
    assert_eq!(ours.len(), tree.len(), "{name}");
}

#[test]
fn e2_ext4_reads_as_its_tree() {
    e2_same("e2-ext4.img", "ext4", "HELIXEXT4", "4c696e75-7820-4865-6c69-782045322121", false);
}

#[test]
fn e2_ext4_in_a_partition() {
    e2_same("e2-ext4-mbr.img", "ext4", "HELIXEXT4", "4c696e75-7820-4865-6c69-782045322121", false);
}

#[test]
fn e2_ext3_reads_as_its_tree() {
    e2_same("e2-ext3.img", "ext3", "diario", "65787433-0000-4000-8000-000000000003", false);
}

#[test]
fn e2_ext2_reads_through_its_block_maps() {
    e2_same("e2-ext2.img", "ext2", "viejo", "65787432-0000-4000-8000-000000000002", true);
    // disperso.bin's last island is past 64 MiB: triple indirection with 1 KiB blocks.
    let mut v = e2_mount("e2-ext2.img");
    let (_, e) = at(&mut v, "disperso.bin");
    assert_eq!(v.cluster_bytes(), 1024);
    let runs = v.runs(&e).unwrap();
    let blocks: u64 = runs.iter().map(|r| r.1 as u64).sum();
    assert_eq!(blocks, e.size.div_ceil(1024));
    assert!(runs.iter().any(|r| r.0 == 0), "holes in disperso.bin");
}

#[test]
fn e2_ext4_details() {
    let mut v = e2_mount("e2-ext4.img");
    let root = v.root();
    assert!(root.folder && root.at.is_none());
    let names: Vec<String> = v.list(&root).unwrap().into_iter().map(|e| e.name).collect();
    // A symbolic link is not served; lost+found is a folder like any other.
    assert!(!names.contains(&"enlace".to_string()), "{names:?}");
    assert!(names.contains(&"lost+found".to_string()));
    // An htree folder, read as a list.
    let (_, muchos) = at(&mut v, "muchos");
    assert_eq!(v.list(&muchos).unwrap().len(), 3000);
    let f = v.find(&muchos, "f2999").unwrap();
    assert_eq!(whole(&mut v, &f), b"fichero 2999\n");
    // Names are bytes: case counts.
    assert_eq!(v.find(&root, "HOLA.TXT").unwrap_err(), disk::err::NOT_FOUND);
    // Hard links: one inode, one number, its links.
    let (_, a) = at(&mut v, "hola.txt");
    let (_, b) = at(&mut v, "docs/duro.txt");
    assert_eq!((a.first, a.at), (b.first, b.at));
    assert_eq!(v.links_of(&a).unwrap(), 2);
    // An uninitialized extent reads as zeros, and so do holes.
    let (_, r) = at(&mut v, "docs/reservado");
    let data = whole(&mut v, &r);
    assert_eq!(data.len(), 65536);
    assert_eq!(&data[..20], b"# E2\n\nSolo lectura.\n");
    assert!(data[20..].iter().all(|&b| b == 0));
    let runs = v.runs(&r).unwrap();
    assert_eq!(runs.iter().map(|r| r.1).sum::<u32>(), 16);
    assert_eq!(runs.iter().filter(|r| r.0 != 0).map(|r| r.1).sum::<u32>(), 1, "{runs:?}");
    // Across an island's end: data, then zeros.
    let (_, d) = at(&mut v, "disperso.bin");
    let runs = v.runs(&d).unwrap();
    let mut out = [0xffu8; 16];
    assert_eq!(v.read(&d, &runs, 8192 - 8, &mut out).unwrap(), 16);
    assert!(out[8..].iter().all(|&b| b == 0) && out[..8].iter().any(|&b| b != 0), "{out:?}");
    // Its extents are more than the inode holds: a tree of depth 1.
    let x = match &v.fs {
        volume::Fs::Ext4(x) => x,
        _ => unreachable!(),
    };
    let inode = x.inode(&mut v.disk, d.first).unwrap();
    assert_eq!(u16::from_le_bytes([inode.blocks[6], inode.blocks[7]]), 1, "disperso.bin's depth");
    // Nothing is written.
    assert_eq!(v.create(&root, "nuevo.txt", false, NOW).unwrap_err(), disk::err::READ_ONLY);
    let (_, mut e) = at(&mut v, "hola.txt");
    let mut runs = v.runs(&e).unwrap();
    assert_eq!(v.write(&mut e, &mut runs, 0, b"x", NOW).unwrap_err(), disk::err::READ_ONLY);
}

#[test]
fn e2_refuses_what_it_does_not_read() {
    // A superblock with an incompatible feature it does not know (inline data): not mounted.
    let mut bytes = std::fs::read(e2_folder().join("e2-ext4.img")).unwrap();
    let incompat = 1024 + 0x60;
    let f = u32::from_le_bytes(bytes[incompat..incompat + 4].try_into().unwrap()) | 0x8000;
    bytes[incompat..incompat + 4].copy_from_slice(&f.to_le_bytes());
    assert_eq!(Volume::mount(Image { bytes }, false).err(), Some(disk::err::INVALID));
}

// E3: NTFS, read only.

fn e3_folder() -> PathBuf {
    for f in ["kernel/out/e3", "out/e3", "../out/e3"] {
        let p = PathBuf::from(f);
        if p.join("e3-ntfs.img").exists() {
            return p;
        }
    }
    panic!("no kernel/out/e3/e3-ntfs.img: make the sticks first with kernel/e3-images.sh");
}

fn e3_mount(name: &str) -> Volume<Image> {
    let bytes = std::fs::read(e3_folder().join(name)).unwrap();
    Volume::mount(Image { bytes }, false).unwrap()
}

/// What e3-fill.py put in the stick: its listing, without blocks nor folders' sizes.
fn e3_expected(name: &str) -> Vec<Row> {
    let text = std::fs::read_to_string(e3_folder().join(name)).unwrap();
    text.lines()
        .map(|l| {
            let n = |k: &str| field(l, k).unwrap().parse::<i64>().unwrap();
            Row {
                path: field(l, "path").unwrap(),
                mode: n("mode") as u32,
                nlink: n("nlink") as u32,
                size: n("size") as u64,
                blocks: 0,
                mtime: n("mtime"),
                mtime_ns: n("mtime_ns") as u32,
                sha256: field(l, "sha256"),
            }
        })
        .collect()
}

fn e3_same(image: &str, label: &str, serial: &str) {
    let mut v = e3_mount(image);
    assert_eq!((v.kind(), v.label().as_str(), v.serial().as_str()), ("NTFS", label, serial), "{image}");
    assert!(v.read_only, "{image}: NTFS is read only");
    let ours: Vec<Row> = walk(&mut v)
        .into_iter()
        .filter(|r| !r.path.is_empty())
        .map(|r| {
            let folder = r.mode & 0o040000 != 0;
            Row { blocks: 0, size: if folder { 0 } else { r.size }, ..r }
        })
        .collect();
    let list = image.replace(".img", ".list");
    let made = e3_expected(&list);
    for (a, b) in ours.iter().zip(made.iter()) {
        assert_eq!(a, b, "{image}: the server and what libntfs-3g wrote differ");
    }
    assert_eq!(ours.len(), made.len(), "{image}");
}

#[test]
fn e3_ntfs_reads_as_libntfs_wrote_it() {
    e3_same("e3-ntfs.img", "Disco de Windows", "4845584E54465331");
}

#[test]
fn e3_ntfs_in_a_partition() {
    e3_same("e3-ntfs-mbr.img", "Disco de Windows", "4845584E54465331");
}

#[test]
fn e3_ntfs_with_small_clusters() {
    e3_same("e3-ntfs-512.img", "pequeño", "4845584E54465332");
}

#[test]
fn e3_ntfs_with_large_clusters() {
    e3_same("e3-ntfs-64k.img", "grande", "4845584E54465333");
}

#[test]
fn e3_ntfs_details() {
    let mut v = e3_mount("e3-ntfs.img");
    let root = v.root();
    let names: Vec<String> = v.list(&root).unwrap().into_iter().map(|e| e.name).collect();
    // No metafiles, no symbolic link, and a file with a DOS name listed once, by its long one.
    for hidden in ["$MFT", "$Volume", "$Extend", ".", "enlace", "DOCUME~1.TXT"] {
        assert!(!names.contains(&hidden.to_string()), "{hidden} is listed: {names:?}");
    }
    assert_eq!(names.iter().filter(|n| *n == "Documento largo de Windows.txt").count(), 1);
    assert!(names.contains(&"oculto.txt".to_string()), "hidden files are shown, as ntfs-3g does");
    // A folder of 3000: an index of more than one level, in order.
    let (_, muchos) = at(&mut v, "muchos");
    let list = v.list(&muchos).unwrap();
    assert_eq!(list.len(), 3000);
    assert!(list.windows(2).all(|w| w[0].name < w[1].name), "the index's order");
    // Names are as they are: case counts.
    assert_eq!(v.find(&root, "HOLA.TXT").unwrap_err(), disk::err::NOT_FOUND);
    // A hard link: one record, one open file.
    let (_, a) = at(&mut v, "hola.txt");
    let (_, b) = at(&mut v, "docs/duro.txt");
    assert_eq!((a.first, a.at), (b.first, b.at));
    // Resident: its data in the record.
    assert!(v.runs(&a).unwrap().is_empty());
    assert_eq!(whole(&mut v, &a), b"Hola, NTFS\n");
    // Sparse: holes as runs of cluster 0, read as zeros, across an island's end.
    let (_, d) = at(&mut v, "disperso.bin");
    let runs = v.runs(&d).unwrap();
    assert!(runs.iter().any(|r| r.0 == 0) && runs.iter().any(|r| r.0 != 0), "{runs:?}");
    let mut out = [0xffu8; 16];
    assert_eq!(v.read(&d, &runs, 8192 - 8, &mut out).unwrap(), 16);
    assert!(out[8..].iter().all(|&b| b == 0) && out[..8].iter().any(|&b| b != 0), "{out:?}");
    // A run list in pieces over several records (an attribute list): every piece.
    let (_, s) = at(&mut v, "fragmentos/salteado.bin");
    let runs = v.runs(&s).unwrap();
    assert!(runs.len() > 1000, "{} runs", runs.len());
    // Compressed, read from the middle of a unit.
    let (_, t) = at(&mut v, "comprimido/texto.txt");
    let all = whole(&mut v, &t);
    let runs = v.runs(&t).unwrap();
    let mut part = vec![0u8; 1000];
    assert_eq!(v.read(&t, &runs, 70_000, &mut part).unwrap(), 1000);
    assert_eq!(part, all[70_000..71_000]);
    // Nothing is written.
    assert_eq!(v.create(&root, "nuevo.txt", false, NOW).unwrap_err(), disk::err::READ_ONLY);
}

#[test]
fn e3_lznt1_and_runs() {
    // A run list: 0x21 = one byte of length, two of offset; a hole (0x01); a negative offset.
    let runs = ntfs::run_list(&[0x21, 0x10, 0x00, 0x01, 0x01, 0x05, 0x11, 0x08, 0xf0, 0x00], 0).unwrap();
    assert_eq!(
        runs,
        [
            ntfs::Run { vcn: 0, lcn: Some(256), len: 16 },
            ntfs::Run { vcn: 16, lcn: None, len: 5 },
            ntfs::Run { vcn: 21, lcn: Some(240), len: 8 },
        ]
    );
    // LZNT1: "abc" then a back-reference of 9 bytes from 3 back, in one compressed chunk.
    let mut out = Vec::new();
    let chunk = [0x08u8, b'a', b'b', b'c', 0x06, 0x20];
    let header = (0x8000u16 | (chunk.len() as u16 - 1)).to_le_bytes();
    let src = [&header[..], &chunk[..]].concat();
    ntfs::lznt1(&src[..], &mut out, 12).unwrap();
    assert_eq!(out, b"abcabcabcabc");
    // Windows' time.
    assert_eq!(ntfs::unix_of(116_444_736_000_000_000 + 15), (0, 1500));
}
