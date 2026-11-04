//! AF_UNIX sockets of the Linux personality (hito N8), as Linux's unix(7) describes them:
//! sockets that never leave the machine, the personality's own. There is no network (it is
//! hito N15): AF_INET is only 127.0.0.1 (hito N13, below), and any other family is EAFNOSUPPORT.
//!
//! - Stream and datagram sockets, a connected pair (socketpair), and names in the abstract
//!   namespace (those that start with a 0): bind, listen, connect, accept.
//! - Hito N9: names in a folder, as files of the server's writable layer. bind makes the
//!   socket's name there (EADDRINUSE if the name is taken, by anything); connect looks the
//!   path up (ENOENT if it is not there) and finds the socket bound to that very file, by its
//!   inode: a name removed and made again is another socket's. Sending a datagram to a path
//!   is not here yet.
//! - What is sent goes to the other end's inbox: runs of bytes for a stream (with the
//!   descriptors sent with the first of them, SCM_RIGHTS), whole messages for datagrams (with
//!   who sent them). A reader of an empty inbox waits while the other end may still send; a
//!   writer to a full one waits while it is read.
//! - Writing to a stream whose other end is gone is EPIPE, and SIGPIPE (but with MSG_NOSIGNAL).
//! - Hito N13: SOCK_SEQPACKET, as WebKit's processes talk: connected one to one as a stream (listen,
//!   accept, the other end gone), and whole messages as datagrams.
//! - Hito N13: AF_INET with SOCK_STREAM to 127.0.0.1, as the desktop's kiosk reaches its shell
//!   server: communication between processes, as an AF_UNIX stream is, with a port for its name,
//!   and no packets, no IP and no TCP (docs/nucleo.md, "Qué entra en el anillo 0"). Any other
//!   address is ENETUNREACH; a socket of another kind of AF_INET, ESOCKTNOSUPPORT.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::{Rc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::Global;
use crate::linux::{self, Fd, Open, Step, Task, What};
use crate::memory;
use crate::sched;
use crate::signals::{self, Info, SI_USER, SIGPIPE};
use crate::syscall::{copy_from_user, copy_to_user, copy_user};

const AF_UNIX: u64 = 1;
const AF_INET: u64 = 2;
const SOCK_STREAM: u64 = 1;
const SOCK_DGRAM: u64 = 2;
const SOCK_SEQPACKET: u64 = 5;
const IPPROTO_TCP: u64 = 6;
const SOCK_NONBLOCK: u64 = 0o4000;
const SOCK_CLOEXEC: u64 = 0o2000000;

const MSG_PEEK: u64 = 2;
const MSG_CTRUNC: u32 = 8;
const MSG_TRUNC: u32 = 0x20;
const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;

const SOL_SOCKET: u64 = 1;
const SCM_RIGHTS: i32 = 1;

const ENOENT: i64 = 2;
const EBADF: i64 = 9;
const EACCES: i64 = 13;
const EAGAIN: i64 = 11;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;
const EPIPE: i64 = 32;
const EAFNOSUPPORT: i64 = 97;
const ENOTSOCK: i64 = 88;
const EMSGSIZE: i64 = 90;
const EPROTOTYPE: i64 = 91;
const ENOPROTOOPT: i64 = 92;
const EPROTONOSUPPORT: i64 = 93;
const ESOCKTNOSUPPORT: i64 = 94;
const EOPNOTSUPP: i64 = 95;
const EADDRINUSE: i64 = 98;
const EISCONN: i64 = 106;
const ENOTCONN: i64 = 107;
const ECONNREFUSED: i64 = 111;
const EADDRNOTAVAIL: i64 = 99;
const ENETUNREACH: i64 = 101;

/// What an inbox holds at most, as Linux's default buffer.
const INBOX: usize = 212_992;
/// The most descriptors one message carries (Linux's SCM_MAX_FD).
const MAX_FDS: usize = 253;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Stream,
    Datagram,
    SeqPacket,
}

impl Kind {
    /// Connected one to one, with listen and accept: a stream and a seqpacket socket.
    fn connected(self) -> bool {
        self != Kind::Datagram
    }

    /// Whole messages: a datagram and a seqpacket socket.
    fn messages(self) -> bool {
        self != Kind::Stream
    }

    fn number(self) -> u64 {
        match self {
            Kind::Stream => SOCK_STREAM,
            Kind::Datagram => SOCK_DGRAM,
            Kind::SeqPacket => SOCK_SEQPACKET,
        }
    }
}

enum State {
    Fresh,
    /// Connections that came, for accept (the server's ends).
    Listening(VecDeque<Rc<RefCell<Socket>>>),
    /// Its other end (a stream), or where it sends by default (datagrams).
    Connected(Weak<RefCell<Socket>>),
}

/// What came: bytes (those of a stream, read from `at` on), the descriptors sent with them,
/// and who sent them (its name, for a datagram).
struct Packet {
    data: Vec<u8>,
    at: usize,
    fds: Vec<Rc<Open>>,
    from: Option<Vec<u8>>,
}

