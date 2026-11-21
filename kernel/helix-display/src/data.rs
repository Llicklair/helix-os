//! The clipboard (docs/ampliacion.md, O1): wl_data_device_manager 3, with its selection. A
//! program copies by making a wl_data_source, saying its types and setting it as the selection;
//! the program with the keyboard always has the selection there is, as a wl_data_offer the server
//! makes (when it gets the keyboard, when it makes its wl_data_device, and each time the selection
//! changes); pasting is wl_data_offer.receive, whose descriptor goes as it is to the selection's
//! owner (wl_data_source.send), which writes into it. helix-display never reads nor keeps what is
//! copied, but for `helix-display ctl selection`, which asks for it as text for whoever is the
//! session. Drag and drop is not here: start_drag is answered with cancelled.
//!
//! The pure part (`Clipboard`: which sources there are, the selection, which offer stands for
//! what) has its tests on the host; the protocol's part is an `impl Server`, as the seat's.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;

use crate::{Args, Ev, Kind, Server, ctl, sys};

/// The most types a source says, and the longest type.
pub const MAX_TYPES: usize = 32;
pub const MAX_TYPE: usize = 255;
/// The first number of the objects the server makes, as libwayland's WL_SERVER_ID_START.
pub const SERVER_IDS: u32 = 0xff00_0000;
/// The text types a program may give, the best first (`helix-display ctl selection`).
pub const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
/// How much of the selection `ctl selection` reads, and for how long.
pub const MOST: usize = 4096;
pub const WAIT_MS: i32 = 2000;

/// A program's wl_data_source: (client, object).
pub type SourceId = (usize, u32);

#[derive(Default)]
pub struct Clipboard {
    /// Each source, and the types it said.
    sources: HashMap<SourceId, Vec<String>>,
    /// The selection: a source, while it is there.
    selection: Option<SourceId>,
    /// The offers the server made: (client, offer) -> the source they stood for when made.
    offers: HashMap<(usize, u32), SourceId>,
    /// Each client's wl_data_devices, with their versions.
    devices: HashMap<usize, Vec<(u32, u32)>>,
    /// The next number each client's server-made objects take: one after the other, as
    /// libwayland's map wants them.
    next: HashMap<usize, u32>,
    /// The clients that were offered a selection: only they are told when there is none (a
    /// program that never saw one hears nothing, as with Weston).
    told: HashSet<usize>,
}

impl Clipboard {
    /// Client `c` is offered the selection there is now.
    pub fn tell(&mut self, c: usize) {
        self.told.insert(c);
    }

    /// Whether client `c` holds an offer, which it is now to be told is no more.
    pub fn untell(&mut self, c: usize) -> bool {
        self.told.remove(&c)
    }

    pub fn new_source(&mut self, s: SourceId) {
        self.sources.insert(s, Vec::new());
    }

    /// wl_data_source.offer: one more type (those over the limits are let go).
    pub fn offer(&mut self, s: SourceId, kind: &str) {
        if let Some(types) = self.sources.get_mut(&s)
            && types.len() < MAX_TYPES
            && !kind.is_empty()
            && kind.len() <= MAX_TYPE
            && !types.iter().any(|t| t == kind)
        {
            types.push(kind.to_string());
        }
    }

    pub fn types(&self, s: SourceId) -> &[String] {
        self.sources.get(&s).map_or(&[], |v| v.as_slice())
    }

    /// wl_data_device.set_selection: the source that is no longer the selection (to be told
    /// cancelled), and whether the selection changed. A source that is not there clears it.
    pub fn set_selection(&mut self, to: Option<SourceId>) -> (Option<SourceId>, bool) {
        let to = to.filter(|s| self.sources.contains_key(s));
        if to == self.selection {
            return (None, false);
        }
        let old = std::mem::replace(&mut self.selection, to);
        (old, true)
    }

    pub fn selection(&self) -> Option<SourceId> {
        self.selection
    }

    /// wl_data_source.destroy: whether it was the selection (now there is none).
    pub fn destroy_source(&mut self, s: SourceId) -> bool {
        self.sources.remove(&s);
        if self.selection == Some(s) {
            self.selection = None;
            return true;
        }
        false
    }

    /// A client went: what was its own goes; whether the selection was.
    pub fn client_gone(&mut self, c: usize) -> bool {
        self.sources.retain(|s, _| s.0 != c);
        self.offers.retain(|o, _| o.0 != c);
        self.devices.remove(&c);
        self.next.remove(&c);
        self.told.remove(&c);
        if self.selection.is_some_and(|s| s.0 == c) {
            self.selection = None;
            return true;
        }
        false
    }

    pub fn add_device(&mut self, c: usize, device: u32, version: u32) {
        self.devices.entry(c).or_default().push((device, version));
    }

