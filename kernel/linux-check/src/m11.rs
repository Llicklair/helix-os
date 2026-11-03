//! Mejora 11 (docs/nucleo.md), C3: what is written is read back as it was last written, with
//! the block cache in Hélix's file server. `reescribe PATH`: three times, PATH is written anew
//! (longer, shorter, longer again), kept on the disk with fsync, closed, opened again and read
//! whole; each time one line says whether it read what it wrote. On Hélix, kernel/m11.sh boots
//! a disk that can be written for it, and the host reads PATH in the image after: the last.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

/// What each round writes: a word, so many times, one per line.
const ROUNDS: [(&str, usize); 3] = [("uno", 2000), ("dos", 3), ("tres", 3000)];

pub fn reescribe(path: &str) -> ! {
    let mut all = true;
    for (word, times) in ROUNDS {
        let data = format!("{word}\n").repeat(times);
        let kept = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .and_then(|mut f| f.write_all(data.as_bytes()).and_then(|()| f.sync_all()));
        let mut back = Vec::new();
        let read = File::open(path).and_then(|mut f| f.read_to_end(&mut back));
        let same = kept.is_ok() && read.is_ok() && back == data.as_bytes();
        all &= same;
        let said = match (&kept, &read) {
            (Err(e), _) => format!("not kept: {:?}", e.kind()),
            (_, Err(e)) => format!("not read back: {:?}", e.kind()),
            _ if same => "read back the same".into(),
            _ => format!("read back {} bytes, not the same", back.len()),
        };
        println!("reescribe {path}: \"{word}\" {times} times, {} bytes, fsync: {said}", data.len());
    }
    std::process::exit(if all { 0 } else { 1 })
}