pub struct Socket {
    kind: Kind,
    /// Its name in the abstract namespace (without its first 0), once it has one.
    name: Option<Vec<u8>>,
    /// Or its name in a folder (hito N9): the path as bind got it, and the inode of the file.
    path: Option<(Vec<u8>, u64)>,
    state: State,
    inbox: VecDeque<Packet>,
    inbox_bytes: usize,
    /// Nothing more is read here (SHUT_RD), or written from here (SHUT_WR).
    reads_shut: bool,
    writes_shut: bool,
    /// The other end sends nothing more (it shut its writing, or it is gone).
    peer_done: bool,
    /// Threads waiting for it to change: all are woken when it does.
    waiting: Vec<u64>,
    /// The process that made it (SO_PEERCRED), and a number of its own (fstat).
    pub owner: u64,
    pub number: u64,
    /// Hito N13: an AF_INET socket of 127.0.0.1, and its port (0 until it has one).
    inet: bool,
    port: u16,
}

/// The abstract namespace: each name, and the socket bound to it.
static NAMES: Global<BTreeMap<Vec<u8>, Weak<RefCell<Socket>>>> = Global::new(BTreeMap::new());
/// The names in folders (hito N9): the inode of each socket's file, and the socket bound to it.
static PATHS: Global<BTreeMap<u64, Weak<RefCell<Socket>>>> = Global::new(BTreeMap::new());
static NUMBERS: AtomicU64 = AtomicU64::new(0x2000);
/// Hito N13: the ports of 127.0.0.1 bound, and the socket bound to each; and the next port a
/// socket that has none gets (Linux's first of ip_local_port_range).
static PORTS: Global<BTreeMap<u16, Weak<RefCell<Socket>>>> = Global::new(BTreeMap::new());
static EPHEMERAL: AtomicU64 = AtomicU64::new(32768);
/// Names given to sockets that asked for any (autobind), as Linux's: five hex digits.
static AUTOBIND: AtomicU64 = AtomicU64::new(1);

fn names() -> &'static mut BTreeMap<Vec<u8>, Weak<RefCell<Socket>>> {
    unsafe { &mut *NAMES.get() }
}

fn paths() -> &'static mut BTreeMap<u64, Weak<RefCell<Socket>>> {
    unsafe { &mut *PATHS.get() }
}

fn ports() -> &'static mut BTreeMap<u16, Weak<RefCell<Socket>>> {
    unsafe { &mut *PORTS.get() }
}

/// A port of 127.0.0.1 nobody has bound, from 32768 to 60999.
fn ephemeral() -> u16 {
    loop {
        let n = 32768 + (EPHEMERAL.fetch_add(1, Ordering::Relaxed) - 32768) % (61000 - 32768);
        if !ports().get(&(n as u16)).is_some_and(|w| w.strong_count() > 0) {
            return n as u16;
        }
    }
}

/// A sockaddr_in of 127.0.0.1 and `port`.
fn inet_address(port: u16) -> Vec<u8> {
    let mut a = vec![0u8; 16];
    a[0] = AF_INET as u8;
    a[2..4].copy_from_slice(&port.to_be_bytes());
    a[4..8].copy_from_slice(&[127, 0, 0, 1]);
    a
}

/// The address and port of the sockaddr_in at `at`.
fn inet_of(at: u64, len: u64) -> Result<([u8; 4], u16), i64> {
    if len < 16 {
        return Err(-EINVAL);
    }
    let mut a = [0u8; 16];
    if !copy_from_user(at, &mut a) {
        return Err(-EFAULT);
    }
    if u16::from_le_bytes([a[0], a[1]]) as u64 != AF_INET {
        return Err(-EAFNOSUPPORT);
    }
    Ok(([a[4], a[5], a[6], a[7]], u16::from_be_bytes([a[2], a[3]])))
}

/// This machine, as AF_INET says it: 127.0.0.0/8, and 0.0.0.0 (any of its addresses, which
/// here is the one).
fn this_machine(addr: [u8; 4]) -> bool {
    addr[0] == 127 || addr == [0; 4]
}

impl Socket {
    fn new(kind: Kind, owner: u64) -> Rc<RefCell<Socket>> {
        Rc::new(RefCell::new(Socket {
            kind,
            name: None,
            path: None,
            state: State::Fresh,
            inbox: VecDeque::new(),
            inbox_bytes: 0,
            reads_shut: false,
            writes_shut: false,
            peer_done: false,
            waiting: Vec::new(),
            owner,
            number: NUMBERS.fetch_add(1, Ordering::Relaxed),
            inet: false,
            port: 0,
        }))
    }

    fn changed(&mut self) {
        for id in self.waiting.drain(..) {
            sched::wake_task(id);
        }
    }

    pub fn wait(&mut self, id: u64) {
        if !self.waiting.contains(&id) {
            self.waiting.push(id);
        }
    }

    /// Its address, as a sockaddr_un says it: the family, and its name (abstract, with its
    /// first 0, or a path, with its ending 0), if it has one.
    fn address(&self) -> Vec<u8> {
        if self.inet {
            return inet_address(self.port);
        }
        let mut a = vec![AF_UNIX as u8, 0];
        if let Some(name) = &self.name {
            a.push(0);
            a.extend_from_slice(name);
        } else if let Some((path, _)) = &self.path {
            a.extend_from_slice(path);
            a.push(0);
        }
        a
    }

    fn peer(&self) -> Option<Rc<RefCell<Socket>>> {
        match &self.state {
            State::Connected(peer) => peer.upgrade(),
            _ => None,
        }
    }