    pub fn remove_device(&mut self, c: usize, device: u32) {
        if let Some(d) = self.devices.get_mut(&c) {
            d.retain(|&(id, _)| id != device);
        }
    }

    pub fn devices(&self, c: usize) -> Vec<(u32, u32)> {
        self.devices.get(&c).cloned().unwrap_or_default()
    }

    /// A new offer for client `c`, of the selection there is now: its number.
    pub fn new_offer(&mut self, c: usize) -> Option<u32> {
        let s = self.selection?;
        let n = self.next.entry(c).or_insert(SERVER_IDS);
        let id = *n;
        *n = n.wrapping_add(1).max(SERVER_IDS);
        self.offers.insert((c, id), s);
        Some(id)
    }

    /// Where a receive on this offer goes: its source, if it is still the selection (an old
    /// offer reaches nobody).
    pub fn target(&self, c: usize, offer: u32) -> Option<SourceId> {
        self.offers.get(&(c, offer)).copied().filter(|s| Some(*s) == self.selection)
    }

    pub fn destroy_offer(&mut self, c: usize, offer: u32) {
        self.offers.remove(&(c, offer));
    }

    #[cfg(test)]
    pub fn is_offer(&self, c: usize, offer: u32) -> bool {
        self.offers.contains_key(&(c, offer))
    }
}

/// The best text type of `types`, if one is text.
pub fn text_type(types: &[String]) -> Option<&str> {
    TEXT.iter().find(|t| types.iter().any(|k| k == *t)).copied()
}

impl Server {
    /// The requests of wl_data_device_manager, wl_data_device, wl_data_source and
    /// wl_data_offer.
    pub(crate) fn data_request(
        &mut self,
        c: usize,
        id: u32,
        kind: Kind,
        version: u32,
        opcode: u16,
        a: &mut Args,
    ) -> Result<(), String> {
        match (kind, opcode) {
            (Kind::DataManager, 0) => {
                let s = a.u()?;
                self.client(c).new_object(s, Kind::DataSource, version, 0)?;
                self.clipboard.new_source((c, s));
            }
            (Kind::DataManager, 1) => {
                let (d, _seat) = (a.u()?, a.u()?);
                self.client(c).new_object(d, Kind::DataDevice, version, 0)?;
                self.clipboard.add_device(c, d, version);
                // It may paste at once if it has the keyboard (and there is something to paste).
                if self.keyboard.is_some_and(|k| k.0 == c) && self.clipboard.selection().is_some() {
                    self.offer_to_device(c, d, version);
                    self.clipboard.tell(c);
                }
            }
            (Kind::DataSource, 0) => {
                let t = a.s()?;
                self.clipboard.offer((c, id), &t);
            }
            (Kind::DataSource, 1) => {
                if self.clipboard.destroy_source((c, id)) {
                    self.selection_changed();
                }
                self.client(c).delete(id);
            }
            // set_actions (dnd): not here.
            (Kind::DataSource, _) => {}
            (Kind::DataDevice, 0) => {
                // start_drag: drag and drop is not in O1; the program is told it was cancelled.
                let source = a.u()?;
                if source != 0 && self.client(c).kind_of(source) == Some(Kind::DataSource) {
                    self.client(c).send(Ev::new(source, 2));
                }
            }
            (Kind::DataDevice, 1) => {
                let (source, _serial) = (a.u()?, a.u()?);
                let to = (source != 0).then_some((c, source));
                if to.is_some() && self.client(c).kind_of(source) != Some(Kind::DataSource) {
                    return Err(format!("set_selection of {source}, not a wl_data_source"));
                }
                let (old, changed) = self.clipboard.set_selection(to);
                if let Some((oc, os)) = old
                    && self.clients.get(oc).is_some_and(|x| x.is_some())
                    && self.client(oc).kind_of(os) == Some(Kind::DataSource)
                {
                    self.client(oc).send(Ev::new(os, 2));
                }
                if changed {
                    self.selection_changed();
                }
            }
            (Kind::DataDevice, 2) => {
                self.clipboard.remove_device(c, id);
                self.client(c).delete(id);
            }
            (Kind::DataDevice, _) => {}
            (Kind::DataOffer, 1) => {
                let t = a.s()?;
                let fd = self.client(c).fds.pop_front().ok_or("receive without its descriptor")?;
                match self.clipboard.target(c, id) {
                    Some((sc, ss)) if self.clients.get(sc).is_some_and(|x| x.is_some()) => {
                        // The descriptor goes beside the message, and is closed here once sent.
                        let cl = self.client(sc);
                        cl.out_fds.push(fd);
                        cl.send(Ev::new(ss, 1).s(&t));
                    }
                    _ => sys::close(fd),
                }
            }
            (Kind::DataOffer, 2) => {
                // A server-made object: no delete_id for it (libwayland's way).
                self.clipboard.destroy_offer(c, id);
                self.client(c).objects.remove(&id);
            }
            // accept, finish, set_actions: drag and drop's.
            (Kind::DataOffer, _) => {}
            (k, op) => return Err(format!("request {op} to a {}, not known", crate::name_of(k))),
        }
        Ok(())
    }

