//! ampliacion.md, R1: the network as Linux programs see it, from what the stack last told the
//! kernel (net.rs, `state`): the interfaces `lo` (index 1) and `eth0` (index 2), as Linux names
//! them where nothing renames them.
//!
//! - /sys/class/net/<interface>/: address, carrier, operstate, mtu, ifindex, type and flags.
//! - /proc/net/dev and /proc/net/route, in Linux's layout.
//! - /etc/resolv.conf: the DNS DHCP gave, over the sealed disk's file, once there is one, when
//!   the network is the system's service (not on hito N15's lab network, whose tree fixes it).
//! - The interfaces' ioctls of ifconfig (SIOCGIF*); the ones that change them are EPERM, as on
//!   Linux without CAP_NET_ADMIN: nobody is root.
//! - Netlink (AF_NETLINK, NETLINK_ROUTE): the lists RTM_GETLINK, RTM_GETADDR and RTM_GETROUTE,
//!   which BusyBox's `ip` and glibc's getifaddrs ask; a change asked is EPERM. No notifications.
//!
//! Facts from Linux's documentation (netdevice(7), rtnetlink(7), netlink(7), sysfs-class-net);
//! the layouts are the kernel's ABI, written here.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::linux::{Fd, Open, Step, Task, What};
use crate::net;
use crate::syscall::{copy_from_user, copy_to_user};

const EPERM: i64 = 1;
const ENODEV: i64 = 19;
const EINVAL: i64 = 22;
const EFAULT: i64 = 14;
const EMFILE: i64 = 24;
const EAGAIN: i64 = 11;
const EOPNOTSUPP: i64 = 95;
const EPROTONOSUPPORT: i64 = 93;
const EADDRNOTAVAIL: i64 = 99;
const ENOTTY: i64 = 25;
const DT_DIR: u8 = 4;
const DT_REG: u8 = 8;

// The interface flags (netdevice(7)).
const IFF_UP: u32 = 0x1;
const IFF_BROADCAST: u32 = 0x2;
const IFF_LOOPBACK: u32 = 0x8;
const IFF_RUNNING: u32 = 0x40;
const IFF_MULTICAST: u32 = 0x1000;
const IFF_LOWER_UP: u32 = 0x10000;
const ARPHRD_ETHER: u16 = 1;
const ARPHRD_LOOPBACK: u16 = 772;

/// An interface, as programs are told it.
pub struct Interface {
    pub index: u32,
    pub name: &'static str,
    pub mac: [u8; 6],
    pub mtu: u32,
    pub kind: u16,
    /// Up (turned on), and with a link.
    pub up: bool,
    pub carrier: bool,
    /// Its IPv4 address and prefix, if it has one; and the gateway and DNS, eth0's.
    pub address: Option<([u8; 4], u8)>,
    pub gateway: [u8; 4],
}

impl Interface {
    /// The flags of the interface itself (sysfs's flags).
    fn flags(&self) -> u32 {
        let base = if self.kind == ARPHRD_LOOPBACK { IFF_LOOPBACK } else { IFF_BROADCAST | IFF_MULTICAST };
        base | if self.up { IFF_UP } else { 0 }
    }

    /// The flags as ioctl and netlink say them: running, and the link, when up with a link.
    fn flags_now(&self) -> u32 {
        let on = self.up && self.carrier;
        self.flags() | if on { IFF_RUNNING | IFF_LOWER_UP } else { 0 }
    }

    /// RFC 2863's operational state, as Linux's operstate: unknown for lo.
    fn operstate(&self) -> (&'static str, u8) {
        match (self.kind, self.up && self.carrier) {
            (ARPHRD_LOOPBACK, _) => ("unknown", 0),
            (_, true) => ("up", 6),
            _ => ("down", 2),
        }
    }

    fn broadcast(&self) -> Option<[u8; 4]> {
        let (a, prefix) = self.address?;
        if self.kind == ARPHRD_LOOPBACK {
            return None;
        }
        let mask = mask_of(prefix);
        Some(core::array::from_fn(|i| a[i] | !mask[i]))
    }
}