    /// What poll sees of it, of `events` (and POLLHUP whatever they are).
    pub fn events(&self, events: u16) -> u16 {
        const POLLIN: u16 = 1;
        const POLLOUT: u16 = 4;
        const POLLHUP: u16 = 0x10;
        const POLLRDHUP: u16 = 0x2000;
        let mut r = 0;
        match &self.state {
            State::Listening(queue) => {
                if !queue.is_empty() {
                    r |= POLLIN;
                }
            }
            _ => {
                let gone = self.kind.connected() && matches!(self.state, State::Connected(_)) && self.peer().is_none();
                if !self.inbox.is_empty() || self.peer_done || self.reads_shut || gone {
                    r |= POLLIN;
                }
                if self.peer_done || gone {
                    r |= POLLRDHUP;
                }
                if gone || (self.writes_shut && self.peer_done) {
                    r |= POLLHUP;
                }
                let room = match self.peer() {
                    Some(peer) => peer.try_borrow().map_or(true, |p| p.inbox_bytes < INBOX),
                    None => self.kind == Kind::Datagram,
                };
                if room && !self.writes_shut {
                    r |= POLLOUT;
                }
            }
        }
        r & (events | POLLHUP)
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if let Some(name) = &self.name
            && names().get(name).is_some_and(|w| w.strong_count() == 0)
        {
            names().remove(name);
        }
        if let Some((_, inode)) = &self.path
            && paths().get(inode).is_some_and(|w| w.strong_count() == 0)
        {
            paths().remove(inode);
        }
        if self.inet && ports().get(&self.port).is_some_and(|w| w.strong_count() == 0) {
            ports().remove(&self.port);
        }
        if let Some(peer) = self.peer()
            && let Ok(mut peer) = peer.try_borrow_mut()
        {
            peer.peer_done = true;
            peer.changed();
        }
    }
}

/// The socket descriptor `fd` is.
fn socket_of(p: &Task, fd: u64) -> Result<(Rc<Open>, Rc<RefCell<Socket>>), i64> {
    let open = p.file(fd).ok_or(-EBADF)?;
    let socket = match &open.what {
        What::Socket(s) => s.clone(),
        _ => return Err(-ENOTSOCK),
    };
    Ok((open, socket))
}

/// A new descriptor for `socket`, with SOCK_NONBLOCK and SOCK_CLOEXEC from `flags`.
fn install(p: &mut Task, socket: Rc<RefCell<Socket>>, flags: u64) -> Result<u64, i64> {
    let fd = p.free_fd(0).ok_or(-EMFILE)?;
    let open = Open::new(What::Socket(socket));
    open.nonblocking.set(flags & SOCK_NONBLOCK != 0);
    p.put(fd, Fd { open, cloexec: flags & SOCK_CLOEXEC != 0 });
    Ok(fd)
}

fn kind_of(domain: u64, ty: u64, protocol: u64) -> Result<Kind, i64> {
    let ty = ty & !(SOCK_NONBLOCK | SOCK_CLOEXEC);
    // Hito N13: 127.0.0.1, as a stream; no network (hito N15).
    if domain == AF_INET {
        return match (ty, protocol) {
            (SOCK_STREAM, 0 | IPPROTO_TCP) => Ok(Kind::Stream),
            (SOCK_STREAM, _) => Err(-EPROTONOSUPPORT),
            _ => Err(-ESOCKTNOSUPPORT),
        };
    }
    if domain != AF_UNIX {
        return Err(-EAFNOSUPPORT);
    }
    if protocol != 0 {
        return Err(-EPROTONOSUPPORT);
    }
    match ty {
        SOCK_STREAM => Ok(Kind::Stream),
        SOCK_DGRAM => Ok(Kind::Datagram),
        SOCK_SEQPACKET => Ok(Kind::SeqPacket),
        _ => Err(-ESOCKTNOSUPPORT),
    }
}

/// socket(domain, type, protocol).
pub fn socket(p: &mut Task, domain: u64, ty: u64, protocol: u64) -> i64 {
    match kind_of(domain, ty, protocol) {
        Ok(kind) => {
            let socket = Socket::new(kind, p.pid);
            socket.borrow_mut().inet = domain == AF_INET;
            install(p, socket, ty).map_or_else(|e| e, |fd| fd as i64)
        }
        Err(e) => e,
    }
}

/// socketpair(domain, type, protocol, sv): two sockets connected to each other.
pub fn socketpair(p: &mut Task, domain: u64, ty: u64, protocol: u64, at: u64) -> i64 {
    if domain == AF_INET {
        return -EOPNOTSUPP;
    }
    let kind = match kind_of(domain, ty, protocol) {
        Ok(kind) => kind,
        Err(e) => return e,
    };
    if !copy_user(at, 8, true, |_, _, _| {}) {
        return -EFAULT;
    }
    let (a, b) = (Socket::new(kind, p.pid), Socket::new(kind, p.pid));
    a.borrow_mut().state = State::Connected(Rc::downgrade(&b));
    b.borrow_mut().state = State::Connected(Rc::downgrade(&a));
    let Ok(fa) = install(p, a, ty) else { return -EMFILE };
    let Ok(fb) = install(p, b, ty) else {
        p.close_fd(fa);
        return -EMFILE;
    };
    let mut both = [0u8; 8];
    both[..4].copy_from_slice(&(fa as i32).to_le_bytes());
    both[4..].copy_from_slice(&(fb as i32).to_le_bytes());
    copy_to_user(at, &both);
    0
}