    /// The selection there is, offered to wl_data_device `d` of client `c` (or none).
    fn offer_to_device(&mut self, c: usize, d: u32, version: u32) {
        let offer = self.clipboard.new_offer(c);
        let types: Vec<String> =
            self.clipboard.selection().map(|s| self.clipboard.types(s).to_vec()).unwrap_or_default();
        let cl = self.client(c);
        match offer {
            Some(o) => {
                let _ = cl.new_object(o, Kind::DataOffer, version, 0);
                cl.send(Ev::new(d, 0).u(o));
                for t in &types {
                    cl.send(Ev::new(o, 0).s(t));
                }
                cl.send(Ev::new(d, 5).u(o));
            }
            None => cl.send(Ev::new(d, 5).u(0)),
        }
    }

    /// The selection there is, to every wl_data_device of client `c` (it is to get the
    /// keyboard: before wl_keyboard.enter).
    /// Without a selection, only a client that holds an offer is told so (`selection` empty).
    pub(crate) fn offer_selection(&mut self, c: usize) {
        if !self.clients.get(c).is_some_and(|x| x.is_some()) {
            return;
        }
        let devices = self.clipboard.devices(c);
        if self.clipboard.selection().is_none() {
            if self.clipboard.untell(c) {
                for (d, v) in devices {
                    self.offer_to_device(c, d, v);
                }
            }
            return;
        }
        for (d, v) in devices {
            self.offer_to_device(c, d, v);
        }
        self.clipboard.tell(c);
    }

    /// The selection changed: the program with the keyboard hears of it.
    fn selection_changed(&mut self) {
        match self.clipboard.selection() {
            Some((c, s)) => {
                println!("helix-display: the selection is client {c}'s ({})", self.clipboard.types((c, s)).join(" "))
            }
            None => println!("helix-display: no selection"),
        }
        if let Some((c, _)) = self.keyboard {
            self.offer_selection(c);
        }
    }

    /// A client went: its sources and offers too.
    pub(crate) fn data_client_gone(&mut self, c: usize) {
        if self.clipboard.client_gone(c) {
            self.selection_changed();
        }
    }

    /// `helix-display ctl selection`, on control connection `k`: the selection as text, asked of
    /// its owner through a pipe and read by a thread of its own, which answers on the
    /// connection (`selection WORD` and `ok`, or `none` and `ok`). Nothing is answered now.
    pub(crate) fn selection_order(&mut self, k: usize) -> String {
        let source = self.clipboard.selection();
        let kind = source.and_then(|s| text_type(self.clipboard.types(s)).map(str::to_string));
        let (Some((sc, ss)), Some(kind)) = (source, kind) else { return "none\nok\n".into() };
        let Ok(stream) = self.controls[k].stream.try_clone() else { return "error no connection\n".into() };
        let Some((read_end, write_end)) = pipe() else { return "error no pipe\n".into() };
        let cl = self.client(sc);
        cl.out_fds.push(write_end);
        cl.send(Ev::new(ss, 1).s(&kind));
        std::thread::spawn(move || answer_selection(read_end, stream));
        String::new()
    }
}

/// A pipe, both ends closed on exec: (read, write).
fn pipe() -> Option<(RawFd, RawFd)> {
    let mut fds = [0i32; 2];
    let r = unsafe { sys::syscall(293, fds.as_mut_ptr() as u64, 0o2000000, 0, 0, 0, 0) }; // pipe2(O_CLOEXEC)
    (r == 0).then_some((fds[0], fds[1]))
}

