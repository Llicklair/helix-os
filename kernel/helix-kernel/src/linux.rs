//! The Linux personality (docs/nucleo.md, hito N4). A task that runs a program built for
//! Linux makes Linux's system calls: the same `syscall` instruction, Linux's x86_64
//! numbers and its registers, and the kernel answers them with its own means. Written from
//! what is published (the manual pages, the System V ABI for x86_64) and checked against
//! Linux itself, byte for byte (kernel/run.sh).
//!
//! What a static program's C library needs is here: memory (brk, mmap, munmap, mprotect),
//! its thread pointer (arch_prctl), standard input, output and error, the time, exit.
//! Any other call is ENOSYS, told the first time each program asks for it.
//!
//! Files (hito N5): the files are the disk's, and the file server's (storage.rs); since hito
//! N6 the disk is the root, and before it starts nothing is there (ENOENT). openat, read,
//! pread64, lseek, fstat, newfstatat, getdents64 and close go to the server as requests, and
//! the task waits for the answer: it makes the same call again when woken, and finds the
//! answer there. Either way, the law is looked at first, here, and what it forbids is EACCES.
//!
//! Hito N9: writing. The disk is still read-only; what is written goes to the file server's
//! writable layer over it (docs/helixfs.md): creating, writing, truncating, renaming and
//! removing files, folders, symbolic links (paths follow them, in the server) and the names
//! of AF_UNIX sockets. Each process has its working directory and its umask. A shared
//! mapping of a file of the layer maps the server's very pages.
//!
//! mmap of a file (hito N6, what the glibc loader needs), from the pages the kernel keeps
//! (storage.rs, mejora 6): the server fills each page once. A read-only mapping maps the
//! kept pages themselves, shared by every task and never written; a writable one is a copy.
//! Past the end of the file, fresh zero pages.
//!
//! Processes (hito N7): fork, execve and wait4 (processes.rs), pipes (pipes.rs), dup, and
//! signals that are delivered (signals.rs). A descriptor is an open file, shared by the
//! descriptors dup makes and by the processes fork makes, with its position, as on Linux;
//! it closes when the last of them closes it. And /dev/null, the personality's own.
//!
//! Coming from Linux gives a program nothing a Hélix task does not have: its memory is
//! never writable and executable at once (W^X), and the law and the immune system see it
//! as any other task. Hito N9: a program on a fixed list may have its pages alternate,
//! writable or executable but never both (`alternate`).

use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell, UnsafeCell};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU64, Ordering};

use helix_immune::Abi;
use helix_immune::syscalls::name as call_name;

use crate::arch::Global;
use crate::inotify_logic::Change;
use crate::memory::{self, BORROWED, NO_EXECUTE, PAGE, USER, USER_END, WRITABLE};
use crate::pipes::Pipe;
use crate::sched::{self, Ending, Personality};
use crate::seal;
use crate::signals::{self, Actions, Info, Mask, SI_USER, SIGPIPE};
use crate::sockets::{self, Extra, Got, Socket};
use crate::storage::protocol::{
    Attributes, LAYER_INODES, NO_FOLLOW, Request, SLOT_DATA, TO_CONNECT, UTIME_NOW, UTIME_OMIT, VOLUME_INODES, op,
};
use crate::storage::{self, NotSent, Pages};
use crate::syscall::{copy_from_user, copy_to_user, copy_user};
use crate::task::STACK_TOP;
use crate::trap::{TICKS, TrapFrame};
use crate::{immune, input, processes, screen};

/// The user and group every Linux program the kernel starts is (U1: `users::HELIX`). Hélix has
/// no root.
pub const UID: u64 = crate::users::HELIX as u64;

/// The stack grows on its own (a fault below it maps another page) down to this, 8 MiB as
/// on Linux; the page under it is never mapped.
pub const STACK_LOWEST: u64 = STACK_TOP - (8 << 20);
pub const STACK_GUARD: u64 = STACK_LOWEST - memory::PAGE;
/// mmap gives out addresses downwards from here.
const MMAP_TOP: u64 = 0x7f00_0000_0000;
/// The most the program break can grow.
const BRK_MAX: u64 = 256 << 20;
/// What a program may write to its standard output or error and the kernel keeps.
const OUTPUT_MAX: usize = 1 << 20;
/// Nanoseconds a timer tick lasts (apic.rs: 0x8000 · 16 counts of QEMU's 1 GHz clock).
pub(crate) const NS_PER_TICK: u64 = 524_288;

/// What a Linux program's standard output or error gathers, for whoever started it (at most
/// OUTPUT_MAX bytes): shared by every process that writes there.
pub type Sink = RefCell<Vec<u8>>;

/// An open file, Linux's "open file description" (hito N7): shared by the descriptors dup
/// makes and by the processes fork makes, with where it is. It closes when the last of
/// them lets it go.
pub struct Open {
    pub(crate) what: What,
    /// O_NONBLOCK, as pipe2 or fcntl left it.
    pub(crate) nonblocking: Cell<bool>,
}

pub(crate) enum What {
    /// The standard input the kernel gave the program, and how much has been read.
    Input(RefCell<(Vec<u8>, usize)>),
    /// Its standard output or error.
    Output(Rc<Sink>),
    /// A file or folder of the disk: the file server's handle, its path, and the inode and
    /// size the server gave when it was opened; and how it was opened (O_RDONLY, O_WRONLY or
    /// O_RDWR, hito N9).
    Disk {
        handle: u64,
        path: Vec<u8>,
        directory: bool,
        inode: u64,
        size: u64,
        access: u64,
    },
    /// The end of a pipe it reads, or writes (pipes.rs).
    Reads(Rc<RefCell<Pipe>>),
    Writes(Rc<RefCell<Pipe>>),
    /// /dev/null, opened with these access flags (O_RDONLY, O_WRONLY or O_RDWR).
    Null(u64),
    /// An AF_UNIX socket (sockets.rs, hito N8).
    Socket(Rc<RefCell<Socket>>),
    /// /dev/fb0: the framebuffer the firmware left (hito N12, screen.rs).
    Framebuffer,
    /// /dev/input/eventN: a keyboard's or a mouse's events, as Linux's evdev (input.rs).
    Event(usize),
    /// /dev/snd/pcmC0D0p: ALSA's device to play sound (sound.rs, ampliacion.md D4).
    /// G2: and /dev/snd/pcmC0D0c, to record: its direction (sound::PLAYBACK, sound::CAPTURE).
    Sound(usize),
    /// /dev/helix/proposals (person.rs, ampliacion.md P1): what reading it gives (every
    /// proposal when it was opened, or the last one this descriptor made), and how much was read.
    Proposals(RefCell<(Vec<u8>, usize)>),
    /// U1: /dev/helix/login, where a process asks to become a user (login.rs).
    Login,
    /// ampliacion.md, U2: /dev/helix/passwd, where a process changes its own password
    /// (accounts.rs).
    Passwd,
    /// N14.2: /dev/helix/first, where the greeter makes the first person (accounts.rs).
    First,
    /// ampliacion.md, R1: a netlink socket of NETLINK_ROUTE (netif.rs).
    Netlink(Rc<RefCell<crate::netif::Netlink>>),
    /// Y1: a pseudo-terminal's master (/dev/ptmx) and its slave (/dev/pts/N, /dev/tty; tty.rs).
    PtyMaster(Rc<RefCell<crate::tty::Pty>>),
    PtySlave(Rc<RefCell<crate::tty::Pty>>),
    /// /dev/urandom and /dev/random (hito N13): what getrandom gives.
    Random,
    /// An eventfd, and a timerfd (timers.rs, hito N13).
    Counter(Rc<RefCell<crate::timers::Counter>>),
    Timer(Rc<RefCell<crate::timers::Timer>>),
    /// A file of /proc, made by the personality when it was opened (procfs.rs, hito N13): its
    /// bytes, and how much has been read; or a folder of it: its entries (name, and d_type), and
    /// how many have been read. A file keeps the path it was made from: an lseek back to its start
    /// makes it again, as Linux's seq_file does (WebKit's memory monitor rereads /proc/meminfo so).
    Made(RefCell<(Vec<u8>, usize)>, Vec<u8>),
    MadeFolder(RefCell<(Vec<(Vec<u8>, u8)>, usize)>),
    /// Hito N15: an epoll instance (epoll_create), the fds it watches and with what.
    Epoll(RefCell<Epoll>),
    /// ampliacion.md, I1: a disk whole, the system's image or the loader, for the installer the
    /// person approved (disks.rs).
    Raw(crate::disks::Raw),
    /// I2: an inotify instance (inotify.rs).
    Inotify(Rc<RefCell<crate::inotify::Inotify>>),
    /// P2: a pidfd, for the process of this number (pidfd.rs).
    Pidfd(u64),
    /// F2: a named pipe opened to read and write: both ends of its pipe (fifo.rs).
    Fifo(Rc<RefCell<Pipe>>),
}

/// Hito N15: what an epoll instance watches. Level-triggered: epoll_wait reports whatever is
/// ready each time, as poll does; EPOLLET is accepted but treated as level. One interest per fd.
pub(crate) struct Epoll {
    pub(crate) interest: Vec<EpollItem>,
}

pub(crate) struct EpollItem {
    pub(crate) fd: u64,
    /// The events asked for (EPOLLIN, EPOLLOUT, ...), ET and ONESHOT bits kept as given.
    pub(crate) events: u32,
    /// The opaque value epoll_wait hands back with a ready event.
    pub(crate) data: u64,
}

impl Open {
    pub(crate) fn new(what: What) -> Rc<Open> {
        Rc::new(Open { what, nonblocking: Cell::new(false) })
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        match &self.what {
            What::Disk { handle, path, directory, access, .. } => {
                // I2: IN_CLOSE_WRITE for what was opened to write, IN_CLOSE_NOWRITE otherwise.
                if crate::inotify::watched() {
                    let (folder, wrote) = (*directory, *access != 0);
                    crate::inotify::changed(Change::Closed { path, folder, wrote });
                }
                storage::close_handle(*handle)
            }
            What::Reads(pipe) => pipe.borrow_mut().close_reader(),
            What::Writes(pipe) => pipe.borrow_mut().close_writer(),
            What::Fifo(pipe) => {
                let mut pipe = pipe.borrow_mut();
                pipe.close_reader();
                pipe.close_writer();
            }
            What::Sound(dir) => crate::sound::close(*dir),
            What::PtyMaster(t) => crate::tty::close_master(t),
            What::PtySlave(t) => crate::tty::close_slave(t),
            _ => {}
        }
    }
}

/// A file descriptor: its open file, and whether execve closes it (O_CLOEXEC).
#[derive(Clone)]
pub(crate) struct Fd {
    pub(crate) open: Rc<Open>,
    pub(crate) cloexec: bool,
}

/// What a Linux process has (hito N8: shared by its threads, each one a task of its own):
/// its memory, its descriptors, its signals' actions, its parent. It owns its address space,
/// which goes when the process does: when its last thread is freed.
pub struct Process {
    /// What it wrote to its standard output and error, once it is freed: what the outputs
    /// it was started with gathered (those of a process fork made are its parent's).
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    sinks: Option<(Rc<Sink>, Rc<Sink>)>,
    /// The program break: where it starts (the page after the program) and where it is.
    brk_start: u64,
    brk: u64,
    /// What mmap gave out and has not been taken back (start, end, protection), and where it
    /// goes next. Anonymous memory gets its pages when they are first touched (hito N8).
    regions: Vec<(u64, u64, u64)>,
    mmap_next: u64,
    /// The lowest page of its first thread's stack mapped so far.
    stack_low: u64,
    /// Its file descriptors, by number; `None` is a closed one.
    fds: Vec<Option<Fd>>,
    /// Hito N7: its parent (0: the kernel started it; processes::ORPHAN: it ended), the
    /// signal it sends its parent when it ends, and its signals' actions.
    pub parent: u64,
    pub exit_signal: u8,
    pub actions: Actions,
    /// Hito N8: its number (getpid), its first thread's; its address space; and how it ended
    /// (exit_group or a signal, for all its threads), or how its first thread did.
    pub pid: u64,
    pub root: u64,
    pub status: Option<Ending>,
    pub first_ended: Option<Ending>,
    /// Hito N9: its working directory (absolute, no trailing slash but for "/"), and the path
    /// of the program it runs (/proc/self/exe; empty for a boot file's).
    pub cwd: Vec<u8>,
    pub exe: Vec<u8>,
    /// Hito N13: its arguments, each with its ending 0 (/proc/<pid>/cmdline).
    pub cmdline: Vec<u8>,
    /// Hito N9: the permissions files and folders it makes do not get (umask).
    pub umask: u64,
    /// Hito N9: a child of clone with CLONE_VM | CLONE_VFORK runs in its parent's memory, which
    /// is not its own to free (`borrowed_root`), until it runs another program or ends; its
    /// parent's thread waits until then (`vfork_parent`).
    pub borrowed_root: bool,
    pub vfork_parent: Option<u64>,
    /// Mejora 10: what its profiles let it do (none: everything), kept through fork, clone and
    /// execve; only a program with a profile of its own adds to it.
    pub confinement: Option<Rc<crate::profiles::Confinement>>,
    /// G1 (docs/ampliacion.md): its process group and its session (0 until it has its pid: then
    /// both are it, for one the kernel started); whether it has run execve (setpgid on it, from
    /// its parent, gives EACCES then); and whether it is stopped.
    pub pgid: u64,
    pub sid: u64,
    pub execed: bool,
    pub stop: StopState,
    /// U1 (docs/ampliacion.md): who it is, as Linux's credentials: kept through fork and
    /// execve; only the kernel makes it another user (login.rs).
    pub creds: crate::users::Credentials,
    /// C2: the CPU's time it has had, and its children's.
    pub cpu: Cpu,
    /// C3: its execution domain (personality(2)): kept and told, changing nothing here.
    pub personality: u32,
}

/// C2 (docs/ampliacion.md): a process's CPU time, in timer ticks (`sched::tick` counts them, as
/// Linux's tick accounting does): in ring 3 and in the kernel, of all its threads, the ended ones
/// too; and of the children it reaped, with their own reaped children (wait4). The most memory
/// it was seen to have (getrusage's ru_maxrss), and its children's, in KiB.
#[derive(Clone, Copy, Default)]
pub struct Cpu {
    pub user: u64,
    pub system: u64,
    pub children_user: u64,
    pub children_system: u64,
    pub max_kib: u64,
    pub children_max_kib: u64,
}

/// G1: a process stopped by a signal, and what its parent's wait4 has not seen yet: that it
/// stopped (WUNTRACED), or that it went on (WCONTINUED).
#[derive(Clone, Copy, Default)]
pub struct StopState {
    pub stopped: Option<u8>,
    pub unseen_stop: bool,
    pub unseen_continue: bool,
}

/// In /proc/<pid>/maps (procfs.rs): the program break's part.
pub(crate) const BREAK: u64 = 1 << 34;

impl Process {
    /// Hito N13: its memory, as /proc/<pid>/maps says it: what mmap gave, the program break
    /// (BREAK) and its first thread's stack, each (start, end, protection), in order. The
    /// program's own segments are not in it.
    pub(crate) fn memory_map(&self) -> Vec<(u64, u64, u64)> {
        let mut map: Vec<(u64, u64, u64)> = self.regions.iter().map(|&(s, e, prot)| (s, e, prot & 7)).collect();
        let brk_end = self.brk.div_ceil(PAGE) * PAGE;
        if brk_end > self.brk_start {
            map.push((self.brk_start, brk_end, PROT_READ | PROT_WRITE | BREAK));
        }
        map.push((self.stack_low, crate::task::STACK_TOP, PROT_READ | PROT_WRITE));
        map.sort_unstable_by_key(|&(s, _, _)| s);
        map
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.root != 0 && !self.borrowed_root {
            memory::destroy_address_space(self.root);
        }
    }
}

/// What a Linux task has besides what every task has: one thread of a process (hito N8).
/// Its process's fields are its own to use (`Deref`): only one thread runs at a time, and
/// none is ever in the middle of a call when another runs.
pub struct Task {
    process: Rc<UnsafeCell<Process>>,
    /// The transfer slot of the file request it waits for (storage.rs).
    waiting: Option<u8>,
    /// Hito N15: the transfer slot of the network request it waits for (net.rs).
    pub(crate) net_slot: Option<u8>,
    /// Hito N15: how many messages of a sendmmsg have gone, so a call that waits and is made
    /// again does not send them twice.
    pub(crate) mmsg_done: u32,
    /// The file mapping the server is filling for it (`map_file`).
    filling: Option<Fill>,
    /// How much of the pipe or socket write it waits in went so far.
    written: u64,
    /// How much of the read or write of a file of the disk it is in went so far (hito N10:
    /// one request carries 64 KiB, and a file's read or write is whole, as on Linux).
    disk_done: u64,
    /// The tick its sleep ends at (nanosleep).
    sleep_until: Option<u64>,
    /// The tick the poll it waits in gives up at, if it waits.
    poll_until: Option<Option<u64>>,
    /// It waits for the keeper to load the program of its execve (processes.rs), and which.
    pub execing: bool,
    pub exec_path: Vec<u8>,
    /// The child of its clone with CLONE_VFORK, while it waits for it (hito N9).
    pub vfork_child: Option<u64>,
    /// Its signal mask, and what is pending for it alone.
    pub signals: Mask,
    /// Where its thread number is cleared, and whoever waits there woken, when it ends
    /// (CLONE_CHILD_CLEARTID, set_tid_address).
    pub clear_tid: u64,
    /// The futex it waits on (futex.rs).
    pub futex: Option<crate::futex::Waiting>,
    /// Hito N13: the name prctl(PR_SET_NAME) gave the thread (/proc's comm).
    pub thread_name: Option<Vec<u8>>,
    /// A1: the file (its inode) whose code the person approved, for the mmap this thread is
    /// making now.
    pub approved_map: Option<u64>,
    /// C2: this thread's CPU time, in timer ticks: (in ring 3, in the kernel).
    pub thread_cpu: (u64, u64),
    /// F2: the open of a named pipe it waits in, with its end held (fifo.rs).
    pub fifo_pending: Option<crate::fifo::Pending>,
    /// S3: the sendfile, splice, tee or copy_file_range it is in the middle of (copy.rs).
    pub copying: Option<crate::copy::Copying>,
}

impl Deref for Task {
    type Target = Process;
    fn deref(&self) -> &Process {
        unsafe { &*self.process.get() }
    }
}

impl DerefMut for Task {
    fn deref_mut(&mut self) -> &mut Process {
        unsafe { &mut *self.process.get() }
    }
}

/// What a process wrote, for whoever started it (sched::wait_full).
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A file mapping waiting for its pages to be kept (hito N6, mejora 6): where it goes, how
/// big it is, and where it starts in the file.
#[derive(Clone, Copy)]
struct Fill {
    start: u64,
    size: u64,
    offset: u64,
}

/// Pages of files mapped so far: shared (the kept pages themselves) and copied (writable).
pub static FILE_PAGES_SHARED: AtomicU64 = AtomicU64::new(0);
pub static FILE_PAGES_COPIED: AtomicU64 = AtomicU64::new(0);

impl Task {
    /// The first thread of a new process, in the address space `root` (it is the process's
    /// from now on), with `stdin` as all of its standard input.
    pub fn new(stdin: Vec<u8>, program_end: u64, stack_low: u64, root: u64) -> Self {
        let (out, err) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(Vec::new())));
        let fd = |what| Some(Fd { open: Open::new(what), cloexec: false });
        let mut process = Process {
            stdout: Vec::new(),
            stderr: Vec::new(),
            fds: vec![
                fd(What::Input(RefCell::new((stdin, 0)))),
                fd(What::Output(out.clone())),
                fd(What::Output(err.clone())),
            ],
            sinks: Some((out, err)),
            brk_start: 0,
            brk: 0,
            regions: Vec::new(),
            mmap_next: MMAP_TOP,
            stack_low,
            parent: 0,
            exit_signal: 0,
            actions: Actions::new(),
            pid: 0,
            root,
            status: None,
            first_ended: None,
            cwd: b"/".to_vec(),
            exe: Vec::new(),
            cmdline: Vec::new(),
            umask: 0o022,
            borrowed_root: false,
            vfork_parent: None,
            confinement: None,
            pgid: 0,
            sid: 0,
            execed: false,
            stop: StopState::default(),
            creds: Default::default(),
            cpu: Cpu::default(),
            personality: 0,
        };
        process.start_image(program_end, stack_low);
        Task::of(Rc::new(UnsafeCell::new(process)), Mask::new())
    }

    fn of(process: Rc<UnsafeCell<Process>>, signals: Mask) -> Self {
        Task {
            process,
            waiting: None,
            net_slot: None,
            mmsg_done: 0,
            filling: None,
            written: 0,
            disk_done: 0,
            sleep_until: None,
            poll_until: None,
            execing: false,
            exec_path: Vec::new(),
            vfork_child: None,
            signals,
            clear_tid: 0,
            futex: None,
            thread_name: None,
            approved_map: None,
            thread_cpu: (0, 0),
            fifo_pending: None,
            copying: None,
        }
    }

    /// The first thread of the child fork makes of this one's process: a process of its own,
    /// in `root` (a copy of the memory), with its memory as it is, its open files (shared), its
    /// signals' actions (nothing pending), this thread's mask, and `parent`.
    pub fn forked(&self, parent: u64, root: u64) -> Task {
        let p: &Task = self;
        let process = Process {
            stdout: Vec::new(),
            stderr: Vec::new(),
            sinks: None,
            brk_start: p.brk_start,
            brk: p.brk,
            regions: p.regions.clone(),
            mmap_next: p.mmap_next,
            stack_low: p.stack_low,
            fds: p.fds.clone(),
            parent,
            exit_signal: 0,
            actions: p.actions.forked(),
            pid: 0,
            root,
            status: None,
            first_ended: None,
            cwd: p.cwd.clone(),
            exe: p.exe.clone(),
            cmdline: p.cmdline.clone(),
            umask: p.umask,
            borrowed_root: false,
            vfork_parent: None,
            confinement: p.confinement.clone(),
            pgid: p.pgid,
            sid: p.sid,
            execed: false,
            stop: StopState::default(),
            creds: p.creds,
            cpu: Cpu::default(),
            personality: p.personality,
        };
        Task::of(Rc::new(UnsafeCell::new(process)), self.signals.forked())
    }

    /// Another thread of this one's process (clone with CLONE_THREAD), with its mask and no
    /// alternate stack.
    pub fn thread(&self) -> Task {
        Task::of(self.process.clone(), self.signals.for_thread())
    }

    /// C2: a tick of the CPU's time, to this thread and its process, in ring 3 (`user`) or in
    /// the kernel.
    pub fn charge(&mut self, user: bool) {
        if user {
            self.thread_cpu.0 += 1;
            self.cpu.user += 1;
        } else {
            self.thread_cpu.1 += 1;
            self.cpu.system += 1;
        }
    }

    /// C2: the most memory its process was seen with, in KiB, now looked at again.
    pub fn max_kib(&mut self) -> u64 {
        let now = if self.root == 0 { 0 } else { memory::resident_in(self.root, 0, USER_END).0 * (PAGE / 1024) };
        self.cpu.max_kib = self.cpu.max_kib.max(now);
        self.cpu.max_kib
    }
}

impl Process {
    /// Its memory as a new program starts with it (a start, or execve).
    pub fn start_image(&mut self, program_end: u64, stack_low: u64) {
        self.brk_start = program_end.div_ceil(PAGE) * PAGE;
        self.brk = self.brk_start;
        self.regions.clear();
        self.mmap_next = MMAP_TOP;
        self.stack_low = stack_low;
    }

    /// execve: the descriptors with O_CLOEXEC close.
    pub fn close_on_exec(&mut self) {
        for fd in self.fds.iter_mut() {
            if fd.as_ref().is_some_and(|f| f.cloexec) {
                *fd = None;
            }
        }
    }

    /// It ended: all it had open closes now.
    pub fn close_all(&mut self) {
        self.fds = Vec::new();
    }

    /// N21: what its standard output gathered so far, taken (the rescue shows it as it goes).
    pub fn take_stdout_so_far(&mut self) -> Vec<u8> {
        self.sinks.as_ref().map(|(out, _)| core::mem::take(&mut *out.borrow_mut())).unwrap_or_default()
    }

    /// It was freed: what its outputs gathered is taken.
    pub fn take_output(&mut self) {
        if let Some((out, err)) = self.sinks.take() {
            self.stdout = core::mem::take(&mut *out.borrow_mut());
            self.stderr = core::mem::take(&mut *err.borrow_mut());
        }
    }

    /// The open file of descriptor `fd`.
    pub(crate) fn file(&self, fd: u64) -> Option<Rc<Open>> {
        Some(self.fds.get(fd as usize)?.as_ref()?.open.clone())
    }

    pub(crate) fn what(&self, fd: u64) -> Option<&What> {
        Some(&self.fds.get(fd as usize)?.as_ref()?.open.what)
    }

    fn open(&self, fd: u64) -> bool {
        self.fds.get(fd as usize).is_some_and(Option::is_some)
    }

    /// The disk handle of `fd`, if it is a file or folder of the disk.
    fn disk(&self, fd: u64) -> Option<(u64, bool)> {
        match self.what(fd)? {
            What::Disk { handle, directory, .. } => Some((*handle, *directory)),
            _ => None,
        }
    }

    /// The lowest closed descriptor from `from`, below 1024 (RLIMIT_NOFILE).
    pub(crate) fn free_fd(&self, from: u64) -> Option<u64> {
        (from..1024).find(|&n| !self.open(n))
    }

    /// Descriptor `fd` is `entry` from now on (what it was closes).
    pub(crate) fn put(&mut self, fd: u64, entry: Fd) {
        if fd as usize >= self.fds.len() {
            self.fds.resize_with(fd as usize + 1, || None);
        }
        self.fds[fd as usize] = Some(entry);
    }

    /// Descriptor `fd` closes.
    pub(crate) fn close_fd(&mut self, fd: u64) {
        if let Some(slot) = self.fds.get_mut(fd as usize) {
            *slot = None;
        }
    }
}

// Linux's x86_64 system call numbers (arch/x86/entry/syscalls/syscall_64.tbl).
const READ: u64 = 0;
const WRITE: u64 = 1;
const OPEN: u64 = 2;
const CLOSE: u64 = 3;
const STAT: u64 = 4;
const FSTAT: u64 = 5;
const LSTAT: u64 = 6;
const POLL: u64 = 7;
const LSEEK: u64 = 8;
const MMAP: u64 = 9;
const MPROTECT: u64 = 10;
const MUNMAP: u64 = 11;
const BRK: u64 = 12;
const RT_SIGACTION: u64 = 13;
const RT_SIGPROCMASK: u64 = 14;
const RT_SIGRETURN: u64 = 15;
const IOCTL: u64 = 16;
const PREAD64: u64 = 17;
const READV: u64 = 19;
const WRITEV: u64 = 20;
const ACCESS: u64 = 21;
const PIPE: u64 = 22;
const SCHED_YIELD: u64 = 24;
const MADVISE: u64 = 28;
const DUP: u64 = 32;
const DUP2: u64 = 33;
const NANOSLEEP: u64 = 35;
const GETITIMER: u64 = 36;
const ALARM: u64 = 37;
const SETITIMER: u64 = 38;
const GETPID: u64 = 39;
const SOCKET: u64 = 41;
const CONNECT: u64 = 42;
const ACCEPT: u64 = 43;
const SENDTO: u64 = 44;
const RECVFROM: u64 = 45;
const SENDMSG: u64 = 46;
const RECVMSG: u64 = 47;
const SHUTDOWN: u64 = 48;
const BIND: u64 = 49;
const LISTEN: u64 = 50;
const GETSOCKNAME: u64 = 51;
const GETPEERNAME: u64 = 52;
const SOCKETPAIR: u64 = 53;
const SETSOCKOPT: u64 = 54;
const GETSOCKOPT: u64 = 55;
const CLONE: u64 = 56;
const FORK: u64 = 57;
const VFORK: u64 = 58;
const EXECVE: u64 = 59;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const KILL: u64 = 62;
const UNAME: u64 = 63;
const FCNTL: u64 = 72;
const GETCWD: u64 = 79;
const READLINK: u64 = 89;
const CHDIR: u64 = 80;
const FCHDIR: u64 = 81;
const GETTIMEOFDAY: u64 = 96;
const GETRLIMIT: u64 = 97;
const GETUID: u64 = 102;
const GETGID: u64 = 104;
const GETEUID: u64 = 107;
const GETEGID: u64 = 108;
const GETPPID: u64 = 110;
// E1: powering off and rebooting.
const REBOOT: u64 = 169;
// ampliacion.md, D8: ejecting a USB stick.
const UMOUNT2: u64 = 166;
// G1: process groups and sessions.
const SETPGID: u64 = 109;
const GETPGRP: u64 = 111;
const SETSID: u64 = 112;
const GETPGID: u64 = 121;
const GETSID: u64 = 124;
const RT_SIGPENDING: u64 = 127;
const RT_SIGSUSPEND: u64 = 130;
const SIGALTSTACK: u64 = 131;
const ARCH_PRCTL: u64 = 158;
const GETTID: u64 = 186;
const TKILL: u64 = 200;
const TIME: u64 = 201;
const FUTEX: u64 = 202;
const SCHED_SETAFFINITY: u64 = 203;
const SCHED_GETAFFINITY: u64 = 204;
const GETDENTS64: u64 = 217;
const SET_TID_ADDRESS: u64 = 218;
const CLOCK_GETTIME: u64 = 228;
const CLOCK_GETRES: u64 = 229;
const CLOCK_NANOSLEEP: u64 = 230;
const EXIT_GROUP: u64 = 231;
const TGKILL: u64 = 234;
const OPENAT: u64 = 257;
const NEWFSTATAT: u64 = 262;
const READLINKAT: u64 = 267;
const PPOLL: u64 = 271;
const FACCESSAT: u64 = 269;
const SET_ROBUST_LIST: u64 = 273;
const ACCEPT4: u64 = 288;
const DUP3: u64 = 292;
const PIPE2: u64 = 293;
const PRLIMIT64: u64 = 302;
const GETRANDOM: u64 = 318;
// Hito N12: shared memory for Wayland's buffers.
const MEMFD_CREATE: u64 = 319;
const FALLOCATE: u64 = 285;
const FACCESSAT2: u64 = 439;
// Hito N9: writing files, and the names of the tree.
const PWRITE64: u64 = 18;
const FSYNC: u64 = 74;
const FDATASYNC: u64 = 75;
const TRUNCATE: u64 = 76;
const FTRUNCATE: u64 = 77;
const RENAME: u64 = 82;
const MKDIR: u64 = 83;
const RMDIR: u64 = 84;
const CREAT: u64 = 85;
const UNLINK: u64 = 87;
const SYMLINK: u64 = 88;
const CHMOD: u64 = 90;
const FCHMOD: u64 = 91;
const UMASK: u64 = 95;
const MKDIRAT: u64 = 258;
const UNLINKAT: u64 = 263;
const RENAMEAT: u64 = 264;
const SYMLINKAT: u64 = 266;
const FCHMODAT: u64 = 268;
const UTIMENSAT: u64 = 280;
// C3 (docs/ampliacion.md): what was left of Linux's calls.
const PREADV: u64 = 295;
const PWRITEV: u64 = 296;
const PREADV2: u64 = 327;
const PWRITEV2: u64 = 328;
const GETCPU: u64 = 309;
const PERSONALITY: u64 = 135;
const SYNC_FILE_RANGE: u64 = 277;
const READAHEAD: u64 = 187;
const IOPRIO_SET: u64 = 251;
const IOPRIO_GET: u64 = 252;
const SCHED_SETATTR: u64 = 314;
const SCHED_GETATTR: u64 = 315;
const MEMBARRIER: u64 = 324;
const MBIND: u64 = 237;
const SET_MEMPOLICY: u64 = 238;
const GET_MEMPOLICY: u64 = 239;
const VHANGUP: u64 = 153;
const EPOLL_PWAIT2: u64 = 441;
const FCHMODAT2: u64 = 452;
// T3: the older ways to set a file's dates.
const UTIME: u64 = 132;
const UTIMES: u64 = 235;
const FUTIMESAT: u64 = 261;
const RENAMEAT2: u64 = 316;
// Hito N10: what Wine asks for besides.
const MINCORE: u64 = 27;
// Mejora 7: what is written is kept on the disk.
const SYNC: u64 = 162;
const SYNCFS: u64 = 306;
// Hito N13: what the desktop's programs ask for besides (WebKit, GTK, GLib, Python).
const CHOWN: u64 = 92;
const FCHOWN: u64 = 93;
const LCHOWN: u64 = 94;
const FLOCK: u64 = 73;
const SYSINFO: u64 = 99;
const GETRESUID: u64 = 118;
const GETRESGID: u64 = 120;
// U1: changing who a process is, by Linux's rules for who is not root.
const SETUID: u64 = 105;
const SETGID: u64 = 106;
const SETREUID: u64 = 113;
const SETREGID: u64 = 114;
const GETGROUPS: u64 = 115;
const SETGROUPS: u64 = 116;
const SETRESUID: u64 = 117;
const SETRESGID: u64 = 119;
const SETFSUID: u64 = 122;
const SETFSGID: u64 = 123;
const STATFS: u64 = 137;
const FSTATFS: u64 = 138;
const GETPRIORITY: u64 = 140;
const SETPRIORITY: u64 = 141;
const SCHED_SETPARAM: u64 = 142;
const SCHED_GETPARAM: u64 = 143;
const SCHED_SETSCHEDULER: u64 = 144;
const SCHED_GETSCHEDULER: u64 = 145;
const SCHED_GET_PRIORITY_MAX: u64 = 146;
const SCHED_GET_PRIORITY_MIN: u64 = 147;
const MLOCK: u64 = 149;
const MUNLOCK: u64 = 150;
const MLOCKALL: u64 = 151;
const MUNLOCKALL: u64 = 152;
const PRCTL: u64 = 157;
const FADVISE64: u64 = 221;
const FCHOWNAT: u64 = 260;
const TIMERFD_CREATE: u64 = 283;
const EVENTFD: u64 = 284;
const TIMERFD_SETTIME: u64 = 286;
const TIMERFD_GETTIME: u64 = 287;
const EVENTFD2: u64 = 290;
const MLOCK2: u64 = 325;
const STATX: u64 = 332;
const CLOSE_RANGE: u64 = 436;
// Hito N15: the network. epoll for sockets, pipes, files and the rest poll handles; sendmmsg
// (glibc's resolver) and recvmmsg.
const EPOLL_CREATE: u64 = 213;
const EPOLL_WAIT: u64 = 232;
const EPOLL_CTL: u64 = 233;
const EPOLL_PWAIT: u64 = 281;
const EPOLL_CREATE1: u64 = 291;
const RECVMMSG: u64 = 299;
const SENDMMSG: u64 = 307;
// W2 (docs/ampliacion.md): select and pselect6 with nothing to wait on, the way Wine sleeps; X1:
// with descriptors (xterm's loop; glibc's select is pselect6).
const SELECT: u64 = 23;
const PSELECT6: u64 = 270;
// C2 (docs/ampliacion.md): what programs asked for and got ENOSYS (the boots' logs): mremap (glibc's
// and musl's realloc), the CPU's time (Wine's times), extended attributes (Wine, WebKit,
// Python's shutil), capabilities (dbus-daemon) and file handles (Wine).
const MREMAP: u64 = 25;
const MSYNC: u64 = 26;
const GETRUSAGE: u64 = 98;
const TIMES: u64 = 100;
const CAPGET: u64 = 125;
const CAPSET: u64 = 126;
const SETXATTR: u64 = 188;
const LSETXATTR: u64 = 189;
const FSETXATTR: u64 = 190;
const GETXATTR: u64 = 191;
const LGETXATTR: u64 = 192;
const FGETXATTR: u64 = 193;
const LISTXATTR: u64 = 194;
const LLISTXATTR: u64 = 195;
const FLISTXATTR: u64 = 196;
const REMOVEXATTR: u64 = 197;
const LREMOVEXATTR: u64 = 198;
const FREMOVEXATTR: u64 = 199;
const NAME_TO_HANDLE_AT: u64 = 303;
const OPEN_BY_HANDLE_AT: u64 = 304;
// I2 (docs/ampliacion.md): inotify (GLib, dbus-daemon, WebKit).
const INOTIFY_INIT: u64 = 253;
const INOTIFY_ADD_WATCH: u64 = 254;
const INOTIFY_RM_WATCH: u64 = 255;
const INOTIFY_INIT1: u64 = 294;
// P2: waitid and pidfds (GLib, Python's asyncio).
const WAITID: u64 = 247;
const PIDFD_SEND_SIGNAL: u64 = 424;
const PIDFD_OPEN: u64 = 434;
// T2: POSIX's timers (alarms.rs).
const TIMER_CREATE: u64 = 222;
const TIMER_SETTIME: u64 = 223;
const TIMER_GETTIME: u64 = 224;
const TIMER_GETOVERRUN: u64 = 225;
const TIMER_DELETE: u64 = 226;
// F2: mknod (named pipes, sockets' names, empty files).
const MKNOD: u64 = 133;
const MKNODAT: u64 = 259;
// L2: hard links.
const LINK: u64 = 86;
const LINKAT: u64 = 265;
// S3: copies in the kernel (copy.rs).
const SENDFILE: u64 = 40;
const SPLICE: u64 = 275;
const TEE: u64 = 276;
const COPY_FILE_RANGE: u64 = 326;
// M2: System V shared memory (shm.rs).
const SHMGET: u64 = 29;
const SHMAT: u64 = 30;
const SHMCTL: u64 = 31;
const SHMDT: u64 = 67;