/// A name a sockaddr_un gives.
enum Name {
    /// None: only the family.
    Unnamed,
    /// In the abstract namespace, without its first 0.
    Abstract(Vec<u8>),
    /// A path, up to its first 0 (hito N9).
    Path(Vec<u8>),
}

/// The name of the sockaddr_un at `at`.
fn address(at: u64, len: u64) -> Result<Name, i64> {
    if len < 2 || len > 110 {
        return Err(-EINVAL);
    }
    let mut a = vec![0u8; len as usize];
    if !copy_from_user(at, &mut a) {
        return Err(-EFAULT);
    }
    if u16::from_le_bytes([a[0], a[1]]) as u64 != AF_UNIX {
        return Err(-EINVAL);
    }
    if len == 2 {
        return Ok(Name::Unnamed);
    }
    if a[2] != 0 {
        let path = a[2..].split(|&c| c == 0).next().unwrap_or(&[]).to_vec();
        return Ok(Name::Path(path));
    }
    Ok(Name::Abstract(a[3..].to_vec()))
}

/// Writes the sockaddr_un `a` at `at`, as much as `*len_at` lets, and its whole length at
/// `len_at`.
fn put_address(at: u64, len_at: u64, a: &[u8]) -> Result<(), i64> {
    if at == 0 || len_at == 0 {
        return Ok(());
    }
    let mut room = [0u8; 4];
    if !copy_from_user(len_at, &mut room) {
        return Err(-EFAULT);
    }
    let room = i32::from_le_bytes(room);
    if room < 0 {
        return Err(-EINVAL);
    }
    let n = (room as usize).min(a.len());
    if !copy_to_user(at, &a[..n]) || !copy_to_user(len_at, &(a.len() as u32).to_le_bytes()) {
        return Err(-EFAULT);
    }
    Ok(())
}

/// bind(fd, addr, len): a name in the abstract namespace, or in a folder (the file server
/// makes it: the thread may wait).
pub fn bind(p: &mut Task, id: u64, fd: u64, at: u64, len: u64) -> Step {
    let (_, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return Step::Done(e),
    };
    if socket.borrow().name.is_some() || socket.borrow().path.is_some() || socket.borrow().port != 0 {
        return Step::Done(-EINVAL);
    }
    // Hito N13: a port of 127.0.0.1 (0: any one nobody has).
    if socket.borrow().inet {
        let (addr, port) = match inet_of(at, len) {
            Ok(a) => a,
            Err(e) => return Step::Done(e),
        };
        if !this_machine(addr) {
            return Step::Done(-EADDRNOTAVAIL);
        }
        let port = if port == 0 { ephemeral() } else { port };
        if ports().get(&port).is_some_and(|w| w.strong_count() > 0) {
            return Step::Done(-EADDRINUSE);
        }
        ports().insert(port, Rc::downgrade(&socket));
        socket.borrow_mut().port = port;
        return Step::Done(0);
    }
    let name = match address(at, len) {
        Ok(Name::Abstract(name)) => name,
        Ok(Name::Unnamed) => autobind_name(),
        Ok(Name::Path(path)) => {
            let attributes = match linux::make_socket(p, id, &path) {
                Ok(a) => a,
                Err(step) => return step,
            };
            paths().insert(attributes.inode, Rc::downgrade(&socket));
            socket.borrow_mut().path = Some((path, attributes.inode));
            return Step::Done(0);
        }
        Err(e) => return Step::Done(e),
    };
    let mut s = socket.borrow_mut();
    if names().get(&name).is_some_and(|w| w.strong_count() > 0) {
        return Step::Done(-EADDRINUSE);
    }
    names().insert(name.clone(), Rc::downgrade(&socket));
    s.name = Some(name);
    Step::Done(0)
}

fn autobind_name() -> Vec<u8> {
    loop {
        let n = AUTOBIND.fetch_add(1, Ordering::Relaxed) & 0xfffff;
        let digits = b"0123456789abcdef";
        let name: Vec<u8> = (0..5).rev().map(|k| digits[((n >> (4 * k)) & 15) as usize]).collect();
        if !names().get(&name).is_some_and(|w| w.strong_count() > 0) {
            return name;
        }
    }
}