fn mask_of(prefix: u8) -> [u8; 4] {
    let bits = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix.min(32) as u32) };
    bits.to_be_bytes()
}

fn prefix_of(mask: [u8; 4]) -> u8 {
    u32::from_be_bytes(mask).leading_ones() as u8
}

/// The interfaces: lo always, and eth0 if there is a card with its stack.
pub fn interfaces() -> Vec<Interface> {
    let mut all = vec![Interface {
        index: 1,
        name: "lo",
        mac: [0; 6],
        mtu: 65536,
        kind: ARPHRD_LOOPBACK,
        up: true,
        carrier: true,
        address: Some(([127, 0, 0, 1], 8)),
        gateway: [0; 4],
    }];
    if let Some(s) = net::state() {
        all.push(Interface {
            index: 2,
            name: "eth0",
            mac: s.mac,
            mtu: 1500,
            kind: ARPHRD_ETHER,
            up: s.on,
            carrier: s.link,
            address: (s.address != [0; 4]).then(|| (s.address, prefix_of(s.mask))),
            gateway: s.gateway,
        });
    }
    all
}

fn mac_text(mac: &[u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

fn ip_text(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

const SYS: &[u8] = b"/sys/class/net";
const FILES: [&[u8]; 7] = [b"address", b"carrier", b"operstate", b"mtu", b"ifindex", b"type", b"flags"];

/// What `path` is if it is one of these files or folders: the file or folder made, or an error;
/// none if it is not.
pub fn open(path: &[u8], writes: bool) -> Option<Result<What, i64>> {
    let made = |bytes: Vec<u8>| Ok(What::Made(RefCell::new((bytes, 0)), path.to_vec()));
    let folder = |names: Vec<Vec<u8>>, kind: u8| {
        let mut entries = vec![(b".".to_vec(), DT_DIR), (b"..".to_vec(), DT_DIR)];
        entries.extend(names.into_iter().map(|n| (n, kind)));
        Ok(What::MadeFolder(RefCell::new((entries, 0))))
    };
    let result = if path == SYS {
        folder(interfaces().iter().map(|i| i.name.as_bytes().to_vec()).collect(), DT_DIR)
    } else if let Some(rest) = path.strip_prefix(SYS).and_then(|r| r.strip_prefix(b"/")) {
        let (name, file) = match rest.iter().position(|&c| c == b'/') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, &rest[rest.len()..]),
        };
        let all = interfaces();
        let i = all.iter().find(|i| i.name.as_bytes() == name)?;
        match file {
            b"" => folder(FILES.iter().map(|f| f.to_vec()).collect(), DT_REG),
            b"address" => made(format!("{}\n", mac_text(&i.mac)).into_bytes()),
            // Linux says EINVAL of an interface that is not up.
            b"carrier" if !i.up => Err(-EINVAL),
            b"carrier" => made(format!("{}\n", i.carrier as u8).into_bytes()),
            b"operstate" => made(format!("{}\n", i.operstate().0).into_bytes()),
            b"mtu" => made(format!("{}\n", i.mtu).into_bytes()),
            b"ifindex" => made(format!("{}\n", i.index).into_bytes()),
            b"type" => made(format!("{}\n", i.kind).into_bytes()),
            b"flags" => made(format!("{:#x}\n", i.flags()).into_bytes()),
            _ => return None,
        }
    } else if path == b"/proc/net/dev" {
        made(proc_net_dev())
    } else if path == b"/proc/net/route" {
        made(proc_net_route())
    } else if path == b"/etc/resolv.conf" && net::is_service() {
        let dns = net::state().map(|s| s.dns).filter(|d| *d != [0; 4])?;
        made(format!("nameserver {}\n", ip_text(dns)).into_bytes())
    } else {
        return None;
    };
    Some(if writes && result.is_ok() { Err(-13) } else { result })
}

/// The mode stat says of `path`, if it is one of these.
pub fn mode(path: &[u8]) -> Option<u32> {
    if path == SYS {
        return Some(0o040755);
    }
    if let Some(rest) = path.strip_prefix(SYS).and_then(|r| r.strip_prefix(b"/")) {
        let (name, file) = match rest.iter().position(|&c| c == b'/') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, &rest[rest.len()..]),
        };
        interfaces().iter().find(|i| i.name.as_bytes() == name)?;
        return match file {
            b"" => Some(0o040755),
            f if FILES.contains(&f) => Some(0o100444),
            _ => None,
        };
    }
    if path == b"/proc/net/dev" || path == b"/proc/net/route" {
        return Some(0o100444);
    }
    if path == b"/etc/resolv.conf" && net::is_service() && net::state().is_some_and(|s| s.dns != [0; 4]) {
        return Some(0o100644);
    }
    None
}

