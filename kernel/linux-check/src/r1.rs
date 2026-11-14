//! R1 (docs/ampliacion.md), on Hélix and on kernel/r1.sh's Linux: `red <phase>`, the network as
//! a program sees it, the same lines on both. eth0's files of /sys/class/net; what netlink lists
//! (links, IPv4 addresses and the main table's routes, of lo and eth0); eth0 by the ioctls of
//! ifconfig; and /etc/resolv.conf. Each line starts with "R1 <phase>".

use crate::syscall;

const SOCKET: u64 = 41;
const SENDTO: u64 = 44;
const RECVFROM: u64 = 45;
const BIND: u64 = 49;
const CLOSE: u64 = 3;
const IOCTL: u64 = 16;
const AF_NETLINK: u64 = 16;
const AF_INET: u64 = 2;
const SOCK_RAW: u64 = 3;
const SOCK_DGRAM: u64 = 2;
const NLM_F_REQUEST: u16 = 1;
const NLM_F_DUMP: u16 = 0x300;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const RTM_NEWROUTE: u16 = 24;
const RTM_GETROUTE: u16 = 26;

fn call(nr: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
    unsafe { syscall(nr, a, b, c, d, e, f) }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn ip(b: &[u8]) -> String {
    if b.len() < 4 { "-".into() } else { format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]) }
}

fn mac(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":")
}

/// The attributes after a message's fixed part: (kind, data).
fn attrs(b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 4 <= b.len() {
        let len = u16_at(b, at) as usize;
        if len < 4 || at + len > b.len() {
            break;
        }
        out.push((u16_at(b, at + 2), &b[at + 4..at + len]));
        at += len.next_multiple_of(4);
    }
    out
}

/// A netlink dump of `kind` with `body`: every message's (type, payload), until NLMSG_DONE.
fn dump(kind: u16, body: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, i64> {
    let fd = call(SOCKET, AF_NETLINK, SOCK_RAW | 0o2000000, 0, 0, 0, 0);
    if fd < 0 {
        return Err(fd);
    }
    let local = [16u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    call(BIND, fd as u64, local.as_ptr() as u64, 12, 0, 0, 0);
    let mut m = Vec::new();
    m.extend_from_slice(&((16 + body.len()) as u32).to_le_bytes());
    m.extend_from_slice(&kind.to_le_bytes());
    m.extend_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_le_bytes());
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&0u32.to_le_bytes());
    m.extend_from_slice(body);
    let kernel = [16u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    if call(SENDTO, fd as u64, m.as_ptr() as u64, m.len() as u64, 0, kernel.as_ptr() as u64, 12) < 0 {
        call(CLOSE, fd as u64, 0, 0, 0, 0, 0);
        return Err(-1);
    }
    let mut out = Vec::new();
    let mut buf = vec![0u8; 32768];
    'all: loop {
        let n = call(RECVFROM, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0, 0);
        if n <= 0 {
            break;
        }
        let got = &buf[..n as usize];
        let mut at = 0;
        while at + 16 <= got.len() {
            let len = u32_at(got, at) as usize;
            let ty = u16_at(got, at + 4);
            if len < 16 || at + len > got.len() {
                break;
            }
            if ty == NLMSG_DONE {
                break 'all;
            }
            if ty == NLMSG_ERROR {
                call(CLOSE, fd as u64, 0, 0, 0, 0, 0);
                return Err(i32::from_le_bytes(got[at + 16..at + 20].try_into().unwrap()) as i64);
            }
            out.push((ty, got[at + 16..at + len].to_vec()));
            at += len.next_multiple_of(4);
        }
    }
    call(CLOSE, fd as u64, 0, 0, 0, 0, 0);
    Ok(out)
}

const NAMES: [&str; 2] = ["lo", "eth0"];

fn links(phase: &str) -> Vec<(u32, String)> {
    let mut names = Vec::new();
    match dump(RTM_GETLINK, &[0u8; 16]) {
        Err(e) => println!("R1 {phase} links: error {e}"),
        Ok(all) => {
            for (ty, b) in all.iter().filter(|(t, b)| *t == RTM_NEWLINK && b.len() >= 16) {
                let _ = ty;
                let (index, flags) = (u32_at(b, 4), u32_at(b, 8));
                let mut line = (String::new(), 0u32, String::new(), 0u8, 0u8);
                for (kind, data) in attrs(&b[16..]) {
                    match kind {
                        3 => line.0 = String::from_utf8_lossy(data).trim_end_matches('\0').to_string(),
                        4 if data.len() >= 4 => line.1 = u32_at(data, 0),
                        1 => line.2 = mac(data),
                        16 if !data.is_empty() => line.3 = data[0],
                        33 if !data.is_empty() => line.4 = data[0],
                        _ => {}
                    }
                }
                if !NAMES.contains(&line.0.as_str()) {
                    continue;
                }
                println!(
                    "R1 {phase} link {index} {}: flags {flags:#x} mtu {} mac {} operstate {} carrier {}",
                    line.0, line.1, line.2, line.3, line.4
                );
                names.push((index, line.0));
            }
        }
    }
    names
}