/// listen(fd, backlog).
pub fn listen(p: &mut Task, fd: u64) -> i64 {
    let (_, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let mut s = socket.borrow_mut();
    if !s.kind.connected() {
        return -EOPNOTSUPP;
    }
    // An AF_INET socket with no port gets one, as on Linux.
    if s.inet && s.port == 0 {
        let port = ephemeral();
        ports().insert(port, Rc::downgrade(&socket));
        s.port = port;
    }
    match s.state {
        State::Fresh if s.name.is_some() || s.path.is_some() || s.port != 0 => {
            s.state = State::Listening(VecDeque::new());
            0
        }
        State::Listening(_) => 0,
        _ => -EINVAL,
    }
}

/// connect(fd, addr, len): to the stream socket listening on that name (its connection waits
/// in its queue for accept), or a datagram socket's default destination. A path is looked up
/// first (the thread may wait for the file server).
pub fn connect(p: &mut Task, id: u64, fd: u64, at: u64, len: u64) -> Step {
    let (_, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return Step::Done(e),
    };
    // Hito N13: the socket listening on that port of this machine; nothing else is reachable.
    if socket.borrow().inet {
        let (addr, port) = match inet_of(at, len) {
            Ok(a) => a,
            Err(e) => return Step::Done(e),
        };
        if !this_machine(addr) {
            return Step::Done(-ENETUNREACH);
        }
        let there = ports().get(&port).and_then(Weak::upgrade).filter(|t| t.borrow().inet);
        if socket.borrow().port == 0 {
            socket.borrow_mut().port = ephemeral();
        }
        return Step::Done(connect_to(&socket, there));
    }
    let there = match address(at, len) {
        // Mejora 10: a name of the abstract namespace is no place a profile can let it reach.
        Ok(Name::Abstract(name)) if p.confinement.is_some() => {
            crate::profiles::denied_abstract(p.confinement.as_ref(), &name);
            return Step::Done(-EACCES);
        }
        Ok(Name::Abstract(name)) => names().get(&name).and_then(Weak::upgrade),
        // The path, looked up to connect: a profile's `connect` lines say where (mejora 10).
        Ok(Name::Path(path)) => match linux::look_up_socket(p, id, &path) {
            Ok(a) if a.is_socket() => paths().get(&a.inode).and_then(Weak::upgrade),
            Ok(_) => None,
            Err(step) => return step,
        },
        Ok(Name::Unnamed) => return Step::Done(-EINVAL),
        Err(e) => return Step::Done(e),
    };
    Step::Done(connect_to(&socket, there))
}

fn connect_to(socket: &Rc<RefCell<Socket>>, there: Option<Rc<RefCell<Socket>>>) -> i64 {
    let Some(there) = there else { return -ECONNREFUSED };
    let kind = socket.borrow().kind;
    if there.borrow().kind != kind {
        return -EPROTOTYPE;
    }
    if kind == Kind::Datagram {
        socket.borrow_mut().state = State::Connected(Rc::downgrade(&there));
        return 0;
    }
    if Rc::ptr_eq(socket, &there) {
        return -ECONNREFUSED; // itself, which cannot be listening and connecting
    }
    if !matches!(socket.borrow().state, State::Fresh) {
        return -EISCONN;
    }
    let mut listener = there.borrow_mut();
    let (owner, name, path) = (listener.owner, listener.name.clone(), listener.path.clone());
    let (inet, port) = (listener.inet, listener.port);
    let State::Listening(queue) = &mut listener.state else { return -ECONNREFUSED };
    let server = Socket::new(kind, owner);
    {
        let mut end = server.borrow_mut();
        end.name = name;
        end.path = path;
        end.inet = inet;
        end.port = port;
        end.state = State::Connected(Rc::downgrade(socket));
    }
    socket.borrow_mut().state = State::Connected(Rc::downgrade(&server));
    queue.push_back(server);
    listener.changed();
    0
}

/// accept and accept4(fd, addr, addrlen, flags): the next connection that came, or the thread
/// waits for one.
pub fn accept(p: &mut Task, id: u64, fd: u64, at: u64, len_at: u64, flags: u64) -> Step {
    if flags & !(SOCK_NONBLOCK | SOCK_CLOEXEC) != 0 {
        return Step::Done(-EINVAL);
    }
    let (open, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return Step::Done(e),
    };
    let mut s = socket.borrow_mut();
    let State::Listening(queue) = &mut s.state else { return Step::Done(-EINVAL) };
    let Some(server) = queue.pop_front() else {
        if open.nonblocking.get() {
            return Step::Done(-EAGAIN);
        }
        s.wait(id);
        return Step::Block;
    };
    drop(s);
    let peer = match server.borrow().peer() {
        Some(c) => c.borrow().address(),
        None if s_inet(&server) => inet_address(0),
        None => vec![AF_UNIX as u8, 0],
    };
    if let Err(e) = put_address(at, len_at, &peer) {
        return Step::Done(e);
    }
    match install(p, server, flags) {
        Ok(fd) => Step::Done(fd as i64),
        Err(e) => Step::Done(e),
    }
}

fn s_inet(socket: &Rc<RefCell<Socket>>) -> bool {
    socket.borrow().inet
}

/// shutdown(fd, how): no more reading (SHUT_RD), writing (SHUT_WR), or both.
pub fn shutdown(p: &mut Task, fd: u64, how: u64) -> i64 {
    let (_, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if how > 2 {
        return -EINVAL;
    }
    let peer = {
        let mut s = socket.borrow_mut();
        if !matches!(s.state, State::Connected(_)) {
            return -ENOTCONN;
        }
        if how != 1 {
            s.reads_shut = true;
        }
        if how != 0 {
            s.writes_shut = true;
        }
        s.changed();
        s.peer()
    };
    if how != 0
        && let Some(peer) = peer
    {
        let mut peer = peer.borrow_mut();
        peer.peer_done = true;
        peer.changed();
    }
    0
}

/// getsockname and getpeername(fd, addr, addrlen).
pub fn name(p: &mut Task, fd: u64, at: u64, len_at: u64, peer: bool) -> i64 {
    let (_, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let s = socket.borrow();
    let a = if peer {
        match s.peer() {
            Some(other) => other.borrow().address(),
            None => return -ENOTCONN,
        }
    } else {
        s.address()
    };
    put_address(at, len_at, &a).map_or_else(|e| e, |_| 0)
}

/// setsockopt(fd, level, name, value, len): the common ones are taken (and change nothing).
pub fn setsockopt(p: &mut Task, fd: u64, level: u64, option: u64) -> i64 {
    if let Err(e) = socket_of(p, fd) {
        return e;
    }
    match (level, option) {
        // SO_REUSEADDR, SO_SNDBUF, SO_RCVBUF, SO_KEEPALIVE, SO_LINGER, SO_REUSEPORT, SO_PASSCRED,
        // SO_RCVTIMEO, SO_SNDTIMEO
        (SOL_SOCKET, 2 | 7 | 8 | 9 | 13 | 15 | 16 | 20 | 21) => 0,
        // Hito N13: TCP_NODELAY and the keepalive's times, IP_TOS: nothing to change here.
        (IPPROTO_TCP, 1 | 4 | 5 | 6) | (0, 1) => 0,
        _ => -ENOPROTOOPT,
    }
}

/// getsockopt(fd, level, name, value, len).
pub fn getsockopt(p: &mut Task, fd: u64, level: u64, option: u64, at: u64, len_at: u64) -> i64 {
    let (_, socket) = match socket_of(p, fd) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let s = socket.borrow();
    let value: Vec<u8> = match (level, option) {
        (SOL_SOCKET, 3) => (s.kind.number() as u32).to_le_bytes().to_vec(),
        (SOL_SOCKET, 9) => 0u32.to_le_bytes().to_vec(), // SO_KEEPALIVE
        (IPPROTO_TCP, 1) if s.inet => 1u32.to_le_bytes().to_vec(), // TCP_NODELAY
        (SOL_SOCKET, 4) => 0u32.to_le_bytes().to_vec(), // SO_ERROR
        (SOL_SOCKET, 7 | 8) => (INBOX as u32).to_le_bytes().to_vec(), // SO_SNDBUF, SO_RCVBUF
        (SOL_SOCKET, 30) => (matches!(s.state, State::Listening(_)) as u32).to_le_bytes().to_vec(),
        (SOL_SOCKET, 38) => 0u32.to_le_bytes().to_vec(), // SO_PROTOCOL
        (SOL_SOCKET, 39) => ((if s.inet { AF_INET } else { AF_UNIX }) as u32).to_le_bytes().to_vec(), // SO_DOMAIN
        (SOL_SOCKET, 17) => {
            // SO_PEERCRED: who made the other end, and Hélix's one user.
            let pid = s.peer().map_or(0, |o| o.borrow().owner) as u32;
            let uid = crate::linux::UID as u32;
            [pid.to_le_bytes(), uid.to_le_bytes(), uid.to_le_bytes()].concat()
        }
        _ => return -ENOPROTOOPT,
    };
    let mut room = [0u8; 4];
    if !copy_from_user(len_at, &mut room) {
        return -EFAULT;
    }
    let n = (u32::from_le_bytes(room) as usize).min(value.len());
    if !copy_to_user(at, &value[..n]) || !copy_to_user(len_at, &(n as u32).to_le_bytes()) {
        return -EFAULT;
    }
    0
}

/// What a send carries besides its bytes: where to (a datagram's), and descriptors.
pub struct Extra {
    pub to: Option<Vec<u8>>,
    pub fds: Vec<Rc<Open>>,
}

/// send, sendto, sendmsg and write on `socket`: `buffers` (already checked readable), `done`
/// bytes of which went already (the thread waited). Gives how many went in all, or waits.
pub fn send(
    p: &mut Task,
    id: u64,
    socket: &Rc<RefCell<Socket>>,
    nonblocking: bool,
    buffers: &[(u64, u64)],
    flags: u64,
    extra: Extra,
    done: u64,
) -> Step {
    let nonblocking = nonblocking || flags & MSG_DONTWAIT != 0;
    let total: u64 = buffers.iter().map(|&(_, len)| len).sum();
    let (kind, writes_shut, from) = {
        let s = socket.borrow();
        (s.kind, s.writes_shut, s.name.clone())
    };
    let broken = |p: &mut Task| {
        if flags & MSG_NOSIGNAL == 0 {
            signals::send_thread(id, SIGPIPE, Info { code: SI_USER, pid: p.pid as u32, status: 0 });
        }
        Step::Done(if done > 0 { done as i64 } else { -EPIPE })
    };
    if writes_shut {
        return broken(p);
    }
    let peer = match (&extra.to, kind) {
        (Some(name), Kind::Datagram) => match names().get(name).and_then(Weak::upgrade) {
            Some(peer) if peer.borrow().kind == Kind::Datagram => peer,
            Some(_) => return Step::Done(-EPROTOTYPE),
            None => return Step::Done(-ECONNREFUSED),
        },
        (Some(_), k) if k.connected() && !matches!(socket.borrow().state, State::Connected(_)) => {
            return Step::Done(-EOPNOTSUPP);
        }
        _ => match socket.borrow().peer() {
            Some(peer) => peer,
            None if kind.connected() && matches!(socket.borrow().state, State::Connected(_)) => return broken(p),
            None => return Step::Done(-ENOTCONN),
        },
    };
    let mut q = peer.borrow_mut();
    if kind.connected() && q.reads_shut {
        drop(q);
        return broken(p);
    }
    let room = INBOX.saturating_sub(q.inbox_bytes);
    if kind.messages() {
        if total as usize > INBOX {
            return Step::Done(-EMSGSIZE);
        }
        if room < total as usize {
            return wait_room(&mut q, id, nonblocking, 0);
        }
        let data = gather(buffers, 0, total as usize);
        q.inbox_bytes += data.len();
        q.inbox.push_back(Packet { data, at: 0, fds: extra.fds, from });
        q.changed();
        return Step::Done(total as i64);
    }
    // A stream: what fits now, the descriptors with the first of it.
    let want = (total - done) as usize;
    let n = want.min(room);
    if n == 0 && want > 0 {
        return wait_room(&mut q, id, nonblocking, done);
    }
    let data = gather(buffers, done as usize, n);
    q.inbox_bytes += data.len();
    let fds = if done == 0 { extra.fds } else { Vec::new() };
    q.inbox.push_back(Packet { data, at: 0, fds, from });
    q.changed();
    let written = done + n as u64;
    if written == total {
        return Step::Done(total as i64);
    }
    if nonblocking {
        return Step::Done(written as i64);
    }
    q.wait(id);
    Step::Wrote(written)
}

fn wait_room(q: &mut Socket, id: u64, nonblocking: bool, done: u64) -> Step {
    if nonblocking {
        return Step::Done(if done > 0 { done as i64 } else { -EAGAIN });
    }
    q.wait(id);
    if done > 0 { Step::Wrote(done) } else { Step::Block }
}

/// `n` bytes of the task's `buffers`, from byte `skip` of them.
fn gather(buffers: &[(u64, u64)], skip: usize, n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n);
    let mut skip = skip as u64;
    for &(at, len) in buffers {
        if out.len() == n {
            break;
        }
        if skip >= len {
            skip -= len;
            continue;
        }
        let k = (len - skip).min((n - out.len()) as u64);
        copy_user(at + skip, k, false, |_, phys, m| {
            out.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(phys), m) })
        });
        skip = 0;
    }
    out
}