/// Every call the personality answers (published with hito N4.3; hito N7's at the end).
pub const IMPLEMENTED: &[u64] = &[
    GETITIMER,
    ALARM,
    SETITIMER,
    READ,
    WRITE,
    OPEN,
    CLOSE,
    STAT,
    FSTAT,
    LSTAT,
    POLL,
    LSEEK,
    MMAP,
    MPROTECT,
    MUNMAP,
    BRK,
    RT_SIGACTION,
    RT_SIGPROCMASK,
    IOCTL,
    PREAD64,
    READV,
    WRITEV,
    ACCESS,
    SCHED_YIELD,
    MADVISE,
    NANOSLEEP,
    GETPID,
    EXIT,
    UNAME,
    FCNTL,
    GETCWD,
    READLINK,
    GETTIMEOFDAY,
    GETRLIMIT,
    GETUID,
    GETGID,
    GETEUID,
    GETEGID,
    GETPPID,
    SIGALTSTACK,
    ARCH_PRCTL,
    GETTID,
    TIME,
    GETDENTS64,
    SET_TID_ADDRESS,
    CLOCK_GETTIME,
    CLOCK_GETRES,
    CLOCK_NANOSLEEP,
    EXIT_GROUP,
    OPENAT,
    NEWFSTATAT,
    READLINKAT,
    FACCESSAT,
    SET_ROBUST_LIST,
    PRLIMIT64,
    GETRANDOM,
    MEMFD_CREATE,
    FALLOCATE,
    FACCESSAT2,
    RT_SIGRETURN,
    PIPE,
    DUP,
    DUP2,
    CLONE,
    FORK,
    VFORK,
    EXECVE,
    WAIT4,
    KILL,
    RT_SIGPENDING,
    RT_SIGSUSPEND,
    TKILL,
    TGKILL,
    DUP3,
    PIPE2,
    FUTEX,
    SCHED_SETAFFINITY,
    SCHED_GETAFFINITY,
    SOCKET,
    CONNECT,
    ACCEPT,
    SENDTO,
    RECVFROM,
    SENDMSG,
    RECVMSG,
    SHUTDOWN,
    BIND,
    LISTEN,
    GETSOCKNAME,
    GETPEERNAME,
    SOCKETPAIR,
    SETSOCKOPT,
    GETSOCKOPT,
    PPOLL,
    ACCEPT4,
    PWRITE64,
    FSYNC,
    FDATASYNC,
    TRUNCATE,
    FTRUNCATE,
    RENAME,
    MKDIR,
    RMDIR,
    CREAT,
    UNLINK,
    SYMLINK,
    CHMOD,
    FCHMOD,
    UMASK,
    MKDIRAT,
    UNLINKAT,
    RENAMEAT,
    SYMLINKAT,
    FCHMODAT,
    UTIMENSAT,
    RENAMEAT2,
    MINCORE,
    SYNC,
    SYNCFS,
    CHOWN,
    FCHOWN,
    LCHOWN,
    FLOCK,
    SYSINFO,
    GETRESUID,
    GETRESGID,
    SETUID,
    SETGID,
    SETREUID,
    SETREGID,
    GETGROUPS,
    SETGROUPS,
    SETRESUID,
    SETRESGID,
    SETFSUID,
    SETFSGID,
    STATFS,
    FSTATFS,
    GETPRIORITY,
    SETPRIORITY,
    SCHED_SETPARAM,
    SCHED_GETPARAM,
    SCHED_SETSCHEDULER,
    SCHED_GETSCHEDULER,
    SCHED_GET_PRIORITY_MAX,
    SCHED_GET_PRIORITY_MIN,
    MLOCK,
    MUNLOCK,
    MLOCKALL,
    MUNLOCKALL,
    PRCTL,
    FADVISE64,
    FCHOWNAT,
    TIMERFD_CREATE,
    EVENTFD,
    TIMERFD_SETTIME,
    TIMERFD_GETTIME,
    EVENTFD2,
    MLOCK2,
    STATX,
    CLOSE_RANGE,
    // Hito N15: the network (sockets to an address that is not 127.0.0.1 go to the stack, net.rs).
    EPOLL_CREATE,
    EPOLL_CREATE1,
    EPOLL_CTL,
    EPOLL_WAIT,
    EPOLL_PWAIT,
    SENDMMSG,
    RECVMMSG,
    // E1: powering off and rebooting.
    REBOOT,
    // G1 (docs/ampliacion.md): process groups and sessions.
    SETPGID,
    GETPGRP,
    SETSID,
    GETPGID,
    GETSID,
    // W2: select and pselect6, to sleep; X1: on descriptors, too.
    SELECT,
    PSELECT6,
    // C2: memory, the CPU's time, extended attributes, capabilities and file handles.
    MREMAP,
    MSYNC,
    GETRUSAGE,
    TIMES,
    CAPGET,
    CAPSET,
    SETXATTR,
    LSETXATTR,
    FSETXATTR,
    GETXATTR,
    LGETXATTR,
    FGETXATTR,
    LISTXATTR,
    LLISTXATTR,
    FLISTXATTR,
    REMOVEXATTR,
    LREMOVEXATTR,
    FREMOVEXATTR,
    NAME_TO_HANDLE_AT,
    OPEN_BY_HANDLE_AT,
    // I2: inotify.
    INOTIFY_INIT,
    INOTIFY_ADD_WATCH,
    INOTIFY_RM_WATCH,
    INOTIFY_INIT1,
    // P2: waitid and pidfds.
    WAITID,
    PIDFD_SEND_SIGNAL,
    PIDFD_OPEN,
    // T2: POSIX's timers.
    TIMER_CREATE,
    TIMER_SETTIME,
    TIMER_GETTIME,
    TIMER_GETOVERRUN,
    TIMER_DELETE,
    // F2: mknod.
    MKNOD,
    MKNODAT,
    // L2: hard links.
    LINK,
    LINKAT,
    // T3: dates.
    UTIME,
    UTIMES,
    FUTIMESAT,
    // C3: what was left.
    PREADV,
    PWRITEV,
    PREADV2,
    PWRITEV2,
    GETCPU,
    PERSONALITY,
    SYNC_FILE_RANGE,
    READAHEAD,
    IOPRIO_SET,
    IOPRIO_GET,
    SCHED_SETATTR,
    SCHED_GETATTR,
    MEMBARRIER,
    MBIND,
    SET_MEMPOLICY,
    GET_MEMPOLICY,
    VHANGUP,
    EPOLL_PWAIT2,
    FCHMODAT2,
    // S3: copies in the kernel.
    SENDFILE,
    SPLICE,
    TEE,
    COPY_FILE_RANGE,
    // M2: System V shared memory.
    SHMGET,
    SHMAT,
    SHMCTL,
    SHMDT,
];

// Linux's error numbers, returned negated.
const ENOENT: i64 = 2;
const ESRCH: i64 = 3;
const EINTR: i64 = 4;
const EPERM: i64 = 1;
const EIO: i64 = 5;
const EBADF: i64 = 9;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EEXIST: i64 = 17;
const ENODEV: i64 = 19;
const ENOTDIR: i64 = 20;
const EISDIR: i64 = 21;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;
const ENOTTY: i64 = 25;
const EAGAIN: i64 = 11;
const EOPNOTSUPP: i64 = 95;
const ESPIPE: i64 = 29;
const EPIPE: i64 = 32;
const ERANGE: i64 = 34;
const ENAMETOOLONG: i64 = 36;
/// V1: a rename from the data volume to the system's, or back.
const EXDEV: i64 = 18;
const ENOSYS: i64 = 38;
const ENOTSOCK: i64 = 88;

/// The directory a path is taken from when it does not start with `/` and names no folder:
/// the task's own, `/`.
pub const AT_FDCWD: i32 = -100;
const AT_EMPTY_PATH: u64 = 0x1000;
const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
const AT_SYMLINK_FOLLOW: u64 = 0x400;
const AT_REMOVEDIR: u64 = 0x200;
const O_CREAT: u64 = 0o100;
const O_EXCL: u64 = 0o200;
const O_TRUNC: u64 = 0o1000;
const O_APPEND: u64 = 0o2000;
const O_NOFOLLOW: u64 = 0o400000;
const O_DIRECTORY: u64 = 0o200000;
const O_NONBLOCK: u64 = 0o4000;
const O_NOCTTY: u64 = 0o400;
const O_CLOEXEC: u64 = 0o2000000;
/// Linux's __O_TMPFILE (O_TMPFILE is it with O_DIRECTORY): a file with no name (hito N12).
const O_TMPFILE: u64 = 0o20000000;

/// Calls asked for that are not here: (program, number), each told once.
static MISSING: Global<BTreeSet<(&'static str, u64)>> = Global::new(BTreeSet::new());

/// The calls some program asked for and the personality does not have, by number.
pub fn missing() -> Vec<u64> {
    let mut numbers: Vec<u64> = unsafe { (*MISSING.get()).iter().map(|&(_, nr)| nr).collect() };
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// A call's name, as Linux calls it.
pub fn name_of(nr: u64) -> &'static str {
    u16::try_from(nr).ok().and_then(|nr| call_name(Abi::X86_64, nr)).unwrap_or("(not a Linux call)")
}

/// A call (or an operation of one) the personality does not have, for the running task.
pub fn not_here_now(nr: u64) -> i64 {
    not_here(sched::current_name(), nr)
}

/// The tick a timespec at `at` says: from now (relative), or since boot (`absolute`), or, of
/// CLOCK_REALTIME (`realtime`, hito N13), since 1970: the firmware's time at boot is taken off.
pub fn deadline(at: u64, absolute: bool, realtime: bool) -> Result<u64, i64> {
    let mut ts = [0u8; 16];
    if !copy_from_user(at, &mut ts) {
        return Err(-EFAULT);
    }
    let (s, n) = (u64::from_le_bytes(ts[..8].try_into().unwrap()), u64::from_le_bytes(ts[8..].try_into().unwrap()));
    if n >= 1_000_000_000 || (s as i64) < 0 {
        return Err(-EINVAL);
    }
    let mut ns = s.saturating_mul(1_000_000_000).saturating_add(n);
    if absolute && realtime {
        ns = ns.saturating_sub(realtime_base_ns());
    }
    let now = TICKS.load(Ordering::Relaxed);
    Ok(if absolute { ns.div_ceil(NS_PER_TICK) } else { now + ns.div_ceil(NS_PER_TICK) })
}

fn not_here(program: &'static str, nr: u64) -> i64 {
    if unsafe { (*MISSING.get()).insert((program, nr)) }
        && u16::try_from(nr).is_ok_and(|n| call_name(Abi::X86_64, n).is_some())
    {
        kprintln!("HELIX-KERNEL: linux: `{program}` asked for {} ({nr}), not in Hélix yet: ENOSYS", name_of(nr));
    }
    -ENOSYS
}

/// Whether Linux answers this call in the program's own memory, by its vDSO, without the program
/// entering the kernel: reading the clock (`time`, `gettimeofday`, and `clock_gettime` and
/// `clock_getres` of the clocks the vDSO serves; a process's or a thread's CPU time does enter).
/// Hélix has no vDSO, so here each of them is a call; but the immune system is not told of them
/// (docs/nucleo.md, N14, decided on 2026-12-10). What the engine learns and judges is then what a
/// sensor on Linux sees of the same program, and a call that only reads the clock says nothing of
/// what the program does. Told of them, the engine froze WebKitWebProcess for some seventy `time`
/// in a row: fontconfig, asked for a font that has a character (2026-12-07, N14.7's second boot).
#[inline(always)]
fn answered_without_the_kernel(nr: u64, a: u64) -> bool {
    // CLOCK_REALTIME, MONOTONIC, MONOTONIC_RAW, REALTIME_COARSE, MONOTONIC_COARSE, BOOTTIME and TAI.
    const VDSO_CLOCKS: u64 = 1 << 0 | 1 << 1 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 | 1 << 11;
    match nr {
        TIME | GETTIMEOFDAY => true,
        CLOCK_GETTIME | CLOCK_GETRES => a < 64 && VDSO_CLOCKS & (1 << a) != 0,
        _ => false,
    }
}

/// A system call of the running Linux task (from trap.rs). Interrupts are off (as for every
/// call).
#[inline(never)]
#[unsafe(link_section = ".text.hot.1")]
pub fn dispatch(frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (id, name) = sched::current_task();
    let nr = f.rax;
    if sched::count_syscall() && !answered_without_the_kernel(nr, f.rdi) {
        immune::syscall(id, name, nr, Personality::Linux);
    }
    let Some(p) = sched::linux_task() else { return sched::exit_current(255) };
    let (a, b) = (f.rdi, f.rsi);
    let result = match nr {
        // A call on files: done, or the task waits for the file server's answer (and makes
        // this same call again), tries again later (every transfer slot is in use), or waits
        // for a pipe, which a signal can cut short.
        READ | PREAD64 | READV | WRITE | WRITEV | OPEN | OPENAT | CLOSE | STAT | LSTAT | NEWFSTATAT | FSTAT
        | ACCESS | FACCESSAT | FACCESSAT2 | READLINK | READLINKAT | GETDENTS64 | LSEEK | MMAP | CHDIR | FCHDIR => {
            match files(p, id, name, nr, f) {
                Step::Done(result) => result,
                Step::Wait => return signals::wait(frame, false),
                Step::Retry => return signals::wait(frame, true),
                Step::Block => return signals::block(frame, true),
                Step::BlockUntil(tick) => return signals::block_until(frame, true, Some(tick)),
                Step::Wrote(n) => return written_so_far(p, frame, n),
            }
        }
        // Hito N15: the process's real-time timer (alarms.rs).
        ALARM => {
            let (left, _) = crate::alarms::set(p.pid, a.saturating_mul(1_000_000_000), 0);
            // Seconds left, rounded as Linux does; a timer that had any time left says 1 at least.
            if left == 0 { 0 } else { ((left + 500_000_000) / 1_000_000_000).max(1) as i64 }
        }
        GETITIMER => itimer_get(p.pid, a, b),
        SETITIMER => itimer_set(p.pid, a, b, f.rdx),
        GETPID => p.pid as i64,
        GETTID => id as i64,
        GETPPID if p.parent == processes::ORPHAN => 0,
        GETPPID => p.parent as i64,
        GETUID => p.creds.uid as i64,
        GETGID => p.creds.gid as i64,
        GETEUID => p.creds.euid as i64,
        GETEGID => p.creds.egid as i64,
        CLOCK_GETTIME => clock(a, b, false),
        _ => return other(p, id, name, nr, frame),
    };
    #[cfg(feature = "trace")]
    crate::trace::done(nr, f, result);
    f.rax = result as u64;
    // A signal it has to take, on its way back (signals.rs).
    if signals::ready(p) {
        return signals::deliver(frame);
    }
    frame
}

/// The calls that are not on the way of every one (`dispatch` has to stay small, as
/// syscall.rs's): out of line.
#[inline(never)]
fn other(p: &mut Task, id: u64, name: &'static str, nr: u64, frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    let result = match nr {
        POLL | PPOLL => return poll_wait(p, frame, nr),
        // X1: with descriptors to wait on (W2's select_sleep has the rest).
        SELECT | PSELECT6 if f.rdi != 0 && [f.rsi, f.rdx, f.r10].iter().any(|&set| set != 0) => {
            return select_wait(p, frame, nr);
        }
        PWRITE64 | CREAT | TRUNCATE | FTRUNCATE | FSYNC | FDATASYNC | RENAME | MKDIR | RMDIR | UNLINK | SYMLINK
        | CHMOD | FCHMOD | MKDIRAT | UNLINKAT | RENAMEAT | SYMLINKAT | FCHMODAT | UTIMENSAT | RENAMEAT2 | SYNC
        | SYNCFS | MEMFD_CREATE | FALLOCATE | STATX | STATFS | CHOWN | FCHOWN | LCHOWN | FCHOWNAT | SETXATTR
        | LSETXATTR | GETXATTR | LGETXATTR | LISTXATTR | LLISTXATTR | REMOVEXATTR | LREMOVEXATTR | MKNOD | MKNODAT
        | LINK | LINKAT | SENDFILE | SPLICE | TEE | COPY_FILE_RANGE | UTIME | UTIMES | FUTIMESAT | PREADV | PWRITEV
        | PREADV2 | PWRITEV2 | SYNC_FILE_RANGE | READAHEAD | FCHMODAT2 => {
            let step = files(p, id, name, nr, f);
            return finish(p, frame, step);
        }
        UMASK => {
            let old = p.umask;
            p.umask = a & 0o777;
            old as i64
        }
        SOCKET => sockets::socket(p, a, b, c),
        SOCKETPAIR => sockets::socketpair(p, a, b, c, d),
        BIND if matches!(p.what(a), Some(What::Netlink(_))) => match p.what(a) {
            Some(What::Netlink(nl)) => crate::netif::bind(p, &nl.clone(), b, c),
            _ => -EBADF,
        },
        BIND => {
            let step = sockets::bind(p, id, a, b, c);
            return finish(p, frame, step);
        }
        LISTEN => {
            let step = sockets::listen(p, id, a, b);
            return finish(p, frame, step);
        }
        CONNECT => {
            let step = sockets::connect(p, id, a, b, c);
            return finish(p, frame, step);
        }
        SHUTDOWN => {
            let step = sockets::shutdown(p, id, a, b);
            return finish(p, frame, step);
        }
        GETSOCKNAME if matches!(p.what(a), Some(What::Netlink(_))) => match p.what(a) {
            Some(What::Netlink(nl)) => crate::netif::name(p, &nl.clone(), b, c),
            _ => -EBADF,
        },
        GETSOCKNAME => {
            let step = sockets::name(p, id, a, b, c, false);
            return finish(p, frame, step);
        }
        GETPEERNAME => {
            let step = sockets::name(p, id, a, b, c, true);
            return finish(p, frame, step);
        }
        // R1: a netlink socket's options are taken, and change nothing.
        SETSOCKOPT | GETSOCKOPT if matches!(p.what(a), Some(What::Netlink(_))) => 0,
        SETSOCKOPT => sockets::setsockopt(p, a, b, c, d, f.r8),
        GETSOCKOPT => sockets::getsockopt(p, a, b, c, d, f.r8),
        ACCEPT | ACCEPT4 | SENDTO | RECVFROM | SENDMSG | RECVMSG => {
            let step = net(p, id, nr, f);
            return finish(p, frame, step);
        }
        SENDMMSG => {
            let step = sendmmsg(p, id, f);
            return finish(p, frame, step);
        }
        RECVMMSG => {
            let step = recvmmsg(p, id, f);
            return finish(p, frame, step);
        }
        EPOLL_CREATE | EPOLL_CREATE1 => epoll_create(p, nr, a),
        EPOLL_CTL => epoll_ctl(p, a, b, c, d),
        EPOLL_WAIT | EPOLL_PWAIT | EPOLL_PWAIT2 => return epoll_wait(p, frame, nr),
        IOCTL => match (p.file(a), b) {
            (None, _) => -EBADF,
            // FIONBIO: O_NONBLOCK, as fcntl's F_SETFL (hito N9: Rust's standard library sets it
            // so on the pipes of a program it runs).
            (Some(open), 0x5421) => {
                let mut on = [0u8; 4];
                if copy_from_user(c, &mut on) {
                    open.nonblocking.set(u32::from_le_bytes(on) != 0);
                    0
                } else {
                    -EFAULT
                }
            }
            // I2: FIONREAD of an inotify instance: the bytes of its events.
            (Some(open), 0x541b) if matches!(open.what, What::Inotify(_)) => match &open.what {
                What::Inotify(n) => {
                    if copy_to_user(c, &crate::inotify::queued(n).to_le_bytes()) {
                        0
                    } else {
                        -EFAULT
                    }
                }
                _ => -ENOTTY,
            },
            // FIOCLEX and FIONCLEX: FD_CLOEXEC, as fcntl's F_SETFD.
            (Some(_), 0x5451 | 0x5450) => {
                if let Some(fd) = p.fds[a as usize].as_mut() {
                    fd.cloexec = b == 0x5451;
                }
                0
            }
            // ampliacion.md, R1: the interfaces' ioctls, on any socket.
            (Some(open), _) if crate::netif::is_ifreq(b) && matches!(open.what, What::Socket(_) | What::Netlink(_)) => {
                crate::netif::ioctl(b, c)
            }
            // ampliacion.md, B1: the consoles' own calls, on /dev/fb0 (consoles.rs).
            (Some(open), crate::consoles::CLAIM..=crate::consoles::SHOW) if matches!(open.what, What::Framebuffer) => {
                crate::consoles::ioctl(p.pid, p.creds.euid, b, c)
            }
            // Hito N12: what the framebuffer is (FBIOGET_VSCREENINFO, FBIOGET_FSCREENINFO).
            (Some(open), 0x4600 | 0x4602) if matches!(open.what, What::Framebuffer) => {
                let copied = if b == 0x4600 {
                    copy_to_user(c, &screen::variable_info())
                } else {
                    copy_to_user(c, &screen::fixed_info())
                };
                if copied { 0 } else { -EFAULT }
            }
            // ampliacion.md, Y1: a pseudo-terminal's calls; TIOCGPTPEER opens the master's slave.
            (Some(open), _) if matches!(open.what, What::PtyMaster(_) | What::PtySlave(_)) => {
                let step = match &open.what {
                    What::PtyMaster(t) if b == 0x5441 => {
                        let number = t.borrow().number as usize;
                        match (p.free_fd(0), crate::tty::open_slave(p, number, c & O_NOCTTY != 0)) {
                            (None, _) => Step::Done(-EMFILE),
                            (_, Err(e)) => Step::Done(e),
                            (Some(fd), Ok(slave)) => {
                                let open = Open::new(What::PtySlave(slave));
                                open.nonblocking.set(c & O_NONBLOCK != 0);
                                p.put(fd, Fd { open, cloexec: c & O_CLOEXEC != 0 });
                                Step::Done(fd as i64)
                            }
                        }
                    }
                    What::PtyMaster(t) => crate::tty::ioctl(p, t, true, b, c),
                    What::PtySlave(t) => crate::tty::ioctl(p, t, false, b, c),
                    _ => Step::Done(-ENOTTY),
                };
                return finish(p, frame, step);
            }
            // ampliacion.md, D4: ALSA's calls, to play sound. They may wait (for the device, for
            // room in the buffer, for the end of a drain) and are made again.
            (Some(open), _) if matches!(open.what, What::Sound(_)) => {
                let dir = if let What::Sound(d) = open.what { d } else { crate::sound::PLAYBACK };
                let step = crate::sound::ioctl(dir, id, b, c, open.nonblocking.get(), p.written);
                if let Step::Done(_) = step {
                    p.written = 0;
                }
                return finish(p, frame, step);
            }
            // ampliacion.md, D5: what an input device is, as Linux's evdev says it.
            (Some(open), _) if matches!(open.what, What::Event(_)) => match &open.what {
                What::Event(n) => evdev_ioctl(*n, b, c),
                _ => -ENOTTY,
            },
            (Some(_), _) => -ENOTTY, // nothing here is a terminal
        },
        FCNTL => fcntl(p, a, b, c),
        DUP => dup(p, a, None, false),
        DUP2 => dup(p, a, Some(b), false),
        DUP3 if a == b || c & !O_CLOEXEC != 0 => -EINVAL,
        DUP3 => dup(p, a, Some(b), c & O_CLOEXEC != 0),
        PIPE => pipe(p, a, 0),
        PIPE2 => pipe(p, a, b),
        MPROTECT => mprotect(p, a, b, c),
        MINCORE => mincore(p, a, b, c),
        MUNMAP => munmap(p, a, b),
        MREMAP => mremap(p, a, b, c, d, f.r8),
        MSYNC => msync(p, a, b, c),
        // M2: System V shared memory.
        SHMGET => crate::shm::shmget(p, a, b, c),
        SHMAT => crate::shm::shmat(p, a, b, c),
        SHMDT => crate::shm::shmdt(p, a),
        SHMCTL => crate::shm::shmctl(p, a, b, c),
        // T2: POSIX's timers.
        TIMER_CREATE => crate::alarms::timer_create(p, a, b, c),
        TIMER_SETTIME => crate::alarms::timer_settime(p, a, b, c, d),
        TIMER_GETTIME => crate::alarms::timer_gettime(p, a, b),
        TIMER_GETOVERRUN => crate::alarms::timer_getoverrun(p, a),
        TIMER_DELETE => crate::alarms::timer_delete(p, a),
        // P2: waitid and pidfds.
        WAITID => return processes::waitid(frame),
        PIDFD_OPEN => crate::pidfd::open(p, a, b),
        PIDFD_SEND_SIGNAL => match crate::pidfd::target(p, a, c, d) {
            Ok(pid) => return signals::kill(frame, id, pid, b),
            Err(e) => e,
        },
        // C3: what was left of Linux's calls.
        GETCPU => {
            let cpu: u32 = crate::arch::without_interrupts(|| crate::smp::this().index);
            if (a != 0 && !copy_to_user(a, &cpu.to_le_bytes())) || (b != 0 && !copy_to_user(b, &0u32.to_le_bytes())) {
                -EFAULT
            } else {
                0
            }
        }
        PERSONALITY => {
            let old = p.personality;
            if a as u32 != u32::MAX {
                p.personality = a as u32;
            }
            old as i64
        }
        IOPRIO_GET | IOPRIO_SET if !(1..=3).contains(&a) => -EINVAL,
        // Every process is IOPRIO_CLASS_BE, level 4 (Linux's IOPRIO_DEFAULT); the scheduler has no
        // classes of input and output, so a class asked for is taken and changes nothing. RT
        // needs a capability nobody has.
        IOPRIO_GET => (2 << 13) | 4,
        IOPRIO_SET if c >> 13 > 3 || c & 0x1fff >= 8 => -EINVAL,
        IOPRIO_SET if c >> 13 == 1 => -EPERM,
        IOPRIO_SET => 0,
        SCHED_GETATTR => sched_getattr(p, a, b, c, d),
        SCHED_SETATTR => sched_setattr(p, a, b, c),
        MEMBARRIER => membarrier(p, a, b),
        GET_MEMPOLICY => get_mempolicy(a, b, c, f.r8),
        SET_MEMPOLICY if (a & !(0b111 << 13)) > 6 => -EINVAL,
        SET_MEMPOLICY => 0,
        MBIND if a % PAGE != 0 || (c & !(0b111 << 13)) > 6 => -EINVAL,
        MBIND => 0,        // one node: every policy keeps memory where it is
        VHANGUP => -EPERM, // CAP_SYS_TTY_CONFIG
        // I2: inotify.
        INOTIFY_INIT => crate::inotify::init(p, 0),
        INOTIFY_INIT1 => crate::inotify::init(p, a),
        INOTIFY_RM_WATCH => crate::inotify::rm_watch(p, a, b),
        INOTIFY_ADD_WATCH => {
            let step = crate::inotify::add_watch(p, id, a, b, c);
            return finish(p, frame, step);
        }
        // C2: the CPU's time, capabilities, extended attributes of an open file, file handles.
        TIMES => times(p, a),
        GETRUSAGE => getrusage(p, a, b),
        CAPGET => capget(p, a, b),
        CAPSET => capset(p, a, b),
        FSETXATTR | FGETXATTR | FLISTXATTR | FREMOVEXATTR if !p.open(a) => -EBADF,
        FSETXATTR | FGETXATTR | FLISTXATTR | FREMOVEXATTR => match xattr_name(nr, b, f.r8) {
            Ok(()) => no_xattrs(nr),
            Err(e) => e,
        },
        // No file system of Hélix gives handles (Linux's export operations): EOPNOTSUPP, as
        // Linux's vfat without them; and opening by one needs a capability nobody has.
        NAME_TO_HANDLE_AT if f.r8 & !(AT_SYMLINK_FOLLOW | AT_EMPTY_PATH) != 0 => -EINVAL,
        NAME_TO_HANDLE_AT => -EOPNOTSUPP,
        OPEN_BY_HANDLE_AT => -EPERM,
        BRK => brk(p, a),
        MADVISE => madvise(p, a, b, c),
        RT_SIGACTION => signals::action(p, a, b, c, d),
        RT_SIGPROCMASK => signals::mask(p, a, b, c, d),
        RT_SIGPENDING => signals::pending(p, a, b),
        RT_SIGSUSPEND => return signals::suspend(frame),
        RT_SIGRETURN => return signals::sigreturn(frame),
        KILL => return signals::kill(frame, id, a, b),
        REBOOT => reboot(p, a, b, c),
        // ampliacion.md, D8: ejecting a USB stick (media.rs); the call waits for it.
        UMOUNT2 => {
            let step = umount(p, id, a, b);
            return finish(p, frame, step);
        }
        // ampliacion.md, S2: only helix-time, once the person allowed it (clock.rs).
        crate::clock::CLOCK_SETTIME => crate::clock::settime(p, a, b),
        crate::clock::SETTIMEOFDAY => crate::clock::settimeofday(p, a, b),
        SETPGID => processes::setpgid(p, a, b),
        GETPGRP => p.pgid as i64,
        SETSID => processes::setsid(p),
        GETPGID => processes::group_of(p, a, false),
        GETSID => processes::group_of(p, a, true),
        TKILL => return signals::tgkill(frame, id, None, a, b),
        TGKILL => return signals::tgkill(frame, id, Some(a), b, c),
        CLONE | FORK | VFORK => match processes::fork(p, f, nr == CLONE) {
            // The parent of a CLONE_VFORK waits for its child (hito N9).
            processes::VFORK_WAIT => return signals::wait(frame, false),
            result => result,
        },
        EXECVE => return processes::execve(frame),
        WAIT4 => return processes::wait4(frame),
        SIGALTSTACK => signals::sigaltstack(p, f.rsp, a, b),
        UNAME => uname(a),
        GETCWD => {
            // The working directory and its ending 0; the length with it, as Linux's call.
            let mut cwd = p.cwd.clone();
            cwd.push(0);
            if (b as usize) < cwd.len() {
                -ERANGE
            } else if !copy_to_user(a, &cwd) {
                -EFAULT
            } else {
                cwd.len() as i64
            }
        }
        SET_TID_ADDRESS => {
            p.clear_tid = a;
            id as i64
        }
        SET_ROBUST_LIST => {
            if b == 24 {
                0
            } else {
                -EINVAL
            }
        }
        ARCH_PRCTL => arch_prctl(a, b),
        GETRLIMIT => limits(0, a, 0, b),
        PRLIMIT64 => limits(a, b, c, d),
        GETRANDOM => random(a, b),
        CLOCK_GETRES => clock(a, b, true),
        GETTIMEOFDAY => {
            let ns = realtime_ns();
            if a != 0 && !copy_to_user(a, &timespec(ns / 1_000_000_000, ns % 1_000_000_000 / 1000)) {
                -EFAULT
            } else {
                0
            }
        }
        TIME => {
            #[cfg(feature = "trace")]
            crate::trace::time_called(f);
            let seconds = realtime_ns() / 1_000_000_000;
            if a != 0 && !copy_to_user(a, &seconds.to_le_bytes()) { -EFAULT } else { seconds as i64 }
        }
        NANOSLEEP | CLOCK_NANOSLEEP => return nanosleep(p, frame),
        SELECT | PSELECT6 => return select_sleep(p, frame),
        SCHED_YIELD => {
            f.rax = 0;
            return sched::yield_now(frame);
        }
        EXIT => return processes::exit_thread(a & 0xff),
        EXIT_GROUP => return processes::exit_group(a & 0xff),
        FUTEX => return crate::futex::futex(frame),
        EVENTFD => crate::timers::eventfd(p, a, 0),
        EVENTFD2 => crate::timers::eventfd(p, a, b),
        TIMERFD_CREATE => crate::timers::timerfd_create(p, a, b),
        TIMERFD_SETTIME => crate::timers::timerfd_settime(p, a, b, c, d),
        TIMERFD_GETTIME => crate::timers::timerfd_gettime(p, a, b),
        SYSINFO => sysinfo(a),
        PRCTL => prctl(p, id, a, b),
        FSTATFS if p.open(a) => statfs(
            b,
            p.file(a).and_then(|o| match &o.what {
                What::Disk { path, .. } => Some((path.clone(), false)),
                _ => None,
            }),
        ),
        FSTATFS => -EBADF,
        CLOSE_RANGE => close_range(p, a, b, c),
        GETRESUID | GETRESGID => {
            let c3 = p.creds;
            let ids = if nr == GETRESUID { [c3.uid, c3.euid, c3.suid] } else { [c3.gid, c3.egid, c3.sgid] };
            let ok = [a, b, c].iter().zip(ids).all(|(&at, id)| copy_to_user(at, &id.to_le_bytes()));
            if ok { 0 } else { -EFAULT }
        }
        // U1: who it is, by Linux's rules for a process without CAP_SETUID or CAP_SETGID.
        SETUID => p.creds.setuid(a as u32),
        SETGID => p.creds.setgid(a as u32),
        SETREUID => p.creds.setreuid(a as u32, b as u32),
        SETREGID => p.creds.setregid(a as u32, b as u32),
        SETRESUID => p.creds.setresuid(a as u32, b as u32, c as u32),
        SETRESGID => p.creds.setresgid(a as u32, b as u32, c as u32),
        SETFSUID => p.creds.setfsuid(a as u32),
        SETFSGID => p.creds.setfsgid(a as u32),
        SETGROUPS => -EPERM,
        GETGROUPS => {
            let groups = p.creds.groups().to_vec();
            if a == 0 {
                groups.len() as i64
            } else if (a as usize) < groups.len() {
                -EINVAL
            } else {
                let bytes: Vec<u8> = groups.iter().flat_map(|g| g.to_le_bytes()).collect();
                if copy_to_user(b, &bytes) { groups.len() as i64 } else { -EFAULT }
            }
        }
        // Whole-file locks of flock, between the processes of one user on one machine: taken.
        FLOCK if p.open(a) => 0,
        FLOCK => -EBADF,
        // Memory is never swapped out here: locked already. And advice on a file is taken.
        MLOCK | MUNLOCK | MLOCKALL | MUNLOCKALL | MLOCK2 | FADVISE64 => 0,
        // The scheduler has one policy (SCHED_OTHER, with its batch and idle forms) and no
        // priorities: a real-time one is not for a program to take (EPERM, as for a user).
        GETPRIORITY => 20,
        SETPRIORITY | SCHED_SETPARAM | SCHED_GETSCHEDULER => 0,
        SCHED_SETSCHEDULER => match b & !0x4000_0000 {
            0 | 3 | 5 => 0,
            1 | 2 => -EPERM,
            _ => -EINVAL,
        },
        SCHED_GETPARAM => {
            if copy_to_user(b, &0u32.to_le_bytes()) {
                0
            } else {
                -EFAULT
            }
        }
        SCHED_GET_PRIORITY_MAX | SCHED_GET_PRIORITY_MIN => match a {
            1 | 2 if nr == SCHED_GET_PRIORITY_MAX => 99,
            1 | 2 => 1,
            0 | 3 | 5 => 0,
            _ => -EINVAL,
        },
        // Mejora 13, S4: the CPUs there are, one bit each in a long, and those a thread (0: the
        // caller) may run on, kept and respected (sched.rs). One that may not run where it is
        // leaves that CPU at its next entry to the kernel.
        SCHED_SETAFFINITY => {
            let mut bytes = [0u8; 8];
            let n = (b as usize).min(8);
            if n == 0 {
                -EINVAL
            } else if !copy_from_user(c, &mut bytes[..n]) {
                -EFAULT
            } else if sched::affinity(a).is_none() {
                -ESRCH
            } else if !sched::set_affinity(a, u64::from_le_bytes(bytes)) {
                -EINVAL // none of the CPUs there are
            } else {
                0
            }
        }
        SCHED_GETAFFINITY => match sched::affinity(a) {
            None => -ESRCH,
            Some(_) if b < 8 => -EINVAL,
            Some(mask) if copy_to_user(c, &mask.to_le_bytes()) => 8,
            Some(_) => -EFAULT,
        },
        _ => not_here(name, nr),
    };
    signals::done(frame, result)
}