fn proc_net_dev() -> Vec<u8> {
    let mut out = String::from(
        "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n",
    );
    let s = net::state().unwrap_or_default();
    for i in interfaces() {
        let (rb, rp, tb, tp) =
            if i.index == 2 { (s.rx_bytes, s.rx_frames, s.tx_bytes, s.tx_frames) } else { (0, 0, 0, 0) };
        out += &format!(
            "{:>6}:{rb:>8} {rp:>7} {:>4} {:>4} {:>4} {:>5} {:>10} {:>9} {tb:>8} {tp:>7} {:>4} {:>4} {:>4} {:>5} {:>7} {:>10}\n",
            i.name, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        );
    }
    out.into_bytes()
}

/// The main routes of eth0: the default one, by its gateway, and its own network's.
fn routes() -> Vec<([u8; 4], u8, [u8; 4], [u8; 4])> {
    let mut out = Vec::new();
    for i in interfaces().into_iter().filter(|i| i.index == 2) {
        let Some((a, prefix)) = i.address else { continue };
        if i.gateway != [0; 4] {
            out.push(([0; 4], 0, i.gateway, a));
        }
        let mask = mask_of(prefix);
        out.push((core::array::from_fn(|n| a[n] & mask[n]), prefix, [0; 4], a));
    }
    out
}

fn proc_net_route() -> Vec<u8> {
    let pad = |line: String| format!("{line:<127}\n");
    let mut out =
        pad(String::from("Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT"));
    let le = |ip: [u8; 4]| u32::from_le_bytes(ip);
    for (dst, prefix, gw, _) in routes() {
        let flags = 0x1 | if gw != [0; 4] { 0x2 } else { 0 }; // RTF_UP, RTF_GATEWAY
        out += &pad(format!(
            "eth0\t{:08X}\t{:08X}\t{flags:04X}\t0\t0\t0\t{:08X}\t0\t0\t0",
            le(dst),
            le(gw),
            le(mask_of(prefix))
        ));
    }
    out.into_bytes()
}

// --- The ioctls of the interfaces (netdevice(7)) ----------------------------------------------

/// Whether `request` is one of the interfaces' ioctls.
pub fn is_ifreq(request: u64) -> bool {
    (0x8910..=0x8950).contains(&request)
}

fn sockaddr_in(ip: [u8; 4]) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[0] = 2; // AF_INET
    a[4..8].copy_from_slice(&ip);
    a
}