/// What a receive got besides its bytes: who sent them, the descriptors, and whether a
/// datagram did not fit.
pub struct Got {
    pub from: Option<Vec<u8>>,
    pub fds: Vec<Rc<Open>>,
    pub truncated: bool,
    /// Of a socket of 127.0.0.1 (hito N13): recvmsg gives no name, as a TCP socket's.
    pub inet: bool,
}

/// recv, recvfrom, recvmsg and read on `socket`, into `buffers` (already checked writable):
/// what there is (a whole datagram, or bytes of a stream); 0 at the end; or the thread waits.
pub fn recv(
    id: u64,
    socket: &Rc<RefCell<Socket>>,
    nonblocking: bool,
    buffers: &[(u64, u64)],
    flags: u64,
    got: &mut Got,
) -> Step {
    let nonblocking = nonblocking || flags & MSG_DONTWAIT != 0;
    let peek = flags & MSG_PEEK != 0;
    let mut s = socket.borrow_mut();
    let room: u64 = buffers.iter().map(|&(_, len)| len).sum();
    got.inet = s.inet;
    if s.inbox.is_empty() {
        let gone = s.kind.connected() && matches!(s.state, State::Connected(_)) && s.peer().is_none();
        if s.reads_shut || s.peer_done || gone || room == 0 {
            return Step::Done(0);
        }
        if s.kind.connected() && !matches!(s.state, State::Connected(_)) {
            return Step::Done(-ENOTCONN);
        }
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        s.wait(id);
        return Step::Block;
    }
    let mut copied = 0usize;
    if s.kind.messages() {
        let packet = if peek { s.inbox.front().map(|p| (p.data.clone(), p.from.clone())) } else { None };
        let (data, from, fds) = match packet {
            Some((data, from)) => (data, from, Vec::new()),
            None => {
                let p = s.inbox.pop_front().expect("not empty");
                s.inbox_bytes -= p.data.len();
                (p.data, p.from, p.fds)
            }
        };
        copied = scatter(buffers, &data);
        got.truncated = data.len() > copied;
        got.from = from;
        got.fds = fds;
        s.changed();
        // MSG_TRUNC: the message's whole length, even if it did not fit, as Linux says it.
        return Step::Done(if flags & MSG_TRUNC as u64 != 0 { data.len() } else { copied } as i64);
    }
    // A stream: from packet to packet, but never past one that brings descriptors once
    // something is read (they go with the bytes they came with, as on Linux).
    let mut first = true;
    let mut i = 0;
    while copied < room as usize && i < s.inbox.len() {
        if !first && !s.inbox[i].fds.is_empty() {
            break;
        }
        let packet = &s.inbox[i];
        let left = &packet.data[packet.at..];
        let n = scatter_from(buffers, copied, left);
        if first {
            got.from = packet.from.clone();
        }
        copied += n;
        if peek {
            i += 1;
        } else {
            let packet = &mut s.inbox[i];
            if first {
                got.fds = core::mem::take(&mut packet.fds);
            }
            packet.at += n;
            if packet.at == packet.data.len() {
                s.inbox.pop_front();
            }
            s.inbox_bytes -= n;
        }
        first = false;
    }
    s.changed();
    Step::Done(copied as i64)
}