/// ampliacion.md, D8: umount2 of /media/<name>, by its owner: the media thread ejects the stick,
/// and the call waits for it (EINVAL for anything else: nothing else is mounted).
#[inline(never)]
fn umount(p: &mut Task, id: u64, at: u64, flags: u64) -> Step {
    let name = match path(at) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let full = match absolute(p, AT_FDCWD as u64, &name) {
        Ok((full, _)) => full,
        Err(e) => return Step::Done(e),
    };
    match crate::media::umount(id, &full, p.creds.euid, flags) {
        Some(result) => Step::Done(result),
        None => Step::Block,
    }
}

/// A step of a call of `other` that may wait, done as `dispatch` does those of `files`.
#[inline(never)]
fn finish(p: &mut Task, frame: *mut TrapFrame, step: Step) -> *mut TrapFrame {
    match step {
        Step::Done(result) => signals::done(frame, result),
        Step::Wait => signals::wait(frame, false),
        Step::Retry => signals::wait(frame, true),
        Step::Block => signals::block(frame, true),
        Step::BlockUntil(tick) => signals::block_until(frame, true, Some(tick)),
        Step::Wrote(n) => written_so_far(p, frame, n),
    }
}

/// A pipe write that waits for room has written `n` bytes: a signal cuts it short with that
/// much, if it is something; otherwise it waits, as any.
#[inline(never)]
fn written_so_far(p: &mut Task, frame: *mut TrapFrame, n: u64) -> *mut TrapFrame {
    p.written = n;
    if n > 0 && signals::ready(p) {
        p.written = 0;
        return signals::done(frame, n as i64);
    }
    signals::block(frame, true)
}

/// E1 (docs/ampliacion.md): reboot(magic1, magic2, cmd): POWER_OFF, RESTART and HALT, for the
/// system's manager (helix-launch) and for a person, a process whose session has a terminal of
/// control (Hélix has no root: as Linux's CAP_SYS_BOOT, EPERM comes first); CAD_ON and CAD_OFF do
/// nothing. Before it goes, the kernel says which Linux processes are left.
#[inline(never)]
fn reboot(p: &Task, magic1: u64, magic2: u64, cmd: u64) -> i64 {
    if p.pid != crate::system::manager().0 && !crate::tty::has_control(p.sid) {
        return -EPERM;
    }
    if magic1 as u32 != 0xfee1_dead || ![672_274_793, 85_072_278, 369_367_448, 537_993_216].contains(&(magic2 as u32)) {
        return -EINVAL;
    }
    let order = cmd as u32;
    if matches!(order, 0x4321_fedc | 0x0123_4567 | 0xcdef_0123) {
        let mut left = Vec::new();
        sched::each_linux(|id, ended, t| {
            if !ended && id == t.pid {
                left.push(alloc::format!("{id} {}", sched::name_of(id).unwrap_or("?")));
            }
        });
        kprintln!("HELIX-KERNEL: power: asked by process {}; the Linux processes left: {}", p.pid, left.join(", "));
    }
    match order {
        0x4321_fedc => crate::power::power_off(),
        0x0123_4567 => crate::power::reboot(),
        0xcdef_0123 => crate::power::halt(),
        0x89ab_cdef | 0 => 0,
        _ => -EINVAL,
    }
}

/// nanosleep and clock_nanosleep: until the time asked for, or a signal (EINTR, and what was
/// left, for a relative one).
#[inline(never)]
/// W2 (docs/ampliacion.md): select(2) and pselect6 with no descriptor to wait on: Wine's
/// NtDelayExecution sleeps with `select(0, NULL, NULL, NULL, &tv)`, again and again until its time
/// is up, and with ENOSYS it went round without sleeping, the CPU all its own. A sleep a signal cuts
/// short (EINTR), as nanosleep's; without a timeout, until a signal comes. The time left, written
/// back as Linux does, is none. With descriptors to wait on it is still ENOSYS (programs use poll).
fn select_sleep(p: &mut Task, frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (nfds, sets, timeout) = (f.rdi, [f.rsi, f.rdx, f.r10], f.r8);
    if nfds != 0 && sets.iter().any(|&set| set != 0) {
        return signals::done(frame, not_here_now(f.rax));
    }
    let now = TICKS.load(Ordering::Relaxed);
    let until = match p.sleep_until {
        Some(until) => until,
        None => {
            let until = if timeout == 0 {
                now + (1 << 50)
            } else {
                let mut t = [0u8; 16];
                if !copy_from_user(timeout, &mut t) {
                    return signals::done(frame, -EFAULT);
                }
                let (s, part) =
                    (u64::from_le_bytes(t[..8].try_into().unwrap()), u64::from_le_bytes(t[8..].try_into().unwrap()));
                // select's is a struct timeval (microseconds), pselect6's a struct timespec.
                let n = if f.rax == SELECT { part.saturating_mul(1000) } else { part };
                if n >= 1_000_000_000 || (s as i64) < 0 {
                    return signals::done(frame, -EINVAL);
                }
                now + s.saturating_mul(1_000_000_000).saturating_add(n).div_ceil(NS_PER_TICK)
            };
            p.sleep_until = Some(until);
            until
        }
    };
    if now >= until {
        p.sleep_until = None;
        if timeout != 0 {
            copy_to_user(timeout, &[0u8; 16]);
        }
        return signals::done(frame, 0);
    }
    if signals::cut_short() {
        p.sleep_until = None;
        f.rax = (-EINTR) as u64;
        return signals::deliver(frame);
    }
    sched::sleep_restart(until, frame)
}

fn nanosleep(p: &mut Task, frame: *mut TrapFrame) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (request, absolute, left) =
        if f.rax == NANOSLEEP { (f.rdi, false, f.rsi) } else { (f.rdx, f.rsi & 1 != 0, f.r10) };
    let now = TICKS.load(Ordering::Relaxed);
    let until = match p.sleep_until {
        Some(until) => until,
        None => {
            let mut ts = [0u8; 16];
            if !copy_from_user(request, &mut ts) {
                return signals::done(frame, -EFAULT);
            }
            let (s, n) =
                (u64::from_le_bytes(ts[..8].try_into().unwrap()), u64::from_le_bytes(ts[8..].try_into().unwrap()));
            if n >= 1_000_000_000 || (s as i64) < 0 {
                return signals::done(frame, -EINVAL);
            }
            let mut ns = s.saturating_mul(1_000_000_000).saturating_add(n);
            if absolute {
                let clock = if f.rax == NANOSLEEP { 1 } else { f.rdi };
                ns = ns.saturating_sub(if realtime(clock) { realtime_ns() } else { now_ns() });
            }
            let until = now + ns.div_ceil(NS_PER_TICK);
            p.sleep_until = Some(until);
            until
        }
    };
    if now >= until {
        p.sleep_until = None;
        return signals::done(frame, 0);
    }
    if signals::cut_short() {
        p.sleep_until = None;
        let rest = (until - now) * NS_PER_TICK;
        if !absolute && left != 0 {
            copy_to_user(left, &timespec(rest / 1_000_000_000, rest % 1_000_000_000));
        }
        f.rax = (-EINTR) as u64;
        return signals::deliver(frame);
    }
    sched::sleep_restart(until, frame)
}

/// The calls on files: standard input and output, or the disk's, through the file server.
#[inline(never)]
fn files(p: &mut Task, id: u64, name: &'static str, nr: u64, f: &TrapFrame) -> Step {
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    match nr {
        READ => read(p, id, a, &[(b, c)], None),
        WRITE => write(p, id, a, &[(b, c)]),
        WRITEV => match iovecs(b, c) {
            Ok(v) => write(p, id, a, &v),
            Err(e) => Step::Done(e),
        },
        PREAD64 if (d as i64) < 0 => Step::Done(-EINVAL),
        PREAD64 => read(p, id, a, &[(b, c)], Some(d)),
        READV => match iovecs(b, c) {
            Ok(v) => read(p, id, a, &v, None),
            Err(e) => Step::Done(e),
        },
        OPEN => open(p, id, name, AT_FDCWD as u64, a, b, c),
        OPENAT => open(p, id, name, a, b, c, d),
        MEMFD_CREATE => memfd(p, id, name, a, b),
        CREAT => open(p, id, name, AT_FDCWD as u64, a, O_CREAT | 1 | O_TRUNC, b),
        CLOSE => close(p, id, a),
        STAT => stat_path(p, id, AT_FDCWD as u64, a, b, true),
        LSTAT => stat_path(p, id, AT_FDCWD as u64, a, b, false),
        NEWFSTATAT => match path(b) {
            Ok(path) if path.is_empty() && d & AT_EMPTY_PATH != 0 => fstat(p, id, a, c),
            Ok(_) => stat_path(p, id, a, b, c, d & AT_SYMLINK_NOFOLLOW == 0),
            Err(e) => Step::Done(e),
        },
        FSTAT => fstat(p, id, a, b),
        STATX => statx(p, id, a, b, c, f.r8),
        // Hito N13: statfs of a path that is there (the file server says so).
        STATFS => match look_up(p, id, AT_FDCWD as u64, a, true) {
            // ampliacion.md, S2: what the path's volume has (space.rs).
            Ok(_) => Step::Done(statfs(b, path(a).ok().and_then(|n| absolute(p, AT_FDCWD as u64, &n).ok()))),
            Err(step) => step,
        },
        ACCESS => access(p, id, AT_FDCWD as u64, a, b),
        FACCESSAT | FACCESSAT2 => access(p, id, a, b, c),
        // C2: extended attributes of a path: the name first, then the file, as Linux.
        SETXATTR | LSETXATTR | GETXATTR | LGETXATTR | LISTXATTR | LLISTXATTR | REMOVEXATTR | LREMOVEXATTR => {
            if let Err(e) = xattr_name(nr, b, f.r8) {
                return Step::Done(e);
            }
            let follow = !matches!(nr, LSETXATTR | LGETXATTR | LLISTXATTR | LREMOVEXATTR);
            match look_up(p, id, AT_FDCWD as u64, a, follow) {
                Ok(_) => Step::Done(no_xattrs(nr)),
                Err(step) => step,
            }
        }
        READLINK => readlink(p, id, AT_FDCWD as u64, a, b, c),
        READLINKAT => readlink(p, id, a, b, c, d),
        CHDIR => chdir(p, id, a),
        FCHDIR => fchdir(p, a),
        GETDENTS64 => entries(p, id, a, b, c),
        LSEEK => match p.disk(a) {
            Some((handle, _)) => seek(p, id, handle, b, c),
            None if matches!(p.what(a), Some(What::Null(_) | What::Random)) => Step::Done(0),
            None if matches!(p.what(a), Some(What::Made(..))) => Step::Done(seek_made(p, a, b as i64, c)),
            None if p.open(a) => Step::Done(-ESPIPE),
            None => Step::Done(-EBADF),
        },
        MMAP => mmap(p, id, a, b, c, d, f.r8, f.r9),
        _ => change(p, id, name, nr, f),
    }
}

/// The calls on sockets that may wait: accept, and sending and receiving.
#[inline(never)]
fn net(p: &mut Task, id: u64, nr: u64, f: &TrapFrame) -> Step {
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    if nr == ACCEPT || nr == ACCEPT4 {
        return sockets::accept(p, id, a, b, c, if nr == ACCEPT4 { d } else { 0 });
    }
    let Some(open) = p.file(a) else { return Step::Done(-EBADF) };
    // ampliacion.md, R1: netlink.
    if let What::Netlink(nl) = &open.what {
        let (nl, nonblocking) = (nl.clone(), open.nonblocking.get());
        return netlink_io(p, nr, f, &nl, nonblocking);
    }
    let What::Socket(socket) = &open.what else { return Step::Done(-ENOTSOCK) };
    let socket = socket.clone();
    let nonblocking = open.nonblocking.get();
    // Hito N15: a network socket's send and receive go to the stack (net.rs).
    if sockets::backs_network(&socket) {
        return net_io(p, id, nr, f, &socket, nonblocking);
    }
    match nr {
        SENDTO | SENDMSG => {
            let (buffers, flags, extra) = if nr == SENDTO {
                let to = match sockets::destination(f.r8, f.r9) {
                    Ok(to) => to,
                    Err(e) => return Step::Done(e),
                };
                (vec![(b, c)], d, Extra { to, fds: Vec::new() })
            } else {
                let h = match sockets::header(b) {
                    Ok(h) => h,
                    Err(e) => return Step::Done(e),
                };
                let buffers = match iovecs(h.iov, h.iov_len) {
                    Ok(v) => v,
                    Err(e) => return Step::Done(e),
                };
                let to = match sockets::destination(h.name, h.name_len) {
                    Ok(to) => to,
                    Err(e) => return Step::Done(e),
                };
                let fds = match sockets::rights(p, &h) {
                    Ok(fds) => fds,
                    Err(e) => return Step::Done(e),
                };
                (buffers, c, Extra { to, fds })
            };
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let done = p.written;
            match sockets::send(p, id, &socket, nonblocking, &buffers, flags, extra, done) {
                Step::Done(n) => {
                    p.written = 0;
                    Step::Done(n)
                }
                step => step,
            }
        }
        RECVFROM => {
            if !copy_user(b, c, true, |_, _, _| {}) {
                return Step::Done(-EFAULT);
            }
            let mut got = Got { from: None, fds: Vec::new(), truncated: false, inet: false };
            let step = sockets::recv(id, &socket, nonblocking, &[(b, c)], d, &mut got);
            if let Step::Done(n) = step
                && n >= 0
                && f.r8 != 0
            {
                // An inet socket (127.0.0.1): a sockaddr_in, not an AF_UNIX one (the old bug).
                let a = if got.inet {
                    sockets::inet_sockaddr([127, 0, 0, 1], 0)
                } else {
                    let mut a = vec![1u8, 0];
                    if let Some(name) = &got.from {
                        a.push(0);
                        a.extend_from_slice(name);
                    }
                    a
                };
                let mut room = [0u8; 4];
                if copy_from_user(f.r9, &mut room) {
                    let k = (u32::from_le_bytes(room) as usize).min(a.len());
                    copy_to_user(f.r8, &a[..k]);
                    copy_to_user(f.r9, &(a.len() as u32).to_le_bytes());
                }
            }
            step
        }
        _ => {
            // RECVMSG
            let h = match sockets::header(b) {
                Ok(h) => h,
                Err(e) => return Step::Done(e),
            };
            let buffers = match iovecs(h.iov, h.iov_len) {
                Ok(v) => v,
                Err(e) => return Step::Done(e),
            };
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let mut got = Got { from: None, fds: Vec::new(), truncated: false, inet: false };
            match sockets::recv(id, &socket, nonblocking, &buffers, c, &mut got) {
                Step::Done(n) if n >= 0 => match sockets::finish_recvmsg(p, b, &h, got, c) {
                    Ok(()) => Step::Done(n),
                    Err(e) => Step::Done(e),
                },
                step => step,
            }
        }
    }
}

/// Hito N15: send and receive on a network socket (net.rs). The data goes through the stack,
/// not a local inbox; the address is a sockaddr_in. A msg's control data (SCM_RIGHTS) has no
/// meaning off the machine and is left out.
#[inline(never)]
fn net_io(p: &mut Task, id: u64, nr: u64, f: &TrapFrame, socket: &Rc<RefCell<Socket>>, nonblocking: bool) -> Step {
    let (b, c, d) = (f.rsi, f.rdx, f.r10);
    match nr {
        SENDTO | SENDMSG => {
            let (buffers, to) = if nr == SENDTO {
                let to = match sockets::inet_dest(f.r8, f.r9) {
                    Ok(to) => to,
                    Err(e) => return Step::Done(e),
                };
                (vec![(b, c)], to)
            } else {
                let h = match sockets::header(b) {
                    Ok(h) => h,
                    Err(e) => return Step::Done(e),
                };
                let buffers = match iovecs(h.iov, h.iov_len) {
                    Ok(v) => v,
                    Err(e) => return Step::Done(e),
                };
                let to = match sockets::inet_dest(h.name, h.name_len) {
                    Ok(to) => to,
                    Err(e) => return Step::Done(e),
                };
                (buffers, to)
            };
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let flags = if nr == SENDTO { d } else { c };
            sockets::net_send(p, id, socket, nonblocking, &buffers, flags, to)
        }
        RECVFROM => {
            if !copy_user(b, c, true, |_, _, _| {}) {
                return Step::Done(-EFAULT);
            }
            let mut got = sockets::NetGot { from: None, truncated: false };
            let step = sockets::net_recv(p, id, socket, nonblocking, &[(b, c)], d, &mut got);
            if let Step::Done(n) = step
                && n >= 0
                && f.r8 != 0
            {
                let (ip, port) = got.from.unwrap_or(([0; 4], 0));
                let addr = sockets::inet_sockaddr(ip, port);
                let mut room = [0u8; 4];
                if copy_from_user(f.r9, &mut room) {
                    let k = (u32::from_le_bytes(room) as usize).min(addr.len());
                    copy_to_user(f.r8, &addr[..k]);
                    copy_to_user(f.r9, &(addr.len() as u32).to_le_bytes());
                }
            }
            step
        }
        _ => {
            // RECVMSG
            let h = match sockets::header(b) {
                Ok(h) => h,
                Err(e) => return Step::Done(e),
            };
            let buffers = match iovecs(h.iov, h.iov_len) {
                Ok(v) => v,
                Err(e) => return Step::Done(e),
            };
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            let mut got = sockets::NetGot { from: None, truncated: false };
            let step = sockets::net_recv(p, id, socket, nonblocking, &buffers, c, &mut got);
            if let Step::Done(n) = step
                && n >= 0
            {
                // The sender's address, no control data, and MSG_TRUNC if a datagram did not fit.
                if h.name != 0 {
                    let (ip, port) = got.from.unwrap_or(([0; 4], 0));
                    let addr = sockets::inet_sockaddr(ip, port);
                    let k = (h.name_len as usize).min(addr.len());
                    copy_to_user(h.name, &addr[..k]);
                    copy_to_user(b + 8, &(addr.len() as u32).to_le_bytes());
                }
                copy_to_user(b + 40, &0u64.to_le_bytes()); // msg_controllen
                let msg_flags: u32 = if got.truncated { 0x20 } else { 0 };
                copy_to_user(b + 48, &msg_flags.to_le_bytes());
            }
            step
        }
    }
}

/// (address, length) pairs of an iovec array.
/// ampliacion.md, R1: sendto, sendmsg, recvfrom and recvmsg of a netlink socket (netif.rs).
fn netlink_io(p: &mut Task, nr: u64, f: &TrapFrame, nl: &RefCell<crate::netif::Netlink>, nonblocking: bool) -> Step {
    let (b, c, d) = (f.rsi, f.rdx, f.r10);
    match nr {
        SENDTO | SENDMSG => {
            let buffers = if nr == SENDTO {
                vec![(b, c)]
            } else {
                match sockets::header(b).and_then(|h| iovecs(h.iov, h.iov_len)) {
                    Ok(v) => v,
                    Err(e) => return Step::Done(e),
                }
            };
            let mut bytes = Vec::new();
            for (ptr, len) in buffers {
                let mut part = vec![0u8; len.min(1 << 16) as usize];
                if !copy_from_user(ptr, &mut part) {
                    return Step::Done(-EFAULT);
                }
                bytes.extend(part);
            }
            Step::Done(crate::netif::request(nl, &bytes))
        }
        RECVFROM => {
            let _ = p;
            match crate::netif::receive(nl, &[(b, c)], d, nonblocking) {
                Ok((whole, copied, _)) => {
                    if f.r8 != 0 {
                        copy_to_user(f.r8, &crate::netif::kernel_address());
                        copy_to_user(f.r9, &12u32.to_le_bytes());
                    }
                    Step::Done(crate::netif::received(whole, copied, d))
                }
                Err(step) => step,
            }
        }
        _ => {
            // RECVMSG
            let h = match sockets::header(b) {
                Ok(h) => h,
                Err(e) => return Step::Done(e),
            };
            let buffers = match iovecs(h.iov, h.iov_len) {
                Ok(v) => v,
                Err(e) => return Step::Done(e),
            };
            match crate::netif::receive(nl, &buffers, c, nonblocking) {
                Ok((whole, copied, truncated)) => {
                    if h.name != 0 {
                        copy_to_user(h.name, &crate::netif::kernel_address());
                        copy_to_user(b + 8, &12u32.to_le_bytes());
                    }
                    copy_to_user(b + 40, &0u64.to_le_bytes()); // msg_controllen
                    copy_to_user(b + 48, &(if truncated { 0x20u32 } else { 0 }).to_le_bytes()); // MSG_TRUNC
                    Step::Done(crate::netif::received(whole, copied, c))
                }
                Err(step) => step,
            }
        }
    }
}

pub(crate) fn iovecs(at: u64, count: u64) -> Result<Vec<(u64, u64)>, i64> {
    if count > 1024 {
        return Err(-EINVAL);
    }
    let mut v = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut iov = [0u8; 16];
        if !copy_from_user(at + i * 16, &mut iov) {
            return Err(-EFAULT);
        }
        v.push((u64::from_le_bytes(iov[..8].try_into().unwrap()), u64::from_le_bytes(iov[8..].try_into().unwrap())));
    }
    Ok(v)
}

/// read, readv and pread64 (from `at`): standard input, a file of the disk, or a pipe.
#[inline(never)]
fn read(p: &mut Task, id: u64, fd: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    let Some(open) = p.file(fd) else { return Step::Done(-EBADF) };
    let input = match &open.what {
        What::Null(access) if access & 3 != 1 => return Step::Done(0),
        What::Input(_)
        | What::Reads(_)
        | What::Fifo(_)
        | What::Socket(_)
        | What::Counter(_)
        | What::Timer(_)
        | What::Inotify(_)
        | What::Proposals(_)
        | What::PtyMaster(_)
        | What::PtySlave(_)
            if at.is_some() =>
        {
            return Step::Done(-ESPIPE);
        }
        // A file of /proc at an offset (pread): from there, and its position stays.
        What::Made(made, _) if at.is_some() => {
            let (bytes, _) = &*made.borrow();
            let mut from = (at.unwrap_or(0) as usize).min(bytes.len());
            let mut total = 0;
            for &(ptr, len) in buffers {
                let n = (len as usize).min(bytes.len() - from);
                if !copy_to_user(ptr, &bytes[from..from + n]) {
                    return Step::Done(if total > 0 { total } else { -EFAULT });
                }
                from += n;
                total += n as i64;
            }
            return Step::Done(total);
        }
        What::Counter(c) => {
            let (ptr, len) = buffers.first().copied().unwrap_or((0, 0));
            return crate::timers::read_counter(c, id, open.nonblocking.get(), ptr, len);
        }
        What::Timer(t) => {
            let (ptr, len) = buffers.first().copied().unwrap_or((0, 0));
            return crate::timers::read_timer(t, id, open.nonblocking.get(), ptr, len);
        }
        What::Inotify(n) => return crate::inotify::read(n, id, open.nonblocking.get(), buffers),
        What::Pidfd(_) => return Step::Done(-EINVAL), // P2: nothing to read, as Linux
        What::Made(made, _) | What::Proposals(made) => made,
        // ampliacion.md, R1: the next answer of a netlink socket.
        What::Netlink(nl) => {
            return match crate::netif::receive(nl, buffers, 0, open.nonblocking.get()) {
                Ok((_, copied, _)) => Step::Done(copied as i64),
                Err(step) => step,
            };
        }
        What::Socket(socket) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            // Hito N15: a network socket's read goes to the stack (net.rs).
            if sockets::backs_network(socket) {
                let socket = socket.clone();
                let mut got = sockets::NetGot { from: None, truncated: false };
                return sockets::net_recv(p, id, &socket, open.nonblocking.get(), buffers, 0, &mut got);
            }
            let mut got = Got { from: None, fds: Vec::new(), truncated: false, inet: false };
            return sockets::recv(id, socket, open.nonblocking.get(), buffers, 0, &mut got);
        }
        What::Input(input) => input,
        What::Disk { access: 1, .. } => return Step::Done(-EBADF), // opened only to write
        What::Disk { handle, path, .. } => {
            let step = read_disk(p, id, *handle, buffers, at);
            // I2: IN_ACCESS.
            if matches!(step, Step::Done(n) if n > 0) && crate::inotify::watched() {
                crate::inotify::changed(Change::Accessed { path });
            }
            // Hito N11: a content of the sealed disk that does not match its inode.
            if seal::sealed()
                && matches!(step, Step::Done(e) if e == -EIO)
                && storage::serving()
                && storage::volume_of(path) == storage::SYSTEM
            {
                seal::broken(path);
            }
            return step;
        }
        What::Reads(pipe) | What::Fifo(pipe) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            return pipe.borrow_mut().read(id, buffers, open.nonblocking.get());
        }
        What::Event(n) => {
            return read_events(id, *n, buffers, open.nonblocking.get(), crate::consoles::may_read(p.pid));
        }
        // ampliacion.md, Y1: a pseudo-terminal.
        What::PtyMaster(t) | What::PtySlave(t) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            return if matches!(open.what, What::PtyMaster(_)) {
                crate::tty::read_master(t, id, buffers, open.nonblocking.get())
            } else {
                crate::tty::read_slave(p, t, id, buffers, open.nonblocking.get())
            };
        }
        What::Random => {
            let mut total = 0;
            for &(ptr, len) in buffers {
                let n = random(ptr, len);
                if n < 0 {
                    return Step::Done(if total > 0 { total } else { n });
                }
                total += n;
            }
            return Step::Done(total);
        }
        What::Framebuffer => return Step::Done(-EINVAL),
        // ampliacion.md, I1.
        What::Raw(r) => return crate::disks::read(p, id, r, buffers, at),
        _ => return Step::Done(-EBADF),
    };
    let (bytes, read) = &mut *input.borrow_mut();
    let mut total = 0;
    for &(at, len) in buffers {
        let n = (len as usize).min(bytes.len() - *read);
        if !copy_to_user(at, &bytes[*read..*read + n]) {
            return Step::Done(if total > 0 { total } else { -EFAULT });
        }
        *read += n;
        total += n as i64;
    }
    Step::Done(total)
}

/// A read of /dev/input/eventN (hito N12): whole events only, as evdev gives them; with none,
/// EAGAIN, or the task waits for the next ones. B1: a console behind (`front` false) has none.
fn read_events(id: u64, n: usize, buffers: &[(u64, u64)], nonblocking: bool, front: bool) -> Step {
    // ampliacion.md, D5: one that was unplugged, as Linux's evdev says it.
    if input::gone(n) {
        return Step::Done(-ENODEV);
    }
    let room: u64 = buffers.iter().map(|b| b.1).sum();
    let most = (room / input::EVENT as u64) as usize;
    if most == 0 {
        return Step::Done(-EINVAL);
    }
    let events = if front { input::take(n, most) } else { Vec::new() };
    if !events.is_empty() && input::LOG_KEYS.load(Ordering::Relaxed) {
        kprintln!(
            "WAKES {} {} took {} events of device {n}",
            crate::wakes::ms(),
            sched::current_name(),
            events.len() / input::EVENT
        );
    }
    if events.is_empty() {
        if nonblocking {
            return Step::Done(-EAGAIN);
        }
        input::wait(n, id);
        return Step::Block;
    }
    let mut done = 0;
    for &(at, len) in buffers {
        let k = (len as usize).min(events.len() - done);
        if !copy_to_user(at, &events[done..done + k]) {
            return Step::Done(-EFAULT);
        }
        done += k;
    }
    Step::Done(done as i64)
}

/// ampliacion.md, D5: evdev's questions of what a device is (linux/input.h, and its answers as
/// drivers/input/evdev.c gives them), for a device whose driver said it, a USB one. A virtio one
/// gives ENOTTY, as in N12. Nothing is changed by one of these (no EVIOCGRAB, no EVIOCS*).
#[inline(never)]
fn evdev_ioctl(n: usize, request: u64, at: u64) -> i64 {
    let Some((id, name)) = input::identity(n) else { return -ENOTTY };
    if input::gone(n) {
        return -ENODEV;
    }
    let (read, size, kind, nr) =
        (request >> 30 == 2, (request >> 16 & 0x3fff) as usize, request >> 8 & 0xff, request & 0xff);
    if kind != b'E' as u64 || !read {
        return -EINVAL;
    }
    // What evdev's bits_to_user and str_to_user give: as much as fits, and how much.
    let give = |bytes: &[u8]| -> i64 {
        let k = bytes.len().min(size);
        if copy_to_user(at, &bytes[..k]) { k as i64 } else { -EFAULT }
    };
    let long = |bits: u64| bits.to_le_bytes();
    match nr {
        // EVIOCGVERSION, EVIOCGID: 0.
        0x01 if size == 4 => give(&0x0001_0001u32.to_le_bytes()).min(0),
        0x02 if size == 8 => {
            let mut v = [0u8; 8];
            for (i, x) in [id.bus, id.vendor, id.product, id.version].iter().enumerate() {
                v[i * 2..i * 2 + 2].copy_from_slice(&x.to_le_bytes());
            }
            give(&v).min(0)
        }
        // EVIOCGNAME, with its ending 0; EVIOCGPHYS and EVIOCGUNIQ: none.
        0x06 => {
            let mut v = name.clone();
            v.push(0);
            give(&v)
        }
        0x07 | 0x08 => -ENOENT,
        // EVIOCGPROP, EVIOCGLED, EVIOCGSND, EVIOCGSW: none of them.
        0x09 | 0x19 | 0x1a | 0x1b => give(&[0; 8]),
        // EVIOCGKEY: the keys down now.
        0x18 => give(&input::keys(n, true)),
        // EVIOCGBIT of type nr - 0x20 (0: the types).
        0x20..=0x3f => match nr - 0x20 {
            0 => give(&long(id.events as u64)),
            1 => give(&input::keys(n, false)),
            2 => give(&long(id.rel as u64)),
            3 => give(&long(id.abs)),
            4 => give(&long(id.msc as u64)),
            0x05 | 0x11 | 0x12 => give(&[0; 8]),
            0x15 => give(&[0; 16]),
            _ => -EINVAL,
        },
        // EVIOCGABS of axis nr - 0x40: its value, least, most, fuzz, flat and resolution; 0.
        0x40..=0x7f => {
            if id.abs == 0 {
                return -EINVAL;
            }
            let code = (nr - 0x40) as u16;
            let (lo, hi) = id.range(code).unwrap_or((0, 0));
            let mut v = [0u8; 24];
            for (i, x) in [input::abs_value(n, code), lo, hi].iter().enumerate() {
                v[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
            }
            give(&v).min(0)
        }
        _ => -EINVAL,
    }
}

/// write and writev: standard output or error, or a pipe.
#[inline(never)]
fn write(p: &mut Task, id: u64, fd: u64, buffers: &[(u64, u64)]) -> Step {
    let Some(open) = p.file(fd) else { return Step::Done(-EBADF) };
    match &open.what {
        What::Output(sink) => Step::Done(write_out(sink, buffers)),
        What::Counter(c) => {
            let (ptr, len) = buffers.first().copied().unwrap_or((0, 0));
            crate::timers::write_counter(c, id, open.nonblocking.get(), ptr, len)
        }
        What::Disk { access: 0, .. } => Step::Done(-EBADF), // opened only to read
        What::Disk { handle, path, .. } => modified(write_disk(p, id, *handle, buffers, None), path),
        // ampliacion.md, I1.
        What::Raw(r) => crate::disks::write(p, id, r, buffers, None),
        // ampliacion.md, R1: requests to a netlink socket.
        What::Netlink(nl) => {
            let mut bytes = Vec::new();
            for &(ptr, len) in buffers {
                let mut part = vec![0u8; len.min(1 << 16) as usize];
                if !copy_from_user(ptr, &mut part) {
                    return Step::Done(-EFAULT);
                }
                bytes.extend(part);
            }
            Step::Done(crate::netif::request(nl, &bytes))
        }
        What::Socket(socket) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            // Hito N15: a network socket's write goes to the stack (net.rs).
            if sockets::backs_network(socket) {
                let socket = socket.clone();
                return sockets::net_send(p, id, &socket, open.nonblocking.get(), buffers, 0, None);
            }
            let done = p.written;
            let extra = Extra { to: None, fds: Vec::new() };
            match sockets::send(p, id, socket, open.nonblocking.get(), buffers, 0, extra, done) {
                Step::Done(n) => {
                    p.written = 0;
                    Step::Done(n)
                }
                step => step,
            }
        }
        // /dev/null takes it all, and keeps nothing; and so do the random devices (hito N13).
        What::Random => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            Step::Done(buffers.iter().map(|&(_, len)| len as i64).sum())
        }
        What::Null(access) if access & 3 != 0 => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            Step::Done(buffers.iter().map(|&(_, len)| len as i64).sum())
        }
        // ampliacion.md, Y1: a pseudo-terminal.
        What::PtyMaster(t) => crate::tty::write_master(t, buffers),
        What::PtySlave(t) => crate::tty::write_slave(p, t, id, buffers),
        // U1: "user", a new line and the password, all in one write: the process becomes that
        // user if the password is right (the kernel's login thread says, and it waits meanwhile),
        // and EACCES if not.
        What::Login => {
            let total: u64 = buffers.iter().map(|b| b.1).sum();
            if let Some(answer) = crate::login::answer(id) {
                return match answer {
                    Ok(creds) => {
                        p.creds = creds;
                        // ampliacion.md, D8: who is in front, for the USB sticks that come.
                        crate::media::entered(id, p.creds.uid, p.creds.gid);
                        Step::Done(total as i64)
                    }
                    Err(e) => Step::Done(e),
                };
            }
            if crate::login::waiting(id) {
                return Step::Block;
            }
            if total > 512 {
                return Step::Done(-EINVAL);
            }
            let mut bytes = alloc::vec![0u8; total as usize];
            let mut at = 0;
            for &(ptr, len) in buffers {
                if !copy_from_user(ptr, &mut bytes[at..at + len as usize]) {
                    return Step::Done(-EFAULT);
                }
                at += len as usize;
            }
            let mut lines = bytes.split(|&c| c == b'\n');
            let (user, password) = (lines.next().unwrap_or(&[]), lines.next().unwrap_or(&[]));
            let asked = !user.is_empty() && crate::login::ask(id, user, password);
            bytes.fill(0);
            if asked { Step::Block } else { Step::Done(-EINVAL) }
        }
        // ampliacion.md, U2: "current\nnew\n", all in one write: the process's own account's
        // password changes (the kernel's accounts thread says, and it waits meanwhile); EACCES
        // after 2 s if the current one is wrong.
        What::Passwd => {
            let total: u64 = buffers.iter().map(|b| b.1).sum();
            if let Some(answer) = crate::accounts::answer(id) {
                return Step::Done(if answer == 0 { total as i64 } else { answer });
            }
            if crate::accounts::waiting(id) {
                return Step::Block;
            }
            if total > 512 {
                return Step::Done(-EINVAL);
            }
            let mut bytes = alloc::vec![0u8; total as usize];
            let mut at = 0;
            for &(ptr, len) in buffers {
                if !copy_from_user(ptr, &mut bytes[at..at + len as usize]) {
                    return Step::Done(-EFAULT);
                }
                at += len as usize;
            }
            let asked = crate::accounts::ask_change(id, p.creds.uid, &bytes);
            bytes.fill(0);
            if asked { Step::Block } else { Step::Done(-EINVAL) }
        }
        // N14.2: "name\nfull name\npassword\n", all in one write, from the system's account only (the
        // greeter's): the first person is made if there is none (the accounts thread says, and it
        // waits meanwhile); EEXIST if there is one.
        What::First => {
            let total: u64 = buffers.iter().map(|b| b.1).sum();
            if let Some(answer) = crate::accounts::first_answer(id) {
                return Step::Done(if answer == 0 { total as i64 } else { answer });
            }
            if crate::accounts::first_waiting(id) {
                return Step::Block;
            }
            if p.creds.uid != crate::startup::SYSTEM_ACCOUNT {
                return Step::Done(-EACCES);
            }
            if total > 512 {
                return Step::Done(-EINVAL);
            }
            let mut bytes = alloc::vec![0u8; total as usize];
            let mut at = 0;
            for &(ptr, len) in buffers {
                if !copy_from_user(ptr, &mut bytes[at..at + len as usize]) {
                    return Step::Done(-EFAULT);
                }
                at += len as usize;
            }
            let asked = crate::accounts::ask_first(id, &bytes);
            bytes.fill(0);
            if asked { Step::Block } else { Step::Done(-EINVAL) }
        }
        // ampliacion.md, P1: a proposal, all of it in one write; reading the same descriptor then
        // gives what the kernel kept of it. Who made it is the kernel's to say.
        What::Proposals(made) => {
            let total: u64 = buffers.iter().map(|b| b.1).sum();
            // A3: a package's proposal lists its files: up to 64 KiB (person.rs checks the rest).
            if total > 66 * 1024 {
                return Step::Done(-EINVAL);
            }
            let mut bytes = alloc::vec![0u8; total as usize];
            let mut at = 0;
            for &(ptr, len) in buffers {
                if !copy_from_user(ptr, &mut bytes[at..at + len as usize]) {
                    return Step::Done(-EFAULT);
                }
                at += len as usize;
            }
            let by = alloc::string::String::from_utf8_lossy(&crate::procfs::comm_of(p)).into_owned();
            // A3: a whole package, each file read by the kernel's thread as this process may read
            // it; it waits. And forgetting one, at once.
            if let Some(paths) = crate::person::package_paths(&bytes) {
                let hashed = match crate::approvals::answers(id, &paths) {
                    Some(h) => h,
                    None if paths.is_empty() => alloc::vec::Vec::new(),
                    None if crate::approvals::waiting(id) => return Step::Block,
                    None if paths.len() > 512 || paths.iter().any(|p| p.first() != Some(&b'/')) => {
                        return Step::Done(-EINVAL);
                    }
                    None => {
                        let cred = crate::users::id_of(&p.creds);
                        return if crate::approvals::ask_many(id, paths, cred) {
                            Step::Block
                        } else {
                            Step::Done(-EAGAIN)
                        };
                    }
                };
                return match crate::person::propose_package(&bytes, &hashed, p.pid, p.creds.uid, &by) {
                    Ok(kept) => {
                        *made.borrow_mut() = (kept, 0);
                        Step::Done(total as i64)
                    }
                    Err(e) => Step::Done(e),
                };
            }
            if let Some(done) = crate::person::forget(&bytes, p.pid, p.creds.uid, &by) {
                return match done {
                    Ok(kept) => {
                        *made.borrow_mut() = (kept, 0);
                        Step::Done(total as i64)
                    }
                    Err(e) => Step::Done(e),
                };
            }
            // A1: a program, read by the kernel's thread as this process may read it; it waits.
            if let Some(path) = crate::person::program_path(&bytes) {
                let path = path.to_vec();
                match crate::approvals::answer(id, &path) {
                    Some(Ok((sha, size))) => {
                        return match crate::person::propose_program(&bytes, &path, sha, size, p.pid, &by) {
                            Ok(kept) => {
                                *made.borrow_mut() = (kept, 0);
                                Step::Done(total as i64)
                            }
                            Err(e) => Step::Done(e),
                        };
                    }
                    Some(Err(e)) => return Step::Done(e),
                    None if crate::approvals::waiting(id) => return Step::Block,
                    None if path.first() != Some(&b'/') => return Step::Done(-EINVAL),
                    None => {
                        let cred = crate::users::id_of(&p.creds);
                        return if crate::approvals::ask(id, &path, cred) { Step::Block } else { Step::Done(-EAGAIN) };
                    }
                }
            }
            match crate::person::propose(&bytes, p.pid, &by) {
                Ok(kept) => {
                    *made.borrow_mut() = (kept, 0);
                    Step::Done(total as i64)
                }
                Err(e) => Step::Done(e),
            }
        }
        What::Writes(pipe) | What::Fifo(pipe) => {
            if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
                return Step::Done(-EFAULT);
            }
            match pipe.borrow_mut().write(id, buffers, p.written, open.nonblocking.get()) {
                Ok(Step::Done(n)) => {
                    p.written = 0;
                    Step::Done(n)
                }
                Ok(step) => step,
                Err(done) => {
                    // Nobody can read it: EPIPE, and SIGPIPE, which ends the writer by default.
                    p.written = 0;
                    signals::send_thread(id, SIGPIPE, Info { code: SI_USER, pid: p.pid as u32, status: 0, value: 0 });
                    Step::Done(if done > 0 { done as i64 } else { -EPIPE })
                }
            }
        }
        _ => Step::Done(-EBADF),
    }
}