/// An ifreq ioctl, or SIOCGIFCONF: its result.
pub fn ioctl(request: u64, at: u64) -> i64 {
    const SIOCGIFNAME: u64 = 0x8910;
    const SIOCGIFCONF: u64 = 0x8912;
    const SIOCGIFFLAGS: u64 = 0x8913;
    const SIOCGIFADDR: u64 = 0x8915;
    const SIOCGIFBRDADDR: u64 = 0x8919;
    const SIOCGIFNETMASK: u64 = 0x891b;
    const SIOCGIFMETRIC: u64 = 0x891d;
    const SIOCGIFMTU: u64 = 0x8921;
    const SIOCGIFHWADDR: u64 = 0x8927;
    const SIOCGIFINDEX: u64 = 0x8933;
    const SIOCGIFTXQLEN: u64 = 0x8942;
    let all = interfaces();
    if request == SIOCGIFCONF {
        let mut conf = [0u8; 16];
        if !copy_from_user(at, &mut conf) {
            return -EFAULT;
        }
        let room = i32::from_le_bytes(conf[0..4].try_into().unwrap()).max(0) as usize;
        let buf = u64::from_le_bytes(conf[8..16].try_into().unwrap());
        let with: Vec<&Interface> = all.iter().filter(|i| i.address.is_some()).collect();
        let mut written = 0;
        if buf == 0 {
            written = with.len() * 40;
        } else {
            for i in with {
                if written + 40 > room {
                    break;
                }
                let mut r = [0u8; 40];
                r[..i.name.len()].copy_from_slice(i.name.as_bytes());
                r[16..32].copy_from_slice(&sockaddr_in(i.address.map_or([0; 4], |a| a.0)));
                if !copy_to_user(buf + written as u64, &r) {
                    return -EFAULT;
                }
                written += 40;
            }
        }
        conf[0..4].copy_from_slice(&(written as i32).to_le_bytes());
        return if copy_to_user(at, &conf[..4]) { 0 } else { -EFAULT };
    }
    let mut r = [0u8; 40];
    if !copy_from_user(at, &mut r) {
        return -EFAULT;
    }
    if request == SIOCGIFNAME {
        let index = u32::from_le_bytes(r[16..20].try_into().unwrap());
        let Some(i) = all.iter().find(|i| i.index == index) else { return -ENODEV };
        r[..16].fill(0);
        r[..i.name.len()].copy_from_slice(i.name.as_bytes());
        return if copy_to_user(at, &r) { 0 } else { -EFAULT };
    }
    let name = &r[..r[..16].iter().position(|&c| c == 0).unwrap_or(16)];
    let Some(i) = all.iter().find(|i| i.name.as_bytes() == name) else { return -ENODEV };
    let mut value = [0u8; 24];
    match request {
        SIOCGIFFLAGS => value[..2].copy_from_slice(&(i.flags_now() as u16).to_le_bytes()),
        SIOCGIFADDR => match i.address {
            Some((a, _)) => value[..16].copy_from_slice(&sockaddr_in(a)),
            None => return -EADDRNOTAVAIL,
        },
        SIOCGIFNETMASK => match i.address {
            Some((_, prefix)) => value[..16].copy_from_slice(&sockaddr_in(mask_of(prefix))),
            None => return -EADDRNOTAVAIL,
        },
        SIOCGIFBRDADDR => match i.broadcast() {
            Some(b) => value[..16].copy_from_slice(&sockaddr_in(b)),
            None => return -EADDRNOTAVAIL,
        },
        SIOCGIFMTU => value[..4].copy_from_slice(&i.mtu.to_le_bytes()),
        SIOCGIFMETRIC => {}
        SIOCGIFINDEX => value[..4].copy_from_slice(&i.index.to_le_bytes()),
        SIOCGIFTXQLEN => value[..4].copy_from_slice(&1000u32.to_le_bytes()),
        SIOCGIFHWADDR => {
            value[..2].copy_from_slice(&i.kind.to_le_bytes());
            value[2..8].copy_from_slice(&i.mac);
        }
        // Every SIOCS*: what changes an interface needs CAP_NET_ADMIN, which nobody has.
        0x8911 | 0x8914 | 0x8916 | 0x8918 | 0x891a | 0x891c | 0x891e | 0x8922 | 0x8924 | 0x8934 | 0x8943 => {
            return -EPERM;
        }
        _ => return -ENOTTY,
    }
    r[16..40].copy_from_slice(&value);
    if copy_to_user(at, &r) { 0 } else { -EFAULT }
}

// --- Netlink, NETLINK_ROUTE (netlink(7), rtnetlink(7)) ------------------------------------------

const AF_NETLINK: u16 = 16;
const NETLINK_ROUTE: u64 = 0;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLM_F_MULTI: u16 = 2;
const NLM_F_ACK: u16 = 4;
const NLM_F_DUMP: u16 = 0x300;
const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const RTM_NEWROUTE: u16 = 24;
const RTM_GETROUTE: u16 = 26;
const MSG_PEEK: u64 = 2;
const MSG_TRUNC: u64 = 0x20;
const MSG_DONTWAIT: u64 = 0x40;

