// I2 (docs/ampliacion.md): the host's test of inotify's logic (helix-kernel/src/inotify_logic.rs,
// the same file the kernel uses), against what Linux's inotify(7) says and does:
//   rustc --edition 2024 --test kernel/inotify-test.rs -o target/inotify-test && target/inotify-test
extern crate alloc;

#[allow(dead_code)]
#[path = "helix-kernel/src/inotify_logic.rs"]
mod inotify_logic;

use inotify_logic::mask::*;
use inotify_logic::{Change, Event, Instance};

/// The queue as (wd, mask, cookie, name), read whole.
fn drain(i: &mut Instance) -> Vec<(i32, u32, u32, String)> {
    let bytes = i.read(1 << 20).unwrap();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let w = |k: usize| u32::from_le_bytes(bytes[at + k..at + k + 4].try_into().unwrap());
        let len = w(12) as usize;
        let name = &bytes[at + 16..at + 16 + len];
        let name = String::from_utf8(name.iter().copied().take_while(|&c| c != 0).collect()).unwrap();
        out.push((w(0) as i32, w(4), w(8), name));
        at += 16 + len;
    }
    out
}

#[test]
fn a_folder_sees_its_children_and_itself() {
    let mut i = Instance::new();
    let home = i.add(b"/home/ana", true, CREATE | DELETE | MODIFY | ATTRIB | CLOSE_WRITE | MOVED_FROM | MOVED_TO).unwrap();
    i.notify(&Change::Created { path: b"/home/ana/notas.txt", folder: false });
    i.notify(&Change::Modified { path: b"/home/ana/notas.txt" });
    i.notify(&Change::Closed { path: b"/home/ana/notas.txt", folder: false, wrote: true });
    i.notify(&Change::Created { path: b"/home/ana/fotos", folder: true });
    // Not its own: a grandchild, and a sibling of the folder.
    i.notify(&Change::Created { path: b"/home/ana/fotos/a.png", folder: false });
    i.notify(&Change::Created { path: b"/home/anabel", folder: false });
    i.notify(&Change::Attrib { path: b"/home/ana", folder: true });
    assert_eq!(
        drain(&mut i),
        [
            (home, CREATE, 0, "notas.txt".into()),
            (home, MODIFY, 0, "notas.txt".into()),
            (home, CLOSE_WRITE, 0, "notas.txt".into()),
            (home, CREATE | ISDIR, 0, "fotos".into()),
            (home, ATTRIB | ISDIR, 0, String::new()),
        ]
    );
}

#[test]
fn both_watches_parent_first() {
    let mut i = Instance::new();
    let dir = i.add(b"/tmp", true, ALL_EVENTS).unwrap();
    let file = i.add(b"/tmp/x", false, ALL_EVENTS).unwrap();
    i.notify(&Change::Opened { path: b"/tmp/x", folder: false });
    assert_eq!(drain(&mut i), [(dir, OPEN, 0, "x".into()), (file, OPEN, 0, String::new())]);
    // Removed: DELETE to the folder, DELETE_SELF and IGNORED to the file's watch, which ends.
    i.notify(&Change::Deleted { path: b"/tmp/x", folder: false });
    assert_eq!(
        drain(&mut i),
        [(dir, DELETE, 0, "x".into()), (file, DELETE_SELF, 0, String::new()), (file, IGNORED, 0, String::new())]
    );
    assert_eq!(i.watches().len(), 1);
}

#[test]
fn a_rename_and_its_watches() {
    let mut i = Instance::new();
    let a = i.add(b"/w/a", true, ALL_EVENTS).unwrap();
    let b = i.add(b"/w/b", true, ALL_EVENTS).unwrap();
    let inner = i.add(b"/w/a/sub", true, ALL_EVENTS).unwrap();
    i.notify(&Change::Moved { from: b"/w/a/sub", to: b"/w/b/nuevo", cookie: 7 });
    assert_eq!(
        drain(&mut i),
        [
            (a, MOVED_FROM | ISDIR, 7, "sub".into()),
            (b, MOVED_TO | ISDIR, 7, "nuevo".into()),
            (inner, MOVE_SELF, 0, String::new()),
        ]
    );
    // The watch followed it: what changes there now reaches it by its new path.
    i.notify(&Change::Created { path: b"/w/b/nuevo/f", folder: false });
    assert_eq!(drain(&mut i), [(inner, CREATE, 0, "f".into())]);
}