fn write_out(sink: &Sink, buffers: &[(u64, u64)]) -> i64 {
    let out = &mut *sink.borrow_mut();
    let mut total = 0;
    for &(at, len) in buffers {
        if !copy_user(at, len, false, |_, _, _| {}) {
            return if total > 0 { total } else { -EFAULT };
        }
        copy_user(at, len, false, |_, phys, n| {
            let room = OUTPUT_MAX.saturating_sub(out.len()).min(n);
            out.extend_from_slice(unsafe { core::slice::from_raw_parts(memory::virt(phys), room) });
        });
        total += len as i64;
    }
    total
}

/// A path the task names, as bytes (without its ending 0).
pub fn path(at: u64) -> Result<Vec<u8>, i64> {
    let mut path = Vec::new();
    loop {
        let mut byte = [0u8];
        if !copy_from_user(at + path.len() as u64, &mut byte) {
            return Err(-EFAULT);
        }
        if byte[0] == 0 {
            return Ok(path);
        }
        if path.len() == 4095 {
            return Err(-ENAMETOOLONG);
        }
        path.push(byte[0]);
    }
}

// --- Files ---------------------------------------------------------------------------------------
//
// Every call here is out of line (#[inline(never)]), and `dispatch` reaches them through one
// function (`files`): the way of every Linux call goes through `dispatch`, which has to stay
// small (as syscall.rs's).

/// A step of a call that asks the file server, or waits for a pipe or a socket.
pub enum Step {
    Done(i64),
    /// It waits for the file server's answer.
    Wait,
    /// It tries again later (every transfer slot is in use).
    Retry,
    /// It waits for a pipe: a signal can cut it short (signals::block).
    Block,
    /// A pipe write waits for room, with this much of it written.
    Wrote(u64),
    /// It waits as Block does, but at most until this tick (a timerfd's next alarm, hito N13).
    BlockUntil(u64),
}

/// The file server's answer to this very call, if the task asked it before and the answer
/// has come; otherwise the request goes now, and the task waits. Gives (result, slot): the
/// caller frees the slot.
pub(crate) fn ask(p: &mut Task, id: u64, request: Request, path: Option<&[u8]>) -> Result<(i64, u8), Step> {
    ask_with(p, id, request, path, &[])
}

/// `ask`, with `data` in the slot's data (a write, hito N9). The data matters only the first
/// time: when the call is made again for its answer, it is not sent again.
pub(crate) fn ask_with(
    p: &mut Task,
    id: u64,
    request: Request,
    path: Option<&[u8]>,
    data: &[u8],
) -> Result<(i64, u8), Step> {
    if let Some(slot) = p.waiting {
        return match storage::collect(slot) {
            Some(result) => {
                p.waiting = None;
                // Mejora 10: outside what its profiles let it, told, and EACCES for the program.
                if result == crate::storage::protocol::error::CONFINED {
                    crate::profiles::denied(p.confinement.as_ref(), request.op, request.position, path);
                    return Ok((-EACCES, slot));
                }
                Ok((result, slot))
            }
            None => Err(Step::Wait),
        };
    }
    // U1: under its credentials too.
    let request = Request {
        confined: p.confinement.as_ref().map_or(0, |c| c.id),
        cred: crate::users::id_of(&p.creds),
        ..request
    };
    match storage::ask_with(id, request, path, data) {
        Ok(slot) => {
            p.waiting = Some(slot);
            Err(Step::Wait)
        }
        Err(NotSent::Busy) => Err(Step::Retry),
        Err(NotSent::Down) => Err(Step::Done(-EIO)),
    }
}

pub(crate) fn request(op: u8, handle: u64, position: u64, length: u64) -> Request {
    Request { op, slot: 0, tag: 0, handle, position, length, path: 0, confined: 0, cred: 0 }
}

/// The server's errors are the POSIX numbers, the same as Linux's.
fn errno(result: i64) -> i64 {
    result
}

/// `name` as an absolute path, from the folder `dirfd` (or `/`, where every Linux task is,
/// for AT_FDCWD), with `.`, `..` and repeated `/` taken out; and whether it has to be a
/// folder (it ended in `/`).
pub fn absolute(p: &Task, dirfd: u64, name: &[u8]) -> Result<(Vec<u8>, bool), i64> {
    if name.is_empty() {
        return Err(-ENOENT);
    }
    let mut full: Vec<u8> = Vec::with_capacity(name.len() + 8);
    if name[0] != b'/' && dirfd as i32 != AT_FDCWD {
        match p.what(dirfd) {
            Some(What::Disk { path, directory: true, .. }) => full.extend_from_slice(path),
            Some(_) => return Err(-ENOTDIR),
            None => return Err(-EBADF),
        }
    } else if name[0] != b'/' {
        full.extend_from_slice(&p.cwd); // hito N9: from the working directory
    }
    full.push(b'/');
    full.extend_from_slice(name);
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in full.split(|&c| c == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let mut out = Vec::with_capacity(full.len());
    for part in &parts {
        out.push(b'/');
        out.extend_from_slice(part);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    // Hito N12: /dev/shm, where shm_open makes its files, is in /tmp, the layer's.
    if let Some(rest) = out.strip_prefix(b"/dev/shm/") {
        let mut moved = b"/tmp/.shm-".to_vec();
        moved.extend(rest.iter().map(|&c| if c == b'/' { b'-' } else { c }));
        out = moved;
    }
    Ok((out, name.last() == Some(&b'/')))
}

/// The path on the disk of `path` (absolute): the same, since the disk is the root (hito N6);
/// none before the disk has started.
fn on_disk(path: &[u8]) -> Option<&[u8]> {
    storage::started().then_some(path)
}

/// open, openat and creat: the law first (it reads it as reading or writing that path); then
/// the file server opens it. To write (or to create or empty it), the server makes, empties or
/// copies it in its writable layer (hito N9), with `mode` less the umask if it is new.
#[inline(never)]
fn open(p: &mut Task, id: u64, program: &'static str, dirfd: u64, at: u64, flags: u64, mode: u64) -> Step {
    let name = match path(at) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let (full, folder) = match absolute(p, dirfd, &name) {
        Ok(f) => f,
        Err(e) => return Step::Done(e),
    };
    open_path(p, id, program, full, folder, flags, mode)
}

/// Hito N12: /dev/fb0 and /dev/input/eventN, the personality's own, as /dev/null is; and hito
/// N13's /dev/urandom and /dev/random.
/// The mode stat gives Hélix's own files of /dev/helix: anyone's to read and write (the proposals),
/// to write (asking to enter, changing one's password), or to read (I1's list of disks). The
/// user 0's, which is nobody.
fn helix_device_mode(path: &[u8]) -> Option<u32> {
    match path {
        b"/dev/helix/proposals" => Some(0o100666),
        b"/dev/helix/login" | b"/dev/helix/passwd" | b"/dev/helix/first" => Some(0o100222),
        b"/dev/helix/disks" => Some(0o100444),
        _ => None,
    }
}

fn device(path: &[u8]) -> Option<What> {
    // Hito N13: the random devices, as WebKit's random device and GLib read them.
    if path == b"/dev/urandom" || path == b"/dev/random" {
        return Some(What::Random);
    }
    if path == b"/dev/fb0" {
        return screen::framebuffer().map(|_| What::Framebuffer);
    }
    // ampliacion.md, P1: proposals for the person to approve, anyone's to make and read.
    if path == b"/dev/helix/proposals" {
        return Some(What::Proposals(RefCell::new((crate::person::listing(), 0))));
    }
    // U1: asking to become a user, anyone's.
    if path == b"/dev/helix/login" {
        return Some(What::Login);
    }
    // U2: changing one's own password, anyone's.
    if path == b"/dev/helix/passwd" {
        return Some(What::Passwd);
    }
    // N14.2: the first person; who may write it is checked when it is written.
    if path == b"/dev/helix/first" {
        return Some(What::First);
    }
    let n: usize = core::str::from_utf8(path.strip_prefix(b"/dev/input/event")?).ok()?.parse().ok()?;
    input::exists(n).then_some(What::Event(n))
}

/// memfd_create (hito N12): a file of the layer with no name, in /tmp (O_TMPFILE), to read and
/// write. Its seals are taken and not kept (F_ADD_SEALS).
fn memfd(p: &mut Task, id: u64, program: &'static str, name: u64, flags: u64) -> Step {
    if let Err(e) = path(name) {
        return Step::Done(e);
    }
    if flags & !3 != 0 {
        return Step::Done(-EINVAL); // MFD_HUGETLB and the rest: not here
    }
    let cloexec = if flags & 1 != 0 { O_CLOEXEC } else { 0 }; // MFD_CLOEXEC
    open_path(p, id, program, b"/tmp".to_vec(), false, 2 | O_TMPFILE | cloexec, 0o600)
}

#[allow(clippy::too_many_arguments)]
fn open_path(p: &mut Task, id: u64, program: &'static str, full: Vec<u8>, folder: bool, flags: u64, mode: u64) -> Step {
    // Writing: opened to write, or to create or empty it.
    let writes = flags & 3 != 0 || flags & (O_CREAT | O_TRUNC) != 0;
    if let Ok(path) = core::str::from_utf8(&full)
        && p.waiting.is_none()
        && !immune::law_allows_file(id, program, path, writes)
    {
        return Step::Done(-EACCES);
    }
    // ampliacion.md, Y1: the pseudo-terminals: a new pair, a slave, and the terminal of control.
    if full == b"/dev/ptmx" || full == b"/dev/tty" || full.starts_with(b"/dev/pts/") {
        if p.free_fd(0).is_none() {
            return Step::Done(-EMFILE);
        }
        let what = if full == b"/dev/ptmx" {
            match crate::tty::open_master() {
                Some(t) => What::PtyMaster(t),
                None => return Step::Done(-28), // ENOSPC
            }
        } else if full == b"/dev/tty" {
            match crate::tty::open_control(p) {
                Ok(t) => What::PtySlave(t),
                Err(e) => return Step::Done(e),
            }
        } else {
            let Some(n) = core::str::from_utf8(&full[9..]).ok().and_then(|n| n.parse::<usize>().ok()) else {
                return Step::Done(-ENOENT);
            };
            match crate::tty::open_slave(p, n, flags & O_NOCTTY != 0) {
                Ok(t) => What::PtySlave(t),
                Err(e) => return Step::Done(e),
            }
        };
        let fd = p.free_fd(0).expect("checked above");
        let open = Open::new(what);
        open.nonblocking.set(flags & O_NONBLOCK != 0);
        p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
        return Step::Done(fd as i64);
    }
    // ampliacion.md, D4: ALSA's device to play, one at a time: a second open with O_NONBLOCK
    // gives EBUSY, and without it waits for the first to close it, as snd_pcm_open. G2: and the
    // one to record, if the card has an input stream.
    let pcm = match full.as_slice() {
        b"/dev/snd/pcmC0D0p" => Some(crate::sound::PLAYBACK),
        b"/dev/snd/pcmC0D0c" => Some(crate::sound::CAPTURE),
        _ => None,
    };
    if let Some(dir) = pcm.filter(|&d| crate::sound::present(d)) {
        if p.free_fd(0).is_none() {
            return Step::Done(-EMFILE);
        }
        match crate::sound::open(dir, id, flags & O_NONBLOCK != 0) {
            Err(e) => return Step::Done(e),
            Ok(false) => return Step::Block,
            Ok(true) => {}
        }
        let fd = p.free_fd(0).expect("checked above");
        let open = Open::new(What::Sound(dir));
        open.nonblocking.set(flags & O_NONBLOCK != 0);
        p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
        return Step::Done(fd as i64);
    }
    // ampliacion.md, I1: the disks, and one of them whole for the installer the person approved.
    if crate::disks::ours(&full) {
        let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
        return match crate::disks::open(p, id, &full, flags) {
            Ok(what) => {
                p.put(fd, Fd { open: Open::new(what), cloexec: flags & O_CLOEXEC != 0 });
                Step::Done(fd as i64)
            }
            Err(step) => step,
        };
    }
    if let Some(what) = device(&full) {
        // ampliacion.md, B1: in the system boot, the screen and the input are the system's.
        if matches!(what, What::Framebuffer | What::Event(_)) && !crate::consoles::may_open(p.creds.euid) {
            return Step::Done(-EACCES);
        }
        let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
        if matches!(what, What::Framebuffer) {
            screen::give_away(); // the kernel's text ends: the screen is the program's now
        }
        let open = Open::new(what);
        open.nonblocking.set(flags & O_NONBLOCK != 0);
        p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
        return Step::Done(fd as i64);
    }
    // Hito N13: what the personality makes of /proc (procfs.rs).
    if let Some(made) = crate::procfs::open(p, &full, writes) {
        let what = match made {
            Ok(what) => what,
            Err(e) => return Step::Done(e),
        };
        if matches!(what, What::Made(..)) && (folder || flags & O_DIRECTORY != 0) {
            return Step::Done(-ENOTDIR);
        }
        let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
        p.put(fd, Fd { open: Open::new(what), cloexec: flags & O_CLOEXEC != 0 });
        return Step::Done(fd as i64);
    }
    let Some(disk_path) = on_disk(&full) else { return Step::Done(-ENOENT) };
    // /dev/null, as every Linux program expects it to be there (BusyBox's sh gives it to the
    // commands it runs in the background as their standard input): the personality's own,
    // not the disk's.
    if disk_path == b"/dev/null" {
        if folder || flags & O_DIRECTORY != 0 {
            return Step::Done(-ENOTDIR);
        }
        let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
        p.put(fd, Fd { open: Open::new(What::Null(flags & 3)), cloexec: flags & O_CLOEXEC != 0 });
        return Step::Done(fd as i64);
    }
    if writes && folder {
        return Step::Done(-EISDIR);
    }
    let Some(fd) = p.free_fd(0) else { return Step::Done(-EMFILE) };
    let asked = if writes {
        let kept = flags & (3 | O_CREAT | O_EXCL | O_TRUNC | O_APPEND | O_DIRECTORY | O_NOFOLLOW | O_TMPFILE);
        request(op::CREATE, 0, mode & 0o7777 & !p.umask, kept)
    } else {
        request(op::OPEN, 0, 0, (flags & O_DIRECTORY != 0 || folder) as u64)
    };
    let (handle, slot) = match ask(p, id, asked, Some(disk_path)) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    let attributes = storage::attributes(slot);
    let resolved = storage::resolved_path(slot);
    let made = writes && flags & O_TMPFILE == 0 && storage::made(slot);
    storage::free(slot);
    if handle < 0 {
        // Refused by a profile or by the permissions: the law looks at what it was all the same
        // (N18.3), and a block of the law is told as one. fs writes the path before either.
        if handle == -EACCES
            && !writes
            && resolved != full
            && let Ok(text) = core::str::from_utf8(&resolved)
            && !text.is_empty()
        {
            immune::law_allows_file(id, program, text, false);
        }
        return Step::Done(errno(handle));
    }
    // The law looks at what it opened, too, its links followed (hito N10: Wine opens its files
    // through the prefix's dosdevices, a link to /).
    if resolved != full
        && let Ok(text) = core::str::from_utf8(&resolved)
        && !immune::law_allows_file(id, program, text, writes)
    {
        storage::close_handle(handle as u64);
        return Step::Done(-EACCES);
    }
    // F2: a named pipe: what goes through it is the kernel's, not the server's.
    if attributes.is_fifo() {
        storage::close_handle(handle as u64);
        return crate::fifo::open(p, id, attributes.inode, flags);
    }
    // I2: IN_CREATE if it made it, and IN_OPEN.
    if crate::inotify::watched() {
        let folder = attributes.is_directory();
        if made {
            crate::inotify::changed(Change::Created { path: disk_path, folder: false });
        }
        crate::inotify::changed(Change::Opened { path: disk_path, folder });
    }
    let open = Open::new(What::Disk {
        handle: handle as u64,
        path: disk_path.to_vec(),
        directory: attributes.is_directory(),
        inode: attributes.inode,
        size: attributes.size,
        access: flags & 3,
    });
    p.put(fd, Fd { open, cloexec: flags & O_CLOEXEC != 0 });
    Step::Done(fd as i64)
}

/// close: the descriptor goes; its file closes when no descriptor of any process has it
/// (a disk file's handle goes back to the server then, without waiting, storage.rs).
#[inline(never)]
fn close(p: &mut Task, _id: u64, fd: u64) -> Step {
    if !p.open(fd) {
        return Step::Done(-EBADF);
    }
    p.fds[fd as usize] = None;
    Step::Done(0)
}

/// dup, dup2 and dup3: descriptor `to` (or the lowest closed one) is `fd`'s open file too.
#[inline(never)]
fn dup(p: &mut Task, fd: u64, to: Option<u64>, cloexec: bool) -> i64 {
    let Some(open) = p.file(fd) else { return -EBADF };
    let to = match to {
        Some(to) if to >= 1024 => return -EBADF,
        Some(to) if to == fd => return to as i64,
        Some(to) => to,
        None => match p.free_fd(0) {
            Some(to) => to,
            None => return -EMFILE,
        },
    };
    p.put(to, Fd { open, cloexec });
    to as i64
}

/// Each pipe's number for fstat.
static PIPES: AtomicU64 = AtomicU64::new(0x1000);

/// pipe and pipe2: a new pipe, its read end and its write end, in the two lowest closed
/// descriptors.
#[inline(never)]
fn pipe(p: &mut Task, at: u64, flags: u64) -> i64 {
    if flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return -EINVAL;
    }
    if !copy_user(at, 8, true, |_, _, _| {}) {
        return -EFAULT;
    }
    let Some(r) = p.free_fd(0) else { return -EMFILE };
    let Some(w) = p.free_fd(r + 1) else { return -EMFILE };
    let pipe = Rc::new(RefCell::new(Pipe::new(PIPES.fetch_add(1, Ordering::Relaxed))));
    let (reads, writes) = (Open::new(What::Reads(pipe.clone())), Open::new(What::Writes(pipe)));
    reads.nonblocking.set(flags & O_NONBLOCK != 0);
    writes.nonblocking.set(flags & O_NONBLOCK != 0);
    let cloexec = flags & O_CLOEXEC != 0;
    p.put(r, Fd { open: reads, cloexec });
    p.put(w, Fd { open: writes, cloexec });
    let mut both = [0u8; 8];
    both[..4].copy_from_slice(&(r as i32).to_le_bytes());
    both[4..].copy_from_slice(&(w as i32).to_le_bytes());
    copy_to_user(at, &both);
    0
}

#[inline(never)]
fn read_disk(p: &mut Task, id: u64, handle: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    // The buffers first: a read the task cannot take is not asked for.
    if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
        return Step::Done(-EFAULT);
    }
    let total = buffers.iter().map(|&(_, len)| len).sum::<u64>();
    // A request at a time, 64 KiB each, until all of it is read or the file ends (hito N10:
    // Wine reads a DLL's section with one pread, and takes what it gets as all there is).
    loop {
        let done = p.disk_done;
        let wanted = (total - done).min(SLOT_DATA as u64);
        if wanted == 0 {
            p.disk_done = 0;
            return Step::Done(done as i64);
        }
        let asked = match at {
            Some(position) => request(op::READ_AT, handle, position + done, wanted),
            None => request(op::READ, handle, 0, wanted),
        };
        let (n, slot) = match ask(p, id, asked, None) {
            Ok(answer) => answer,
            Err(step) => return step,
        };
        if n > 0 {
            let mut data = vec![0u8; n as usize];
            storage::data(slot, 0, &mut data);
            scatter(buffers, done, &data);
        }
        storage::free(slot);
        if n <= 0 || (n as u64) < wanted {
            p.disk_done = 0;
            let got = done + n.max(0) as u64;
            return Step::Done(if n < 0 && done == 0 { errno(n) } else { got as i64 });
        }
        p.disk_done = done + n as u64;
    }
}

/// Copies `data` to the buffers, from byte `skip` of them on.
fn scatter(buffers: &[(u64, u64)], mut skip: u64, mut data: &[u8]) {
    for &(ptr, len) in buffers {
        if data.is_empty() {
            return;
        }
        if skip >= len {
            skip -= len;
            continue;
        }
        let k = ((len - skip) as usize).min(data.len());
        copy_to_user(ptr + skip, &data[..k]);
        data = &data[k..];
        skip = 0;
    }
}

/// Bytes [skip, skip + n) of the buffers, or EFAULT.
fn gather(buffers: &[(u64, u64)], mut skip: u64, n: usize) -> Result<Vec<u8>, i64> {
    let mut data = Vec::with_capacity(n);
    for &(ptr, len) in buffers {
        if data.len() == n {
            break;
        }
        if skip >= len {
            skip -= len;
            continue;
        }
        let k = ((len - skip) as usize).min(n - data.len());
        let start = data.len();
        data.resize(start + k, 0);
        if !copy_from_user(ptr + skip, &mut data[start..]) {
            return Err(-EFAULT);
        }
        skip = 0;
    }
    Ok(data)
}

/// write, writev and pwrite64 (at `at`) to a file of the disk: to the server, which keeps it
/// in its writable layer (hito N9), 64 KiB a request (a slot), until all of it is written (hito
/// N10: whole, as Linux writes a regular file).
#[inline(never)]
fn write_disk(p: &mut Task, id: u64, handle: u64, buffers: &[(u64, u64)], at: Option<u64>) -> Step {
    let total = buffers.iter().map(|&(_, len)| len).sum::<u64>();
    loop {
        let done = p.disk_done;
        let wanted = (total - done).min(SLOT_DATA as u64);
        if wanted == 0 {
            p.disk_done = 0;
            return Step::Done(done as i64);
        }
        // The bytes go in the slot with the request; a repeated call (the answer came) needs
        // them no more.
        let data = if p.waiting.is_none() {
            match gather(buffers, done, wanted as usize) {
                Ok(data) => data,
                Err(e) => {
                    p.disk_done = 0;
                    return Step::Done(if done > 0 { done as i64 } else { e });
                }
            }
        } else {
            Vec::new()
        };
        let asked = match at {
            Some(position) => request(op::WRITE_AT, handle, position + done, wanted),
            None => request(op::WRITE, handle, 0, wanted),
        };
        let (n, slot) = match ask_with(p, id, asked, None, &data) {
            Ok(answer) => answer,
            Err(step) => return step,
        };
        storage::free(slot);
        if n <= 0 || (n as u64) < wanted {
            p.disk_done = 0;
            return Step::Done(if n < 0 && done == 0 { errno(n) } else { (done + n.max(0) as u64) as i64 });
        }
        p.disk_done = done + n as u64;
    }
}

#[inline(never)]
fn seek(p: &mut Task, id: u64, handle: u64, offset: u64, whence: u64) -> Step {
    if whence > 2 {
        return Step::Done(-EINVAL);
    }
    let (result, slot) = match ask(p, id, request(op::SEEK, handle, offset, whence), None) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    storage::free(slot);
    Step::Done(errno(result))
}

/// lseek on a file of /proc or /sys (hito N13), as Linux's seq_file: SEEK_SET and SEEK_CUR, never
/// before the start (EINVAL), SEEK_END not (EINVAL). Back to the start, the file is made again
/// from what the kernel knows now: a program that keeps /proc/meminfo open and rewinds it reads
/// the memory of now, not of when it opened it.
#[inline(never)]
fn seek_made(p: &Task, fd: u64, offset: i64, whence: u64) -> i64 {
    let Some(What::Made(made, path)) = p.what(fd) else { return -EBADF };
    let now = made.borrow().1 as i64;
    let to = match whence {
        0 => offset,
        1 => now.saturating_add(offset),
        _ => return -EINVAL,
    };
    if to < 0 {
        return -EINVAL;
    }
    if to == 0 {
        if let Some(Ok(What::Made(again, _))) = crate::procfs::open(p, path, false) {
            made.borrow_mut().0 = again.into_inner().0;
        }
    }
    let mut made = made.borrow_mut();
    made.1 = (to as usize).min(made.0.len());
    to
}

/// getdents64: the folder's next entries, in the server's records (the same layout).
#[inline(never)]
fn entries(p: &mut Task, id: u64, fd: u64, at: u64, count: u64) -> Step {
    // Hito N13: a folder of /proc the personality made.
    if let Some(What::MadeFolder(made)) = p.what(fd) {
        return Step::Done(crate::procfs::entries(made, at, count));
    }
    let handle = match p.disk(fd) {
        Some((handle, true)) => handle,
        Some((_, false)) => return Step::Done(-ENOTDIR),
        None if p.open(fd) => return Step::Done(-ENOTDIR),
        None => return Step::Done(-EBADF),
    };
    if !copy_user(at, count, true, |_, _, _| {}) {
        return Step::Done(-EFAULT);
    }
    let (n, slot) = match ask(p, id, request(op::ENTRIES, handle, 0, count.min(SLOT_DATA as u64)), None) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    if n > 0 {
        let mut data = vec![0u8; n as usize];
        storage::data(slot, 0, &mut data);
        copy_to_user(at, &data);
    }
    storage::free(slot);
    Step::Done(if n < 0 { errno(n) } else { n })
}

/// Linux's struct stat for a file of the disk.
fn stat_of(a: &Attributes) -> [u8; 144] {
    let mut st = [0u8; 144];
    let mut put = |at: usize, v: u64| st[at..at + 8].copy_from_slice(&v.to_le_bytes());
    // V1: the data volume, /home, is another device, as another file system is on Linux; and
    // (D8) a USB stick, another.
    let media = a.inode & crate::storage::MEDIA_INODES != 0;
    put(0, DISK_DEVICE + if media { 2 } else { (a.inode & VOLUME_INODES != 0) as u64 }); // st_dev
    put(8, a.inode & !(VOLUME_INODES | crate::storage::MEDIA_INODES));
    put(16, a.links as u64);
    put(40, 0); // st_rdev
    put(48, a.size);
    put(56, PAGE); // st_blksize
    // D8: the blocks the server says it takes (FAT: whole clusters), else its pages.
    put(64, if a.blocks != 0 { a.blocks as u64 } else { a.size.div_ceil(PAGE) * (PAGE / 512) }); // st_blocks
    // T3: access, modification and change of status; a server that keeps only the second gives
    // it for all three.
    let or_mtime = |t: i64, ns: u32| if t == 0 && ns == 0 { (a.mtime, a.mtime_ns) } else { (t, ns) };
    for (at, (t, ns)) in
        [(72, or_mtime(a.atime, a.atime_ns)), (88, (a.mtime, a.mtime_ns)), (104, or_mtime(a.ctime, a.ctime_ns))]
    {
        put(at, t as u64);
        put(at + 8, ns as u64);
    }
    st[24..28].copy_from_slice(&a.mode.to_le_bytes());
    st[28..32].copy_from_slice(&a.uid.to_le_bytes());
    st[32..36].copy_from_slice(&a.gid.to_le_bytes());
    st
}

/// The device number Linux programs see for the disk.
const DISK_DEVICE: u64 = 0x4801;

/// The attributes of the path at `at` (from `dirfd`), from the server, its last part followed
/// if it is a link and `follow` says so (hito N9).
fn look_up(p: &mut Task, id: u64, dirfd: u64, at: u64, follow: bool) -> Result<Attributes, Step> {
    let name = path(at).map_err(Step::Done)?;
    look_up_name(p, id, dirfd, &name, follow)
}

pub(crate) fn look_up_name(p: &mut Task, id: u64, dirfd: u64, name: &[u8], follow: bool) -> Result<Attributes, Step> {
    look_up_as(p, id, dirfd, name, follow, 0)
}

/// `look_up_name`, of a socket to connect to (mejora 10: a profile's `connect`, not its
/// `read`).
pub(crate) fn look_up_socket(p: &mut Task, id: u64, name: &[u8]) -> Result<Attributes, Step> {
    look_up_as(p, id, AT_FDCWD as u64, name, true, TO_CONNECT)
}

fn look_up_as(p: &mut Task, id: u64, dirfd: u64, name: &[u8], follow: bool, why: u64) -> Result<Attributes, Step> {
    let (full, folder) = absolute(p, dirfd, name).map_err(Step::Done)?;
    let Some(disk_path) = on_disk(&full) else { return Err(Step::Done(-ENOENT)) };
    // A path that ends in `/` names what a link there points to, as on Linux.
    let how = if follow || folder { why } else { NO_FOLLOW | why };
    let (result, slot) = ask(p, id, request(op::LOOK_UP, 0, how, 0), Some(disk_path))?;
    let attributes = storage::attributes(slot);
    storage::free(slot);
    if result < 0 {
        return Err(Step::Done(errno(result)));
    }
    if folder && !attributes.is_directory() {
        return Err(Step::Done(-ENOTDIR));
    }
    Ok(attributes)
}

/// stat, lstat and newfstatat: what the server says of the path (lstat, and AT_SYMLINK_NOFOLLOW,
/// of a link itself).
#[inline(never)]
fn stat_path(p: &mut Task, id: u64, dirfd: u64, at: u64, out: u64, follow: bool) -> Step {
    // ampliacion.md, Y1: /dev/ptmx, /dev/tty and the slaves there are, character devices.
    if let Ok(name) = path(at)
        && let Ok((full, _)) = absolute(p, dirfd, &name)
        && let Some(rdev) = crate::tty::device_number(&full)
    {
        let mut st = [0u8; 144];
        st[8..16].copy_from_slice(&(0x2000 + rdev).to_le_bytes()); // st_ino
        st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        st[24..28].copy_from_slice(&0o020620u32.to_le_bytes()); // st_mode: crw--w----
        st[28..32].copy_from_slice(&p.creds.euid.to_le_bytes());
        st[40..48].copy_from_slice(&rdev.to_le_bytes()); // st_rdev
        st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
        return Step::Done(if copy_to_user(out, &st) { 0 } else { -EFAULT });
    }
    // Hélix's own files of /dev/helix (P1, U1, U2, I1), as their fstat says, so that a program
    // that asks whether one is there before opening it (R2's serve.py, os.path.exists) finds it.
    if let Ok(name) = path(at)
        && let Ok((full, _)) = absolute(p, dirfd, &name)
        && let Some(mode) = helix_device_mode(&full)
    {
        let mut st = [0u8; 144];
        st[8..16].copy_from_slice(&(0xa000 + full.len() as u64).to_le_bytes()); // st_ino
        st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        st[24..28].copy_from_slice(&mode.to_le_bytes()); // st_mode
        st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
        return Step::Done(if copy_to_user(out, &st) { 0 } else { -EFAULT });
    }
    // Hito N13: a file or folder of /proc the personality makes.
    if let Ok(name) = path(at)
        && let Ok((full, _)) = absolute(p, dirfd, &name)
        && let Some(mode) = crate::procfs::mode(p, &full)
    {
        let mut st = [0u8; 144];
        st[8..16].copy_from_slice(&(0x9000 + full.len() as u64).to_le_bytes()); // st_ino
        st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        st[24..28].copy_from_slice(&mode.to_le_bytes()); // st_mode
        st[28..32].copy_from_slice(&p.creds.euid.to_le_bytes());
        st[32..36].copy_from_slice(&p.creds.egid.to_le_bytes());
        st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
        return Step::Done(if copy_to_user(out, &st) { 0 } else { -EFAULT });
    }
    match look_up(p, id, dirfd, at, follow) {
        Ok(a) => Step::Done(if copy_to_user(out, &stat_of(&a)) { 0 } else { -EFAULT }),
        Err(step) => step,
    }
}

