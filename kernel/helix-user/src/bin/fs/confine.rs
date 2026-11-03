//! Mejora 10 (docs/nucleo.md): confinements, what a program's profile lets a process read,
//! change and connect to, as the kernel says them (CONFINE). The kernel works out each
//! process's (with two profiles, what both let it) and gives it a number; its requests carry
//! that number. Here, the server looks at the very path it reaches, its links followed, at
//! the moment it reaches it: a link inside a confinement to somewhere outside lets nothing
//! through, and nothing can change the link between a look and the act.

use alloc::vec::Vec;

use helix_user::files::error;

use super::Server;

/// What a confinement lets do: the places, without their ending "/" (but "/" itself).
#[derive(Default)]
pub(super) struct Confinement {
    read: Vec<Vec<u8>>,
    write: Vec<Vec<u8>>,
    connect: Vec<Vec<u8>>,
}

/// Whether `path` (absolute) is one of `places` or below one.
fn covers(places: &[Vec<u8>], path: &[u8]) -> bool {
    places
        .iter()
        .any(|p| path.starts_with(p) && (path.len() == p.len() || p.as_slice() == b"/" || path[p.len()] == b'/'))
}

impl Server {
    /// CONFINE: confinement `id` is what `text` says, a line each (`r`, `w` or `c`, a space, a
    /// path).
    pub(super) fn confine(&mut self, id: u64, text: &[u8]) -> Result<i64, i64> {
        if id == 0 || id > u16::MAX as u64 {
            return Err(error::INVALID);
        }
        let mut c = Confinement::default();
        for line in text.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            let (kind, path) = match line {
                [k, b' ', rest @ ..] if rest.first() == Some(&b'/') => (*k, rest.to_vec()),
                _ => return Err(error::INVALID),
            };
            match kind {
                b'r' => c.read.push(path),
                b'w' => c.write.push(path),
                b'c' => c.connect.push(path),
                _ => return Err(error::INVALID),
            }
        }
        let i = id as usize - 1;
        if self.confinements.len() <= i {
            self.confinements.resize_with(i + 1, || None);
        }
        self.confinements[i] = Some(c);
        Ok(0)
    }

    /// The confinement of the request being served, if any. An unknown number confines to
    /// nothing at all.
    fn confinement(&self) -> Option<Result<&Confinement, ()>> {
        if self.confined == 0 {
            return None;
        }
        Some(self.confinements.get(self.confined as usize - 1).and_then(|c| c.as_ref()).ok_or(()))
    }

    fn may(&self, path: &[u8], places: fn(&Confinement) -> &[Vec<u8>]) -> Result<(), i64> {
        match self.confinement() {
            None => Ok(()),
            Some(Ok(c)) if covers(places(c), path) => Ok(()),
            Some(_) => Err(error::CONFINED),
        }
    }

    /// Whether the request may read `path` (absolute, its links followed).
    pub(super) fn may_read(&self, path: &[u8]) -> Result<(), i64> {
        self.may(path, |c| &c.read)
    }

    /// Whether it may change `path`: make, write, empty, remove or rename it.
    pub(super) fn may_write(&self, path: &[u8]) -> Result<(), i64> {
        self.may(path, |c| &c.write)
    }

    /// Whether it may connect to the socket at `path`.
    pub(super) fn may_connect(&self, path: &[u8]) -> Result<(), i64> {
        self.may(path, |c| &c.connect)
    }
}