/// A netlink socket: its address (its process's number, once bound) and the answers waiting.
pub struct Netlink {
    pid: u32,
    groups: u32,
    queue: VecDeque<Vec<u8>>,
}

impl Netlink {
    pub fn readable(&self) -> bool {
        !self.queue.is_empty()
    }
}

/// socket(AF_NETLINK, SOCK_RAW or SOCK_DGRAM, NETLINK_ROUTE): its descriptor.
pub fn socket(p: &mut Task, ty: u64, protocol: u64) -> i64 {
    const SOCK_NONBLOCK: u64 = 0o4000;
    const SOCK_CLOEXEC: u64 = 0o2000000;
    if protocol != NETLINK_ROUTE {
        return -EPROTONOSUPPORT;
    }
    if !matches!(ty & 0xf, 2 | 3) {
        return -94; // ESOCKTNOSUPPORT: only datagrams and raw, as Linux's netlink_create
    }
    let Some(fd) = p.free_fd(0) else { return -EMFILE };
    let nl = Netlink { pid: 0, groups: 0, queue: VecDeque::new() };
    let open = Open::new(What::Netlink(Rc::new(RefCell::new(nl))));
    open.nonblocking.set(ty & SOCK_NONBLOCK != 0);
    p.put(fd, Fd { open, cloexec: ty & SOCK_CLOEXEC != 0 });
    fd as i64
}

fn sockaddr_nl(pid: u32, groups: u32) -> [u8; 12] {
    let mut a = [0u8; 12];
    a[0..2].copy_from_slice(&AF_NETLINK.to_le_bytes());
    a[4..8].copy_from_slice(&pid.to_le_bytes());
    a[8..12].copy_from_slice(&groups.to_le_bytes());
    a
}

/// bind: its port number (the process's, if it asks 0) and groups (kept; no notifications come).
pub fn bind(p: &Task, nl: &RefCell<Netlink>, at: u64, len: u64) -> i64 {
    let mut a = [0u8; 12];
    if len < 12 || !copy_from_user(at, &mut a) {
        return -EINVAL;
    }
    if u16::from_le_bytes([a[0], a[1]]) != AF_NETLINK {
        return -EINVAL;
    }
    let mut n = nl.borrow_mut();
    let pid = u32::from_le_bytes(a[4..8].try_into().unwrap());
    n.pid = if pid == 0 { p.pid as u32 } else { pid };
    n.groups = u32::from_le_bytes(a[8..12].try_into().unwrap());
    0
}

/// getsockname: its address.
pub fn name(p: &Task, nl: &RefCell<Netlink>, at: u64, len_at: u64) -> i64 {
    let mut n = nl.borrow_mut();
    if n.pid == 0 {
        n.pid = p.pid as u32;
    }
    let a = sockaddr_nl(n.pid, n.groups);
    if copy_to_user(at, &a) && copy_to_user(len_at, &12u32.to_le_bytes()) { 0 } else { -EFAULT }
}