/// Standard input, output and error look like pipes, as they are on Linux when a program's
/// output is taken, and pipes are; a file of the disk is what the server says.
#[inline(never)]
fn fstat(p: &mut Task, id: u64, fd: u64, at: u64) -> Step {
    if let Some((handle, _)) = p.disk(fd) {
        let (result, slot) = match ask(p, id, request(op::ATTRIBUTES, handle, 0, 0), None) {
            Ok(answer) => answer,
            Err(step) => return step,
        };
        let attributes = storage::attributes(slot);
        storage::free(slot);
        if result < 0 {
            return Step::Done(errno(result));
        }
        return Step::Done(if copy_to_user(at, &stat_of(&attributes)) { 0 } else { -EFAULT });
    }
    let Some(what) = p.what(fd) else { return Step::Done(-EBADF) };
    if let What::Null(_) | What::Random = what {
        // A character device, rw-rw-rw-, number 1:3, as Linux's /dev/null (1:9, /dev/urandom).
        let rdev: u64 = if matches!(what, What::Random) { 0x109 } else { 0x103 };
        let mut st = [0u8; 144];
        st[8..16].copy_from_slice(&(rdev & 0xff).to_le_bytes()); // st_ino
        st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        st[24..28].copy_from_slice(&0o020666u32.to_le_bytes()); // st_mode
        st[40..48].copy_from_slice(&rdev.to_le_bytes()); // st_rdev
        st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
        return Step::Done(if copy_to_user(at, &st) { 0 } else { -EFAULT });
    }
    if let What::Framebuffer | What::Event(_) | What::Sound(_) | What::PtyMaster(_) | What::PtySlave(_) = what {
        let rdev: u64 = match what {
            What::Event(n) => 13 << 8 | (64 + *n as u64),
            // ALSA's minors: pcmC0D0p 16, pcmC0D0c 24.
            What::Sound(dir) => 116 << 8 | if *dir == crate::sound::CAPTURE { 24 } else { 16 },
            What::PtyMaster(_) => 5 << 8 | 2,
            What::PtySlave(t) => 136 << 8 | t.borrow().number as u64,
            _ => 29 << 8,
        };
        let mut st = [0u8; 144];
        st[8..16].copy_from_slice(&(rdev + 0x1000).to_le_bytes()); // st_ino
        st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        st[24..28].copy_from_slice(&0o020660u32.to_le_bytes()); // st_mode
        st[40..48].copy_from_slice(&rdev.to_le_bytes()); // st_rdev
        st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
        return Step::Done(if copy_to_user(at, &st) { 0 } else { -EFAULT });
    }
    let (inode, mode) = match what {
        What::Reads(pipe) | What::Writes(pipe) | What::Fifo(pipe) => (pipe.borrow().number, 0o010600u32),
        What::Socket(socket) => (socket.borrow().number, 0o140777), // a socket, rwxrwxrwx
        // Hito N13: a file of /proc is r--r--r--, and says it is empty, as Linux's; a folder r-xr-xr-x;
        // an eventfd and a timerfd, rw------- with no kind, as Linux's anonymous inodes.
        What::Made(..) => (fd + 1, 0o100444),
        What::Proposals(_) => (fd + 1, 0o100666),
        What::MadeFolder(_) => (fd + 1, 0o040555),
        What::Counter(_) | What::Timer(_) | What::Inotify(_) | What::Pidfd(_) => (fd + 1, 0o600),
        _ => (fd + 1, 0o010600),
    };
    let mut st = [0u8; 144];
    st[8..16].copy_from_slice(&inode.to_le_bytes()); // st_ino
    st[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
    st[24..28].copy_from_slice(&mode.to_le_bytes()); // st_mode: a pipe, rw-------, or a socket
    st[28..32].copy_from_slice(&p.creds.euid.to_le_bytes());
    st[32..36].copy_from_slice(&p.creds.egid.to_le_bytes());
    st[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
    Step::Done(if copy_to_user(at, &st) { 0 } else { -EFAULT })
}

/// access and faccessat: whether the task may read (4), write (2) or run (1) the path, with
/// its real uid and gid (U1), by Linux's rules for who is not root. Since hito N9 a file of the
/// disk can be written too: in the writable layer.
#[inline(never)]
fn access(p: &mut Task, id: u64, dirfd: u64, at: u64, mode: u64) -> Step {
    if mode > 7 {
        return Step::Done(-EINVAL);
    }
    match look_up(p, id, dirfd, at, true) {
        Ok(a) => {
            let may = p.creds.may(a.uid, a.gid, a.mode, mode as u32, true);
            Step::Done(if may { 0 } else { -EACCES })
        }
        Err(step) => step,
    }
}

/// readlink and readlinkat: where a link points (hito N9), as the server says; up to `size`
/// bytes, with no ending 0, as Linux.
#[inline(never)]
fn readlink(p: &mut Task, id: u64, dirfd: u64, at: u64, buf: u64, size: u64) -> Step {
    // /proc/self/exe and /proc/<pid>/exe (hito N9): the program a process runs; and the links
    // on the way to it (hito N10), for realpath.
    if let Ok(name) = path(at)
        && let Some(link) = proc_link(p, &name)
    {
        if (size as i64) <= 0 {
            return Step::Done(-EINVAL);
        }
        return Step::Done(match link {
            Ok(target) => {
                let n = target.len().min(size as usize);
                if copy_to_user(buf, &target[..n]) { n as i64 } else { -EFAULT }
            }
            Err(e) => e,
        });
    }
    if (size as i64) <= 0 {
        return Step::Done(-EINVAL);
    }
    let name = match path(at) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let full = match absolute(p, dirfd, &name) {
        Ok((full, _)) => full,
        Err(e) => return Step::Done(e),
    };
    let Some(disk_path) = on_disk(&full) else { return Step::Done(-ENOENT) };
    let (n, slot) = match ask(p, id, request(op::READLINK, 0, 0, 0), Some(disk_path)) {
        Ok(answer) => answer,
        Err(step) => return step,
    };
    let n = if n > 0 {
        let mut target = vec![0u8; (n as usize).min(size as usize)];
        storage::data(slot, 0, &mut target);
        if copy_to_user(buf, &target) { target.len() as i64 } else { -EFAULT }
    } else {
        errno(n)
    };
    storage::free(slot);
    Step::Done(n)
}

/// The path of the file the running task's descriptor `fd` has open, if it is one of the disk.
#[cfg(feature = "trace")]
pub(crate) fn fd_path(fd: u64) -> Option<Vec<u8>> {
    match sched::linux_task()?.what(fd)? {
        What::Disk { path, .. } => Some(path.clone()),
        _ => None,
    }
}

/// What readlink says of a path of /proc (hito N10), if it is one the personality has: Hélix
/// has no /proc of its own, only the way to the program a process runs, as realpath walks it
/// (Wine finds itself so). /proc and /proc/<pid> are folders (EINVAL, not links); /proc/self
/// points to the process's number, /proc/thread-self to its thread's; /proc/<pid>/exe to its
/// program. Anything else of /proc is not there (the file server says so).
fn proc_link(p: &Task, name: &[u8]) -> Option<Result<Vec<u8>, i64>> {
    use alloc::format;
    if let Some(exe) = proc_exe(p, name) {
        return Some(Ok(exe));
    }
    let name = name.strip_suffix(b"/").unwrap_or(name);
    if name == b"/proc" {
        return Some(Err(-EINVAL));
    }
    let rest = name.strip_prefix(b"/proc/")?;
    if rest == b"self" {
        return Some(Ok(format!("{}", p.pid).into_bytes()));
    }
    if rest == b"thread-self" {
        return Some(Ok(format!("{}/task/{}", p.pid, sched::current_task().0).into_bytes()));
    }
    let pid: u64 = core::str::from_utf8(rest).ok()?.parse().ok()?;
    Some(if processes::threads(pid).is_empty() { Err(-ENOENT) } else { Err(-EINVAL) })
}

/// What /proc/self/exe or /proc/<pid>/exe points to, if `name` is one of them and the process
/// is there (a process of a boot file has no path: none).
pub(crate) fn proc_exe(p: &Task, name: &[u8]) -> Option<Vec<u8>> {
    let rest = name.strip_prefix(b"/proc/")?.strip_suffix(b"/exe")?;
    let exe = if rest == b"self" || rest == b"thread-self" {
        p.exe.clone()
    } else {
        let pid: u64 = core::str::from_utf8(rest).ok()?.parse().ok()?;
        if pid == p.pid { p.exe.clone() } else { processes::exe_of(pid)? }
    };
    (!exe.is_empty()).then_some(exe)
}

/// chdir: the working directory becomes `at`, if it is a folder.
#[inline(never)]
fn chdir(p: &mut Task, id: u64, at: u64) -> Step {
    let name = match path(at) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let full = match absolute(p, AT_FDCWD as u64, &name) {
        Ok((full, _)) => full,
        Err(e) => return Step::Done(e),
    };
    match look_up(p, id, AT_FDCWD as u64, at, true) {
        Ok(a) if a.is_directory() => {
            p.cwd = full;
            Step::Done(0)
        }
        Ok(_) => Step::Done(-ENOTDIR),
        Err(step) => step,
    }
}

/// fchdir: the working directory becomes the folder `fd` has open.
#[inline(never)]
fn fchdir(p: &mut Task, fd: u64) -> Step {
    match p.what(fd) {
        Some(What::Disk { path, directory: true, .. }) => {
            let path = path.clone();
            p.cwd = path;
            Step::Done(0)
        }
        Some(_) => Step::Done(-ENOTDIR),
        None => Step::Done(-EBADF),
    }
}

// --- Writing (hito N9) ---------------------------------------------------------------------------

/// The calls that write files or change the tree: in the file server's writable layer, over
/// the read-only disk. The law reads each as writing its path (both, for a rename).
#[inline(never)]
fn change(p: &mut Task, id: u64, program: &'static str, nr: u64, f: &TrapFrame) -> Step {
    let (a, b, c, d) = (f.rdi, f.rsi, f.rdx, f.r10);
    match nr {
        PWRITE64 if (d as i64) < 0 => Step::Done(-EINVAL),
        PWRITE64 => match p.what(a) {
            Some(What::Disk { access: 0, .. }) => Step::Done(-EBADF),
            Some(What::Disk { handle, directory: false, path, .. }) => {
                let (handle, path) = (*handle, path.clone());
                modified(write_disk(p, id, handle, &[(b, c)], Some(d)), &path)
            }
            Some(What::Disk { .. }) => Step::Done(-EISDIR),
            // ampliacion.md, I1.
            Some(What::Raw(_)) => match p.file(a) {
                Some(open) => match &open.what {
                    What::Raw(r) => crate::disks::write(p, id, r, &[(b, c)], Some(d)),
                    _ => Step::Done(-EBADF),
                },
                None => Step::Done(-EBADF),
            },
            Some(_) => Step::Done(-ESPIPE),
            None => Step::Done(-EBADF),
        },
        // fallocate (hito N12): only to make a file at least that long (mode 0), as a file of
        // the layer has no blocks to set aside.
        FALLOCATE if b != 0 => Step::Done(-EOPNOTSUPP),
        FALLOCATE if (c as i64) < 0 || (d as i64) <= 0 || c.checked_add(d).is_none_or(|e| e as i64 <= 0) => {
            Step::Done(-EINVAL)
        }
        FALLOCATE => match p.what(a) {
            Some(What::Disk { handle, directory: false, access, path, .. }) if *access != 0 => {
                let (handle, path) = (*handle, path.clone());
                modified(done(p, id, request(op::TRUNCATE, handle, c + d, 1), None), &path)
            }
            Some(What::Disk { directory: false, .. }) => Step::Done(-EBADF),
            Some(What::Disk { .. }) => Step::Done(-EISDIR),
            Some(What::Reads(_) | What::Writes(_)) => Step::Done(-ESPIPE),
            Some(_) => Step::Done(-ENODEV),
            None => Step::Done(-EBADF),
        },
        FTRUNCATE if (b as i64) < 0 => Step::Done(-EINVAL),
        FTRUNCATE => match p.what(a) {
            Some(What::Disk { handle, directory: false, access, path, .. }) if *access != 0 => {
                let (handle, path) = (*handle, path.clone());
                modified(done(p, id, request(op::TRUNCATE, handle, b, 0), None), &path)
            }
            Some(_) => Step::Done(-EINVAL),
            None => Step::Done(-EBADF),
        },
        FCHMOD => match p.what(a) {
            Some(What::Disk { handle, path, directory, .. }) => {
                let (handle, path, folder) = (*handle, path.clone(), *directory);
                attrib(done(p, id, request(op::CHMOD, handle, b & 0o7777, 0), None), &path, folder)
            }
            Some(_) => Step::Done(0), // a pipe, a socket: nothing to keep
            None => Step::Done(-EBADF),
        },
        // Mejora 7: a file of the disk (or its folder) asks the server to keep what is written,
        // all of it, as one commit; on a disk it cannot write, that is 0 at once, as on a tmpfs.
        // Anything else is in memory only.
        // V1: with its handle, so that it goes to the file's volume.
        FSYNC | FDATASYNC | SYNCFS => match p.disk(a) {
            Some((handle, _)) => done(p, id, request(op::SYNC, handle, 0, 0), None),
            // ampliacion.md, I1: a disk whole: its driver's FLUSH.
            None if matches!(p.what(a), Some(What::Raw(_))) => match p.file(a) {
                Some(open) => match &open.what {
                    What::Raw(r) => crate::disks::flush(id, r),
                    _ => Step::Done(-EBADF),
                },
                None => Step::Done(-EBADF),
            },
            None => Step::Done(if p.open(a) { 0 } else { -EBADF }),
        },
        // sync(2) cannot fail: whatever the server says, 0.
        SYNC if !storage::started() => Step::Done(0),
        SYNC => match ask(p, id, request(op::SYNC, 0, 0, 0), None) {
            Ok((_, slot)) => {
                storage::free(slot);
                Step::Done(0)
            }
            Err(Step::Done(_)) => Step::Done(0),
            Err(step) => step,
        },
        TRUNCATE if (b as i64) < 0 => Step::Done(-EINVAL),
        TRUNCATE => on_path(p, id, program, AT_FDCWD as u64, a, request(op::TRUNCATE, 0, b, 0)),
        MKDIR => {
            let mode = b & 0o7777 & !p.umask;
            on_path(p, id, program, AT_FDCWD as u64, a, request(op::MKDIR, 0, mode, 0))
        }
        MKDIRAT => {
            let mode = c & 0o7777 & !p.umask;
            on_path(p, id, program, a, b, request(op::MKDIR, 0, mode, 0))
        }
        RMDIR => on_path(p, id, program, AT_FDCWD as u64, a, request(op::UNLINK, 0, 0, 1)),
        UNLINK => on_path(p, id, program, AT_FDCWD as u64, a, request(op::UNLINK, 0, 0, 0)),
        UNLINKAT if c & !AT_REMOVEDIR != 0 => Step::Done(-EINVAL),
        UNLINKAT => on_path(p, id, program, a, b, request(op::UNLINK, 0, 0, (c & AT_REMOVEDIR != 0) as u64)),
        CHMOD => on_path(p, id, program, AT_FDCWD as u64, a, request(op::CHMOD, 0, b & 0o7777, 0)),
        FCHMODAT => on_path(p, id, program, a, b, request(op::CHMOD, 0, c & 0o7777, 0)),
        // U1: the owner and the group, as the file server lets (-1: as it is).
        CHOWN | LCHOWN => {
            on_path(p, id, program, AT_FDCWD as u64, a, request(op::CHOWN, 0, b as u32 as u64, c as u32 as u64))
        }
        FCHOWNAT => on_path(p, id, program, a, b, request(op::CHOWN, 0, c as u32 as u64, d as u32 as u64)),
        FCHOWN => match p.what(a) {
            Some(What::Disk { handle, path, directory, .. }) => {
                let (handle, path, folder) = (*handle, path.clone(), *directory);
                attrib(done(p, id, request(op::CHOWN, handle, b as u32 as u64, c as u32 as u64), None), &path, folder)
            }
            Some(_) => Step::Done(0), // a pipe, a socket: nothing to keep
            None => Step::Done(-EBADF),
        },
        // C3: what was left of Linux's calls.
        PREADV | PREADV2 if (d as i64) < -1 || (nr == PREADV && (d as i64) < 0) => Step::Done(-EINVAL),
        PREADV2 | PWRITEV2 if f.r9 & !0x1f != 0 => Step::Done(-EOPNOTSUPP),
        PREADV | PREADV2 => match iovecs(b, c) {
            Ok(v) => read(p, id, a, &v, ((d as i64) >= 0).then_some(d)),
            Err(e) => Step::Done(e),
        },
        PWRITEV | PWRITEV2 if (d as i64) < -1 || (nr == PWRITEV && (d as i64) < 0) => Step::Done(-EINVAL),
        PWRITEV2 if d as i64 == -1 => match iovecs(b, c) {
            Ok(v) => write(p, id, a, &v),
            Err(e) => Step::Done(e),
        },
        PWRITEV | PWRITEV2 => match (iovecs(b, c), p.what(a)) {
            (Err(e), _) => Step::Done(e),
            (Ok(_), None) => Step::Done(-EBADF),
            (Ok(_), Some(What::Disk { access: 0, .. })) => Step::Done(-EBADF),
            (Ok(_), Some(What::Disk { directory: true, .. })) => Step::Done(-EISDIR),
            (Ok(v), Some(What::Disk { handle, path, .. })) => {
                let (handle, path) = (*handle, path.clone());
                modified(write_disk(p, id, handle, &v, Some(d)), &path)
            }
            (Ok(_), Some(_)) => Step::Done(-ESPIPE),
        },
        SYNC_FILE_RANGE if (b as i64) < 0 || (c as i64) < 0 || d & !7 != 0 => Step::Done(-EINVAL),
        SYNC_FILE_RANGE => Step::Done(match p.what(a) {
            Some(What::Disk { .. }) => 0, // what is written reaches the disk with its commit
            Some(What::Reads(_) | What::Writes(_) | What::Fifo(_)) => -ESPIPE,
            Some(_) => -EINVAL,
            None => -EBADF,
        }),
        READAHEAD => Step::Done(match p.what(a) {
            Some(What::Disk { directory: false, .. }) => 0,
            Some(_) => -EINVAL,
            None => -EBADF,
        }),
        FCHMODAT2 if f.r10 & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 => Step::Done(-EINVAL),
        FCHMODAT2 if f.r10 & AT_EMPTY_PATH != 0 && path(b).is_ok_and(|n| n.is_empty()) => match p.what(a) {
            Some(What::Disk { handle, path, directory, .. }) => {
                let (handle, path, folder) = (*handle, path.clone(), *directory);
                attrib(done(p, id, request(op::CHMOD, handle, c & 0o7777, 0), None), &path, folder)
            }
            Some(_) => Step::Done(0),
            None => Step::Done(-EBADF),
        },
        FCHMODAT2 => {
            let nofollow = (f.r10 & AT_SYMLINK_NOFOLLOW != 0) as u64;
            on_path(p, id, program, a, b, request(op::CHMOD, 0, c & 0o7777, nofollow))
        }
        // S3: copies in the kernel.
        SENDFILE => crate::copy::sendfile(p, id, a, b, c, d),
        SPLICE => crate::copy::splice(p, id, (a, b), (c, d), f.r8, f.r9),
        TEE => crate::copy::tee(p, id, a, b, c, d),
        COPY_FILE_RANGE => crate::copy::copy_file_range(p, id, (a, b), (c, d), f.r8, f.r9),
        LINK => link(p, id, program, (AT_FDCWD as u64, a), (AT_FDCWD as u64, b), 0),
        LINKAT => link(p, id, program, (a, b), (c, d), f.r8),
        MKNOD => mknod(p, id, program, AT_FDCWD as u64, a, b),
        MKNODAT => mknod(p, id, program, a, b, c),
        SYMLINK => symlink(p, id, program, a, AT_FDCWD as u64, b),
        SYMLINKAT => symlink(p, id, program, a, b, c),
        RENAME => rename(p, id, program, AT_FDCWD as u64, a, AT_FDCWD as u64, b),
        RENAMEAT => rename(p, id, program, a, b, c, d),
        RENAMEAT2 if f.r8 != 0 => Step::Done(-EINVAL), // RENAME_NOREPLACE and the others: not yet
        RENAMEAT2 => rename(p, id, program, a, b, c, d),
        // utimensat: the dates stay those of the disk (2026-11-02): the path has to be there.
        // T3: the dates, kept by the file server: utimensat (futimens without a path), utimes,
        // utime and futimesat.
        UTIMENSAT => match timespecs(c) {
            Ok(times) => set_times(p, id, program, a, b, times, d),
            Err(e) => Step::Done(e),
        },
        UTIMES | FUTIMESAT => {
            let (dirfd, at, tv) = if nr == UTIMES { (AT_FDCWD as u64, a, b) } else { (a, b, c) };
            match timevals(tv) {
                Ok(times) => set_times(p, id, program, dirfd, at, times, 0),
                Err(e) => Step::Done(e),
            }
        }
        UTIME => {
            let mut buf = [0u8; 16];
            let times = if b == 0 {
                [(0, UTIME_NOW); 2]
            } else if copy_from_user(b, &mut buf) {
                let w = |i: usize| i64::from_le_bytes(buf[i..i + 8].try_into().unwrap());
                [(w(0), 0), (w(8), 0)]
            } else {
                return Step::Done(-EFAULT);
            };
            set_times(p, id, program, AT_FDCWD as u64, a, times, 0)
        }
        _ => Step::Done(-ENOSYS),
    }
}

/// C3: sched_getattr(pid, attr, size, flags): SCHED_OTHER, as every thread is (struct sched_attr,
/// its first VER1 56 bytes).
fn sched_getattr(p: &Task, pid: u64, at: u64, size: u64, flags: u64) -> i64 {
    if flags != 0 || (pid as i64) < 0 || size < 48 {
        return -EINVAL;
    }
    if pid != 0 && pid != p.pid && sched::linux_of(pid).is_none() {
        return -ESRCH;
    }
    let n = size.min(56) as usize;
    let mut attr = [0u8; 56];
    attr[..4].copy_from_slice(&(n as u32).to_le_bytes());
    attr[52..56].copy_from_slice(&1024u32.to_le_bytes()); // sched_util_max
    if copy_to_user(at, &attr[..n]) { 0 } else { -EFAULT }
}

/// C3: sched_setattr(pid, attr, flags): SCHED_OTHER, SCHED_BATCH and SCHED_IDLE are taken (the
/// scheduler treats all alike); the real-time ones need a capability nobody has.
fn sched_setattr(p: &Task, pid: u64, at: u64, flags: u64) -> i64 {
    if flags != 0 || (pid as i64) < 0 {
        return -EINVAL;
    }
    if pid != 0 && pid != p.pid && sched::linux_of(pid).is_none() {
        return -ESRCH;
    }
    let mut head = [0u8; 8];
    if !copy_from_user(at, &mut head) {
        return -EFAULT;
    }
    let size = u32::from_le_bytes(head[..4].try_into().unwrap());
    if size != 0 && size < 48 {
        return -7; // E2BIG
    }
    match u32::from_le_bytes(head[4..].try_into().unwrap()) {
        0 | 3 | 5 => 0,
        1 | 2 | 6 => -EPERM,
        _ => -EINVAL,
    }
}

/// C3: membarrier(cmd, flags): each thread of the process that runs on another CPU now goes
/// through a barrier before the call returns: a flush of its CPU's TLB (tlb.rs), whose interrupt
/// is a serializing one. The private commands need their registration first, as Linux's.
fn membarrier(p: &Task, cmd: u64, flags: u64) -> i64 {
    use crate::arch::Global;
    use alloc::collections::BTreeMap;
    static REGISTERED: Global<BTreeMap<u64, u64>> = Global::new(BTreeMap::new());
    let registered = unsafe { &mut *REGISTERED.get() };
    registered.retain(|&pid, _| sched::linux_of(pid).is_some());
    const SUPPORTED: u64 = 1 | 2 | 4 | 8 | 16 | 32 | 64;
    if flags != 0 {
        return -EINVAL;
    }
    let mine = registered.get(&p.pid).copied().unwrap_or(0);
    match cmd {
        0 => return SUPPORTED as i64,
        512 => return mine as i64, // MEMBARRIER_CMD_GET_REGISTRATIONS
        4 | 16 | 64 => {
            *registered.entry(p.pid).or_default() |= cmd;
            return 0;
        }
        8 if mine & 16 == 0 => return -EPERM,
        32 if mine & 64 == 0 => return -EPERM,
        2 if mine & 4 == 0 => return -EPERM,
        1 | 2 | 8 | 32 => {}
        _ => return -EINVAL,
    }
    if crate::tlb::remote(p.root) {
        crate::tlb::changed(p.root);
    }
    0
}

/// C3: get_mempolicy(mode, nodemask, maxnode, addr, flags): one node, 0, and MPOL_DEFAULT.
fn get_mempolicy(mode: u64, mask: u64, maxnode: u64, flags: u64) -> i64 {
    // MPOL_F_NODE (1) asks for the node instead of the mode: 0 either way.
    const MPOL_F_MEMS_ALLOWED: u64 = 4;
    if flags & !7 != 0 {
        return -EINVAL;
    }
    if mode != 0 && !copy_to_user(mode, &0i32.to_le_bytes()) {
        return -EFAULT;
    }
    if mask != 0 && maxnode > 0 {
        let words = maxnode.div_ceil(64) as usize;
        let mut bits = vec![0u8; words * 8];
        if flags & MPOL_F_MEMS_ALLOWED != 0 {
            bits[0] = 1;
        }
        if !copy_to_user(mask, &bits) {
            return -EFAULT;
        }
    }
    0
}

/// T3: utimensat's two timespecs at `at` (none: both now), as (seconds, nanoseconds), checked.
fn timespecs(at: u64) -> Result<[(i64, i64); 2], i64> {
    if at == 0 {
        return Ok([(0, UTIME_NOW); 2]);
    }
    let mut b = [0u8; 32];
    if !copy_from_user(at, &mut b) {
        return Err(-EFAULT);
    }
    let w = |i: usize| i64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let times = [(w(0), w(8)), (w(16), w(24))];
    if times.iter().any(|&(_, ns)| !(0..1_000_000_000).contains(&ns) && ns != UTIME_NOW && ns != UTIME_OMIT) {
        return Err(-EINVAL);
    }
    Ok(times)
}

/// T3: utimes' and futimesat's two timevals (seconds, microseconds), as timespecs.
fn timevals(at: u64) -> Result<[(i64, i64); 2], i64> {
    if at == 0 {
        return Ok([(0, UTIME_NOW); 2]);
    }
    let mut b = [0u8; 32];
    if !copy_from_user(at, &mut b) {
        return Err(-EFAULT);
    }
    let w = |i: usize| i64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let times = [(w(0), w(8)), (w(16), w(24))];
    if times.iter().any(|&(_, us)| !(0..1_000_000).contains(&us)) {
        return Err(-EINVAL);
    }
    Ok(times.map(|(s, us)| (s, us * 1000)))
}

/// T3: sets the dates (access, modification) of the path at `at` from `dirfd`, or (no path) of
/// the file `dirfd` has open, as the file server keeps them (SETTIMES). Both left as they are
/// (UTIME_OMIT) changes nothing.
fn set_times(
    p: &mut Task,
    id: u64,
    program: &'static str,
    dirfd: u64,
    at: u64,
    times: [(i64, i64); 2],
    flags: u64,
) -> Step {
    if flags & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 {
        return Step::Done(-EINVAL);
    }
    let mut data = [0u8; 32];
    for (i, (s, ns)) in times.iter().enumerate() {
        data[i * 16..i * 16 + 8].copy_from_slice(&s.to_le_bytes());
        data[i * 16 + 8..i * 16 + 16].copy_from_slice(&ns.to_le_bytes());
    }
    let name = if at == 0 { Vec::new() } else { path(at).unwrap_or_default() };
    if at == 0 || (name.is_empty() && flags & AT_EMPTY_PATH != 0) {
        // futimens: the file the descriptor has open; a pipe's or a socket's: nothing kept.
        let (handle, path, folder) = match p.what(dirfd) {
            Some(What::Disk { handle, path, directory, .. }) => (*handle, path.clone(), *directory),
            Some(_) => return Step::Done(0),
            None => return Step::Done(-EBADF),
        };
        if times.iter().all(|&(_, ns)| ns == UTIME_OMIT) {
            return Step::Done(0);
        }
        let step = match ask_with(p, id, request(op::SETTIMES, handle, 0, 0), None, &data) {
            Ok((result, slot)) => {
                storage::free(slot);
                Step::Done(errno(result))
            }
            Err(step) => step,
        };
        return attrib(step, &path, folder);
    }
    let full = match to_write(p, id, program, dirfd, &name) {
        Ok(full) => full,
        Err(e) => return Step::Done(e),
    };
    if times.iter().all(|&(_, ns)| ns == UTIME_OMIT) {
        return match look_up_name(p, id, dirfd, &name, flags & AT_SYMLINK_NOFOLLOW == 0) {
            Ok(_) => Step::Done(0),
            Err(step) => step,
        };
    }
    let asked = request(op::SETTIMES, 0, 0, (flags & AT_SYMLINK_NOFOLLOW != 0) as u64);
    let step = match ask_with(p, id, asked, Some(&full), &data) {
        Ok((result, slot)) => {
            storage::free(slot);
            Step::Done(errno(result))
        }
        Err(step) => step,
    };
    attrib(step, &full, false)
}

/// Asks the server `request` (with `path` in its slot) and gives its result.
fn done(p: &mut Task, id: u64, request: Request, path: Option<&[u8]>) -> Step {
    match ask(p, id, request, path) {
        Ok((result, slot)) => {
            storage::free(slot);
            Step::Done(errno(result))
        }
        Err(step) => step,
    }
}

/// The path at `at` (from `dirfd`), absolute, if the law lets `program` write it.
fn to_write(p: &Task, id: u64, program: &'static str, dirfd: u64, name: &[u8]) -> Result<Vec<u8>, i64> {
    let (full, _) = absolute(p, dirfd, name)?;
    if let Ok(text) = core::str::from_utf8(&full)
        && p.waiting.is_none()
        && !immune::law_allows_file(id, program, text, true)
    {
        return Err(-EACCES);
    }
    if on_disk(&full).is_none() {
        return Err(-ENOENT);
    }
    Ok(full)
}

/// `request` on the path at `at` (from `dirfd`), which the law has to let `program` write.
fn on_path(p: &mut Task, id: u64, program: &'static str, dirfd: u64, at: u64, request: Request) -> Step {
    let full = match path(at).and_then(|name| to_write(p, id, program, dirfd, &name)) {
        Ok(full) => full,
        Err(e) => return Step::Done(e),
    };
    let (what, length) = (request.op, request.length);
    let step = done(p, id, request, Some(&full));
    // I2: what it changed, to inotify.
    if matches!(step, Step::Done(0)) && crate::inotify::watched() {
        let path = full.as_slice();
        crate::inotify::changed(match what {
            op::MKDIR => Change::Created { path, folder: true },
            op::MKSOCK => Change::Created { path, folder: false },
            op::UNLINK => Change::Deleted { path, folder: length == 1 },
            op::TRUNCATE => Change::Modified { path },
            _ => Change::Attrib { path, folder: false }, // CHMOD, CHOWN
        });
    }
    step
}

/// I2: a write that ended well (some bytes, or 0 from a truncation) to inotify, IN_MODIFY.
fn modified(step: Step, path: &[u8]) -> Step {
    if matches!(step, Step::Done(n) if n >= 0) && crate::inotify::watched() {
        crate::inotify::changed(Change::Modified { path });
    }
    step
}

/// I2: a change of permissions, owner or dates that ended well, IN_ATTRIB.
fn attrib(step: Step, path: &[u8], folder: bool) -> Step {
    if matches!(step, Step::Done(0)) && crate::inotify::watched() && !path.is_empty() {
        crate::inotify::changed(Change::Attrib { path, folder });
    }
    step
}

/// Two paths for the server, each with its ending 0 but the last (the slot adds it).
fn both(first: &[u8], second: &[u8]) -> Result<Vec<u8>, i64> {
    if first.len() + 1 + second.len() > crate::storage::protocol::PATH_MAX {
        return Err(-ENAMETOOLONG);
    }
    let mut out = Vec::with_capacity(first.len() + 1 + second.len());
    out.extend_from_slice(first);
    out.push(0);
    out.extend_from_slice(second);
    Ok(out)
}

/// L2: link and linkat: `to` becomes another name of the file at `from`, each (folder's
/// descriptor, path). Its last link is followed only with AT_SYMLINK_FOLLOW; with AT_EMPTY_PATH
/// and no path, the file the descriptor has open is the one; and /proc/self/fd/N, followed, is
/// descriptor N's file (GLib names a file it made with O_TMPFILE so). Both names on one volume
/// (EXDEV otherwise, as rename).
fn link(p: &mut Task, id: u64, program: &'static str, from: (u64, u64), to: (u64, u64), flags: u64) -> Step {
    if flags & !(AT_SYMLINK_FOLLOW | AT_EMPTY_PATH) != 0 {
        return Step::Done(-EINVAL);
    }
    let to_full = match path(to.1).and_then(|name| to_write(p, id, program, to.0, &name)) {
        Ok(full) => full,
        Err(e) => return Step::Done(e),
    };
    let from_name = match path(from.1) {
        Ok(name) => name,
        Err(e) => return Step::Done(e),
    };
    let by_fd = if from_name.is_empty() && flags & AT_EMPTY_PATH != 0 {
        Some(from.0)
    } else if flags & AT_SYMLINK_FOLLOW != 0 {
        proc_fd(p, &from_name)
    } else {
        None
    };
    if from_name.is_empty() && by_fd.is_none() {
        return Step::Done(-ENOENT);
    }
    let (step, source) = match by_fd {
        Some(fd) => match p.what(fd) {
            Some(What::Disk { directory: true, .. }) => return Step::Done(-EPERM),
            Some(What::Disk { handle, path: source, .. }) => {
                if storage::volume_of(source) != storage::volume_of(&to_full) {
                    return Step::Done(-EXDEV);
                }
                let (handle, source) = (*handle, source.clone());
                (done(p, id, request(op::LINK, handle, 1, 0), Some(&to_full)), source)
            }
            Some(_) => return Step::Done(-ENOENT), // a pipe, a socket: nothing with a name
            None => return Step::Done(-EBADF),
        },
        None => {
            let from_full = match to_write(p, id, program, from.0, &from_name) {
                Ok(full) => full,
                Err(e) => return Step::Done(e),
            };
            if storage::volume_of(&from_full) != storage::volume_of(&to_full) {
                return Step::Done(-EXDEV);
            }
            let follow = (flags & AT_SYMLINK_FOLLOW != 0) as u64;
            match both(&from_full, &to_full) {
                Ok(both) => (done(p, id, request(op::LINK, 0, 0, follow), Some(&both)), from_full),
                Err(e) => return Step::Done(e),
            }
        }
    };
    // I2: IN_CREATE for the new name, IN_ATTRIB (its links) for the file.
    if matches!(step, Step::Done(0)) && crate::inotify::watched() {
        crate::inotify::changed(Change::Created { path: &to_full, folder: false });
        crate::inotify::changed(Change::Attrib { path: &source, folder: false });
    }
    step
}

/// "/proc/self/fd/N" (or the process's own number for "self"): N.
fn proc_fd(p: &Task, name: &[u8]) -> Option<u64> {
    let rest = name.strip_prefix(b"/proc/")?;
    let slash = rest.iter().position(|&c| c == b'/')?;
    let (who, n) = (&rest[..slash], &rest[slash + 1..]);
    let n = n.strip_prefix(b"fd/")?;
    let mine = who == b"self" || core::str::from_utf8(who).ok()?.parse::<u64>().ok()? == p.pid;
    let n: u64 = core::str::from_utf8(n).ok()?.parse().ok()?;
    mine.then_some(n)
}

/// F2: mknod and mknodat: a named pipe (S_IFIFO), a socket's name (S_IFSOCK) or an empty file
/// (S_IFREG, or no type), with `mode`'s permissions less the umask; a device needs a capability
/// nobody has (EPERM), and a folder is mkdir's (EPERM, as Linux).
fn mknod(p: &mut Task, id: u64, program: &'static str, dirfd: u64, at: u64, mode: u64) -> Step {
    let perms = mode & 0o7777 & !p.umask;
    match mode & 0o170000 {
        0o010000 => on_path(p, id, program, dirfd, at, request(op::MKSOCK, 0, perms, 1)),
        0o140000 => on_path(p, id, program, dirfd, at, request(op::MKSOCK, 0, perms, 0)),
        0 | 0o100000 => {
            let full = match path(at).and_then(|name| to_write(p, id, program, dirfd, &name)) {
                Ok(full) => full,
                Err(e) => return Step::Done(e),
            };
            match ask(p, id, request(op::CREATE, 0, perms, O_CREAT | O_EXCL | 1), Some(&full)) {
                Ok((handle, slot)) => {
                    storage::free(slot);
                    if handle < 0 {
                        return Step::Done(errno(handle));
                    }
                    storage::close_handle(handle as u64);
                    if crate::inotify::watched() {
                        crate::inotify::changed(Change::Created { path: &full, folder: false });
                    }
                    Step::Done(0)
                }
                Err(step) => step,
            }
        }
        0o020000 | 0o060000 | 0o040000 => Step::Done(-EPERM),
        _ => Step::Done(-EINVAL),
    }
}

/// symlink and symlinkat: a link at `at` (from `dirfd`) that points to `target`, as it is.
fn symlink(p: &mut Task, id: u64, program: &'static str, target: u64, dirfd: u64, at: u64) -> Step {
    let target = match path(target) {
        Ok(t) if t.is_empty() => return Step::Done(-ENOENT),
        Ok(t) => t,
        Err(e) => return Step::Done(e),
    };
    let full = match path(at).and_then(|name| to_write(p, id, program, dirfd, &name)) {
        Ok(full) => full,
        Err(e) => return Step::Done(e),
    };
    let step = match both(&target, &full) {
        Ok(both) => done(p, id, request(op::SYMLINK, 0, 0, 0), Some(&both)),
        Err(e) => Step::Done(e),
    };
    // I2: IN_CREATE.
    if matches!(step, Step::Done(0)) && crate::inotify::watched() {
        crate::inotify::changed(Change::Created { path: &full, folder: false });
    }
    step
}

/// rename, renameat and renameat2: the name `from` becomes `to` (what `to` named goes).
fn rename(p: &mut Task, id: u64, program: &'static str, from_dir: u64, from: u64, to_dir: u64, to: u64) -> Step {
    let from = path(from).and_then(|name| to_write(p, id, program, from_dir, &name));
    let to = path(to).and_then(|name| to_write(p, id, program, to_dir, &name));
    match (from, to) {
        // V1: from one volume to the other, as from one file system to another on Linux.
        (Ok(from), Ok(to)) if storage::volume_of(&from) != storage::volume_of(&to) => Step::Done(-EXDEV),
        (Ok(from), Ok(to)) => match both(&from, &to) {
            Ok(both) => {
                let step = done(p, id, request(op::RENAME, 0, 0, 0), Some(&both));
                // I2: IN_MOVED_FROM and IN_MOVED_TO, with one cookie.
                if matches!(step, Step::Done(0)) && crate::inotify::watched() {
                    let cookie = crate::inotify::cookie();
                    crate::inotify::changed(Change::Moved { from: &from, to: &to, cookie });
                }
                step
            }
            Err(e) => Step::Done(e),
        },
        (Err(e), _) | (_, Err(e)) => Step::Done(e),
    }
}

/// bind of an AF_UNIX socket to a path (hito N9, sockets.rs): its name, made in the writable
/// layer as a socket, with the permissions Linux gives it (0777 less the umask). Its attributes,
/// or why not (EADDRINUSE if the name is taken).
pub(crate) fn make_socket(p: &mut Task, id: u64, name: &[u8]) -> Result<Attributes, Step> {
    let program = sched::current_task().1;
    let full = to_write(p, id, program, AT_FDCWD as u64, name).map_err(Step::Done)?;
    let mode = 0o777 & !p.umask;
    let (result, slot) = ask(p, id, request(op::MKSOCK, 0, mode, 0), Some(&full))?;
    let attributes = storage::attributes(slot);
    storage::free(slot);
    match result {
        0 => {
            // I2: a socket's name made is IN_CREATE, as any file.
            if crate::inotify::watched() {
                crate::inotify::changed(Change::Created { path: &full, folder: false });
            }
            Ok(attributes)
        }
        r if r == crate::storage::protocol::error::EXISTS => Err(Step::Done(-98)), // EADDRINUSE
        r => Err(Step::Done(errno(r))),
    }
}

/// poll(fds, n, timeout) and ppoll(fds, n, timeout, mask, size): what is ready now; if
/// nothing, the thread waits (hito N8) until something is, its time runs out, or a signal
/// cuts it short (EINTR). ppoll's mask is the thread's while it waits.
#[inline(never)]
fn poll_wait(p: &mut Task, frame: *mut TrapFrame, nr: u64) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (at, count) = (f.rdi, f.rsi);
    let now = TICKS.load(Ordering::Relaxed);
    let masked = nr == PPOLL && f.r10 != 0;
    let until = match p.poll_until {
        Some(until) => until,
        None => {
            let until = if nr == POLL {
                let ms = f.rdx as i32;
                (ms >= 0).then(|| now + (ms as u64 * 1_000_000).div_ceil(NS_PER_TICK))
            } else if f.rdx == 0 {
                None
            } else {
                match deadline(f.rdx, false, false) {
                    Ok(until) => Some(until),
                    Err(e) => return signals::done(frame, e),
                }
            };
            if masked {
                let mut m = [0u8; 8];
                if f.r8 != 8 {
                    return signals::done(frame, -EINVAL);
                }
                if !copy_from_user(f.r10, &mut m) {
                    return signals::done(frame, -EFAULT);
                }
                signals::swap_mask(p, u64::from_le_bytes(m));
            }
            p.poll_until = Some(until);
            until
        }
    };
    let ready = poll(p, at, count);
    let finish = |p: &mut Task, frame: *mut TrapFrame, result: i64| {
        p.poll_until = None;
        if masked {
            signals::restore_mask(p);
        }
        signals::done(frame, result)
    };
    if ready != 0 || until.is_some_and(|u| now >= u) {
        return finish(p, frame, ready);
    }
    if signals::cut_short() {
        p.poll_until = None;
        return signals::interrupted(frame, false);
    }
    // Woken by any of them when it changes, or by the first timerfd's alarm (hito N13).
    let id = sched::current_task().0;
    let mut until = until;
    for i in 0..count.min(1024) {
        let mut pfd = [0u8; 8];
        if !copy_from_user(at + i * 8, &mut pfd) {
            break;
        }
        let fd = i32::from_le_bytes(pfd[..4].try_into().unwrap());
        match p.what(fd as u64) {
            Some(What::Reads(pipe) | What::Writes(pipe) | What::Fifo(pipe)) => pipe.borrow_mut().wait(id),
            Some(What::Socket(socket)) => sockets::register_poll(socket, id),
            Some(What::Event(n)) => input::wait(*n, id),
            Some(What::Framebuffer) => crate::consoles::wait(id), // ampliacion.md, B1
            Some(What::PtyMaster(t) | What::PtySlave(t)) => t.borrow_mut().wait(id),
            Some(What::Counter(c)) => c.borrow_mut().wait(id),
            Some(What::Inotify(n)) => crate::inotify::wait(n, id),
            Some(What::Pidfd(pid)) => crate::pidfd::wait(*pid, id),
            Some(What::Timer(t)) => {
                let mut t = t.borrow_mut();
                t.wait(id);
                if let Some(next) = t.next() {
                    until = Some(until.map_or(next, |u| u.min(next)));
                }
            }
            _ => {}
        }
    }
    match until {
        Some(until) => sched::wait_until(until, frame),
        None => sched::wait_for_answer(frame),
    }
}

/// ampliacion.md, X1: select(n, readfds, writefds, exceptfds, timeval) and pselect6(n, readfds,
/// writefds, exceptfds, timespec, {mask, its size}), as Linux: poll's readiness (fd_revents) over
/// the three sets of descriptors below `n` (read: POLLIN, POLLHUP or POLLERR; write: POLLOUT or
/// POLLERR; except: POLLPRI), EBADF for one set that is not open. With none ready, the thread
/// waits as in poll until one is, its time runs out, or a signal cuts it short (EINTR). When it
/// answers, the sets say what is ready, and the timeout what was left of it.
#[inline(never)]
fn select_wait(p: &mut Task, frame: *mut TrapFrame, nr: u64) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (n, sets, timeout) = (f.rdi, [f.rsi, f.rdx, f.r10], f.r8);
    if n > 1024 {
        return signals::done(frame, -EINVAL);
    }
    // pselect6's mask: a pointer to {the mask, its size}.
    let mut mask_at = 0;
    if nr == PSELECT6 && f.r9 != 0 {
        let mut m = [0u8; 16];
        if !copy_from_user(f.r9, &mut m) {
            return signals::done(frame, -EFAULT);
        }
        mask_at = u64::from_le_bytes(m[..8].try_into().unwrap());
        if mask_at != 0 && u64::from_le_bytes(m[8..].try_into().unwrap()) != 8 {
            return signals::done(frame, -EINVAL);
        }
    }
    let masked = mask_at != 0;
    let now = TICKS.load(Ordering::Relaxed);
    let until = match p.poll_until {
        Some(until) => until,
        None => {
            let until = if timeout == 0 {
                None
            } else if nr == PSELECT6 {
                match deadline(timeout, false, false) {
                    Ok(until) => Some(until),
                    Err(e) => return signals::done(frame, e),
                }
            } else {
                let mut tv = [0u8; 16];
                if !copy_from_user(timeout, &mut tv) {
                    return signals::done(frame, -EFAULT);
                }
                let (s, us) =
                    (i64::from_le_bytes(tv[..8].try_into().unwrap()), i64::from_le_bytes(tv[8..].try_into().unwrap()));
                if s < 0 || !(0..1_000_000).contains(&us) {
                    return signals::done(frame, -EINVAL);
                }
                Some(now + (s as u64 * 1_000_000_000 + us as u64 * 1000).div_ceil(NS_PER_TICK))
            };
            if masked {
                let mut m = [0u8; 8];
                if !copy_from_user(mask_at, &mut m) {
                    return signals::done(frame, -EFAULT);
                }
                signals::swap_mask(p, u64::from_le_bytes(m));
            }
            p.poll_until = Some(until);
            until
        }
    };
    // The sets asked, a word for each 64 descriptors.
    let words = n.div_ceil(64) as usize;
    let mut asked = [[0u64; 16]; 3];
    for (k, &at) in sets.iter().enumerate() {
        if at == 0 {
            continue;
        }
        let mut raw = [0u8; 128];
        if !copy_from_user(at, &mut raw[..words * 8]) {
            p.poll_until = None;
            if masked {
                signals::restore_mask(p);
            }
            return signals::done(frame, -EFAULT);
        }
        for w in 0..words {
            asked[k][w] = u64::from_le_bytes(raw[w * 8..w * 8 + 8].try_into().unwrap());
        }
    }
    // The bits above `n` are not looked at.
    if n % 64 != 0 {
        for set in &mut asked {
            set[words - 1] &= (1u64 << (n % 64)) - 1;
        }
    }
    let mut ready = [[0u64; 16]; 3];
    let mut count = 0i64;
    let mut bad = false;
    for fd in 0..n as usize {
        let (w, bit) = (fd / 64, 1u64 << (fd % 64));
        if (asked[0][w] | asked[1][w] | asked[2][w]) & bit == 0 {
            continue;
        }
        let revents = fd_revents(p, fd as i32, 1 | 2 | 4);
        if revents & 0x20 != 0 {
            bad = true;
            break;
        }
        let got = [revents & (1 | 8 | 0x10) != 0, revents & (4 | 8) != 0, revents & 2 != 0];
        for k in 0..3 {
            if got[k] && asked[k][w] & bit != 0 {
                ready[k][w] |= bit;
                count += 1;
            }
        }
    }
    let finish = |p: &mut Task, frame: *mut TrapFrame, result: i64| {
        p.poll_until = None;
        if masked {
            signals::restore_mask(p);
        }
        signals::done(frame, result)
    };
    if bad {
        return finish(p, frame, -EBADF);
    }
    if count != 0 || until.is_some_and(|u| now >= u) {
        for (k, &at) in sets.iter().enumerate() {
            if at == 0 {
                continue;
            }
            let bytes: Vec<u8> = ready[k][..words].iter().flat_map(|w| w.to_le_bytes()).collect();
            if !copy_to_user(at, &bytes) {
                return finish(p, frame, -EFAULT);
            }
        }
        // What was left of the time, as Linux writes it back.
        if let Some(u) = until {
            let left = u.saturating_sub(now) * NS_PER_TICK;
            let (s, sub) = (left / 1_000_000_000, left % 1_000_000_000);
            let second = if nr == PSELECT6 { sub } else { sub / 1000 };
            let mut out = [0u8; 16];
            out[..8].copy_from_slice(&s.to_le_bytes());
            out[8..].copy_from_slice(&second.to_le_bytes());
            let _ = copy_to_user(timeout, &out);
        }
        return finish(p, frame, count);
    }
    if signals::cut_short() {
        p.poll_until = None;
        if masked {
            signals::restore_mask(p);
        }
        return signals::interrupted(frame, false);
    }
    // Woken by any of them when it changes, as poll is.
    let id = sched::current_task().0;
    let mut until = until;
    for fd in 0..n as usize {
        let (w, bit) = (fd / 64, 1u64 << (fd % 64));
        if (asked[0][w] | asked[1][w] | asked[2][w]) & bit == 0 {
            continue;
        }
        match p.what(fd as u64) {
            Some(What::Reads(pipe) | What::Writes(pipe) | What::Fifo(pipe)) => pipe.borrow_mut().wait(id),
            Some(What::Socket(socket)) => sockets::register_poll(socket, id),
            Some(What::Event(n)) => input::wait(*n, id),
            Some(What::Framebuffer) => crate::consoles::wait(id),
            Some(What::PtyMaster(t) | What::PtySlave(t)) => t.borrow_mut().wait(id),
            Some(What::Counter(c)) => c.borrow_mut().wait(id),
            Some(What::Inotify(n)) => crate::inotify::wait(n, id),
            Some(What::Pidfd(pid)) => crate::pidfd::wait(*pid, id),
            Some(What::Timer(t)) => {
                let mut t = t.borrow_mut();
                t.wait(id);
                if let Some(next) = t.next() {
                    until = Some(until.map_or(next, |u| u.min(next)));
                }
            }
            _ => {}
        }
    }
    match until {
        Some(until) => sched::wait_until(until, frame),
        None => sched::wait_for_answer(frame),
    }
}

