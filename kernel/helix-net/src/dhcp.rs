//! The DHCP client (RFC 2131, options from RFC 2132): DISCOVER, OFFER, REQUEST and ACK, then
//! renewing the lease at T1 (to the server) and T2 (to everyone), and starting over if it runs out
//! or the server says NAK.

use crate::wire::*;
use crate::{Config, Ip};
use alloc::vec;
use alloc::vec::Vec;

pub(crate) const CLIENT_PORT: u16 = 68;
pub(crate) const SERVER_PORT: u16 = 67;

const COOKIE: [u8; 4] = [99, 130, 83, 99];
/// BOOTP's fixed part (236 bytes), the cookie and 308 bytes of options: the 548-byte message that
/// RFC 2131 says every server takes. QEMU's server ignores anything shorter than that.
const MESSAGE: usize = 548;
const FIRST_RETRY_MS: u64 = 2_000;
const MAX_RETRY_MS: u64 = 32_000;
/// REQUESTs without an answer before starting again from DISCOVER.
const REQUEST_TRIES: u32 = 4;
/// What the client asks for (option 55): mask, router, DNS, lease time, server.
const WANTED: [u8; 5] = [1, 3, 6, 51, 54];

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Off,
    Selecting,
    Requesting,
    Bound,
    Renewing,
    Rebinding,
}

struct Lease {
    config: Config,
    t2: u64,
    expires: u64,
}

/// A DHCP message to send from port 68 to port 67.
pub(crate) struct Message {
    pub src: Ip,
    pub dst: Ip,
    pub payload: Vec<u8>,
}

pub(crate) enum Change {
    Bound(Config),
    Lost,
}

pub(crate) struct Dhcp {
    phase: Phase,
    mac: [u8; 6],
    rng: Rng,
    xid: u32,
    started: u64,
    next: Option<u64>,
    tries: u32,
    retry_ms: u64,
    offered: Ip,
    server: Ip,
    lease: Option<Lease>,
}

impl Dhcp {
    pub(crate) fn new(mac: [u8; 6], seed: u64) -> Dhcp {
        Dhcp {
            phase: Phase::Off,
            mac,
            rng: Rng::new(seed),
            xid: 0,
            started: 0,
            next: None,
            tries: 0,
            retry_ms: FIRST_RETRY_MS,
            offered: ZERO_IP,
            server: ZERO_IP,
            lease: None,
        }
    }

    pub(crate) fn start(&mut self, now: u64) {
        if self.phase == Phase::Off {
            self.select(now);
        }
    }

    /// ampliacion.md, R1: the network off: no more messages, no lease.
    pub(crate) fn stop(&mut self) {
        self.phase = Phase::Off;
        self.next = None;
        self.lease = None;
    }

    /// R1: the cable came back: from DISCOVER again (RFC 2131, 3.7, lets a client start over).
    pub(crate) fn restart(&mut self, now: u64) {
        if self.phase != Phase::Off {
            self.select(now);
        }
    }

    fn select(&mut self, now: u64) {
        self.phase = Phase::Selecting;
        self.xid = self.rng.next() as u32;
        self.started = now;
        self.tries = 0;
        self.retry_ms = FIRST_RETRY_MS;
        self.next = Some(now);
        self.offered = ZERO_IP;
        self.server = ZERO_IP;
    }

    pub(crate) fn deadline(&self) -> Option<u64> {
        self.next
    }

    // RFC 2131 4.1: doubling waits, randomized so that clients that started together spread.
    fn backoff(&mut self, now: u64) -> u64 {
        let wait = self.retry_ms;
        self.retry_ms = (self.retry_ms * 2).min(MAX_RETRY_MS);
        now + wait - wait / 4 + self.rng.next() % (wait / 2)
    }

    /// The timer's work: a message to send, and maybe the loss of the lease.
    pub(crate) fn timer(&mut self, now: u64) -> (Option<Message>, Option<Change>) {
        match self.next {
            Some(t) if now >= t => {}
            _ => return (None, None),
        }
        let address = self.lease.as_ref().map_or(ZERO_IP, |l| l.config.address);
        match self.phase {
            Phase::Off => (None, None),
            Phase::Selecting => {
                self.tries += 1;
                self.next = Some(self.backoff(now));
                (Some(self.message(DISCOVER, now)), None)
            }
            Phase::Requesting if self.tries >= REQUEST_TRIES => {
                self.select(now);
                self.timer(now)
            }
            Phase::Requesting => {
                self.tries += 1;
                self.next = Some(self.backoff(now));
                (Some(self.message(REQUEST, now)), None)
            }
            Phase::Bound | Phase::Renewing | Phase::Rebinding => {
                let (t2, expires) = self.lease.as_ref().map_or((now, now), |l| (l.t2, l.expires));
                if now >= expires {
                    self.lease = None;
                    self.select(now);
                    return (self.timer(now).0, Some(Change::Lost));
                }
                if self.phase == Phase::Bound {
                    self.phase = Phase::Renewing;
                    self.started = now;
                    self.retry_ms = FIRST_RETRY_MS;
                }
                if now >= t2 && self.phase == Phase::Renewing {
                    self.phase = Phase::Rebinding;
                    self.retry_ms = FIRST_RETRY_MS;
                }
                let limit = if self.phase == Phase::Renewing { t2 } else { expires };
                self.next = Some(self.backoff(now).min(limit));
                let mut m = self.message(REQUEST, now);
                m.src = address;
                if self.phase == Phase::Renewing {
                    m.dst = self.server;
                }
                (Some(m), None)
            }
        }
    }