/// What comes on `fd` until its end, MOST bytes or WAIT_MS, as the answer of `ctl selection`.
fn answer_selection(fd: RawFd, mut stream: UnixStream) {
    let mut got = Vec::new();
    let until = sys::now_us() + WAIT_MS as u64 * 1000;
    let mut buf = [0u8; 1024];
    while got.len() < MOST {
        let left = until.saturating_sub(sys::now_us()) / 1000;
        if left == 0 || sys::poll(&[(fd, 1)], left as i32)[0] == 0 {
            break;
        }
        let n = sys::read(fd, &mut buf);
        if n <= 0 {
            break;
        }
        got.extend_from_slice(&buf[..n as usize]);
    }
    sys::close(fd);
    got.truncate(MOST);
    let line = format!("selection {}\nok\n", ctl::encode(&String::from_utf8_lossy(&got)));
    // The connection does not block: a short answer goes at once, else it is tried for 2 s.
    let mut bytes = line.as_bytes();
    let until = sys::now_us() + 2_000_000;
    while !bytes.is_empty() && sys::now_us() < until {
        match stream.write(bytes) {
            Ok(n) if n > 0 => bytes = &bytes[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn copy_and_offer() {
        let mut k = Clipboard::default();
        k.new_source((1, 10));
        k.offer((1, 10), "text/plain;charset=utf-8");
        k.offer((1, 10), "UTF8_STRING");
        k.offer((1, 10), "UTF8_STRING");
        k.offer((1, 10), "");
        assert_eq!(k.types((1, 10)), ["text/plain;charset=utf-8", "UTF8_STRING"]);
        // Nothing to offer before there is a selection.
        assert_eq!(k.new_offer(2), None);
        assert_eq!(k.set_selection(Some((1, 10))), (None, true));
        assert_eq!(k.set_selection(Some((1, 10))), (None, false));
        // Offers are made one after the other, from libwayland's first server number, per client.
        assert_eq!(k.new_offer(2), Some(SERVER_IDS));
        assert_eq!(k.new_offer(2), Some(SERVER_IDS + 1));
        assert_eq!(k.new_offer(3), Some(SERVER_IDS));
        assert_eq!(k.target(2, SERVER_IDS + 1), Some((1, 10)));
        assert_eq!(k.target(2, SERVER_IDS + 7), None);
        assert!(k.is_offer(3, SERVER_IDS));
        k.destroy_offer(3, SERVER_IDS);
        assert!(!k.is_offer(3, SERVER_IDS));
    }

    #[test]
    fn a_new_selection() {
        let mut k = Clipboard::default();
        k.new_source((1, 10));
        k.new_source((2, 5));
        k.set_selection(Some((1, 10)));
        let old = k.new_offer(3).unwrap();
        // The one before is told cancelled; an offer of it reaches nobody now.
        assert_eq!(k.set_selection(Some((2, 5))), (Some((1, 10)), true));
        assert_eq!(k.target(3, old), None);
        let new = k.new_offer(3).unwrap();
        assert_eq!(k.target(3, new), Some((2, 5)));
        // A source that is not there clears it.
        assert_eq!(k.set_selection(Some((9, 9))), (Some((2, 5)), true));
        assert_eq!(k.selection(), None);
        assert_eq!(k.set_selection(None), (None, false));
    }

    #[test]
    fn sources_and_clients_that_go() {
        let mut k = Clipboard::default();
        k.new_source((1, 10));
        k.new_source((1, 11));
        k.set_selection(Some((1, 10)));
        assert!(!k.destroy_source((1, 11)));
        assert!(k.destroy_source((1, 10)));
        assert_eq!(k.selection(), None);
        k.new_source((2, 4));
        k.set_selection(Some((2, 4)));
        k.add_device(2, 7, 3);
        k.add_device(3, 8, 3);
        let o = k.new_offer(3).unwrap();
        assert!(!k.client_gone(3));
        assert!(!k.is_offer(3, o));
        assert_eq!(k.devices(3), vec![]);
        assert!(k.client_gone(2));
        assert_eq!(k.selection(), None);
        assert_eq!(k.types((2, 4)), [] as [String; 0]);
    }

    #[test]
    fn told_only_once() {
        let mut k = Clipboard::default();
        // A client never offered anything is not told there is nothing.
        assert!(!k.untell(1));
        k.tell(1);
        assert!(k.untell(1));
        assert!(!k.untell(1));
        k.tell(2);
        k.client_gone(2);
        assert!(!k.untell(2));
    }

    #[test]
    fn devices() {
        let mut k = Clipboard::default();
        k.add_device(1, 5, 3);
        k.add_device(1, 6, 1);
        assert_eq!(k.devices(1), vec![(5, 3), (6, 1)]);
        k.remove_device(1, 5);
        assert_eq!(k.devices(1), vec![(6, 1)]);
    }

    #[test]
    fn limits() {
        let mut k = Clipboard::default();
        k.new_source((1, 1));
        for i in 0..40 {
            k.offer((1, 1), &format!("type/{i}"));
        }
        assert_eq!(k.types((1, 1)).len(), MAX_TYPES);
        k.new_source((1, 2));
        k.offer((1, 2), &"x".repeat(MAX_TYPE + 1));
        assert!(k.types((1, 2)).is_empty());
        // Types of a source that is not there go nowhere.
        k.offer((5, 5), "text/plain");
        assert!(k.types((5, 5)).is_empty());
    }

    #[test]
    fn text() {
        assert_eq!(
            text_type(&types(&["image/png", "UTF8_STRING", "text/plain;charset=utf-8"])),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(text_type(&types(&["STRING", "text/plain"])), Some("text/plain"));
        assert_eq!(text_type(&types(&["image/png"])), None);
    }
}