fn poll(p: &Task, at: u64, count: u64) -> i64 {
    if count > 1024 {
        return -EINVAL;
    }
    let mut ready = 0;
    for i in 0..count {
        let mut pfd = [0u8; 8];
        if !copy_from_user(at + i * 8, &mut pfd) {
            return -EFAULT;
        }
        let fd = i32::from_le_bytes(pfd[..4].try_into().unwrap());
        let events = u16::from_le_bytes(pfd[4..6].try_into().unwrap());
        let revents = fd_revents(p, fd, events);
        pfd[6..8].copy_from_slice(&revents.to_le_bytes());
        if !copy_to_user(at + i * 8, &pfd) {
            return -EFAULT;
        }
        ready += (revents != 0) as i64;
    }
    ready
}

/// What is ready now on descriptor `fd`, of the events `events` asks for (and POLLNVAL,
/// POLLHUP, POLLERR whatever they are): poll's per-fd answer, shared with epoll (hito N15).
fn fd_revents(p: &Task, fd: i32, events: u16) -> u16 {
    match p.what(fd as u64) {
        _ if fd < 0 => 0,
        None => 0x20,                                                                         // POLLNVAL
        Some(What::Input(_)) => events & 1, // POLLIN: what is left, or its end, is always there
        Some(What::Disk { .. }) => events & 5, // a file is always ready, as on Linux
        Some(What::Output(_)) => events & 4, // POLLOUT
        Some(What::Null(_)) => events & 5,  // always ready, as on Linux
        Some(What::Login | What::Passwd | What::First) => events & 4, // U1, U2, N14.2: written, never read
        Some(What::Netlink(nl)) => (if nl.borrow().readable() { 1 } else { 0 } | 4) & events, // R1
        Some(What::Socket(socket)) => socket.borrow().events(events),
        // A pipe, as Linux says: POLLIN with bytes, POLLHUP with no writers; POLLOUT with
        // room, POLLERR with no readers.
        Some(What::Reads(pipe)) => {
            let pipe = pipe.borrow();
            (if pipe.len() > 0 { events & 1 } else { 0 }) | if pipe.writers() == 0 { 0x10 } else { 0 }
        }
        Some(What::Writes(pipe)) => {
            let pipe = pipe.borrow();
            (if pipe.len() < crate::pipes::SIZE { events & 4 } else { 0 }) | if pipe.readers() == 0 { 8 } else { 0 }
        }
        // F2: a named pipe opened both ways: it is its own reader and writer.
        Some(What::Fifo(pipe)) => {
            let pipe = pipe.borrow();
            (if pipe.len() > 0 { events & 1 } else { 0 }) | if pipe.len() < crate::pipes::SIZE { events & 4 } else { 0 }
        }
        // ampliacion.md, B1: POLLPRI when its console came to the front or went behind.
        Some(What::Framebuffer) => events & 5 | if crate::consoles::changed(p.pid) { events & 2 } else { 0 },
        // ampliacion.md, D4: POLLOUT with room in the buffer, POLLERR when it ran dry.
        Some(What::Sound(dir)) => crate::sound::poll(*dir, events),
        Some(What::PtyMaster(t)) => crate::tty::poll(t, true, events),
        Some(What::PtySlave(t)) => crate::tty::poll(t, false, events),
        Some(What::Made(..) | What::MadeFolder(_) | What::Random | What::Proposals(_)) => events & 5,
        Some(What::Raw(_)) => events & 5, // I1: as a file
        Some(What::Counter(c)) => c.borrow().events(events),
        Some(What::Inotify(n)) => crate::inotify::events(n, events),
        Some(What::Pidfd(pid)) => crate::pidfd::events(*pid, events),
        Some(What::Timer(t)) => t.borrow_mut().events(events),
        Some(What::Event(n)) => {
            if input::gone(*n) {
                0x18 // POLLERR | POLLHUP: unplugged (D5)
            } else if input::ready(*n) && crate::consoles::may_read(p.pid) {
                events & 1
            } else {
                0
            }
        }
        // Hito N15: an epoll fd is readable (POLLIN) when any of what it watches is ready.
        Some(What::Epoll(e)) => {
            if e.borrow().interest.iter().any(|it| fd_revents(p, it.fd as i32, epoll_to_poll(it.events)) != 0) {
                events & 1
            } else {
                0
            }
        }
    }
}

/// Development (wakes.rs): what Linux thread `p`, waiting in the call its `frame` made, waits
/// for, as text, and whether some of it is there already: a descriptor ready for what it asked,
/// or a futex word that is no longer the value it waited on. A thread that waits for something
/// that is there lost its wakeup.
#[inline(never)]
pub fn waiting_for(p: &Task, frame: &TrapFrame) -> (alloc::string::String, bool) {
    use core::fmt::Write;
    let mut s = alloc::string::String::new();
    let mut ready = false;
    let one = |s: &mut alloc::string::String, fd: i32, events: u16| -> bool {
        let what = p.what(fd as u64);
        let kind = match what {
            None => "none",
            Some(What::Socket(sk)) => {
                if sockets::backs_network(sk) {
                    "net"
                } else {
                    "sock"
                }
            }
            Some(What::Reads(_)) => "pipe-r",
            Some(What::Writes(_)) => "pipe-w",
            Some(What::Counter(_)) => "eventfd",
            Some(What::Timer(_)) => "timerfd",
            Some(What::Inotify(_)) => "inotify",
            Some(What::Pidfd(_)) => "pidfd",
            Some(What::Event(_)) => "evdev",
            Some(What::Epoll(_)) => "epoll",
            Some(What::PtyMaster(_) | What::PtySlave(_)) => "pty",
            Some(What::Framebuffer) => "fb",
            Some(What::Netlink(_)) => "netlink",
            Some(What::Disk { .. }) => "disk",
            Some(_) => "other",
        };
        // Only what can make a thread wait counts: a file of the disk is always "ready".
        let counts =
            matches!(kind, "sock" | "net" | "pipe-r" | "pipe-w" | "eventfd" | "timerfd" | "evdev" | "epoll" | "pty");
        let r = if counts { fd_revents(p, fd, events) } else { 0 };
        let _ = write!(s, " {fd}:{kind}/{events:#x}={r:#x}");
        r != 0
    };
    let peek = |at: u64, out: &mut [u8]| -> bool {
        for (i, b) in out.iter_mut().enumerate() {
            match memory::translate(p.root, at + i as u64) {
                Some(phys) => *b = unsafe { *memory::virt(phys) },
                None => return false,
            }
        }
        true
    };
    let nr = frame.rax;
    match nr {
        POLL | PPOLL => {
            let _ = write!(s, "{} n={} timeout={:#x}", if nr == POLL { "poll" } else { "ppoll" }, frame.rsi, frame.rdx);
            for i in 0..frame.rsi.min(64) {
                let mut pfd = [0u8; 8];
                if !peek(frame.rdi + i * 8, &mut pfd) {
                    s.push_str(" ?");
                    break;
                }
                let fd = i32::from_le_bytes(pfd[..4].try_into().unwrap());
                let events = u16::from_le_bytes(pfd[4..6].try_into().unwrap());
                if fd >= 0 {
                    ready |= one(&mut s, fd, events);
                }
            }
        }
        EPOLL_WAIT | EPOLL_PWAIT => {
            let _ = write!(s, "epoll_wait epfd={} timeout={}", frame.rdi, frame.r10 as i32);
            if let Some(open) = p.file(frame.rdi)
                && let What::Epoll(e) = &open.what
            {
                let items: Vec<(u64, u32)> = e.borrow().interest.iter().map(|it| (it.fd, it.events)).collect();
                for (fd, events) in items {
                    ready |= one(&mut s, fd as i32, epoll_to_poll(events));
                }
            }
        }
        READ | READV | RECVFROM | RECVMSG | RECVMMSG | ACCEPT | ACCEPT4 => {
            let _ = write!(s, "read-like call {nr}");
            ready |= one(&mut s, frame.rdi as i32, 1);
        }
        WRITE | WRITEV | SENDTO | SENDMSG | SENDMMSG => {
            let _ = write!(s, "write-like call {nr}");
            ready |= one(&mut s, frame.rdi as i32, 4);
        }
        FUTEX => {
            let mut w = [0u8; 4];
            let now = if peek(frame.rdi, &mut w) { Some(u32::from_le_bytes(w)) } else { None };
            let woken = p.futex.as_ref().map(|w| w.woken);
            let _ = write!(
                s,
                "futex op={:#x} at={:#x} val={:#x} word={now:x?} woken={woken:?}",
                frame.rsi, frame.rdi, frame.rdx as u32
            );
            let op = frame.rsi & !(128 | 256);
            ready = (op == 0 || op == 9) && now.is_some_and(|v| v != frame.rdx as u32) && woken == Some(false);
        }
        _ => {
            let _ = write!(s, "call {nr} ({:#x}, {:#x}, {:#x})", frame.rdi, frame.rsi, frame.rdx);
        }
    }
    (s, ready)
}

// --- epoll (hito N15) ---------------------------------------------------------------------
//
// epoll over every descriptor poll handles (sockets of both kinds, pipes, files, eventfd and
// timerfd). Level-triggered: epoll_wait reports whatever is ready each time it is called, as
// poll does; EPOLLET is accepted and treated as level. The poll bits and the epoll bits are the
// same values for IN/OUT/PRI/ERR/HUP/RDHUP, so the two translate by keeping the low 16 bits.

const EPOLL_CTL_ADD: u64 = 1;
const EPOLL_CTL_DEL: u64 = 2;
const EPOLL_CTL_MOD: u64 = 3;
const EPOLLERR: u32 = 8;
const EPOLLHUP: u32 = 0x10;
/// One epoll_event: a u32 of events and a u64 of the caller's data, packed (12 bytes).
const EPOLL_EVENT: u64 = 12;

/// The poll events an epoll interest asks for (its low 16 bits; EPOLLET and EPOLLONESHOT are
/// above bit 16 and drop out).
fn epoll_to_poll(events: u32) -> u16 {
    (events & 0xffff) as u16
}

/// epoll_create (its size is ignored, must be positive) and epoll_create1 (only EPOLL_CLOEXEC).
fn epoll_create(p: &mut Task, nr: u64, arg: u64) -> i64 {
    let cloexec = if nr == EPOLL_CREATE1 {
        if arg & !O_CLOEXEC != 0 {
            return -EINVAL;
        }
        arg & O_CLOEXEC != 0
    } else {
        if (arg as i64) <= 0 {
            return -EINVAL;
        }
        false
    };
    let Some(fd) = p.free_fd(0) else { return -EMFILE };
    let open = Open::new(What::Epoll(RefCell::new(Epoll { interest: Vec::new() })));
    p.put(fd, Fd { open, cloexec });
    fd as i64
}

/// epoll_ctl(epfd, op, fd, event): add, change or drop what `epfd` watches on `fd`.
fn epoll_ctl(p: &mut Task, epfd: u64, op: u64, fd: u64, ev: u64) -> i64 {
    let Some(open) = p.file(epfd) else { return -EBADF };
    let What::Epoll(epoll) = &open.what else { return -EINVAL };
    if !p.open(fd) {
        return -EBADF;
    }
    if fd == epfd {
        return -EINVAL; // an epoll fd cannot watch itself
    }
    let (events, data) = if op == EPOLL_CTL_DEL {
        (0, 0)
    } else {
        let mut e = [0u8; EPOLL_EVENT as usize];
        if !copy_from_user(ev, &mut e) {
            return -EFAULT;
        }
        (u32::from_le_bytes(e[..4].try_into().unwrap()), u64::from_le_bytes(e[4..12].try_into().unwrap()))
    };
    let mut ep = epoll.borrow_mut();
    let pos = ep.interest.iter().position(|it| it.fd == fd);
    match op {
        EPOLL_CTL_ADD if pos.is_some() => -EEXIST,
        EPOLL_CTL_ADD => {
            ep.interest.push(EpollItem { fd, events, data });
            0
        }
        EPOLL_CTL_MOD => match pos {
            Some(i) => {
                ep.interest[i].events = events;
                ep.interest[i].data = data;
                0
            }
            None => -ENOENT,
        },
        EPOLL_CTL_DEL => match pos {
            Some(i) => {
                ep.interest.remove(i);
                0
            }
            None => -ENOENT,
        },
        _ => -EINVAL,
    }
}

/// epoll_wait(epfd, events, maxevents, timeout) and epoll_pwait (with a mask while it waits):
/// what is ready now; if nothing, the thread waits as poll does, until something is, the time
/// runs out, or a signal cuts it short.
#[inline(never)]
fn epoll_wait(p: &mut Task, frame: *mut TrapFrame, nr: u64) -> *mut TrapFrame {
    let f = unsafe { &mut *frame };
    let (epfd, out, maxevents) = (f.rdi, f.rsi, f.rdx as i64);
    if maxevents <= 0 {
        return signals::done(frame, -EINVAL);
    }
    let Some(open) = p.file(epfd) else { return signals::done(frame, -EBADF) };
    let What::Epoll(epoll) = &open.what else { return signals::done(frame, -EINVAL) };
    let now = TICKS.load(Ordering::Relaxed);
    let masked = (nr == EPOLL_PWAIT || nr == EPOLL_PWAIT2) && f.r8 != 0;
    let until = match p.poll_until {
        Some(until) => until,
        None => {
            let until = if nr == EPOLL_PWAIT2 {
                // C3: a timespec (none: no limit), read only this first time.
                match f.r10 {
                    0 => None,
                    at => {
                        let mut ts = [0u8; 16];
                        if !copy_from_user(at, &mut ts) {
                            return signals::done(frame, -EFAULT);
                        }
                        let (s, ns) = (
                            i64::from_le_bytes(ts[..8].try_into().unwrap()),
                            i64::from_le_bytes(ts[8..].try_into().unwrap()),
                        );
                        if s < 0 || !(0..1_000_000_000).contains(&ns) {
                            return signals::done(frame, -EINVAL);
                        }
                        Some(
                            now + (s as u64)
                                .saturating_mul(1_000_000_000)
                                .saturating_add(ns as u64)
                                .div_ceil(NS_PER_TICK),
                        )
                    }
                }
            } else {
                let ms = f.r10 as i32;
                (ms >= 0).then(|| now + (ms as u64 * 1_000_000).div_ceil(NS_PER_TICK))
            };
            if masked {
                if f.r9 != 8 {
                    return signals::done(frame, -EINVAL);
                }
                let mut m = [0u8; 8];
                if !copy_from_user(f.r8, &mut m) {
                    return signals::done(frame, -EFAULT);
                }
                signals::swap_mask(p, u64::from_le_bytes(m));
            }
            p.poll_until = Some(until);
            until
        }
    };
    // What it watches, copied out so no borrow is held while readiness is computed.
    let items: Vec<(u64, u32, u64)> = epoll.borrow().interest.iter().map(|it| (it.fd, it.events, it.data)).collect();
    let finish_wait = |p: &mut Task, frame: *mut TrapFrame, result: i64| {
        p.poll_until = None;
        if masked {
            signals::restore_mask(p);
        }
        signals::done(frame, result)
    };
    let mut out_events: Vec<(u32, u64)> = Vec::new();
    for &(fd, events, data) in &items {
        let revents = fd_revents(p, fd as i32, epoll_to_poll(events));
        if revents != 0 {
            let ready = (revents as u32) & (events | EPOLLERR | EPOLLHUP);
            if ready != 0 {
                out_events.push((ready, data));
                if out_events.len() as i64 >= maxevents {
                    break;
                }
            }
        }
    }
    if !out_events.is_empty() || until.is_some_and(|u| now >= u) {
        for (i, &(ev, data)) in out_events.iter().enumerate() {
            let mut rec = [0u8; EPOLL_EVENT as usize];
            rec[..4].copy_from_slice(&ev.to_le_bytes());
            rec[4..12].copy_from_slice(&data.to_le_bytes());
            if !copy_to_user(out + i as u64 * EPOLL_EVENT, &rec) {
                return finish_wait(p, frame, -EFAULT);
            }
        }
        return finish_wait(p, frame, out_events.len() as i64);
    }
    if signals::cut_short() {
        p.poll_until = None;
        return signals::interrupted(frame, false);
    }
    // Woken by any watched fd when it changes, or by the first timerfd's alarm (as poll does).
    let id = sched::current_task().0;
    let mut until = until;
    for &(fd, _, _) in &items {
        match p.what(fd) {
            Some(What::Reads(pipe) | What::Writes(pipe) | What::Fifo(pipe)) => pipe.borrow_mut().wait(id),
            Some(What::Socket(socket)) => sockets::register_poll(socket, id),
            Some(What::Event(n)) => input::wait(*n, id),
            Some(What::Framebuffer) => crate::consoles::wait(id), // ampliacion.md, B1
            Some(What::PtyMaster(t) | What::PtySlave(t)) => t.borrow_mut().wait(id),
            Some(What::Counter(c)) => c.borrow_mut().wait(id),
            Some(What::Inotify(n)) => crate::inotify::wait(n, id),
            Some(What::Pidfd(pid)) => crate::pidfd::wait(*pid, id),
            Some(What::Timer(t)) => {
                let mut t = t.borrow_mut();
                t.wait(id);
                if let Some(next) = t.next() {
                    until = Some(until.map_or(next, |u| u.min(next)));
                }
            }
            _ => {}
        }
    }
    match until {
        Some(until) => sched::wait_until(until, frame),
        None => sched::wait_for_answer(frame),
    }
}

// --- sendmmsg and recvmmsg (hito N15) -----------------------------------------------------
//
// sendmmsg is repeated sendmsg (glibc's resolver sends its A and AAAA queries with it); a call
// that waits is made again and resumes at `p.mmsg_done`, so a message is never sent twice.
// recvmmsg receives one message (vlen >= 1) and returns 1: enough for glibc, which can cope.

/// The stride of one mmsghdr: a msghdr (56 bytes) and its msg_len (u32), padded to 8.
const MMSGHDR: u64 = 64;

fn sendmmsg(p: &mut Task, id: u64, f: &TrapFrame) -> Step {
    let (fd, vec, vlen, flags) = (f.rdi, f.rsi, (f.rdx as u32).min(1024), f.r10);
    let Some(open) = p.file(fd) else { return Step::Done(-EBADF) };
    let What::Socket(socket) = &open.what else { return Step::Done(-ENOTSOCK) };
    let (socket, is_net, nonblocking) = (socket.clone(), sockets::backs_network(socket), open.nonblocking.get());
    if vlen == 0 {
        return Step::Done(0);
    }
    while p.mmsg_done < vlen {
        let base = vec + p.mmsg_done as u64 * MMSGHDR;
        match send_one(p, id, &socket, is_net, nonblocking, base, flags) {
            Step::Done(n) if n >= 0 => {
                if !copy_to_user(base + 56, &(n as u32).to_le_bytes()) {
                    let done = core::mem::replace(&mut p.mmsg_done, 0);
                    return Step::Done(if done > 0 { done as i64 } else { -EFAULT });
                }
                p.mmsg_done += 1;
            }
            Step::Done(e) => {
                let done = core::mem::replace(&mut p.mmsg_done, 0);
                return Step::Done(if done > 0 { done as i64 } else { e });
            }
            // Waiting for the stack or for room: the call is made again, resuming here.
            step => return step,
        }
    }
    let n = core::mem::replace(&mut p.mmsg_done, 0);
    Step::Done(n as i64)
}

/// One message of a sendmmsg (or a sendmsg), on a network or a local socket.
fn send_one(
    p: &mut Task,
    id: u64,
    socket: &Rc<RefCell<Socket>>,
    is_net: bool,
    nonblocking: bool,
    msghdr: u64,
    flags: u64,
) -> Step {
    let h = match sockets::header(msghdr) {
        Ok(h) => h,
        Err(e) => return Step::Done(e),
    };
    let buffers = match iovecs(h.iov, h.iov_len) {
        Ok(v) => v,
        Err(e) => return Step::Done(e),
    };
    if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, false, |_, _, _| {})) {
        return Step::Done(-EFAULT);
    }
    if is_net {
        let to = match sockets::inet_dest(h.name, h.name_len) {
            Ok(t) => t,
            Err(e) => return Step::Done(e),
        };
        sockets::net_send(p, id, socket, nonblocking, &buffers, flags, to)
    } else {
        let to = match sockets::destination(h.name, h.name_len) {
            Ok(t) => t,
            Err(e) => return Step::Done(e),
        };
        let fds = match sockets::rights(p, &h) {
            Ok(f) => f,
            Err(e) => return Step::Done(e),
        };
        let done = p.written;
        match sockets::send(p, id, socket, nonblocking, &buffers, flags, Extra { to, fds }, done) {
            Step::Done(n) => {
                p.written = 0;
                Step::Done(n)
            }
            step => step,
        }
    }
}