fn align(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn attr(v: &mut Vec<u8>, kind: u16, data: &[u8]) {
    v.extend_from_slice(&((4 + data.len()) as u16).to_le_bytes());
    v.extend_from_slice(&kind.to_le_bytes());
    v.extend_from_slice(data);
    align(v);
}

/// One message: its header (with the asker's sequence number and port) and `body`.
fn message(kind: u16, flags: u16, seq: u32, pid: u32, body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(16 + body.len());
    m.extend_from_slice(&((16 + body.len()) as u32).to_le_bytes());
    m.extend_from_slice(&kind.to_le_bytes());
    m.extend_from_slice(&flags.to_le_bytes());
    m.extend_from_slice(&seq.to_le_bytes());
    m.extend_from_slice(&pid.to_le_bytes());
    m.extend_from_slice(body);
    align(&mut m);
    m
}

fn link_body(i: &Interface) -> Vec<u8> {
    let mut b = Vec::new();
    b.push(0); // AF_UNSPEC
    b.push(0);
    b.extend_from_slice(&i.kind.to_le_bytes());
    b.extend_from_slice(&(i.index as i32).to_le_bytes());
    b.extend_from_slice(&i.flags_now().to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes()); // ifi_change
    let mut name = i.name.as_bytes().to_vec();
    name.push(0);
    attr(&mut b, 3, &name); // IFLA_IFNAME
    attr(&mut b, 13, &1000u32.to_le_bytes()); // IFLA_TXQLEN
    attr(&mut b, 16, &[i.operstate().1]); // IFLA_OPERSTATE
    attr(&mut b, 17, &[0]); // IFLA_LINKMODE
    attr(&mut b, 4, &i.mtu.to_le_bytes()); // IFLA_MTU
    attr(&mut b, 1, &i.mac); // IFLA_ADDRESS
    let broadcast = if i.kind == ARPHRD_LOOPBACK { [0u8; 6] } else { [0xff; 6] };
    attr(&mut b, 2, &broadcast); // IFLA_BROADCAST
    attr(&mut b, 33, &[i.carrier as u8]); // IFLA_CARRIER
    b
}

fn addr_body(i: &Interface) -> Option<Vec<u8>> {
    let (a, prefix) = i.address?;
    let mut b = vec![2, prefix, 0x80, if i.kind == ARPHRD_LOOPBACK { 254 } else { 0 }]; // AF_INET, IFA_F_PERMANENT, scope
    b.extend_from_slice(&i.index.to_le_bytes());
    attr(&mut b, 1, &a); // IFA_ADDRESS
    attr(&mut b, 2, &a); // IFA_LOCAL
    if let Some(brd) = i.broadcast() {
        attr(&mut b, 4, &brd); // IFA_BROADCAST
    }
    let mut label = i.name.as_bytes().to_vec();
    label.push(0);
    attr(&mut b, 3, &label); // IFA_LABEL
    attr(&mut b, 8, &0x80u32.to_le_bytes()); // IFA_FLAGS
    Some(b)
}

fn route_body(dst: [u8; 4], prefix: u8, gateway: [u8; 4], source: [u8; 4]) -> Vec<u8> {
    let via = gateway != [0; 4];
    // rtmsg: AF_INET, dst_len, src_len, tos, table main, protocol (boot for the default, kernel
    // for the network's own), scope (universe, or link), type unicast, flags.
    let mut b = vec![2, prefix, 0, 0, 254, if via { 3 } else { 2 }, if via { 0 } else { 253 }, 1];
    b.extend_from_slice(&0u32.to_le_bytes());
    attr(&mut b, 15, &254u32.to_le_bytes()); // RTA_TABLE
    if prefix > 0 {
        attr(&mut b, 1, &dst); // RTA_DST
    }
    if via {
        attr(&mut b, 5, &gateway); // RTA_GATEWAY
    } else {
        attr(&mut b, 7, &source); // RTA_PREFSRC
    }
    attr(&mut b, 4, &2u32.to_le_bytes()); // RTA_OIF: eth0
    b
}

/// What a process sent: every message in it answered, the answers queued.
pub fn request(nl: &RefCell<Netlink>, bytes: &[u8]) -> i64 {
    let mut n = nl.borrow_mut();
    let pid = n.pid;
    let mut at = 0;
    while at + 16 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if len < 16 || at + len > bytes.len() {
            break;
        }
        let kind = u16::from_le_bytes([bytes[at + 4], bytes[at + 5]]);
        let flags = u16::from_le_bytes([bytes[at + 6], bytes[at + 7]]);
        let seq = u32::from_le_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        let body = &bytes[at + 16..at + len];
        let header = &bytes[at..at + 16];
        let error = |e: i64| {
            let mut b = (e as i32).to_le_bytes().to_vec();
            b.extend_from_slice(header);
            message(NLMSG_ERROR, 0, seq, pid, &b)
        };
        let dump = |parts: Vec<Vec<u8>>, kind: u16| {
            let mut all = Vec::new();
            for p in parts {
                all.extend(message(kind, NLM_F_MULTI, seq, pid, &p));
            }
            (all, message(NLMSG_DONE, NLM_F_MULTI, seq, pid, &0i32.to_le_bytes()))
        };
        let family = body.first().copied().unwrap_or(0);
        match kind {
            RTM_GETLINK if flags & NLM_F_DUMP != 0 => {
                let (all, done) = dump(interfaces().iter().map(link_body).collect(), RTM_NEWLINK);
                n.queue.push_back(all);
                n.queue.push_back(done);
            }
            RTM_GETLINK => {
                let index = body.get(4..8).map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap()));
                match interfaces().iter().find(|i| i.index as i32 == index) {
                    Some(i) => n.queue.push_back(message(RTM_NEWLINK, 0, seq, pid, &link_body(i))),
                    None => n.queue.push_back(error(-ENODEV)),
                }
            }
            RTM_GETADDR if flags & NLM_F_DUMP != 0 => {
                let parts = if family == 0 || family == 2 {
                    interfaces().iter().filter_map(addr_body).collect()
                } else {
                    Vec::new() // no IPv6
                };
                let (all, done) = dump(parts, RTM_NEWADDR);
                if !all.is_empty() {
                    n.queue.push_back(all);
                }
                n.queue.push_back(done);
            }
            RTM_GETROUTE if flags & NLM_F_DUMP != 0 => {
                let parts = if family == 0 || family == 2 {
                    routes().into_iter().map(|(d, p, g, s)| route_body(d, p, g, s)).collect()
                } else {
                    Vec::new()
                };
                let (all, done) = dump(parts, RTM_NEWROUTE);
                if !all.is_empty() {
                    n.queue.push_back(all);
                }
                n.queue.push_back(done);
            }
            // Changing links, addresses or routes: CAP_NET_ADMIN, which nobody has.
            16 | 17 | 19 | 20 | 21 | 24 | 25 => n.queue.push_back(error(-EPERM)),
            _ => n.queue.push_back(error(-EOPNOTSUPP)),
        }
        if flags & NLM_F_ACK != 0 && matches!(kind, RTM_GETLINK | RTM_GETADDR | RTM_GETROUTE) && flags & NLM_F_DUMP == 0
        {
            n.queue.push_back(error(0));
        }
        at += len.next_multiple_of(4);
    }
    bytes.len() as i64
}