/// Copies `data` into `buffers`: how much fitted.
fn scatter(buffers: &[(u64, u64)], data: &[u8]) -> usize {
    scatter_from(buffers, 0, data)
}

/// Copies `data` into `buffers` from byte `skip` of them on: how much fitted.
fn scatter_from(buffers: &[(u64, u64)], skip: usize, data: &[u8]) -> usize {
    let mut done = 0;
    let mut skip = skip as u64;
    for &(at, len) in buffers {
        if done == data.len() {
            break;
        }
        if skip >= len {
            skip -= len;
            continue;
        }
        let k = ((len - skip) as usize).min(data.len() - done);
        copy_to_user(at + skip, &data[done..done + k]);
        done += k;
        skip = 0;
    }
    done
}

/// A msghdr of the task's (sendmsg, recvmsg): its name, its iovecs, its control data.
pub struct Header {
    pub name: u64,
    pub name_len: u64,
    pub iov: u64,
    pub iov_len: u64,
    pub control: u64,
    pub control_len: u64,
}

pub fn header(at: u64) -> Result<Header, i64> {
    let mut h = [0u8; 56];
    if !copy_from_user(at, &mut h) {
        return Err(-EFAULT);
    }
    let w = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
    Ok(Header {
        name: w(0),
        name_len: u32::from_le_bytes(h[8..12].try_into().unwrap()) as u64,
        iov: w(16),
        iov_len: w(24),
        control: w(32),
        control_len: w(40),
    })
}