fn recvmmsg(p: &mut Task, id: u64, f: &TrapFrame) -> Step {
    let (fd, vec, vlen, flags) = (f.rdi, f.rsi, f.rdx as u32, f.r10);
    if vlen == 0 {
        return Step::Done(0);
    }
    let Some(open) = p.file(fd) else { return Step::Done(-EBADF) };
    let What::Socket(socket) = &open.what else { return Step::Done(-ENOTSOCK) };
    let (socket, is_net, nonblocking) = (socket.clone(), sockets::backs_network(socket), open.nonblocking.get());
    match recv_one(p, id, &socket, is_net, nonblocking, vec, flags) {
        Step::Done(n) if n >= 0 => {
            if !copy_to_user(vec + 56, &(n as u32).to_le_bytes()) {
                return Step::Done(-EFAULT);
            }
            Step::Done(1)
        }
        step => step,
    }
}

/// One message of a recvmmsg (or a recvmsg), on a network or a local socket.
fn recv_one(
    p: &mut Task,
    id: u64,
    socket: &Rc<RefCell<Socket>>,
    is_net: bool,
    nonblocking: bool,
    msghdr: u64,
    flags: u64,
) -> Step {
    let h = match sockets::header(msghdr) {
        Ok(h) => h,
        Err(e) => return Step::Done(e),
    };
    let buffers = match iovecs(h.iov, h.iov_len) {
        Ok(v) => v,
        Err(e) => return Step::Done(e),
    };
    if buffers.iter().any(|&(ptr, len)| !copy_user(ptr, len, true, |_, _, _| {})) {
        return Step::Done(-EFAULT);
    }
    if is_net {
        let mut got = sockets::NetGot { from: None, truncated: false };
        let step = sockets::net_recv(p, id, socket, nonblocking, &buffers, flags, &mut got);
        if let Step::Done(n) = step
            && n >= 0
        {
            if h.name != 0 {
                let (ip, port) = got.from.unwrap_or(([0; 4], 0));
                let addr = sockets::inet_sockaddr(ip, port);
                let k = (h.name_len as usize).min(addr.len());
                copy_to_user(h.name, &addr[..k]);
                copy_to_user(msghdr + 8, &(addr.len() as u32).to_le_bytes());
            }
            copy_to_user(msghdr + 40, &0u64.to_le_bytes());
            let msg_flags: u32 = if got.truncated { 0x20 } else { 0 };
            copy_to_user(msghdr + 48, &msg_flags.to_le_bytes());
        }
        step
    } else {
        let mut got = Got { from: None, fds: Vec::new(), truncated: false, inet: false };
        match sockets::recv(id, socket, nonblocking, &buffers, flags, &mut got) {
            Step::Done(n) if n >= 0 => match sockets::finish_recvmsg(p, msghdr, &h, got, flags) {
                Ok(()) => Step::Done(n),
                Err(e) => Step::Done(e),
            },
            step => step,
        }
    }
}

#[inline(never)]
fn fcntl(p: &mut Task, fd: u64, cmd: u64, arg: u64) -> i64 {
    let Some(open) = p.file(fd) else { return -EBADF };
    match cmd {
        // F_DUPFD and F_DUPFD_CLOEXEC: the lowest closed descriptor from `arg`.
        0 | 1030 => {
            if arg >= 1024 {
                return -EINVAL;
            }
            match p.free_fd(arg) {
                Some(to) => {
                    p.put(to, Fd { open, cloexec: cmd == 1030 });
                    to as i64
                }
                None => -EMFILE,
            }
        }
        // F_GETFD and F_SETFD: FD_CLOEXEC.
        1 => p.fds[fd as usize].as_ref().is_some_and(|f| f.cloexec) as i64,
        // F_ADD_SEALS and F_GET_SEALS (hito N12: Wayland's buffers): taken, and none kept.
        1033 | 1034 if matches!(open.what, What::Disk { .. }) => 0,
        2 => {
            if let Some(f) = p.fds[fd as usize].as_mut() {
                f.cloexec = arg & 1 != 0;
            }
            0
        }
        // F_GETFL: O_RDONLY for standard input and a pipe's read end, O_WRONLY for output,
        // error and a pipe's write end, and O_RDONLY | O_LARGEFILE for a file of the disk;
        // with O_NONBLOCK if it is set.
        3 => {
            let mode = match &open.what {
                What::Input(_) | What::Reads(_) | What::Inotify(_) => 0,
                What::Disk { access, .. } => 0o100000 | *access as i64,
                What::Null(access) => (*access as i64) | 0o100000,
                What::Socket(_)
                | What::Framebuffer
                | What::Pidfd(_)
                | What::Fifo(_)
                | What::Counter(_)
                | What::Random
                | What::Sound(_)
                | What::Proposals(_)
                | What::PtyMaster(_)
                | What::PtySlave(_) => {
                    2 // O_RDWR
                }
                What::Login | What::Passwd | What::First => 1, // O_WRONLY
                What::Netlink(_) => 2,
                What::Event(_) | What::Timer(_) | What::Made(..) | What::MadeFolder(_) | What::Epoll(_) => 0,
                What::Output(_) | What::Writes(_) => 1,
                What::Raw(r) => 0o100000 | if r.writable { 2 } else { 0 }, // I1
            };
            mode | if open.nonblocking.get() { O_NONBLOCK as i64 } else { 0 }
        }
        // F_SETFL: only O_NONBLOCK changes anything here.
        4 => {
            open.nonblocking.set(arg & O_NONBLOCK != 0);
            0
        }
        // F_GETLK, F_SETLK and F_SETLKW (and the open file description ones, 36 to 38): a lock
        // on a whole file (hito N9: wineserver's). Taken by another process, F_SETLK says
        // EAGAIN; F_SETLKW does too, rather than wait.
        5..=7 | 36..=38 => {
            let What::Disk { inode, .. } = &open.what else { return -EINVAL };
            let mut flock = [0u8; 32];
            if !copy_from_user(arg, &mut flock) {
                return -EFAULT;
            }
            let kind = i16::from_le_bytes([flock[0], flock[1]]);
            let pid = p.pid;
            match locks::apply(*inode, pid, kind, cmd == 5 || cmd == 36) {
                Ok(None) => 0,
                Ok(Some((holder, held))) => {
                    // F_GETLK: who holds what would conflict (or F_UNLCK, nobody).
                    flock[0..2].copy_from_slice(&held.to_le_bytes());
                    flock[24..28].copy_from_slice(&(holder as u32).to_le_bytes());
                    if copy_to_user(arg, &flock) { 0 } else { -EFAULT }
                }
                Err(e) => e,
            }
        }
        _ => -EINVAL,
    }
}

/// Whole-file locks (fcntl F_SETLK, hito N9): which process holds each file, and how; a
/// process's go when it ends (processes.rs).
pub mod locks {
    use alloc::collections::BTreeMap;

    use crate::arch::Global;

    pub const F_RDLCK: i16 = 0;
    pub const F_WRLCK: i16 = 1;
    pub const F_UNLCK: i16 = 2;
    const EAGAIN: i64 = 11;
    const EINVAL: i64 = 22;

    /// inode -> the processes that hold it, and whether it is a write lock.
    static LOCKS: Global<BTreeMap<u64, (alloc::vec::Vec<u64>, bool)>> = Global::new(BTreeMap::new());

    /// Takes, changes or drops `pid`'s lock of `inode`; with `ask` (F_GETLK), only says who
    /// would stand in the way: Some((pid, kind)), or Some((0, F_UNLCK)) for nobody.
    pub fn apply(inode: u64, pid: u64, kind: i16, ask: bool) -> Result<Option<(u64, i16)>, i64> {
        let locks = unsafe { &mut *LOCKS.get() };
        let held = locks.get(&inode).cloned();
        let others: alloc::vec::Vec<u64> = held
            .as_ref()
            .map(|(holders, _)| holders.iter().copied().filter(|&h| h != pid).collect())
            .unwrap_or_default();
        let write_held = held.as_ref().is_some_and(|(_, w)| *w);
        let blocked = match kind {
            F_UNLCK => false,
            F_RDLCK => write_held && !others.is_empty(),
            F_WRLCK => !others.is_empty(),
            _ => return Err(-EINVAL),
        };
        if ask {
            return Ok(Some(match (blocked, others.first()) {
                (true, Some(&h)) => (h, if write_held { F_WRLCK } else { F_RDLCK }),
                _ => (0, F_UNLCK),
            }));
        }
        if blocked {
            return Err(-EAGAIN);
        }
        match kind {
            F_UNLCK => {
                if let Some((holders, _)) = locks.get_mut(&inode) {
                    holders.retain(|&h| h != pid);
                    if holders.is_empty() {
                        locks.remove(&inode);
                    }
                }
            }
            _ => {
                let entry = locks.entry(inode).or_insert_with(|| (alloc::vec::Vec::new(), false));
                if !entry.0.contains(&pid) {
                    entry.0.push(pid);
                }
                entry.1 = kind == F_WRLCK;
            }
        }
        Ok(None)
    }

    /// Process `pid` ended: its locks go.
    pub fn drop_all(pid: u64) {
        let locks = unsafe { &mut *LOCKS.get() };
        for (holders, _) in locks.values_mut() {
            holders.retain(|&h| h != pid);
        }
        locks.retain(|_, (holders, _)| !holders.is_empty());
    }
}

fn uname(at: u64) -> i64 {
    let mut u = [0u8; 6 * 65];
    for (i, field) in
        [&b"Linux"[..], b"helix", b"6.8.0-helix", b"#1 SMP Helix", b"x86_64", b"(none)"].iter().enumerate()
    {
        u[i * 65..i * 65 + field.len()].copy_from_slice(field);
    }
    if copy_to_user(at, &u) { 0 } else { -EFAULT }
}

fn arch_prctl(code: u64, addr: u64) -> i64 {
    match code {
        0x1002 => {
            // ARCH_SET_FS: anywhere in the task's own half.
            if addr >= USER_END {
                return -1; // EPERM
            }
            sched::set_fs_base(addr);
            0
        }
        0x1003 => {
            if copy_to_user(addr, &sched::fs_base().to_le_bytes()) {
                0
            } else {
                -EFAULT
            }
        }
        0x1001 => {
            // ARCH_SET_GS (hito N9): Wine puts the Windows thread block there.
            if addr >= USER_END {
                return -1; // EPERM
            }
            sched::set_gs_base(addr);
            0
        }
        0x1004 => {
            if copy_to_user(addr, &sched::gs_base().to_le_bytes()) {
                0
            } else {
                -EFAULT
            }
        }
        _ => -EINVAL,
    }
}

/// getrlimit and prlimit64 (of itself only): the stack is 8 MiB, as Linux gives, and
/// anything else unlimited. New limits are taken and change nothing.
fn limits(pid: u64, resource: u64, _new: u64, old: u64) -> i64 {
    if pid != 0 && pid != sched::current_task().0 {
        return -ESRCH;
    }
    if resource > 15 {
        return -EINVAL;
    }
    let (cur, max) = match resource {
        3 => (8 << 20, u64::MAX), // RLIMIT_STACK
        7 => (1024, 1024),        // RLIMIT_NOFILE
        _ => (u64::MAX, u64::MAX),
    };
    let mut r = [0u8; 16];
    r[..8].copy_from_slice(&u64::to_le_bytes(cur));
    r[8..].copy_from_slice(&u64::to_le_bytes(max));
    if old != 0 && !copy_to_user(old, &r) { -EFAULT } else { 0 }
}

fn random(at: u64, len: u64) -> i64 {
    let len = len.min(1 << 25);
    let mut done = 0;
    while done < len {
        let bytes = crate::arch::random().to_le_bytes();
        let n = (len - done).min(8);
        if !copy_to_user(at + done, &bytes[..n as usize]) {
            return if done > 0 { done as i64 } else { -EFAULT };
        }
        done += n;
    }
    len as i64
}

/// Time since boot (the wall clock is it and the firmware's time at boot, below: hito N13).
fn now_ns() -> u64 {
    TICKS.load(Ordering::Relaxed) * NS_PER_TICK
}

/// Hito N13: the wall clock when the kernel started counting its ticks, as the firmware said it
/// to helix-boot (UEFI's GetTime), in nanoseconds since 1970; 0 if it said nothing.
static REALTIME_BASE: AtomicU64 = AtomicU64::new(0);

pub fn set_realtime_base(seconds: u64) {
    REALTIME_BASE.store(seconds.saturating_mul(1_000_000_000), Ordering::Relaxed);
}

pub(crate) fn realtime_base_ns() -> u64 {
    REALTIME_BASE.load(Ordering::Relaxed)
}

/// ampliacion.md, S2: the clock put in time (clock.rs), a new base in nanoseconds since 1970.
pub(crate) fn set_realtime_base_ns(ns: u64) {
    REALTIME_BASE.store(ns, Ordering::Relaxed);
}

/// CLOCK_REALTIME and the clocks that are it (_COARSE, _ALARM, and TAI, with no leap seconds).
fn realtime(clock: u64) -> bool {
    matches!(clock, 0 | 5 | 8 | 11)
}

/// The wall clock now, in nanoseconds since 1970.
pub(crate) fn realtime_ns() -> u64 {
    realtime_base_ns() + now_ns()
}

fn timespec(seconds: u64, fraction: u64) -> [u8; 16] {
    let mut t = [0u8; 16];
    t[..8].copy_from_slice(&seconds.to_le_bytes());
    t[8..].copy_from_slice(&fraction.to_le_bytes());
    t
}

const ITIMER_REAL: u64 = 0;

/// A struct itimerval: its interval, then its value, each a timeval (seconds, microseconds).
fn itimerval(interval_ns: u64, value_ns: u64) -> [u8; 32] {
    let mut v = [0u8; 32];
    v[..16].copy_from_slice(&timespec(interval_ns / 1_000_000_000, interval_ns % 1_000_000_000 / 1000));
    v[16..].copy_from_slice(&timespec(value_ns / 1_000_000_000, value_ns % 1_000_000_000 / 1000));
    v
}

/// getitimer(which, curr): ITIMER_REAL only (hito N15); the virtual and profiling timers are not
/// kept, and say EINVAL.
fn itimer_get(pid: u64, which: u64, curr: u64) -> i64 {
    if which != ITIMER_REAL {
        return -EINVAL;
    }
    let (left, interval) = crate::alarms::get(pid);
    if copy_to_user(curr, &itimerval(interval, left)) { 0 } else { -EFAULT }
}

/// setitimer(which, new, old): ITIMER_REAL only, as getitimer.
fn itimer_set(pid: u64, which: u64, new: u64, old: u64) -> i64 {
    if which != ITIMER_REAL {
        return -EINVAL;
    }
    let mut v = [0u8; 32];
    if new == 0 || !copy_from_user(new, &mut v) {
        return -EFAULT;
    }
    let word = |at: usize| u64::from_le_bytes(v[at..at + 8].try_into().unwrap());
    let (isec, iusec, vsec, vusec) = (word(0), word(8), word(16), word(24));
    if iusec >= 1_000_000 || vusec >= 1_000_000 || isec >> 62 != 0 || vsec >> 62 != 0 {
        return -EINVAL;
    }
    let ns = |s: u64, us: u64| s.saturating_mul(1_000_000_000).saturating_add(us * 1000);
    let (left, interval) = crate::alarms::set(pid, ns(vsec, vusec), ns(isec, iusec));
    if old != 0 && !copy_to_user(old, &itimerval(interval, left)) {
        return -EFAULT;
    }
    0
}

fn clock(clock: u64, at: u64, resolution: bool) -> i64 {
    if clock == 2 || clock == 3 || (clock as i64) < 0 {
        return cpu_clock(clock, at, resolution);
    }
    if clock > 11 {
        return -EINVAL;
    }
    let ns = if resolution {
        NS_PER_TICK
    } else if realtime(clock) {
        realtime_ns()
    } else {
        now_ns()
    };
    if at != 0 && !copy_to_user(at, &timespec(ns / 1_000_000_000, ns % 1_000_000_000)) { -EFAULT } else { 0 }
}

/// C2: a CPU clock (until C2 they said the time since boot): the process's (2), the thread's (3),
/// or another's, as glibc's clock_getcpuclockid and pthread_getcpuclockid make them (negative:
/// the pid or tid, inverted, from bit 3; bit 2 a thread's; bits 0 and 1 what is counted: 0 ring 3
/// and the kernel, 1 ring 3 only, 2 all of it). A thread's only of the caller's own process, as on
/// Linux. Counted in timer ticks (`Task::charge`): its resolution is one.
#[inline(never)]
fn cpu_clock(clock: u64, at: u64, resolution: bool) -> i64 {
    let Some(me) = sched::linux_task() else { return -EINVAL };
    let (whose, thread, which) = match clock {
        2 => (0, false, 2),
        3 => (0, true, 2),
        c => (!(c as i64 >> 3) as u64, c & 4 != 0, c & 3),
    };
    if which == 3 {
        return -EINVAL;
    }
    let (user, system) = if whose == 0 || (thread && whose == sched::current_task().0) || (!thread && whose == me.pid) {
        if thread { me.thread_cpu } else { (me.cpu.user, me.cpu.system) }
    } else {
        let pid = me.pid;
        match sched::linux_of(whose) {
            Some(t) if thread && t.pid == pid => t.thread_cpu,
            Some(t) if !thread && t.pid == whose => (t.cpu.user, t.cpu.system),
            _ => return -EINVAL,
        }
    };
    let ticks = if which == 1 { user } else { user + system };
    let ns = if resolution { NS_PER_TICK } else { ticks * NS_PER_TICK };
    if at != 0 && !copy_to_user(at, &timespec(ns / 1_000_000_000, ns % 1_000_000_000)) { -EFAULT } else { 0 }
}

/// Clock ticks of times and /proc/<pid>/stat (USER_HZ, 100 a second), from timer ticks.
pub fn user_hz(ticks: u64) -> u64 {
    ticks * NS_PER_TICK / 10_000_000
}

/// times (C2): the process's CPU time and its reaped children's, in clock ticks; and the clock
/// ticks since boot, a point in the past as Linux says.
fn times(p: &mut Task, at: u64) -> i64 {
    let c = p.cpu;
    let mut tms = [0u8; 32];
    for (i, v) in [c.user, c.system, c.children_user, c.children_system].into_iter().enumerate() {
        tms[i * 8..i * 8 + 8].copy_from_slice(&user_hz(v).to_le_bytes());
    }
    if at != 0 && !copy_to_user(at, &tms) {
        return -EFAULT;
    }
    (now_ns() / 10_000_000) as i64
}

/// A struct rusage with CPU times (in timer ticks) and ru_maxrss (KiB): what Hélix counts. The
/// rest (page faults, blocks, switches) it does not count: zero.
pub fn rusage(user: u64, system: u64, max_kib: u64) -> [u8; 144] {
    let mut r = [0u8; 144];
    for (at, ticks) in [(0, user), (16, system)] {
        let us = ticks * NS_PER_TICK / 1000;
        r[at..at + 8].copy_from_slice(&(us / 1_000_000).to_le_bytes());
        r[at + 8..at + 16].copy_from_slice(&(us % 1_000_000).to_le_bytes());
    }
    r[32..40].copy_from_slice(&max_kib.to_le_bytes());
    r
}

/// getrusage (C2): of the process (RUSAGE_SELF), of its reaped children (RUSAGE_CHILDREN), or of
/// the thread (RUSAGE_THREAD).
fn getrusage(p: &mut Task, who: u64, at: u64) -> i64 {
    let r = match who as i64 {
        0 => {
            let kib = p.max_kib();
            rusage(p.cpu.user, p.cpu.system, kib)
        }
        -1 => rusage(p.cpu.children_user, p.cpu.children_system, p.cpu.children_max_kib),
        1 => {
            let kib = p.max_kib();
            rusage(p.thread_cpu.0, p.thread_cpu.1, kib)
        }
        _ => return -EINVAL,
    };
    if copy_to_user(at, &r) { 0 } else { -EFAULT }
}

const CAPABILITY_V1: u32 = 0x1998_0330;
const CAPABILITY_V2: u32 = 0x2007_1026;
const CAPABILITY_V3: u32 = 0x2008_0522;

/// The header of capget and capset: (version's 32-bit words, pid), or the error, as Linux's
/// cap_validate_magic: an unknown version gets the one it knows written in it (V3).
fn capability_header(hdr: u64) -> Result<(usize, i32), i64> {
    let mut h = [0u8; 8];
    if !copy_from_user(hdr, &mut h) {
        return Err(-EFAULT);
    }
    let words = match u32::from_le_bytes(h[..4].try_into().unwrap()) {
        CAPABILITY_V1 => 1,
        CAPABILITY_V2 | CAPABILITY_V3 => 2,
        _ => {
            if !copy_to_user(hdr, &CAPABILITY_V3.to_le_bytes()) {
                return Err(-EFAULT);
            }
            return Err(-EINVAL);
        }
    };
    Ok((words, i32::from_le_bytes(h[4..].try_into().unwrap())))
}

/// capget (C2): no process of Hélix has a capability (U1: there is no root, and nobody gets a
/// root's rights), so every set of every process is empty. dbus-daemon asks.
fn capget(p: &Task, hdr: u64, data: u64) -> i64 {
    let (words, pid) = match capability_header(hdr) {
        Ok(h) => h,
        Err(e) if e == -EINVAL && data == 0 => return 0,
        Err(e) => return e,
    };
    if data == 0 {
        return 0;
    }
    if pid < 0 {
        return -EINVAL;
    }
    if pid != 0 && pid as u64 != p.pid && sched::linux_of(pid as u64).is_none() {
        return -ESRCH;
    }
    if copy_to_user(data, &vec![0u8; 12 * words]) { 0 } else { -EFAULT }
}

/// capset (C2): only of itself, and only to keep its sets empty: a capability it would gain is
/// EPERM, as for anyone without them on Linux.
fn capset(p: &Task, hdr: u64, data: u64) -> i64 {
    let (words, pid) = match capability_header(hdr) {
        Ok(h) => h,
        Err(e) => return e,
    };
    if pid != 0 && pid as u64 != p.pid {
        return -EPERM;
    }
    let mut sets = vec![0u8; 12 * words];
    if !copy_from_user(data, &mut sets) {
        return -EFAULT;
    }
    if sets.iter().any(|&b| b != 0) { -EPERM } else { 0 }
}

/// C2: the name of an extended attribute (and setxattr's flags), as Linux looks at them before
/// the file: empty or longer than 255 bytes, ERANGE.
fn xattr_name(nr: u64, name: u64, flags: u64) -> Result<(), i64> {
    if matches!(nr, SETXATTR | LSETXATTR | FSETXATTR) && flags & !3 != 0 {
        return Err(-EINVAL);
    }
    if matches!(nr, LISTXATTR | LLISTXATTR | FLISTXATTR) {
        return Ok(());
    }
    match path(name) {
        Ok(n) if !n.is_empty() && n.len() <= 255 => Ok(()),
        Err(e) if e != -ENAMETOOLONG => Err(e),
        _ => Err(-ERANGE),
    }
}

/// C2: what an extended attribute call on a file that is there gives. Hélix's file systems have
/// none, as Linux's vfat: a list of them is empty, and getting, setting or removing one is
/// EOPNOTSUPP (Wine keeps DOS attributes without them; Python's shutil copies none).
fn no_xattrs(nr: u64) -> i64 {
    if matches!(nr, LISTXATTR | LLISTXATTR | FLISTXATTR) { 0 } else { -EOPNOTSUPP }
}

/// statx (hito N13): what stat says, in statx's form. The struct stat is made first where the
/// statx goes (it is bigger), then made into it.
#[inline(never)]
fn statx(p: &mut Task, id: u64, dirfd: u64, at: u64, flags: u64, out: u64) -> Step {
    if !copy_user(out, 256, true, |_, _, _| {}) {
        return Step::Done(-EFAULT);
    }
    let step = match path(at) {
        Ok(path) if path.is_empty() && flags & AT_EMPTY_PATH != 0 => fstat(p, id, dirfd, out),
        Ok(_) => stat_path(p, id, dirfd, at, out, flags & AT_SYMLINK_NOFOLLOW == 0),
        Err(e) => Step::Done(e),
    };
    if !matches!(step, Step::Done(0)) {
        return step;
    }
    let mut st = [0u8; 144];
    if !copy_from_user(out, &mut st) {
        return Step::Done(-EFAULT);
    }
    let w = |i: usize| u64::from_le_bytes(st[i..i + 8].try_into().unwrap());
    let h = |i: usize| u32::from_le_bytes(st[i..i + 4].try_into().unwrap());
    let (dev, rdev) = (w(0), w(40));
    let mut x = [0u8; 256];
    x[0..4].copy_from_slice(&0x7ffu32.to_le_bytes()); // STATX_BASIC_STATS
    x[4..8].copy_from_slice(&(w(56) as u32).to_le_bytes()); // stx_blksize
    x[16..20].copy_from_slice(&(w(16) as u32).to_le_bytes()); // stx_nlink
    x[20..24].copy_from_slice(&h(28).to_le_bytes()); // stx_uid
    x[24..28].copy_from_slice(&h(32).to_le_bytes()); // stx_gid
    x[28..30].copy_from_slice(&(h(24) as u16).to_le_bytes()); // stx_mode
    x[32..40].copy_from_slice(&w(8).to_le_bytes()); // stx_ino
    x[40..48].copy_from_slice(&w(48).to_le_bytes()); // stx_size
    x[48..56].copy_from_slice(&w(64).to_le_bytes()); // stx_blocks
    // stx_atime, stx_btime (none: the change's), stx_ctime and stx_mtime: seconds and nanoseconds.
    for (to, from) in [(64, 72), (80, 104), (96, 104), (112, 88)] {
        x[to..to + 8].copy_from_slice(&w(from).to_le_bytes());
        x[to + 8..to + 12].copy_from_slice(&(w(from + 8) as u32).to_le_bytes());
    }
    // A device number's major and minor, as Linux's MAJOR and MINOR.
    let split = |d: u64| -> (u32, u32) {
        (((d >> 8) & 0xfff | (d >> 32) & !0xfff) as u32, ((d & 0xff) | ((d >> 12) & !0xff)) as u32)
    };
    let (rmaj, rmin) = split(rdev);
    let (dmaj, dmin) = split(dev);
    x[128..132].copy_from_slice(&rmaj.to_le_bytes());
    x[132..136].copy_from_slice(&rmin.to_le_bytes());
    x[136..140].copy_from_slice(&dmaj.to_le_bytes());
    x[140..144].copy_from_slice(&dmin.to_le_bytes());
    Step::Done(if copy_to_user(out, &x) { 0 } else { -EFAULT })
}

/// statfs and fstatfs (hito N13): Hélix's own type ("HELX"), and 1 GiB of 4 KiB blocks, half of
/// them free; or (ampliacion.md, S2) the blocks and the free ones of the volume `on` is on, once
/// its server has said (space.rs).
fn statfs(out: u64, on: Option<(Vec<u8>, bool)>) -> i64 {
    let (blocks, free) = on.and_then(|(path, _)| crate::space::of_path(&path)).unwrap_or((1 << 18, 1 << 17));
    let mut f = [0u8; 120];
    let put = |f: &mut [u8; 120], i: usize, v: u64| f[i..i + 8].copy_from_slice(&v.to_le_bytes());
    put(&mut f, 0, 0x4845_4c58); // f_type
    put(&mut f, 8, PAGE); // f_bsize
    put(&mut f, 16, blocks); // f_blocks
    put(&mut f, 24, free); // f_bfree
    put(&mut f, 32, free); // f_bavail
    put(&mut f, 40, 1 << 16); // f_files
    put(&mut f, 48, 1 << 15); // f_ffree
    put(&mut f, 64, 255); // f_namelen
    put(&mut f, 72, PAGE); // f_frsize
    if copy_to_user(out, &f) { 0 } else { -EFAULT }
}

/// sysinfo (hito N13): the time since boot, the memory (in bytes), and how many processes.
fn sysinfo(out: u64) -> i64 {
    let (free, total) = memory::frame_counts();
    let mut info = [0u8; 112];
    let put = |info: &mut [u8; 112], i: usize, v: u64| info[i..i + 8].copy_from_slice(&v.to_le_bytes());
    put(&mut info, 0, now_ns() / 1_000_000_000); // uptime
    put(&mut info, 32, total as u64 * PAGE); // totalram
    put(&mut info, 40, free as u64 * PAGE); // freeram
    info[80..82].copy_from_slice(&(processes::count() as u16).to_le_bytes()); // procs
    info[104..108].copy_from_slice(&1u32.to_le_bytes()); // mem_unit
    if copy_to_user(out, &info) { 0 } else { -EFAULT }
}

/// prctl (hito N13): a thread's name (PR_SET_NAME and PR_GET_NAME, /proc's comm), and the
/// options programs set and read that change nothing here.
fn prctl(p: &mut Task, id: u64, option: u64, arg: u64) -> i64 {
    match option {
        // PR_SET_NAME: 16 bytes at most, with its ending 0, as Linux keeps it.
        15 => {
            let mut name = [0u8; 16];
            for (i, b) in name.iter_mut().enumerate().take(15) {
                let mut c = [0u8; 1];
                if !copy_from_user(arg + i as u64, &mut c) {
                    return -EFAULT;
                }
                if c[0] == 0 {
                    break;
                }
                *b = c[0];
            }
            let len = name.iter().position(|&c| c == 0).unwrap_or(15);
            p.thread_name = Some(name[..len].to_vec());
            let _ = id;
            0
        }
        // PR_GET_NAME.
        16 => {
            let mut name = [0u8; 16];
            let own = crate::procfs::comm_of(p);
            name[..own.len().min(15)].copy_from_slice(&own[..own.len().min(15)]);
            if copy_to_user(arg, &name) { 0 } else { -EFAULT }
        }
        // PR_SET_PDEATHSIG, PR_SET_DUMPABLE, PR_SET_TIMERSLACK, PR_SET_CHILD_SUBREAPER and
        // PR_SET_NO_NEW_PRIVS: taken.
        1 | 4 | 29 | 36 | 38 => 0,
        // PR_GET_PDEATHSIG: none.
        2 => {
            if copy_to_user(arg, &0u32.to_le_bytes()) {
                0
            } else {
                -EFAULT
            }
        }
        // PR_GET_DUMPABLE: yes. PR_GET_NO_NEW_PRIVS: no. PR_CAPBSET_READ: no capability is
        // anyone's (there is no root).
        3 => 1,
        39 | 23 => 0,
        _ => -EINVAL,
    }
}

/// close_range (hito N13): the descriptors from `first` to `last`, closed, or with
/// CLOSE_RANGE_CLOEXEC, closed when the process runs another program.
fn close_range(p: &mut Task, first: u64, last: u64, flags: u64) -> i64 {
    if first > last || flags & !(2 | 4) != 0 {
        return -EINVAL;
    }
    let end = last.min(p.fds.len() as u64 - 1);
    for fd in first..=end {
        if flags & 4 != 0 {
            if let Some(f) = p.fds[fd as usize].as_mut() {
                f.cloexec = true;
            }
        } else {
            p.close_fd(fd);
        }
    }
    0
}

/// madvise: MADV_DONTNEED and MADV_FREE give back the pages of anonymous private memory, which
/// is zero when touched next, as on Linux (glibc's calloc counts on it); any other advice, or
/// memory of a file, is taken and changes nothing.
fn madvise(p: &mut Task, at: u64, len: u64, advice: u64) -> i64 {
    if at % PAGE != 0 {
        return -EINVAL;
    }
    if advice != 4 && advice != 8 || len == 0 {
        return 0;
    }
    let Some((start, end)) = span(at, len) else { return -EINVAL };
    let root = sched::current_root();
    let anonymous: Vec<(u64, u64)> = p
        .regions
        .iter()
        .filter(|&&(s, e, prot)| s < end && e > start && prot & ANONYMOUS != 0)
        .map(|&(s, e, _)| (s.max(start), e.min(end)))
        .collect();
    for (s, e) in anonymous {
        for a in memory::mapped_in(root, s, e) {
            release(root, a);
        }
    }
    0
}

// --- Memory --------------------------------------------------------------------------------------

const PROT_READ: u64 = 1;
const PROT_WRITE: u64 = 2;
const PROT_EXEC: u64 = 4;

/// The page flags `prot` asks for; none for PROT_NONE (the page is the kernel's to touch
/// only). Writable and executable at once is never given: a page that may alternate (asked
/// for both, by a program that has leave) starts writable (`alternate`).
fn page_flags(prot: u64) -> u64 {
    if prot & (PROT_READ | PROT_WRITE | PROT_EXEC) == 0 {
        return NO_EXECUTE;
    }
    let runs = prot & PROT_EXEC != 0 && prot & PROT_WRITE == 0;
    USER | if prot & PROT_WRITE != 0 { WRITABLE } else { 0 } | if runs { 0 } else { NO_EXECUTE }
}

/// The programs whose pages may alternate between writable and executable (hito N9), by
/// path: a fixed list of the kernel. Hito N10: Wine, which loads Windows' code as data and then
/// runs it.
const MAY_ALTERNATE: &[&[u8]] = &[b"/usr/bin/linux-check-wx", b"/usr/lib/wine/wine64"];

fn may_alternate(p: &Task) -> bool {
    MAY_ALTERNATE.contains(&p.exe.as_slice())
}

/// Pages that went from writable to executable, or back (`alternate`), and changes after which
/// a page was both at once (which has to stay 0).
pub static ALTERNATIONS: AtomicU64 = AtomicU64::new(0);
pub static BOTH_AT_ONCE: AtomicU64 = AtomicU64::new(0);
/// Mappings and mprotects asked for writable and executable at once, given (with leave to
/// alternate) as pages that are one or the other.
pub static BOTH_ASKED: AtomicU64 = AtomicU64::new(0);
/// Hito N13: mappings and mprotects asked for writable and executable at once, and refused (W^X).
pub static BOTH_REFUSED: AtomicU64 = AtomicU64::new(0);

/// Hito N13: what the kernel refused to the programs, so far: memory writable and executable at
/// once (W^X), and code that is not of a file of the sealed disk (seal.rs).
#[derive(Clone, Copy)]
pub struct Refused {
    pub writable_executable: u64,
    pub unsealed_code: u64,
}

impl Refused {
    pub fn since(&self, before: &Refused) -> Refused {
        Refused {
            writable_executable: self.writable_executable - before.writable_executable,
            unsealed_code: self.unsealed_code - before.unsealed_code,
        }
    }

    pub fn none(&self) -> bool {
        self.writable_executable == 0 && self.unsealed_code == 0
    }
}

pub fn refused() -> Refused {
    Refused {
        writable_executable: BOTH_REFUSED.load(Ordering::Relaxed),
        unsealed_code: crate::seal::REFUSED.load(Ordering::Relaxed),
    }
}

/// W^X, with leave to alternate (hito N9). A page of a region asked for writable and
/// executable, of a program on MAY_ALTERNATE, is one or the other, never both: running it
/// makes it executable and no longer writable, and writing it, the other way. The kernel
/// checks each change, counts it, and the immune system sees it as what it is, an mprotect.
/// Whether the task goes on.
fn alternate(address: u64, error: u64) -> bool {
    let Some(p) = sched::linux_task() else { return false };
    let both = PROT_WRITE | PROT_EXEC;
    if !region_prot(p, address).is_some_and(|prot| prot & both == both) || !may_alternate(p) {
        return false;
    }
    let root = sched::current_root();
    let page = address & !(PAGE - 1);
    let Some((frame, flags)) = memory::page(root, page) else { return false };
    let to = if error & 0x10 != 0 && flags & NO_EXECUTE != 0 {
        flags & !(WRITABLE | NO_EXECUTE)
    } else if error & 2 != 0 && flags & WRITABLE == 0 {
        flags | WRITABLE | NO_EXECUTE
    } else {
        return false;
    };
    memory::remap(root, page, frame, to);
    if memory::page(root, page).is_some_and(|(_, now)| now & WRITABLE != 0 && now & NO_EXECUTE == 0) {
        BOTH_AT_ONCE.fetch_add(1, Ordering::Relaxed);
    }
    ALTERNATIONS.fetch_add(1, Ordering::Relaxed);
    let (id, name) = sched::current_task();
    immune::syscall(id, name, MPROTECT, Personality::Linux);
    true
}

