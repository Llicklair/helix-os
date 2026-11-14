//! SNTP, version 4 (RFC 4330), as `helix-time` speaks it (docs/ampliacion.md, S2): the request,
//! what is accepted of a reply, and the offset and delay. Written from the RFC, with the standard
//! library only; no clock is read or set here, so that it can be tested anywhere.
//!
//! An NTP timestamp is 64 bits: seconds since 1900-01-01 in the high 32, and the fraction in the
//! low 32. It wraps in 2036 (RFC 4330, section 3): with the high bit of the seconds set the time is
//! between 1968 and 2036, counted from 1900; with it clear, between 2036 and 2104, counted from
//! 2036-02-07 06:28:16 UTC.

/// Seconds from 1900-01-01 to 1970-01-01.
pub const NTP_TO_UNIX: i128 = 2_208_988_800;
pub const PACKET: usize = 48;
pub const PORT: u16 = 123;
const NS: i128 = 1_000_000_000;
const VERSION: u8 = 4;
const CLIENT: u8 = 3;
const SERVER: u8 = 4;

/// An instant (nanoseconds since 1970) as an NTP timestamp.
pub fn to_ntp(unix_ns: i128) -> u64 {
    let seconds = unix_ns.div_euclid(NS) + NTP_TO_UNIX;
    let fraction = ((unix_ns.rem_euclid(NS) << 32) / NS) as u64;
    ((seconds as u64 & 0xffff_ffff) << 32) | fraction
}

/// An NTP timestamp as nanoseconds since 1970, with its era as RFC 4330 says.
pub fn from_ntp(ts: u64) -> i128 {
    let seconds = (ts >> 32) as i128;
    let era = if seconds & 0x8000_0000 != 0 { 0 } else { 1i128 << 32 };
    let fraction = ((ts & 0xffff_ffff) as i128 * NS) >> 32;
    (seconds + era - NTP_TO_UNIX) * NS + fraction
}

/// A client's request: LI 0, version 4, mode 3, and `transmit` (its own time when it sends it) as
/// its transmit timestamp, which the server sends back as the originate.
pub fn request(transmit: u64) -> [u8; PACKET] {
    let mut p = [0u8; PACKET];
    p[0] = VERSION << 3 | CLIENT;
    p[40..48].copy_from_slice(&transmit.to_be_bytes());
    p
}

/// What is taken of a server's reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub stratum: u8,
    pub originate: u64,
    pub receive: u64,
    pub transmit: u64,
}

fn word(p: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(p[at..at + 8].try_into().unwrap())
}

/// A server's reply to the request whose transmit timestamp was `sent`, if it may be believed
/// (RFC 4330, section 5): mode 4, version 3 or 4, stratum 1 to 15 (0 is a kiss-o'-death), its
/// leap indicator not 3 (the server's clock is not synchronized), its originate the one sent, and
/// its transmit not 0.
pub fn parse(p: &[u8], sent: u64) -> Result<Reply, &'static str> {
    if p.len() < PACKET {
        return Err("too short for an NTP packet");
    }
    let (li, version, mode) = (p[0] >> 6, p[0] >> 3 & 7, p[0] & 7);
    if mode != SERVER {
        return Err("not a server's reply (mode 4)");
    }
    if !(3..=4).contains(&version) {
        return Err("a version that is not 3 or 4");
    }
    if p[1] == 0 {
        return Err("a kiss-o'-death (stratum 0)");
    }
    if p[1] > 15 {
        return Err("a stratum over 15");
    }
    if li == 3 {
        return Err("the server's clock is not synchronized (LI 3)");
    }
    let r = Reply { stratum: p[1], originate: word(p, 24), receive: word(p, 32), transmit: word(p, 40) };
    if r.originate != sent {
        return Err("not the reply to what was sent (originate)");
    }
    if r.transmit == 0 {
        return Err("no transmit timestamp");
    }
    Ok(r)
}

/// The offset of the server's clock from ours, and the round trip's delay, in nanoseconds
/// (RFC 4330, section 5): T1 we sent, T2 it received, T3 it sent, T4 we received.
pub fn offset_delay(t1: i128, t2: i128, t3: i128, t4: i128) -> (i128, i128) {
    (((t2 - t1) + (t3 - t4)) / 2, (t4 - t1) - (t3 - t2))
}