    fn message(&self, kind: u8, now: u64) -> Message {
        let mut m = vec![0u8; MESSAGE];
        m[0] = 1;
        m[1] = 1;
        m[2] = 6;
        put32(&mut m, 4, self.xid);
        put16(&mut m, 8, ((now - self.started) / 1000).min(0xffff) as u16);
        let renewing = matches!(self.phase, Phase::Renewing | Phase::Rebinding);
        if renewing {
            if let Some(l) = &self.lease {
                m[12..16].copy_from_slice(&l.config.address);
            }
        } else {
            // Without an address we cannot take unicast, so the answer has to come to everyone.
            put16(&mut m, 10, 0x8000);
        }
        m[28..34].copy_from_slice(&self.mac);
        m[236..240].copy_from_slice(&COOKIE);
        let mut at = 240;
        let mut option = |code: u8, data: &[u8]| {
            m[at] = code;
            m[at + 1] = data.len() as u8;
            m[at + 2..at + 2 + data.len()].copy_from_slice(data);
            at += 2 + data.len();
        };
        option(53, &[kind]);
        if kind == REQUEST && !renewing {
            option(50, &self.offered);
            option(54, &self.server);
        }
        option(55, &WANTED);
        m[at] = 255;
        Message { src: ZERO_IP, dst: BROADCAST_IP, payload: m }
    }

    /// A message from a server (to port 68), from `src`.
    pub(crate) fn input(&mut self, p: &[u8], src: Ip, now: u64) -> Option<Change> {
        if self.phase == Phase::Off
            || p.len() < 240
            || p[0] != 2
            || get32(p, 4) != self.xid
            || p[28..34] != self.mac
            || p[236..240] != COOKIE
        {
            return None;
        }
        let options = Options(&p[240..]);
        let yiaddr = ip_at(p, 16);
        let kind = options.find(53).and_then(|d| d.first().copied())?;
        let server = options.ip(54).unwrap_or(src);
        match (self.phase, kind) {
            (Phase::Selecting, OFFER) if yiaddr != ZERO_IP => {
                self.offered = yiaddr;
                self.server = server;
                self.phase = Phase::Requesting;
                self.tries = 0;
                self.retry_ms = FIRST_RETRY_MS;
                self.next = Some(now);
                None
            }
            (Phase::Requesting, ACK) if server != self.server || yiaddr != self.offered => None,
            (Phase::Requesting | Phase::Renewing | Phase::Rebinding, ACK) if yiaddr != ZERO_IP => {
                let lease_secs = options.u32(51).unwrap_or(3600);
                let config = Config {
                    address: yiaddr,
                    netmask: options.ip(1).unwrap_or([255, 255, 255, 0]),
                    gateway: options.ip(3).unwrap_or(ZERO_IP),
                    dns: options.ip(6).unwrap_or(ZERO_IP),
                    lease_secs,
                };
                let ms = |secs: u32| now + secs as u64 * 1000;
                let infinite = lease_secs == u32::MAX;
                let t1 = options.u32(58).unwrap_or(lease_secs / 2);
                let t2 = options.u32(59).unwrap_or(lease_secs / 8 * 7);
                self.server = server;
                self.lease = Some(Lease {
                    config,
                    t2: if infinite { u64::MAX } else { ms(t2) },
                    expires: if infinite { u64::MAX } else { ms(lease_secs) },
                });
                self.phase = Phase::Bound;
                self.next = if infinite { None } else { Some(ms(t1)) };
                Some(Change::Bound(config))
            }
            (Phase::Requesting | Phase::Renewing | Phase::Rebinding, NAK) if server == self.server => {
                self.lease = None;
                self.select(now);
                Some(Change::Lost)
            }
            _ => None,
        }
    }
}

/// The options field: code, length, data; 0 pads and 255 ends.
struct Options<'a>(&'a [u8]);

impl<'a> Options<'a> {
    fn find(&self, code: u8) -> Option<&'a [u8]> {
        let p = self.0;
        let mut at = 0;
        while at < p.len() {
            match p[at] {
                0 => at += 1,
                255 => return None,
                c => {
                    let len = *p.get(at + 1)? as usize;
                    let data = p.get(at + 2..at + 2 + len)?;
                    if c == code {
                        return Some(data);
                    }
                    at += 2 + len;
                }
            }
        }
        None
    }

    fn ip(&self, code: u8) -> Option<Ip> {
        self.find(code).filter(|d| d.len() >= 4).map(|d| ip_at(d, 0))
    }

    fn u32(&self, code: u8) -> Option<u32> {
        self.find(code).filter(|d| d.len() >= 4).map(|d| get32(d, 0))
    }
}