fn addresses(phase: &str) {
    let mut body = [0u8; 8];
    body[0] = AF_INET as u8;
    match dump(RTM_GETADDR, &body) {
        Err(e) => println!("R1 {phase} addresses: error {e}"),
        Ok(all) => {
            for (_, b) in all.iter().filter(|(t, b)| *t == RTM_NEWADDR && b.len() >= 8) {
                let (prefix, scope) = (b[1], b[3]);
                let (mut local, mut brd, mut label) = (String::from("-"), String::from("-"), String::new());
                for (kind, data) in attrs(&b[8..]) {
                    match kind {
                        2 => local = ip(data),
                        4 => brd = ip(data),
                        3 => label = String::from_utf8_lossy(data).trim_end_matches('\0').to_string(),
                        _ => {}
                    }
                }
                if NAMES.contains(&label.as_str()) {
                    println!("R1 {phase} addr {label}: {local}/{prefix} brd {brd} scope {scope}");
                }
            }
        }
    }
}

fn routes(phase: &str, links: &[(u32, String)]) {
    let mut body = [0u8; 12];
    body[0] = AF_INET as u8;
    match dump(RTM_GETROUTE, &body) {
        Err(e) => println!("R1 {phase} routes: error {e}"),
        Ok(all) => {
            for (_, b) in all.iter().filter(|(t, b)| *t == RTM_NEWROUTE && b.len() >= 12) {
                let (dst_len, table, scope) = (b[1], b[4], b[6]);
                let (mut dst, mut gw, mut src, mut oif, mut table32) =
                    (String::from("0.0.0.0"), String::from("-"), String::from("-"), 0u32, table as u32);
                for (kind, data) in attrs(&b[12..]) {
                    match kind {
                        1 => dst = ip(data),
                        5 => gw = ip(data),
                        7 => src = ip(data),
                        4 if data.len() >= 4 => oif = u32_at(data, 0),
                        15 if data.len() >= 4 => table32 = u32_at(data, 0),
                        _ => {}
                    }
                }
                if table32 != 254 {
                    continue; // only the main table, as `ip route` shows
                }
                let dev = links.iter().find(|(i, _)| *i == oif).map_or("?", |(_, n)| n.as_str());
                println!("R1 {phase} route: {dst}/{dst_len} via {gw} dev {dev} scope {scope} src {src}");
            }
        }
    }
}

fn ioctls(phase: &str) {
    let fd = call(SOCKET, AF_INET, SOCK_DGRAM, 0, 0, 0, 0);
    if fd < 0 {
        println!("R1 {phase} ioctl: no socket ({fd})");
        return;
    }
    let ask = |request: u64| -> Result<[u8; 40], i64> {
        let mut r = [0u8; 40];
        r[..4].copy_from_slice(b"eth0");
        let n = call(IOCTL, fd as u64, request, r.as_mut_ptr() as u64, 0, 0, 0);
        if n < 0 { Err(n) } else { Ok(r) }
    };
    let show = |r: Result<[u8; 40], i64>, how: &dyn Fn(&[u8; 40]) -> String| match r {
        Ok(r) => how(&r),
        Err(e) => format!("error {e}"),
    };
    let flags = show(ask(0x8913), &|r| format!("{:#x}", u16_at(r, 16)));
    let addr = show(ask(0x8915), &|r| ip(&r[20..24]));
    let mask = show(ask(0x891b), &|r| ip(&r[20..24]));
    let brd = show(ask(0x8919), &|r| ip(&r[20..24]));
    let mtu = show(ask(0x8921), &|r| u32_at(r, 16).to_string());
    let hw = show(ask(0x8927), &|r| format!("{} {}", u16_at(r, 16), mac(&r[18..24])));
    let index = show(ask(0x8933), &|r| u32_at(r, 16).to_string());
    println!("R1 {phase} ioctl eth0: flags {flags} addr {addr} mask {mask} brd {brd} mtu {mtu} hw {hw} index {index}");
    call(CLOSE, fd as u64, 0, 0, 0, 0, 0);
}

pub fn red(phase: &str) -> ! {
    for file in ["address", "carrier", "operstate", "mtu", "ifindex", "type", "flags"] {
        let value = match std::fs::read_to_string(format!("/sys/class/net/eth0/{file}")) {
            Ok(v) => v.trim().to_string(),
            Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
        };
        println!("R1 {phase} sys eth0 {file}: {value}");
    }
    let links = links(phase);
    addresses(phase);
    routes(phase, &links);
    ioctls(phase);
    match std::fs::read_to_string("/etc/resolv.conf") {
        Ok(text) => {
            for line in text.lines().filter(|l| l.starts_with("nameserver")) {
                println!("R1 {phase} resolv: {line}");
            }
        }
        Err(e) => println!("R1 {phase} resolv: errno {}", e.raw_os_error().unwrap_or(0)),
    }
    std::process::exit(0)
}
