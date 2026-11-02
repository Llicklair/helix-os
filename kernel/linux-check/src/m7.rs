//! The modes of mejora 7 (docs/helixfs.md): what is written is kept on the disk, with fsync,
//! fdatasync and syncfs, from Rust's standard library on musl (and a raw call for syncfs).
//! The same file on Hélix and on Linux.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;

use super::{cycles, syscall};

const SYNCFS: u64 = 306;

fn said(r: &std::io::Result<()>) -> String {
    match r {
        Ok(()) => "0".into(),
        Err(e) => format!("{:?}", e.kind()),
    }
}

/// `fsync FILE`: writes 100 KiB and keeps them with fsync; writes 3 bytes in the middle with
/// pwrite and keeps them with fdatasync; cuts the file to 70 000 bytes and keeps that with
/// fsync; and syncfs. One line with what each call gave.
pub fn fsync(path: &str) -> ! {
    let data: Vec<u8> = (0..102_400u32).map(|i| (i % 251) as u8).collect();
    let Ok(mut f) = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path) else {
        println!("fsync: cannot make {path}");
        std::process::exit(1)
    };
    let wrote = f.write_all(&data);
    let first = f.sync_all();
    let pwrite = f.write_all_at(b"XYZ", 50_000);
    let second = f.sync_data();
    let cut = f.set_len(70_000);
    let third = f.sync_all();
    let syncfs = unsafe { syscall(SYNCFS, f.as_raw_fd() as u64, 0, 0, 0, 0, 0) };
    println!(
        "fsync: wrote {} bytes, fsync {}; pwrite of 3 bytes at 50000 {}, fdatasync {}; ftruncate to 70000 {}, fsync {}; syncfs {syncfs}",
        if wrote.is_ok() { data.len() } else { 0 },
        said(&first),
        said(&pwrite),
        said(&second),
        said(&cut),
        said(&third)
    );
    let all = [&wrote, &first, &pwrite, &second, &cut, &third].iter().all(|r| r.is_ok()) && syncfs == 0;
    std::process::exit(if all { 0 } else { 1 })
}

/// `commit DIR N`: a file of 1 MiB in DIR (made again, emptied, each time) written and kept
/// with fsync, N times after 2: the fsync alone and the whole (create, write, fsync, close),
/// averages in cycles. The file stays, for whoever looks at the last commit.
pub fn commit(dir: &str, n: u32) -> ! {
    let path = format!("{dir}/m.bin");
    let data: Vec<u8> = (0..1u32 << 20).map(|i| (i * 13 + i / 4096) as u8).collect();
    let once = || -> Option<(u64, u64)> {
        let t0 = cycles();
        let mut f = File::create(&path).ok()?;
        f.write_all(&data).ok()?;
        let t1 = cycles();
        f.sync_all().ok()?;
        let t2 = cycles();
        drop(f);
        Some((t2 - t1, cycles() - t0))
    };
    for _ in 0..2 {
        once();
    }
    let (mut fsync, mut whole, mut done) = (0, 0, 0);
    for _ in 0..n {
        if let Some((a, b)) = once() {
            fsync += a;
            whole += b;
            done += 1;
        }
    }
    println!(
        "commit: a file of 1 MiB written and kept with fsync, {done} of {n} times: the fsync {} cycles, the whole (create, write, fsync and close) {} cycles (averages)",
        fsync / done.max(1),
        whole / done.max(1)
    );
    std::process::exit(if done == n as u64 { 0 } else { 1 })
}

/// `churn-sync DIR N`: N times, a file of 64 KiB made in DIR, written and kept with fsync,
/// then removed and that kept with an fsync of DIR: two commits each.
pub fn churn_sync(dir: &str, n: u32) -> ! {
    let path = format!("{dir}/churn.bin");
    let data: Vec<u8> = (0..65536u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let mut kept = 0;
    for _ in 0..n {
        let once = || -> std::io::Result<()> {
            let mut f = File::create(&path)?;
            f.write_all(&data)?;
            f.sync_all()?;
            drop(f);
            std::fs::remove_file(&path)?;
            File::open(dir)?.sync_all()
        };
        kept += once().is_ok() as u32;
    }
    println!(
        "churn-sync: {kept} of {n} times, 64 KiB written and kept with fsync, then removed and that kept with fsync of its folder"
    );
    std::process::exit(if kept == n { 0 } else { 1 })
}