/// Takes the next answer into `buffers`: how many bytes it had (with MSG_TRUNC) or were copied;
/// EAGAIN if there is none and it may not wait. With `from`, the kernel's address goes there.
pub fn receive(
    nl: &RefCell<Netlink>,
    buffers: &[(u64, u64)],
    flags: u64,
    nonblocking: bool,
) -> Result<(usize, usize, bool), Step> {
    let mut n = nl.borrow_mut();
    let Some(next) = n.queue.front().cloned() else {
        return Err(if nonblocking || flags & MSG_DONTWAIT != 0 { Step::Done(-EAGAIN) } else { Step::Block });
    };
    if flags & MSG_PEEK == 0 {
        n.queue.pop_front();
    }
    let mut copied = 0;
    for &(ptr, len) in buffers {
        if copied >= next.len() {
            break;
        }
        let take = (len as usize).min(next.len() - copied);
        if !copy_to_user(ptr, &next[copied..copied + take]) {
            return Err(Step::Done(-EFAULT));
        }
        copied += take;
    }
    let truncated = copied < next.len();
    Ok((next.len(), copied, truncated))
}

/// The kernel's address, as recvfrom and recvmsg give it: port 0.
pub fn kernel_address() -> [u8; 12] {
    sockaddr_nl(0, 0)
}

/// What a received answer's call returns: the whole length with MSG_TRUNC, else what was copied.
pub fn received(whole: usize, copied: usize, flags: u64) -> i64 {
    if flags & MSG_TRUNC != 0 { whole as i64 } else { copied as i64 }
}