fn fresh(root: u64, at: u64, flags: u64) -> bool {
    let Some(frame) = memory::alloc_frame() else { return false };
    unsafe { core::ptr::write_bytes(memory::virt(frame), 0, PAGE as usize) };
    memory::map(root, at, frame, flags);
    true
}

fn release(root: u64, at: u64) {
    memory::release(root, at);
}

/// The protection of the region mmap gave that `at` is in, if any.
fn region_prot(p: &Task, at: u64) -> Option<u64> {
    p.regions.iter().find(|&&(start, end, _)| (start..end).contains(&at)).map(|&(_, _, prot)| prot)
}

/// Whether some region mmap gave is in [start, end).
fn overlaps(p: &Task, start: u64, end: u64) -> bool {
    p.regions.iter().any(|&(s, e, _)| s < end && e > start)
}

/// The parts of [start, end) that no region mmap gave covers.
fn uncovered(p: &Task, start: u64, end: u64) -> Vec<(u64, u64)> {
    let mut inside: Vec<(u64, u64)> = p
        .regions
        .iter()
        .filter(|&&(s, e, _)| s < end && e > start)
        .map(|&(s, e, _)| (s.max(start), e.min(end)))
        .collect();
    inside.sort_unstable();
    let mut gaps = Vec::new();
    let mut at = start;
    for (s, e) in inside {
        if s > at {
            gaps.push((at, s));
        }
        at = at.max(e);
    }
    if at < end {
        gaps.push((at, end));
    }
    gaps
}

/// Takes [start, end) out of the regions mmap gave.
fn forget(p: &mut Task, start: u64, end: u64) {
    let mut kept = Vec::with_capacity(p.regions.len() + 1);
    for &(s, e, prot) in &p.regions {
        if e <= start || s >= end {
            kept.push((s, e, prot));
            continue;
        }
        if s < start {
            kept.push((s, start, prot));
        }
        if e > end {
            kept.push((end, e, prot));
        }
    }
    p.regions = kept;
}

/// The parts of [start, end) in regions mmap gave have protection `prot` from now on (and
/// keep whether they map a file of the writable layer, hito N11).
fn set_prot(p: &mut Task, start: u64, end: u64, prot: u64) {
    let inside: Vec<(u64, u64, u64)> = p
        .regions
        .iter()
        .filter(|&&(s, e, _)| s < end && e > start)
        .map(|&(s, e, old)| (s.max(start), e.min(end), old & (FROM_LAYER | ANONYMOUS | MAPS_FILE | SHM)))
        .collect();
    for (s, e, kept) in inside {
        forget(p, s, e);
        p.regions.push((s, e, prot | kept));
    }
}

/// A page of the running Linux task's memory at `at` that is not there yet, to be read (or
/// written, `write`): a fresh zero page if a region mmap gave allows it, or the stack growing
/// to it (hito N8: anonymous memory, thread stacks included, gets its pages when first
/// touched, by the task or by the kernel for it). Whether it is there now.
pub fn demand(at: u64, write: bool) -> bool {
    if sched::current_personality() != Personality::Linux {
        return false;
    }
    let Some(p) = sched::linux_task() else { return false };
    let page = at & !(PAGE - 1);
    let root = sched::current_root();
    if let Some((_, flags)) = memory::page(root, page) {
        // K3: the kernel writes to a page fork shares (copy_user): a frame of its own first.
        return write && flags & memory::COPY_ON_WRITE != 0 && memory::break_cow(root, page);
    }
    match region_prot(p, page) {
        Some(prot) if prot & (PROT_READ | PROT_WRITE | PROT_EXEC) != 0 && (!write || prot & PROT_WRITE != 0) => {
            fresh(root, page, page_flags(prot))
        }
        Some(_) => false,
        None => grow_stack(page, 0),
    }
}

/// A page fault of the running task at `address` (`error` as the CPU gave it): a Linux task's
/// page that is not there yet but may be (`demand`). Whether it goes on.
pub fn fault(address: u64, error: u64) -> bool {
    // Mejora 13: two threads of a process can fault on the same page at once, on two CPUs. The
    // first makes it (a fresh page, the stack growing, W^X's alternation) and the second finds it
    // made: if the page now lets what the access wanted, the instruction runs again.
    if allows_now(address, error) {
        crate::arch::invlpg(address);
        return true;
    }
    // K3: a write to a page fork shares: a frame of its own now.
    if error & 3 == 3 && memory::break_cow(sched::current_root(), address & !(PAGE - 1)) {
        return true;
    }
    if error & 1 != 0 {
        return alternate(address, error); // the page is there: only one that may alternate goes on
    }
    if error & 0x10 != 0
        && let Some(p) = sched::linux_task()
        && region_prot(p, address).is_some_and(|prot| prot & PROT_EXEC == 0)
    {
        return false; // running what is not code
    }
    demand(address, error & 2 != 0)
}

/// Whether the running task's page at `address` lets now what a fault with `error` wanted: to
/// read, to write (bit 1) or to run (bit 4), from ring 3.
fn allows_now(address: u64, error: u64) -> bool {
    if address >= USER_END {
        return false;
    }
    let Some((_, flags)) = memory::lookup(sched::current_root(), address) else { return false };
    flags & USER != 0 && (error & 2 == 0 || flags & WRITABLE != 0) && (error & 0x10 == 0 || flags & NO_EXECUTE == 0)
}

/// Page-aligned [start, end) of a call's address and length, inside the task's half.
fn span(at: u64, len: u64) -> Option<(u64, u64)> {
    let end = at.checked_add(len)?.checked_add(PAGE - 1)? & !(PAGE - 1);
    (at % PAGE == 0 && len > 0 && at >= PAGE && end <= USER_END).then_some((at, end))
}

const MAP_SHARED: u64 = 1;
const MAP_PRIVATE: u64 = 2;
const MAP_FIXED: u64 = 0x10;
const MAP_ANONYMOUS: u64 = 0x20;
const MAP_FIXED_NOREPLACE: u64 = 0x10_0000;

/// mmap: memory of its own (anonymous), or a private copy of a file of the disk.
#[allow(clippy::too_many_arguments)]
fn mmap(p: &mut Task, id: u64, hint: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Step {
    if p.filling.is_some() {
        return map_file(p, id, hint, len, prot, flags, fd, offset); // a fill this same call began
    }
    if prot & !7 != 0 || flags & (MAP_SHARED | MAP_PRIVATE) == 0 || len == 0 {
        return Step::Done(-EINVAL);
    }
    if prot & PROT_WRITE != 0 && prot & PROT_EXEC != 0 {
        if !may_alternate(p) {
            BOTH_REFUSED.fetch_add(1, Ordering::Relaxed);
            return Step::Done(-EACCES); // W^X
        }
        BOTH_ASKED.fetch_add(1, Ordering::Relaxed);
    }
    if flags & MAP_ANONYMOUS == 0 {
        return map_file(p, id, hint, len, prot, flags, fd, offset);
    }
    let start = match place(p, hint, len, flags) {
        Ok(start) => start,
        Err(e) => return Step::Done(e),
    };
    let anonymous = if flags & MAP_SHARED == 0 { ANONYMOUS } else { 0 };
    Step::Done(reserve(p, start, len, prot | anonymous))
}

/// mmap of /dev/fb0 (hito N12): the framebuffer's own pages, borrowed (they are not the task's,
/// and are never freed with it), shared with whoever else maps them.
fn map_framebuffer(p: &mut Task, hint: u64, len: u64, prot: u64, flags: u64, offset: u64) -> Step {
    let Some(fb) = screen::framebuffer() else { return Step::Done(-ENODEV) };
    let size = fb.size.div_ceil(PAGE) * PAGE;
    if flags & MAP_SHARED == 0
        || prot & PROT_EXEC != 0
        || offset % PAGE != 0
        || offset.checked_add(len).is_none_or(|e| e > size)
    {
        return Step::Done(-EINVAL);
    }
    let start = match place(p, hint, len, flags) {
        Ok(start) => start,
        Err(e) => return Step::Done(e),
    };
    let r = reserve(p, start, len, prot | MAPS_FILE);
    if r < 0 {
        return Step::Done(r);
    }
    let root = sched::current_root();
    // ampliacion.md, B1: a console behind draws on a page nobody sees (consoles.rs).
    let sink = crate::consoles::sink_for(p.pid);
    for i in 0..len.div_ceil(PAGE) {
        let frame = sink.unwrap_or(fb.base + offset + i * PAGE);
        memory::map(root, start + i * PAGE, frame, page_flags(prot) | memory::BORROWED);
    }
    crate::consoles::mapped(p.pid, start, len.div_ceil(PAGE), offset);
    Step::Done(start as i64)
}

/// Where a mapping of `len` bytes goes, as `flags` say: at `hint` (fixed; what was there goes),
/// or the next place down that nothing has (a fixed mapping may have taken some).
fn place(p: &mut Task, hint: u64, len: u64, flags: u64) -> Result<u64, i64> {
    let size = len.checked_add(PAGE - 1).map(|l| l & !(PAGE - 1)).ok_or(-ENOMEM)?;
    let root = sched::current_root();
    if flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0 {
        let (start, end) = span(hint, size).ok_or(-EINVAL)?;
        if end > STACK_GUARD && start < STACK_TOP {
            // The stack's place: something is there, as Linux says for MAP_FIXED_NOREPLACE.
            return Err(if flags & MAP_FIXED_NOREPLACE != 0 { -EEXIST } else { -ENOMEM });
        }
        let mapped = memory::mapped_in(root, start, end);
        if (!mapped.is_empty() || overlaps(p, start, end)) && flags & MAP_FIXED_NOREPLACE != 0 {
            return Err(-EEXIST);
        }
        for a in mapped {
            release(root, a);
        }
        forget(p, start, end);
        return Ok(start);
    }
    loop {
        let start = p.mmap_next.checked_sub(size).ok_or(-ENOMEM)?;
        if start < p.brk_start + BRK_MAX {
            return Err(-ENOMEM);
        }
        p.mmap_next = start;
        if memory::mapped_in(root, start, start + size).is_empty() && !overlaps(p, start, start + size) {
            return Ok(start);
        }
    }
}

/// [start, start + len) is the task's from now on, with `prot`: its pages are fresh zero pages,
/// each given when first touched (`demand`). Gives `start`.
fn reserve(p: &mut Task, start: u64, len: u64, prot: u64) -> i64 {
    let end = start + len.div_ceil(PAGE) * PAGE;
    p.regions.push((start, end, prot));
    start as i64
}

/// mmap of a file of the disk (hito N6, mejora 6). Its pages come from what the kernel keeps
/// (storage.rs): until they are all kept, the server is asked to fill the next run of them,
/// at most LOAN_SIZE a request, and the task waits and makes this same call again, which
/// goes on where it was (`p.filling`). Then a read-only mapping maps the kept pages, shared
/// and never written (`BORROWED` makes mprotect copy them first); a writable one gets a copy.
/// Pages wholly past the end of the file are fresh zero pages, not kept.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn map_file(p: &mut Task, id: u64, hint: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Step {
    if matches!(p.what(fd), Some(What::Framebuffer)) {
        return map_framebuffer(p, hint, len, prot, flags, offset);
    }
    let (handle, inode, file_size, access, path) = match p.what(fd) {
        Some(What::Disk { handle, directory: false, inode, size, access, path }) => {
            (*handle, *inode, *size, *access, path.clone())
        }
        Some(_) => return Step::Done(-ENODEV), // a folder, standard input, output and error, a pipe
        None => return Step::Done(-EBADF),
    };
    // A1: code from a file not on the sealed disk, if the person approved its content: the
    // kernel's thread reads it as this process may, and the call waits, before anything is placed.
    if p.filling.is_none()
        && inode >= LAYER_INODES
        && seal::sealed()
        && prot & PROT_EXEC != 0
        && p.approved_map != Some(inode)
    {
        match crate::approvals::answer(id, &path) {
            Some(Ok((sha, _))) if crate::approvals::approved_now(&sha) => p.approved_map = Some(inode),
            Some(_) => {} // not approved: refused below
            None if crate::approvals::waiting(id) => return Step::Block,
            None => {
                if crate::approvals::ask(id, &path, crate::users::id_of(&p.creds)) {
                    return Step::Block;
                }
            }
        }
    }
    let fill = match p.filling {
        Some(fill) => fill,
        None => {
            // A shared mapping to write, of a file opened to read and write, as on Linux (a file
            // of the disk opened so is in the writable layer: hito N9).
            if flags & MAP_SHARED != 0 && prot & PROT_WRITE != 0 && access != 2 {
                return Step::Done(-EACCES);
            }
            if offset % PAGE != 0 {
                return Step::Done(-EINVAL);
            }
            let start = match place(p, hint, len, flags) {
                Ok(start) => start,
                Err(e) => return Step::Done(e),
            };
            if prot == 0 {
                return Step::Done(reserve(p, start, len, MAPS_FILE));
            }
            Fill { start, size: len.div_ceil(PAGE) * PAGE, offset }
        }
    };
    if inode >= LAYER_INODES {
        // Hito N11: with a seal, no code from a file that is not on the sealed disk: the
        // writable layer's, or (V1) the data volume's; unless the person approved it (A1).
        if seal::sealed() && prot & PROT_EXEC != 0 && p.approved_map != Some(inode) {
            p.approved_map = None;
            p.filling = None;
            seal::refused("code from", &path);
            return Step::Done(-EACCES);
        }
        if inode & !VOLUME_INODES >= LAYER_INODES {
            return map_layer(p, id, fill, prot, flags, handle);
        }
    }
    // The answer for the run asked last time.
    if let Some(slot) = p.waiting {
        let Some(n) = storage::collect(slot) else { return Step::Wait };
        p.waiting = None;
        storage::free(slot);
        if n < 0 {
            p.filling = None;
            if n == -EIO && seal::sealed() && storage::serving() && inode < LAYER_INODES {
                seal::broken(&path);
            }
            return Step::Done(errno(n));
        }
    }
    let first = fill.offset / PAGE;
    // The pages of the file in it: up to its last page, the one the end of the file is in.
    let in_file = file_size.div_ceil(PAGE).saturating_sub(first).min(fill.size / PAGE);
    match storage::pages(inode, first, in_file) {
        Pages::Missing { first, count } => match storage::fill(id, handle, inode, first, count) {
            Ok(slot) => {
                p.waiting = Some(slot);
                p.filling = Some(fill);
                Step::Wait
            }
            Err(NotSent::Busy) => {
                p.filling = Some(fill);
                Step::Retry
            }
            Err(NotSent::Down) => {
                p.filling = None;
                Step::Done(-EIO)
            }
        },
        // Someone else asked for them first: they are on their way.
        Pages::Filling => {
            p.filling = Some(fill);
            Step::Retry
        }
        Pages::Ready => {
            p.filling = None;
            // Development (wakes.rs): where each program's code goes, to read its samples by.
            if prot & PROT_EXEC != 0 && input::LOG_KEYS.load(Ordering::Relaxed) {
                kprintln!(
                    "WAKES map pid {} {:x}-{:x} offset {:x} {}",
                    p.pid,
                    fill.start,
                    fill.start + fill.size,
                    first * PAGE,
                    core::str::from_utf8(&path).unwrap_or("?")
                );
            }
            Step::Done(map_kept(p, fill, prot, inode, first, in_file))
        }
    }
}

/// Maps a file mapping whose pages are all kept: shared if read-only, copied if writable, and
/// fresh zero pages past the file. Gives its start, or ENOMEM.
fn map_kept(p: &mut Task, fill: Fill, prot: u64, inode: u64, first: u64, in_file: u64) -> i64 {
    let root = sched::current_root();
    let flags = page_flags(prot);
    let writable = prot & PROT_WRITE != 0;
    for i in 0..fill.size / PAGE {
        let at = fill.start + i * PAGE;
        let kept = if i < in_file { storage::take_page(inode, first + i) } else { None };
        let mapped = match kept {
            Some(frame) if !writable => {
                memory::map(root, at, frame, flags | memory::SHARED | BORROWED);
                FILE_PAGES_SHARED.fetch_add(1, Ordering::Relaxed);
                true
            }
            Some(frame) => {
                let copied = fresh(root, at, flags);
                if copied {
                    let (copy, _) = memory::page(root, at).expect("just mapped");
                    unsafe { core::ptr::copy_nonoverlapping(memory::virt(frame), memory::virt(copy), PAGE as usize) };
                    FILE_PAGES_COPIED.fetch_add(1, Ordering::Relaxed);
                }
                memory::let_go(frame);
                copied
            }
            None => fresh(root, at, flags),
        };
        if !mapped {
            for b in (fill.start..at).step_by(PAGE as usize) {
                release(root, b);
            }
            return -ENOMEM;
        }
    }
    // V1: a file of the data volume is not on the sealed disk either; A1: unless approved.
    let mark = if inode >= LAYER_INODES && p.approved_map != Some(inode) { FROM_LAYER } else { 0 };
    p.approved_map = None;
    p.regions.push((fill.start, fill.start + fill.size, prot | mark | MAPS_FILE));
    fill.start as i64
}

/// In a region's protection: a mapping of a file of the writable layer, which with a seal can
/// never become executable (hito N11). Above Linux's PROT_ bits.
const FROM_LAYER: u64 = 1 << 32;
/// In a region's protection: anonymous private memory, which madvise can give back (hito N13).
const ANONYMOUS: u64 = 1 << 33;
/// In a region's protection (C2): a mapping of a file, or of the framebuffer, whose pages were
/// all mapped by mmap: mremap moves it, but cannot make it larger (nothing would fill the rest).
const MAPS_FILE: u64 = 1 << 34;
/// In a region's protection (M2): a System V shared memory segment attached (shmat): shmdt finds
/// it where it was attached, so mremap does not move it.
const SHM: u64 = 1 << 35;

/// M2: `frames` (a segment's, each held once more here) mapped at a place as shmat asks: `hint`
/// (0: where mmap would put it), MAP_FIXED or MAP_FIXED_NOREPLACE in `flags`; read-only or not.
/// Where, or the error.
pub(crate) fn attach_frames(p: &mut Task, hint: u64, flags: u64, frames: &[u64], read_only: bool) -> Result<u64, i64> {
    let len = frames.len() as u64 * PAGE;
    let start = place(p, hint, len, flags)?;
    let prot = if read_only { PROT_READ } else { PROT_READ | PROT_WRITE };
    let root = sched::current_root();
    for (i, &frame) in frames.iter().enumerate() {
        memory::hold(frame);
        memory::map(root, start + i as u64 * PAGE, frame, page_flags(prot) | memory::SHARED);
    }
    p.regions.push((start, start + len, prot | MAPS_FILE | SHM));
    Ok(start)
}

/// M2: the segment attached at `start`, `pages` long, goes from the task's memory (shmdt).
pub(crate) fn detach_frames(p: &mut Task, start: u64, pages: u64) {
    let root = sched::current_root();
    let end = start + pages * PAGE;
    for a in memory::mapped_in(root, start, end) {
        release(root, a);
    }
    forget(p, start, end);
}

/// M2: MAP_FIXED and MAP_FIXED_NOREPLACE, for shmat.
pub(crate) const PLACE_FIXED: u64 = MAP_FIXED;
pub(crate) const PLACE_NOREPLACE: u64 = MAP_FIXED_NOREPLACE;

/// mmap of a file of the writable layer (hito N9): the server says where its pages are, made
/// if missing (PAGES), and a shared mapping maps those very pages, so that what one process
/// writes there every other sees, and `read` too. A private one gets a copy of them, whole,
/// now. Its pages are not kept (storage.rs): they change.
fn map_layer(p: &mut Task, id: u64, fill: Fill, prot: u64, flags: u64, handle: u64) -> Step {
    let count = fill.size / PAGE;
    if count > (SLOT_DATA / 8) as u64 {
        return Step::Done(-ENOMEM); // more than one request: not yet
    }
    p.filling = Some(fill);
    let (n, slot) = match ask(p, id, request(op::PAGES, handle, fill.offset / PAGE, count), None) {
        Ok(answer) => answer,
        Err(Step::Done(e)) => {
            p.filling = None;
            return Step::Done(e);
        }
        Err(step) => return step,
    };
    p.filling = None;
    if n < 0 {
        storage::free(slot);
        return Step::Done(errno(n));
    }
    let mut at = vec![0u8; n as usize * 8];
    storage::data(slot, 0, &mut at);
    // V1: the pages are in the address space of the server that answered, either volume's.
    let server = storage::server_root_of(slot);
    storage::free(slot);
    let pages: Vec<u64> = at.chunks(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).collect();
    let Some(server) = server else { return Step::Done(-EIO) };
    Step::Done(map_pages(p, fill, prot, flags & MAP_SHARED != 0, server, &pages))
}

fn map_pages(p: &mut Task, fill: Fill, prot: u64, shared: bool, server: u64, pages: &[u64]) -> i64 {
    let root = sched::current_root();
    let flags = page_flags(prot);
    for i in 0..fill.size / PAGE {
        let at = fill.start + i * PAGE;
        let theirs = pages.get(i as usize).and_then(|&va| Some((va, memory::page(server, va)?)));
        let mapped = match theirs {
            Some((va, (frame, held))) if shared => {
                // Held by both from now on: the last of them to let it go frees it.
                if held & memory::SHARED == 0 {
                    memory::remap(server, va, frame, held | memory::SHARED);
                }
                memory::hold(frame);
                memory::map(root, at, frame, flags | memory::SHARED);
                true
            }
            Some((_, (frame, _))) => {
                let copied = fresh(root, at, flags);
                if copied {
                    let (copy, _) = memory::page(root, at).expect("just mapped");
                    unsafe { core::ptr::copy_nonoverlapping(memory::virt(frame), memory::virt(copy), PAGE as usize) };
                }
                copied
            }
            None => fresh(root, at, flags),
        };
        if !mapped {
            for b in (fill.start..at).step_by(PAGE as usize) {
                release(root, b);
            }
            return -ENOMEM;
        }
    }
    // A1: from a file the person approved, it may become code later (mprotect).
    let mark = if p.approved_map.take().is_some() { 0 } else { FROM_LAYER };
    p.regions.push((fill.start, fill.start + fill.size, prot | mark | MAPS_FILE));
    fill.start as i64
}

fn mprotect(p: &mut Task, at: u64, len: u64, prot: u64) -> i64 {
    if prot & !7 != 0 || at % PAGE != 0 {
        return -EINVAL;
    }
    if prot & PROT_WRITE != 0 && prot & PROT_EXEC != 0 {
        if !may_alternate(p) {
            BOTH_REFUSED.fetch_add(1, Ordering::Relaxed);
            return -EACCES; // W^X
        }
        BOTH_ASKED.fetch_add(1, Ordering::Relaxed);
    }
    if len == 0 {
        return 0;
    }
    let Some((start, end)) = span(at, len) else { return -ENOMEM };
    // Hito N11: what a file of the writable layer was mapped to stays not executable.
    if seal::sealed()
        && prot & PROT_EXEC != 0
        && p.regions.iter().any(|&(s, e, old)| s < end && e > start && old & FROM_LAYER != 0)
    {
        seal::refused("code from", b"a file of the writable layer");
        return -EACCES;
    }
    let root = sched::current_root();
    // All of it has to be the task's, as on Linux: in a region mmap gave, the stack, or mapped
    // (a program's own segments).
    let mapped = memory::mapped_in(root, start, end);
    for (s, e) in uncovered(p, start, end) {
        let (s, e) = if e > STACK_LOWEST && s < STACK_TOP { (s, e.min(STACK_LOWEST)) } else { (s, e) };
        let here = mapped.partition_point(|&a| a < s);
        let there = mapped.partition_point(|&a| a < e);
        if s < e && (there - here) as u64 != (e - s) / PAGE {
            return -ENOMEM;
        }
    }
    let flags = page_flags(prot);
    for a in mapped {
        match memory::page(root, a) {
            // A borrowed page asked to be writable becomes the task's own copy.
            Some((frame, old)) if old & BORROWED != 0 && prot & PROT_WRITE != 0 => {
                let Some(copy) = memory::alloc_frame() else { return -ENOMEM };
                unsafe { core::ptr::copy_nonoverlapping(memory::virt(frame), memory::virt(copy), PAGE as usize) };
                memory::remap(root, a, copy, flags);
                if old & memory::SHARED != 0 {
                    // A kept page of a file: this task holds it no more (once no CPU of it can
                    // reach it, mejora 13).
                    memory::let_go_unmapped(root, frame);
                }
            }
            // K3: a page fork shares stays read-only while it is shared: writable means copy on
            // write.
            Some((frame, old)) if old & memory::PRIVATE != 0 => {
                let cow = if prot & PROT_WRITE != 0 { memory::COPY_ON_WRITE } else { 0 };
                memory::remap(root, a, frame, (flags & !WRITABLE) | memory::SHARED | memory::PRIVATE | cow);
            }
            Some((frame, old)) => {
                memory::remap(root, a, frame, flags | (old & (BORROWED | memory::SHARED)));
            }
            // Not touched yet: it gets its page, with `prot`, when it is.
            None => {}
        }
    }
    set_prot(p, start, end, prot);
    0
}

/// mincore(at, len, vec): which pages of [at, at + len) are there now (1) or not yet (0), one
/// byte each in `vec`. ENOMEM if a page is not the task's at all (no region, no stack, not
/// mapped), as on Linux.
fn mincore(p: &mut Task, at: u64, len: u64, vec: u64) -> i64 {
    if at % PAGE != 0 {
        return -EINVAL;
    }
    let Some((start, end)) = span(at, len) else { return -ENOMEM };
    let root = sched::current_root();
    let mapped = memory::mapped_in(root, start, end);
    let mut out = vec![0u8; ((end - start) / PAGE) as usize];
    for &a in &mapped {
        out[((a - start) / PAGE) as usize] = 1;
    }
    for (s, e) in uncovered(p, start, end) {
        for a in (s..e).step_by(PAGE as usize) {
            let stack = (STACK_LOWEST..STACK_TOP).contains(&a);
            if out[((a - start) / PAGE) as usize] == 0 && !stack {
                return -ENOMEM;
            }
        }
    }
    if copy_to_user(vec, &out) { 0 } else { -EFAULT }
}

fn munmap(p: &mut Task, at: u64, len: u64) -> i64 {
    let Some((start, end)) = span(at, len) else { return -EINVAL };
    let root = sched::current_root();
    for a in memory::mapped_in(root, start, end) {
        release(root, a);
    }
    forget(p, start, end);
    0
}

const MREMAP_MAYMOVE: u64 = 1;
const MREMAP_FIXED: u64 = 2;
const MREMAP_DONTUNMAP: u64 = 4;

/// The region mmap gave that `at` is in, as one of Linux's VMAs: with the regions next to it that
/// have the same protection and marks (mprotect splits regions where Linux splits VMAs, and
/// putting a protection back joins them, as Linux merges).
fn vma_at(p: &Task, at: u64) -> Option<(u64, u64, u64)> {
    let &(mut start, mut end, prot) = p.regions.iter().find(|&&(s, e, _)| (s..e).contains(&at))?;
    loop {
        if let Some(&(s, _, _)) = p.regions.iter().find(|&&(_, e, q)| e == start && q == prot) {
            start = s;
        } else if let Some(&(_, e, _)) = p.regions.iter().find(|&&(s, _, q)| s == end && q == prot) {
            end = e;
        } else {
            return Some((start, end, prot));
        }
    }
}

/// Whether [start, end) is nobody's: no region, no page (a program's segment), not the stack's
/// place nor the break's.
fn nobody_has(p: &Task, root: u64, start: u64, end: u64) -> bool {
    end <= USER_END
        && !(end > STACK_GUARD && start < STACK_TOP)
        && !(end > p.brk_start && start < p.brk_start + BRK_MAX)
        && !overlaps(p, start, end)
        && memory::mapped_in(root, start, end).is_empty()
}

/// mremap (C2), as Linux 6.8's: a region mmap gave made smaller (its end unmapped), larger (in
/// place if nothing is after it; elsewhere with MREMAP_MAYMOVE), or moved (MREMAP_FIXED to a
/// place; MREMAP_DONTUNMAP leaves the old place mapped, and empty). Its pages go with it, their
/// frames and not copies (`memory::move_page`): what glibc's and musl's realloc of a large block
/// does. Only anonymous memory grows: a file's mapping has all its pages from mmap, and nothing
/// would fill the rest (ENOMEM, as when Linux cannot grow one); the framebuffer's mapping stays
/// where the consoles know it (EINVAL). The program's segments, its break and its stack are not
/// regions of mmap here (EFAULT). With an old size of 0, Linux copies a shared mapping: not here
/// (EINVAL, as Linux for a private one).
fn mremap(p: &mut Task, old: u64, old_len: u64, new_len: u64, flags: u64, new_at: u64) -> i64 {
    if flags & !(MREMAP_MAYMOVE | MREMAP_FIXED | MREMAP_DONTUNMAP) != 0 || !old.is_multiple_of(PAGE) {
        return -EINVAL;
    }
    if flags & (MREMAP_FIXED | MREMAP_DONTUNMAP) != 0 && flags & MREMAP_MAYMOVE == 0 {
        return -EINVAL;
    }
    let round = |n: u64| n.checked_add(PAGE - 1).map(|n| n & !(PAGE - 1));
    let (Some(old_size), Some(new_size)) = (round(old_len), round(new_len)) else { return -EINVAL };
    if old_size == 0 || new_size == 0 || old.checked_add(new_size).is_none_or(|e| e > USER_END) {
        return -EINVAL;
    }
    if flags & MREMAP_DONTUNMAP != 0 && old_size != new_size {
        return -EINVAL;
    }
    let root = sched::current_root();
    // The framebuffer's pages are borrowed and not shared (map_framebuffer).
    let framebuffer = |root: u64, s: u64, e: u64| {
        memory::mapped_in(root, s, e)
            .into_iter()
            .any(|a| memory::page(root, a).is_some_and(|(_, f)| f & memory::BORROWED != 0 && f & memory::SHARED == 0))
    };
    if old.checked_add(old_size).is_some_and(|e| e <= USER_END) && framebuffer(root, old, old + old_size) {
        return -EINVAL;
    }
    // M2: a System V segment stays where shmat put it (shmdt finds it there).
    if vma_at(p, old).is_some_and(|(_, _, prot)| prot & SHM != 0) {
        return -EINVAL;
    }
    if flags & (MREMAP_FIXED | MREMAP_DONTUNMAP) == 0 {
        // Smaller, or the same: always, as munmap of the end.
        if old_size >= new_size {
            if old_size > new_size {
                let r = munmap(p, old + new_size, old_size - new_size);
                if r < 0 {
                    return r;
                }
            }
            return old as i64;
        }
        let Some((_, end, prot)) = vma_at(p, old) else { return -EFAULT };
        if old + old_size > end {
            return -EFAULT;
        }
        if prot & MAPS_FILE != 0 {
            return -ENOMEM;
        }
        // At the region's end, with nobody after it: it grows where it is.
        if old + old_size == end && nobody_has(p, root, end, old + new_size) {
            p.regions.push((end, old + new_size, prot));
            return old as i64;
        }
        if flags & MREMAP_MAYMOVE == 0 {
            return -ENOMEM;
        }
        let to = match place(p, 0, new_size, 0) {
            Ok(to) => to,
            Err(e) => return e,
        };
        move_region(p, root, (old, old_size), (to, new_size), prot, false);
        return to as i64;
    }
    // Linux's mremap_to: the new place freed (MREMAP_FIXED), the end that goes unmapped, then the
    // move.
    let fixed = flags & MREMAP_FIXED != 0;
    if fixed {
        if !new_at.is_multiple_of(PAGE) || new_at.checked_add(new_size).is_none_or(|e| e > USER_END) {
            return -EINVAL;
        }
        if old + old_size > new_at && new_at + new_size > old {
            return -EINVAL;
        }
        if let Err(e) = place(p, new_at, new_size, MAP_FIXED) {
            return e;
        }
    }
    let mut old_size = old_size;
    if old_size > new_size {
        let r = munmap(p, old + new_size, old_size - new_size);
        if r < 0 {
            return r;
        }
        old_size = new_size;
    }
    let Some((_, end, prot)) = vma_at(p, old) else { return -EFAULT };
    if old + old_size > end {
        return -EFAULT;
    }
    if new_size > old_size && prot & MAPS_FILE != 0 {
        return -ENOMEM;
    }
    let keep = flags & MREMAP_DONTUNMAP != 0;
    if keep && prot & MAPS_FILE != 0 {
        return -EINVAL; // its old place would have no pages, and nothing to fill them
    }
    let to = if fixed {
        new_at
    } else {
        match place(p, 0, new_size, 0) {
            Ok(to) => to,
            Err(e) => return e,
        }
    };
    move_region(p, root, (old, old_size), (to, new_size), prot, keep);
    to as i64
}

/// The pages of [from, from + size) go to `to` (`memory::move_page`), and the region is there
/// from now on, `new_size` long (the rest a fresh anonymous part); the old place stays a region,
/// without its pages, if `keep` (MREMAP_DONTUNMAP).
fn move_region(p: &mut Task, root: u64, (from, size): (u64, u64), (to, new_size): (u64, u64), prot: u64, keep: bool) {
    for a in memory::mapped_in(root, from, from + size) {
        memory::move_page(root, a, to + (a - from));
    }
    if !keep {
        forget(p, from, from + size);
    }
    p.regions.push((to, to + new_size, prot));
}

/// msync (C2): nothing to write back. A shared mapping of a file of the writable layer maps the
/// server's own pages (hito N9), which every reader of the file sees at once, and the rest is
/// private; what reaches a disk goes with fsync (mejora 7). It checks what Linux checks: its
/// flags, the alignment, and that all of [at, at + len) is the task's (ENOMEM).
fn msync(p: &mut Task, at: u64, len: u64, flags: u64) -> i64 {
    const MS_ASYNC: u64 = 1;
    const MS_INVALIDATE: u64 = 2;
    const MS_SYNC: u64 = 4;
    if flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0 || !at.is_multiple_of(PAGE) {
        return -EINVAL;
    }
    if flags & MS_ASYNC != 0 && flags & MS_SYNC != 0 {
        return -EINVAL;
    }
    if len == 0 {
        return 0;
    }
    let Some((start, end)) = span(at, len) else { return -ENOMEM };
    let root = sched::current_root();
    for (s, e) in uncovered(p, start, end) {
        for a in (s..e).step_by(PAGE as usize) {
            if !(STACK_LOWEST..STACK_TOP).contains(&a) && memory::page(root, a).is_none() {
                return -ENOMEM;
            }
        }
    }
    0
}

/// The program break: brk(0), or one it cannot have, says where it is.
fn brk(p: &mut Task, to: u64) -> i64 {
    if to < p.brk_start || to > p.brk_start + BRK_MAX {
        return p.brk as i64;
    }
    let root = sched::current_root();
    let (old_end, new_end) = (p.brk.div_ceil(PAGE) * PAGE, to.div_ceil(PAGE) * PAGE);
    if new_end > old_end {
        if (old_end..new_end).step_by(PAGE as usize).any(|a| memory::page(root, a).is_some()) {
            return p.brk as i64;
        }
        for a in (old_end..new_end).step_by(PAGE as usize) {
            if !fresh(root, a, USER | WRITABLE | NO_EXECUTE) {
                for b in (old_end..a).step_by(PAGE as usize) {
                    release(root, b);
                }
                return p.brk as i64;
            }
        }
    }
    for a in (new_end..old_end).step_by(PAGE as usize) {
        release(root, a);
    }
    p.brk = to;
    to as i64
}

/// The running task touched `address` (`error` as the CPU gave it): if it is a Linux task
/// touching the page below its stack, within 8 MiB, the stack grows to it and the task goes
/// on.
fn grow_stack(address: u64, error: u64) -> bool {
    if sched::current_personality() != Personality::Linux || error & 1 != 0 {
        return false;
    }
    let Some(p) = sched::linux_task() else { return false };
    if !(STACK_LOWEST..p.stack_low).contains(&address) {
        return false;
    }
    let root = sched::current_root();
    let page = address & !(PAGE - 1);
    for a in (page..p.stack_low).step_by(PAGE as usize) {
        if memory::page(root, a).is_none() && !fresh(root, a, USER | WRITABLE | NO_EXECUTE) {
            return false;
        }
    }
    p.stack_low = page;
    true
}
