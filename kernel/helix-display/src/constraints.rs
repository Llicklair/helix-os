//! W2 (docs/ampliacion.md): the two protocols Wine's Wayland driver (winewayland.drv, Wine 9.0)
//! will not start without, though a program of Windows with a window rarely uses them:
//!
//! - **zwp_pointer_constraints_v1** (version 1): a program may ask to lock the pointer where it is
//!   or to confine it to a region of a surface. helix-display takes the objects and never
//!   activates them (the protocol lets a compositor choose not to: it says so with the `locked` or
//!   `confined` events, which never come). The pointer stays the person's.
//! - **zwp_relative_pointer_manager_v1** (version 1): how far the pointer moved, besides where it
//!   is. A client's relative pointers get `relative_motion` while that client has the pointer.
//!
//! The requests are here; main.rs only gives them their kinds.

use crate::{Ev, Kind, Server, sys};

impl Server {
    /// A request to one of this module's objects: `Ok(false)` if it is not one of them.
    pub(crate) fn constraints_request(
        &mut self,
        c: usize,
        id: u32,
        kind: Kind,
        opcode: u16,
        args: &[u8],
    ) -> Result<bool, String> {
        let word = |n: usize| -> Result<u32, String> {
            let b = args.get(n * 4..n * 4 + 4).ok_or("a request too short")?;
            Ok(u32::from_le_bytes(b.try_into().unwrap()))
        };
        let version = self.client(c).objects.get(&id).map_or(1, |o| o.version);
        match (kind, opcode) {
            // destroy, of every one of them.
            (
                Kind::ConstraintsManager
                | Kind::LockedPointer
                | Kind::ConfinedPointer
                | Kind::RelativeManager
                | Kind::RelativePointer,
                0,
            ) => self.client(c).delete(id),
            // lock_pointer and confine_pointer: id, surface, pointer, region, lifetime.
            (Kind::ConstraintsManager, 1 | 2) => {
                let (new, surface) = (word(0)?, word(1)?);
                let cl = self.client(c);
                if !cl.surfaces.contains_key(&surface) {
                    return Err(format!("a pointer constraint on {surface}, not a surface"));
                }
                let k = if opcode == 1 { Kind::LockedPointer } else { Kind::ConfinedPointer };
                cl.new_object(new, k, version, surface)?;
                println!(
                    "helix-display: a {} pointer asked on surface {surface}: not activated",
                    if opcode == 1 { "locked" } else { "confined" }
                );
            }
            // set_cursor_position_hint, set_region: nothing to do while it is not active.
            (Kind::LockedPointer | Kind::ConfinedPointer, _) => {}
            // get_relative_pointer: id, pointer.
            (Kind::RelativeManager, 1) => {
                let new = word(0)?;
                self.client(c).new_object(new, Kind::RelativePointer, version, 0)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The pointer went from `from` to `to`: the relative pointers of the client it belongs to
    /// (the one that holds a button on it, or the one it is over) hear by how much.
    pub(crate) fn relative_motion(&mut self, from: (i32, i32), to: (i32, i32)) {
        let Some((c, _)) = self.implicit.or(self.pointer_on) else { return };
        if self.clients.get(c).is_none_or(|x| x.is_none()) {
            return;
        }
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        if dx == 0 && dy == 0 {
            return;
        }
        let us = sys::now_us();
        let cl = self.client(c);
        for (rel, _) in cl.all(Kind::RelativePointer) {
            cl.send(Ev::new(rel, 0).u((us >> 32) as u32).u(us as u32).fixed(dx).fixed(dy).fixed(dx).fixed(dy));
        }
    }
}