/// The descriptors a sendmsg's control data passes (SCM_RIGHTS), as the open files they are.
pub fn rights(p: &Task, h: &Header) -> Result<Vec<Rc<Open>>, i64> {
    let mut fds = Vec::new();
    if h.control == 0 || h.control_len == 0 {
        return Ok(fds);
    }
    if h.control_len > 4096 {
        return Err(-EINVAL);
    }
    let mut c = vec![0u8; h.control_len as usize];
    if !copy_from_user(h.control, &mut c) {
        return Err(-EFAULT);
    }
    let mut at = 0;
    while at + 16 <= c.len() {
        let len = u64::from_le_bytes(c[at..at + 8].try_into().unwrap()) as usize;
        let level = i32::from_le_bytes(c[at + 8..at + 12].try_into().unwrap()) as u64;
        let kind = i32::from_le_bytes(c[at + 12..at + 16].try_into().unwrap());
        if len < 16 || at + len > c.len() {
            return Err(-EINVAL);
        }
        if level == SOL_SOCKET && kind == SCM_RIGHTS {
            for k in (at + 16..at + len).step_by(4) {
                if k + 4 > at + len {
                    break;
                }
                let fd = i32::from_le_bytes(c[k..k + 4].try_into().unwrap());
                fds.push(p.file(fd as u64).ok_or(-EBADF)?);
                if fds.len() > MAX_FDS {
                    return Err(-EINVAL);
                }
            }
        }
        at += len.div_ceil(8) * 8;
    }
    Ok(fds)
}

/// After a recvmsg: the sender's name, the descriptors that came (as new descriptors of the
/// task, in one SCM_RIGHTS message if the control data has room; dropped and MSG_CTRUNC if
/// not), and msg_flags.
pub fn finish_recvmsg(p: &mut Task, at: u64, h: &Header, got: Got, flags: u64) -> Result<(), i64> {
    let mut msg_flags = if got.truncated { MSG_TRUNC } else { 0 };
    if got.inet {
        copy_to_user(at + 8, &0u32.to_le_bytes());
    } else if h.name != 0 {
        let mut a = vec![AF_UNIX as u8, 0];
        if let Some(name) = &got.from {
            a.push(0);
            a.extend_from_slice(name);
        }
        let n = (h.name_len as usize).min(a.len());
        copy_to_user(h.name, &a[..n]);
        copy_to_user(at + 8, &(a.len() as u32).to_le_bytes());
    }
    let mut control_used = 0u64;
    if !got.fds.is_empty() {
        let need = 16 + 4 * got.fds.len() as u64;
        let fits = ((h.control_len.saturating_sub(16)) / 4) as usize;
        let taking = got.fds.len().min(fits);
        if taking < got.fds.len() {
            msg_flags |= MSG_CTRUNC;
        }
        if taking > 0 {
            let mut c = Vec::with_capacity(need as usize);
            c.extend_from_slice(&(16 + 4 * taking as u64).to_le_bytes());
            c.extend_from_slice(&(SOL_SOCKET as i32).to_le_bytes());
            c.extend_from_slice(&SCM_RIGHTS.to_le_bytes());
            for open in got.fds.into_iter().take(taking) {
                let fd = p.free_fd(0).ok_or(-EMFILE)?;
                p.put(fd, Fd { open, cloexec: flags & MSG_CMSG_CLOEXEC != 0 });
                c.extend_from_slice(&(fd as i32).to_le_bytes());
            }
            copy_to_user(h.control, &c);
            control_used = (c.len() as u64).div_ceil(8) * 8;
            control_used = control_used.min(h.control_len);
        }
    }
    copy_to_user(at + 40, &control_used.to_le_bytes());
    copy_to_user(at + 48, &msg_flags.to_le_bytes());
    Ok(())
}

/// A name from a sendto's or sendmsg's address, if it gives one.
pub fn destination(at: u64, len: u64) -> Result<Option<Vec<u8>>, i64> {
    if at == 0 || len == 0 {
        return Ok(None);
    }
    // Hito N13: an address of 127.0.0.1 on a connected stream: taken no notice of, as TCP does.
    let mut family = [0u8; 2];
    if len >= 2 && copy_from_user(at, &mut family) && u16::from_le_bytes(family) as u64 == AF_INET {
        return Ok(None);
    }
    match address(at, len) {
        Ok(Name::Abstract(name)) => Ok(Some(name)),
        Ok(Name::Path(_)) => Err(-ENOENT), // a datagram to a path: not yet
        Ok(Name::Unnamed) => Err(-EINVAL),
        Err(e) => Err(e),
    }
}