#[test]
fn a_rename_over_a_watched_file() {
    let mut i = Instance::new();
    let dir = i.add(b"/d", true, MOVED_FROM | MOVED_TO).unwrap();
    let old = i.add(b"/d/config", false, ALL_EVENTS).unwrap();
    // The way programs save: a new file, renamed over the old one.
    i.notify(&Change::Moved { from: b"/d/config.tmp", to: b"/d/config", cookie: 3 });
    assert_eq!(
        drain(&mut i),
        [
            (dir, MOVED_FROM, 3, "config.tmp".into()),
            (dir, MOVED_TO, 3, "config".into()),
            (old, DELETE_SELF, 0, String::new()),
            (old, IGNORED, 0, String::new()),
        ]
    );
}

#[test]
fn masks_and_flags() {
    let mut i = Instance::new();
    assert_eq!(i.add(b"/x", false, ONLYDIR | CREATE), Err(inotify_logic::ENOTDIR));
    assert_eq!(i.add(b"/x", false, 0), Err(inotify_logic::EINVAL));
    let w = i.add(b"/x", false, MODIFY).unwrap();
    assert_eq!(i.add(b"/x", false, ATTRIB | MASK_ADD), Ok(w));
    assert_eq!(i.watches()[0].mask, MODIFY | ATTRIB);
    assert_eq!(i.add(b"/x", false, ATTRIB), Ok(w));
    assert_eq!(i.watches()[0].mask, ATTRIB);
    assert_eq!(i.add(b"/x", false, ATTRIB | MASK_CREATE), Err(inotify_logic::EEXIST));
    // Not wanted, not queued.
    i.notify(&Change::Modified { path: b"/x" });
    assert!(!i.has_events());
    // IN_ONESHOT: one event, then IN_IGNORED.
    let once = i.add(b"/y", false, MODIFY | ONESHOT).unwrap();
    i.notify(&Change::Modified { path: b"/y" });
    i.notify(&Change::Modified { path: b"/y" });
    assert_eq!(drain(&mut i), [(once, MODIFY, 0, String::new()), (once, IGNORED, 0, String::new())]);
    // inotify_rm_watch.
    assert_eq!(i.remove(w), Ok(()));
    assert_eq!(i.remove(w), Err(inotify_logic::EINVAL));
    assert_eq!(drain(&mut i), [(w, IGNORED, 0, String::new())]);
}

#[test]
fn the_queue() {
    let mut i = Instance::new();
    let w = i.add(b"/d", true, MODIFY).unwrap();
    // The same event again, not read: once.
    for _ in 0..3 {
        i.notify(&Change::Modified { path: b"/d/f" });
    }
    assert_eq!(drain(&mut i).len(), 1);
    // Names padded to 16: "f" takes 16 bytes, a name of 16 takes 32.
    i.notify(&Change::Modified { path: b"/d/f" });
    assert_eq!(i.queued_bytes(), 32);
    i.notify(&Change::Modified { path: b"/d/0123456789abcdef" });
    assert_eq!(i.queued_bytes(), 32 + 48);
    // A read too small for the first: EINVAL; one that fits it, only it.
    assert_eq!(i.read(31), Err(inotify_logic::EINVAL));
    assert_eq!(i.read(40).unwrap().len(), 32);
    assert_eq!(i.read(1000).unwrap().len(), 48);
    // Past MAX_EVENTS: one IN_Q_OVERFLOW.
    for k in 0..inotify_logic::MAX_EVENTS + 10 {
        i.notify(&Change::Modified { path: format!("/d/{k}").as_bytes() });
    }
    let all = drain(&mut i);
    assert_eq!(all.len(), inotify_logic::MAX_EVENTS + 1);
    assert_eq!(all.last().unwrap().0, -1);
    assert_eq!(all.last().unwrap().1, Q_OVERFLOW);
    assert_eq!(Event { wd: w, mask: MODIFY, cookie: 0, name: Vec::new() }.size(), 16);
}

#[test]
fn a_stick_goes() {
    let mut i = Instance::new();
    let w = i.add(b"/media/MEMORIA/fotos", true, CREATE).unwrap();
    let other = i.add(b"/home/ana", true, CREATE).unwrap();
    i.notify(&Change::Unmounted { under: b"/media/MEMORIA" });
    assert_eq!(drain(&mut i), [(w, UNMOUNT, 0, String::new()), (w, IGNORED, 0, String::new())]);
    assert_eq!(i.watches().iter().map(|w| w.wd).collect::<Vec<_>>(), [other]);
    assert_eq!(inotify_logic::split(b"/a"), (&b"/"[..], &b"a"[..]));
    assert!(inotify_logic::under(b"/a/b", b"/a") && !inotify_logic::under(b"/ab", b"/a") && inotify_logic::under(b"/x", b"/"));
}