/// The client's side, on Linux's calls (the personality's on Hélix): the clock, a poll, and one
/// exchange with a server.
#[cfg(target_os = "linux")]
pub mod client {
    use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use super::{from_ntp, offset_delay, parse, request, to_ntp};

    /// How long a reply is waited for, and how many requests are sent.
    pub const WAIT_MS: i32 = 3000;
    pub const TRIES: u32 = 3;

    pub fn now_ns() -> i128 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128)
    }

    pub fn syscall(n: i64, a: u64, b: u64, c: u64) -> i64 {
        let r: i64;
        unsafe {
            std::arch::asm!("syscall", inlateout("rax") n => r, in("rdi") a, in("rsi") b, in("rdx") c,
                 out("rcx") _, out("r11") _, options(nostack));
        }
        r
    }

    /// Waits at most `ms` for something to read on `fd`: whether there is.
    pub fn readable(fd: i32, ms: i32) -> bool {
        let mut p = [fd as u32 as u64 | 1 << 32]; // struct pollfd: fd, POLLIN
        let n = syscall(7, p.as_mut_ptr() as u64, 1, ms as i64 as u64);
        n > 0 && (p[0] >> 48) & 1 != 0
    }

    /// One exchange with `server` at `port`: the offset and the delay (ns), and its address. Only
    /// that address's reply to what was sent is taken; TRIES requests, WAIT_MS each.
    pub fn exchange(server: &str, port: u16) -> Result<(i128, i128, SocketAddr), String> {
        let addresses: Vec<SocketAddr> = (server, port)
            .to_socket_addrs()
            .map_err(|e| format!("{server}: {e}"))?
            .filter(SocketAddr::is_ipv4)
            .collect();
        let address = *addresses.first().ok_or_else(|| format!("{server}: no IPv4 address"))?;
        let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("a UDP socket: {e}"))?;
        let mut last = String::from("no reply");
        for _ in 0..TRIES {
            let t1 = now_ns();
            let sent = to_ntp(t1);
            socket.send_to(&request(sent), address).map_err(|e| format!("{address}: {e}"))?;
            let until = Instant::now() + Duration::from_millis(WAIT_MS as u64);
            while Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now()).as_millis() as i32;
                if !readable(socket.as_raw_fd(), left.max(1)) {
                    break;
                }
                let mut buf = [0u8; 512];
                let (n, from) = socket.recv_from(&mut buf).map_err(|e| format!("{address}: {e}"))?;
                let t4 = now_ns();
                // Only the server asked, and only the reply to what was sent (RFC 4330, section 5).
                if from != address {
                    continue;
                }
                match parse(&buf[..n], sent) {
                    Ok(r) => {
                        let (offset, delay) = offset_delay(t1, from_ntp(r.receive), from_ntp(r.transmit), t4);
                        return Ok((offset, delay, address));
                    }
                    Err(why) => last = why.to_string(),
                }
            }
        }
        Err(format!("{address}: {last}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i128 = 1_000_000_000;
    // 2026-11-14 12:00:00 UTC.
    const NOW: i128 = 1_794_657_600 * S;

    #[test]
    fn timestamps_go_and_come_back() {
        for ns in [0, NOW, NOW + 123_456_789, 2_085_978_496 * S - 1, 2_085_978_496 * S + 5 * S] {
            let back = from_ntp(to_ntp(ns));
            assert!((back - ns).abs() <= 1, "{ns} came back as {back}");
        }
        // 1970 is 2208988800 s after 1900.
        assert_eq!(to_ntp(0) >> 32, 2_208_988_800);
        assert_eq!(to_ntp(S / 2) & 0xffff_ffff, 1 << 31);
    }

    /// RFC 4330, section 3: after 2036-02-07 06:28:16 UTC the seconds start again from 0, and
    /// their high bit clear says so.
    #[test]
    fn the_era_after_2036() {
        let wrap = 2_085_978_496 * S; // 2036-02-07 06:28:16 UTC
        assert_eq!(to_ntp(wrap) >> 32, 0);
        assert_eq!(from_ntp(0), wrap);
        assert_eq!(from_ntp(10 << 32), wrap + 10 * S);
        assert_eq!(from_ntp(0x8000_0000 << 32), (0x8000_0000 - NTP_TO_UNIX) * S); // 1968
    }

    fn reply(li: u8, version: u8, mode: u8, stratum: u8, originate: u64, transmit: u64) -> [u8; PACKET] {
        let mut p = [0u8; PACKET];
        p[0] = li << 6 | version << 3 | mode;
        p[1] = stratum;
        p[24..32].copy_from_slice(&originate.to_be_bytes());
        p[32..40].copy_from_slice(&(transmit - 1).to_be_bytes());
        p[40..48].copy_from_slice(&transmit.to_be_bytes());
        p
    }

    #[test]
    fn the_request() {
        let p = request(0x1122_3344_5566_7788);
        assert_eq!(p[0], 0x23);
        assert_eq!(&p[1..40], &[0u8; 39]);
        assert_eq!(&p[40..], &0x1122_3344_5566_7788u64.to_be_bytes());
    }

    #[test]
    fn what_is_believed() {
        let sent = to_ntp(NOW);
        let good = reply(0, 4, 4, 2, sent, to_ntp(NOW + S));
        assert_eq!(parse(&good, sent).map(|r| r.stratum), Ok(2));
        assert!(parse(&reply(0, 3, 4, 1, sent, 9), sent).is_ok());
        assert_eq!(parse(&good[..47], sent), Err("too short for an NTP packet"));
        assert_eq!(parse(&reply(0, 4, 3, 2, sent, 9), sent), Err("not a server's reply (mode 4)"));
        assert_eq!(parse(&reply(0, 2, 4, 2, sent, 9), sent), Err("a version that is not 3 or 4"));
        assert_eq!(parse(&reply(0, 4, 4, 0, sent, 9), sent), Err("a kiss-o'-death (stratum 0)"));
        assert_eq!(parse(&reply(0, 4, 4, 16, sent, 9), sent), Err("a stratum over 15"));
        assert_eq!(parse(&reply(3, 4, 4, 2, sent, 9), sent), Err("the server's clock is not synchronized (LI 3)"));
        assert_eq!(parse(&reply(0, 4, 4, 2, sent + 1, 9), sent), Err("not the reply to what was sent (originate)"));
        let mut none = reply(0, 4, 4, 2, sent, 9);
        none[40..48].fill(0);
        assert_eq!(parse(&none, sent), Err("no transmit timestamp"));
    }

    /// One exchange over UDP with a server made here, 7 s ahead of this clock: a reply from
    /// elsewhere and a reply to something else are not taken, the good one is, and the offset is
    /// the 7 s (within the time the exchange took).
    #[cfg(target_os = "linux")]
    #[test]
    fn an_exchange_with_a_server() {
        use std::net::UdpSocket;
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
        let answering = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = server.recv_from(&mut buf).unwrap();
            assert_eq!((n, buf[0]), (PACKET, 0x23));
            let sent = u64::from_be_bytes(buf[40..48].try_into().unwrap());
            let ahead = |ns: i128| to_ntp(ns + 7 * S);
            let mut r = [0u8; PACKET];
            r[0] = 4 << 3 | 4;
            r[1] = 2;
            r[24..32].copy_from_slice(&sent.to_be_bytes());
            r[32..40].copy_from_slice(&ahead(client::now_ns()).to_be_bytes());
            r[40..48].copy_from_slice(&ahead(client::now_ns()).to_be_bytes());
            // From another address first, then to another request, then the reply.
            stranger.send_to(&r, from).unwrap();
            let mut other = r;
            other[24..32].copy_from_slice(&(sent ^ 1).to_be_bytes());
            server.send_to(&other, from).unwrap();
            server.send_to(&r, from).unwrap();
        });
        let (offset, delay, address) = client::exchange("127.0.0.1", port).unwrap();
        answering.join().unwrap();
        assert_eq!(address.port(), port);
        assert!((offset - 7 * S).abs() < S / 2, "offset {offset}");
        assert!((0..S).contains(&delay), "delay {delay}");
    }

    /// RFC 4330's formulas: a server 10 s ahead, 40 ms each way, 2 ms to answer.
    #[test]
    fn offset_and_delay() {
        let ms = S / 1000;
        let t1 = NOW;
        let t2 = NOW + 10 * S + 40 * ms;
        let t3 = t2 + 2 * ms;
        let t4 = NOW + 82 * ms;
        assert_eq!(offset_delay(t1, t2, t3, t4), (10 * S, 80 * ms));
        assert_eq!(offset_delay(t1, t1 - 5 * S, t1 - 5 * S, t1), (-5 * S, 0));
    }
}
