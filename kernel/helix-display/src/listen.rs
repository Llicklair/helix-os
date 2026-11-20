//! W2 (docs/ampliacion.md): display sockets that whoever is the session hands over. A program that
//! opens several connections to the display (Wine: one for each of its processes with windows)
//! cannot live on the single connection a session gives each program (WAYLAND_SOCKET), so
//! serve.py makes a listening socket of its own for it, in its $XDG_RUNTIME_DIR, and gives it
//! here with `listen FRAME APP_ID` on a control connection (the descriptor beside the line,
//! SCM_RIGHTS). While that control connection is open, helix-display accepts clients on it; their
//! windows have the frame FRAME says (`program`: the program draws its own, as Wine does), and the
//! app_id APP_ID while they say none of their own (the .desktop's, for the taskbar).

use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixListener;

use crate::{Client, Control, Server, sys};

/// SO_ACCEPTCONN: whether a socket listens.
const SOL_SOCKET: u64 = 1;
const SO_ACCEPTCONN: u64 = 30;
const SYS_GETSOCKOPT: u64 = 55;

/// A listening socket handed over on a control connection.
pub struct Handed {
    pub listener: UnixListener,
    /// Its clients draw their own frame.
    pub program_frame: bool,
    /// The app_id of their windows while they say none.
    pub app_id: String,
}

fn listens(fd: RawFd) -> bool {
    let mut v: i32 = 0;
    let mut len: u32 = 4;
    let r = unsafe {
        sys::syscall(
            SYS_GETSOCKOPT,
            fd as u64,
            SOL_SOCKET,
            SO_ACCEPTCONN,
            &mut v as *mut i32 as u64,
            &mut len as *mut u32 as u64,
            0,
        )
    };
    r == 0 && v != 0
}

impl Drop for Control {
    fn drop(&mut self) {
        for fd in self.fds.drain(..) {
            sys::close(fd);
        }
    }
}

impl Server {
    /// `listen` on control connection `k`: the descriptor that came with the line becomes a
    /// display socket of that connection's.
    pub(crate) fn listen(&mut self, k: usize, program_frame: bool, app_id: String) -> String {
        let conn = &mut self.controls[k];
        let Some(fd) = conn.fds.pop_front() else { return "error listen comes with a socket's descriptor\n".into() };
        // Any other descriptor that came with it is of no use.
        for extra in conn.fds.drain(..) {
            sys::close(extra);
        }
        if conn.handed.is_some() {
            sys::close(fd);
            return "error this connection already gave a socket\n".into();
        }
        if !listens(fd) {
            sys::close(fd);
            return "error not a socket that listens\n".into();
        }
        let listener = unsafe { UnixListener::from_raw_fd(fd) };
        if listener.set_nonblocking(true).is_err() {
            return "error not a socket that listens\n".into();
        }
        println!(
            "helix-display: a display socket handed over: frame {}, app {}",
            if program_frame { "program" } else { "helix" },
            if app_id.is_empty() { "-" } else { &app_id }
        );
        conn.handed = Some(Handed { listener, program_frame, app_id });
        "ok\n".into()
    }

    /// The descriptors of the handed sockets to poll, and the control connection of each.
    pub(crate) fn handed_fds(&self) -> Vec<(usize, RawFd)> {
        self.controls
            .iter()
            .enumerate()
            .filter_map(|(k, c)| c.handed.as_ref().map(|h| (k, h.listener.as_raw_fd())))
            .collect()
    }

    /// The clients waiting on the socket control connection `k` handed over.
    pub(crate) fn accept_handed(&mut self, k: usize) {
        let Some(h) = self.controls.get(k).and_then(|c| c.handed.as_ref()) else { return };
        let (program_frame, app_id) = (h.program_frame, h.app_id.clone());
        let mut got = Vec::new();
        while let Ok((stream, _)) = h.listener.accept() {
            let _ = stream.set_nonblocking(true);
            got.push(stream);
        }
        for stream in got {
            let mut cl = Client::new(stream);
            cl.program_frame = program_frame;
            cl.app_hint = app_id.clone();
            self.clients.push(Some(cl));
        }
    }
}
