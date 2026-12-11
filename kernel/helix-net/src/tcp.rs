//! One TCP connection (RFC 9293), with the retransmission timer of RFC 6298 and the congestion
//! control of RFC 5681 and RFC 6582 (NewReno). A connection never builds frames: `plan` says what
//! segment should go next, the stack builds and sends it, and `commit` records that it went.

use crate::ring::Ring;
use crate::{Addr, Error, Events};
use alloc::vec::Vec;

pub(crate) const FIN: u8 = 0x01;
pub(crate) const SYN: u8 = 0x02;
pub(crate) const RST: u8 = 0x04;
pub(crate) const PSH: u8 = 0x08;
pub(crate) const ACK: u8 = 0x10;

/// What we take per segment on Ethernet: 1500 less the IP and TCP headers.
pub(crate) const MSS: u16 = 1460;
/// RFC 9293 3.7.1: what a peer that says nothing takes.
const DEFAULT_MSS: u16 = 536;
/// The send and the receive buffer, each.
pub(crate) const BUFFER: usize = 256 * 1024;
/// Without window scaling, the largest window the header can carry.
const MAX_WINDOW: usize = 65535;
const INITIAL_RTO_MS: u64 = 1_000;
const MIN_RTO_MS: u64 = 200;
const MAX_RTO_MS: u64 = 60_000;
/// Retransmissions before giving up: of a SYN (1 + 2 + 4 + 8 + 16 + 32 s, about a minute) and of
/// data (from the 200 ms minimum, doubling, a little under three minutes).
const SYN_RETRIES: u32 = 5;
const DATA_RETRIES: u32 = 10;
/// RFC 1122 4.2.3.2 allows up to 500 ms; Linux waits 40 ms at least.
const DELAYED_ACK_MS: u64 = 40;
/// Twice the maximum segment lifetime, short: the stack talks to one emulated network.
pub(crate) const TIME_WAIT_MS: u64 = 2_000;
/// A closed connection whose peer never sends its FIN is dropped after this.
const ORPHAN_FIN_WAIT_MS: u64 = 30_000;
/// Out-of-order segments held while waiting for the hole before them.
const OUT_OF_ORDER: usize = 64;
const MAX_CWND: u32 = 4 << 20;

// Sequence numbers compare modulo 2^32 (RFC 9293 3.4).
pub(crate) fn lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

pub(crate) fn le(a: u32, b: u32) -> bool {
    !lt(b, a)
}

pub(crate) fn gt(a: u32, b: u32) -> bool {
    lt(b, a)
}

pub(crate) fn ge(a: u32, b: u32) -> bool {
    !lt(a, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    SynSent,
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    Closed,
}

/// A received segment, checksum already checked.
pub(crate) struct Segment<'a> {
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub mss: Option<u16>,
    pub data: &'a [u8],
}

impl Segment<'_> {
    pub(crate) fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

/// A reset the connection wants sent in answer to a segment.
pub(crate) struct Rst {
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
}

/// The next segment to send: `len` bytes of the send buffer from `seq`.
pub(crate) struct Plan {
    pub seq: u32,
    pub len: usize,
    pub flags: u8,
    pub mss: Option<u16>,
    resend_one: bool,
}

struct OutOfOrder {
    seq: u32,
    data: Vec<u8>,
    fin: bool,
}

pub(crate) struct Tcb {
    pub state: State,
    pub local: (Addr, u16),
    pub remote: (Addr, u16),
    /// What the caller has not been told yet (`take_error`, or a `send`/`recv` that fails).
    pub error: Option<Error>,
    /// The caller let go of the handle: the stack frees the connection once it is closed.
    pub orphan: bool,
    /// The listener of a connection that has not been accepted yet.
    pub parent: Option<u32>,
    active: bool,

    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    /// The highest sequence number sent: after a timeout `snd_nxt` goes back, this does not.
    snd_max: u32,
    snd_wnd: u32,
    snd_wl1: u32,
    snd_wl2: u32,
    snd_max_wnd: u32,
    snd_mss: u32,
    /// Bytes from `snd_una` on: sent and not acknowledged, then not sent yet.
    send: Ring,
    fin_queued: bool,
    fin_seq: Option<u32>,

    irs: u32,
    rcv_nxt: u32,
    recv: Ring,
    fin_received: bool,
    out_of_order: Vec<OutOfOrder>,
    /// The right edge of the window last advertised.
    adv_edge: u32,

    ack_now: bool,
    /// Duplicate ACKs owed, one per segment that arrived out of order: the sender counts them to
    /// retransmit fast (RFC 5681 3.2), so several that arrive together must not merge into one.
    acks_owed: u32,
    ack_due: Option<u64>,
    unacked: u32,

    rto: u64,
    srtt8: u64,
    rttvar4: u64,
    measured: bool,
    rtt_seq: Option<(u32, u64)>,
    rto_at: Option<u64>,
    retries: u32,
    probe: bool,

    cwnd: u32,
    ssthresh: u32,
    dup_acks: u32,
    recover: Option<u32>,
    resend_one: bool,

    time_wait_until: Option<u64>,
    orphan_until: Option<u64>,
}

impl Tcb {
    fn blank(local: (Addr, u16), remote: (Addr, u16), iss: u32, state: State) -> Tcb {
        Tcb {
            state,
            local,
            remote,
            error: None,
            orphan: false,
            parent: None,
            active: false,
            iss,
            snd_una: iss,
            snd_nxt: iss,
            snd_max: iss,
            snd_wnd: 0,
            snd_wl1: 0,
            snd_wl2: 0,
            snd_max_wnd: 0,
            snd_mss: DEFAULT_MSS as u32,
            send: Ring::new(BUFFER),
            fin_queued: false,
            fin_seq: None,
            irs: 0,
            rcv_nxt: 0,
            recv: Ring::new(BUFFER),
            fin_received: false,
            out_of_order: Vec::new(),
            adv_edge: 0,
            ack_now: false,
            acks_owed: 0,
            ack_due: None,
            unacked: 0,
            rto: INITIAL_RTO_MS,
            srtt8: 0,
            rttvar4: 0,
            measured: false,
            rtt_seq: None,
            rto_at: None,
            retries: 0,
            probe: false,
            cwnd: 10 * DEFAULT_MSS as u32,
            ssthresh: u32::MAX,
            dup_acks: 0,
            recover: None,
            resend_one: false,
            time_wait_until: None,
            orphan_until: None,
        }
    }

    /// Active open: the SYN goes with the next `plan`.
    pub(crate) fn connect(local: (Addr, u16), remote: (Addr, u16), iss: u32) -> Tcb {
        let mut t = Tcb::blank(local, remote, iss, State::SynSent);
        t.active = true;
        t
    }

    /// Passive open, from a SYN that reached a listener: the SYN-ACK goes with the next `plan`.
    pub(crate) fn passive(local: (Addr, u16), remote: (Addr, u16), iss: u32, syn: &Segment) -> Tcb {
        let mut t = Tcb::blank(local, remote, iss, State::SynReceived);
        t.irs = syn.seq;
        t.rcv_nxt = syn.seq.wrapping_add(1);
        t.adv_edge = t.rcv_nxt.wrapping_add(t.rcv_window());
        t.set_mss(syn.mss);
        t.snd_wnd = syn.window as u32;
        t.snd_max_wnd = t.snd_wnd;
        t.snd_wl1 = syn.seq;
        t.snd_wl2 = iss;
        t
    }

    /// N2b: the largest segment this connection's packets carry in one Ethernet frame: 1460 over
    /// IPv4, 1440 over IPv6 (its header is 20 bytes more, RFC 8200).
    fn own_mss(&self) -> u16 {
        if self.local.0.ipv4().is_some() { MSS } else { MSS - 20 }
    }

    // RFC 6928: an initial window of ten segments, as Linux.
    fn set_mss(&mut self, offered: Option<u16>) {
        self.snd_mss = offered.unwrap_or(DEFAULT_MSS).clamp(64, self.own_mss()) as u32;
        self.cwnd = 10 * self.snd_mss;
    }

    pub(crate) fn rcv_window(&self) -> u32 {
        self.recv.free().min(MAX_WINDOW) as u32
    }

    pub(crate) fn rcv_nxt(&self) -> u32 {
        self.rcv_nxt
    }

    fn data_end(&self) -> u32 {
        self.snd_una.wrapping_add(self.send.len() as u32)
    }

    fn flight(&self) -> u32 {
        self.snd_nxt.wrapping_sub(self.snd_una)
    }

    fn unsent(&self) -> usize {
        self.send.len().saturating_sub(self.flight() as usize)
    }

    fn fin_acked(&self) -> bool {
        self.fin_seq.is_some_and(|f| gt(self.snd_una, f))
    }

    fn sends_data(&self) -> bool {
        matches!(self.state, State::Established | State::CloseWait | State::FinWait1 | State::Closing | State::LastAck)
    }

    /// Copies `out.len()` bytes of the send buffer, starting at sequence number `seq`.
    pub(crate) fn copy_out(&self, seq: u32, out: &mut [u8]) {
        self.send.peek(seq.wrapping_sub(self.snd_una) as usize, out);
    }

    /// The next segment to send, if any. It decides and changes nothing: `commit` does.
    pub(crate) fn plan(&self) -> Option<Plan> {
        let own = self.own_mss();
        let syn = |flags| Plan { seq: self.iss, len: 0, flags, mss: Some(own), resend_one: false };
        let ack = || Plan { seq: self.acceptable_seq(), len: 0, flags: ACK, mss: None, resend_one: false };
        match self.state {
            State::Closed => None,
            State::SynSent => (self.snd_nxt == self.iss).then(|| syn(SYN)),
            State::SynReceived if self.snd_nxt == self.iss => Some(syn(SYN | ACK)),
            State::SynReceived | State::TimeWait | State::FinWait2 => (self.ack_now || self.acks_owed > 0).then(ack),
            _ if self.acks_owed > 0 => Some(ack()),
            _ => self.plan_data().or_else(|| self.ack_now.then(ack)),
        }
    }

    fn plan_data(&self) -> Option<Plan> {
        if !self.sends_data() {
            return None;
        }
        let mss = self.snd_mss as usize;
        let segment = |seq, len, last: bool, resend_one| {
            let fin = last && self.fin_queued;
            let flags = ACK | if len > 0 && last { PSH } else { 0 } | if fin { FIN } else { 0 };
            Some(Plan { seq, len, flags, mss: None, resend_one })
        };
        if self.resend_one && self.snd_una != self.snd_max {
            let len = self.send.len().min(mss);
            let last = len == self.send.len() && self.fin_seq.is_some();
            if len > 0 || (last && self.fin_queued) {
                return segment(self.snd_una, len, last, true);
            }
        }
        let flight = self.flight() as usize;
        let unsent = self.unsent();
        if unsent > 0 {
            // Limited transmit (RFC 3042): each of the first two duplicate ACKs lets one new
            // segment go, so that a small window still yields the three that trigger a fast
            // retransmit instead of waiting for the timer.
            // The window counts whole segments (as Linux counts packets): a part of one left over
            // after congestion avoidance must not hold a segment back.
            let limited = if self.recover.is_none() { self.dup_acks.min(2) } else { 0 };
            let cwnd = (self.cwnd.div_ceil(self.snd_mss) + limited) * self.snd_mss;
            let usable = (self.snd_wnd.min(cwnd) as usize).saturating_sub(flight);
            let mut len = unsent.min(usable).min(mss);
            if len == 0 && self.probe {
                len = 1;
            }
            if len == 0 {
                return None;
            }
            // Sender silly window avoidance (RFC 1122 4.2.3.4): while something is in flight, its
            // acknowledgment will open more room, so a small piece waits for it.
            if len < mss && len < unsent && flight > 0 && len < self.snd_max_wnd as usize / 2 && !self.probe {
                return None;
            }
            return segment(self.snd_nxt, len, len == unsent, false);
        }
        if self.fin_queued && self.snd_nxt == self.data_end() {
            return segment(self.snd_nxt, 0, true, false);
        }
        None
    }

    /// Records that the segment of `plan` went out.
    pub(crate) fn commit(&mut self, p: &Plan, now: u64) {
        let syn = p.flags & SYN != 0;
        let fin = p.flags & FIN != 0;
        let occupies = p.len > 0 || syn || fin;
        let end = p.seq.wrapping_add(p.len as u32 + syn as u32 + fin as u32);
        if fin {
            self.fin_seq = Some(p.seq.wrapping_add(p.len as u32));
        }
        if p.resend_one {
            self.resend_one = false;
            self.rtt_seq = None;
        } else if occupies {
            // Karn: a segment sent again cannot time the round trip.
            if p.seq == self.snd_max {
                if self.rtt_seq.is_none() {
                    self.rtt_seq = Some((end, now));
                }
            } else {
                self.rtt_seq = None;
            }
            self.snd_nxt = end;
            if gt(end, self.snd_max) {
                self.snd_max = end;
            }
        }
        if occupies && self.rto_at.is_none() {
            self.rto_at = Some(now + self.rto);
        }
        if p.flags & ACK != 0 {
            if !occupies {
                self.acks_owed = self.acks_owed.saturating_sub(1);
            }
            self.ack_now = false;
            self.ack_due = None;
            self.unacked = 0;
            self.adv_edge = self.rcv_nxt.wrapping_add(self.rcv_window());
        }
        self.probe = false;
    }

    /// The sequence number of a segment without data. After a timeout `snd_nxt` goes back, and
    /// the peer may already hold what lies after it: a pure ACK sent from there would look old and
    /// be dropped, and two ends going back at once would stop hearing each other. So, as BSD and
    /// Linux do, it goes from the highest number sent, but never past the peer's window.
    fn acceptable_seq(&self) -> u32 {
        let edge = self.snd_una.wrapping_add(self.snd_wnd);
        if le(self.snd_max, edge) { self.snd_max } else { edge }
    }

    /// The reset that aborts this connection.
    pub(crate) fn abort_rst(&self) -> Rst {
        Rst { seq: self.acceptable_seq(), ack: self.rcv_nxt, flags: RST | ACK }
    }

    /// Ends the connection with an error for the caller (an ICMP error, ARP giving up).
    pub(crate) fn fail(&mut self, e: Error) {
        self.error = Some(e);
        self.become_closed();
    }

    /// Ends the connection without telling the caller anything (after a reset was sent).
    pub(crate) fn abort(&mut self) {
        self.become_closed();
    }

    fn become_closed(&mut self) {
        self.state = State::Closed;
        self.rto_at = None;
        self.time_wait_until = None;
        self.orphan_until = None;
        self.ack_due = None;
        self.ack_now = false;
        self.acks_owed = 0;
        self.send.clear();
        self.out_of_order.clear();
    }

    fn enter_time_wait(&mut self, now: u64) {
        self.state = State::TimeWait;
        self.time_wait_until = Some(now + TIME_WAIT_MS);
        self.rto_at = None;
        self.send.clear();
    }

    /// A segment for this connection (RFC 9293 3.10.7). It may ask for a reset in answer.
    pub(crate) fn input(&mut self, s: &Segment, now: u64) -> Option<Rst> {
        match self.state {
            State::Closed => return None,
            State::SynSent => return self.input_syn_sent(s, now),
            _ => {}
        }
        // Our SYN-ACK was lost and the SYN comes again, or (simultaneous open) the peer's
        // SYN-ACK answers ours.
        if self.state == State::SynReceived && s.has(SYN) && s.seq == self.irs && !s.has(RST) {
            if !s.has(ACK) {
                self.snd_nxt = self.iss;
            } else if gt(s.ack, self.snd_una) && le(s.ack, self.snd_max) {
                self.snd_una = s.ack;
                self.state = State::Established;
                self.rto_at = None;
                self.retries = 0;
                self.ack_now = true;
            }
            return None;
        }

        let wnd = self.rcv_window();
        let len = s.data.len() as u32 + s.has(SYN) as u32 + s.has(FIN) as u32;
        let rcv_nxt = self.rcv_nxt;
        let in_window = |x: u32| le(rcv_nxt, x) && lt(x, rcv_nxt.wrapping_add(wnd));
        let acceptable = match (len, wnd) {
            (0, 0) => s.seq == rcv_nxt,
            (0, _) => in_window(s.seq),
            (_, 0) => false,
            _ => in_window(s.seq) || in_window(s.seq.wrapping_add(len - 1)),
        };
        // RFC 9293: with a closed window, ACKs and resets at the right place still count.
        if !acceptable && !(wnd == 0 && s.seq == rcv_nxt) {
            if !s.has(RST) {
                self.ack_now = true;
            }
            if self.state == State::TimeWait && s.has(FIN) {
                self.time_wait_until = Some(now + TIME_WAIT_MS);
            }
            return None;
        }

        if s.has(RST) {
            // RFC 5961 3.2: only a reset at exactly the next expected byte counts; one elsewhere
            // in the window gets an ACK, so a blind attacker has to guess the sequence number.
            if s.seq != rcv_nxt {
                self.ack_now = true;
                return None;
            }
            match self.state {
                State::SynReceived if self.active => self.error = Some(Error::Refused),
                State::Established | State::FinWait1 | State::FinWait2 | State::CloseWait => {
                    self.error = Some(Error::Reset)
                }
                _ => {}
            }
            self.become_closed();
            return None;
        }
        if s.has(SYN) {
            // RFC 5961 4.2: a SYN inside a synchronized connection gets an ACK, not a reset.
            self.ack_now = true;
            return None;
        }
        if !s.has(ACK) {
            return None;
        }
        if self.state == State::SynReceived {
            if !(gt(s.ack, self.snd_una) && le(s.ack, self.snd_max)) {
                return Some(Rst { seq: s.ack, ack: 0, flags: RST });
            }
            self.state = State::Established;
            self.retries = 0;
        }
        if !self.process_ack(s, now) {
            return None;
        }
        match self.state {
            State::FinWait1 if self.fin_acked() => self.state = State::FinWait2,
            State::Closing if self.fin_acked() => self.enter_time_wait(now),
            State::LastAck if self.fin_acked() => {
                self.become_closed();
                return None;
            }
            _ => {}
        }
        if matches!(self.state, State::Established | State::FinWait1 | State::FinWait2) {
            self.accept_data(s.seq, s.data, s.has(FIN), now);
        }
        None
    }

    fn input_syn_sent(&mut self, s: &Segment, now: u64) -> Option<Rst> {
        if s.has(ACK) && (le(s.ack, self.iss) || gt(s.ack, self.snd_max)) {
            return (!s.has(RST)).then_some(Rst { seq: s.ack, ack: 0, flags: RST });
        }
        if s.has(RST) {
            if s.has(ACK) {
                self.error = Some(Error::Refused);
                self.become_closed();
            }
            return None;
        }
        if !s.has(SYN) {
            return None;
        }
        self.irs = s.seq;
        self.rcv_nxt = s.seq.wrapping_add(1);
        self.adv_edge = self.rcv_nxt.wrapping_add(self.rcv_window());
        self.set_mss(s.mss);
        self.snd_wnd = s.window as u32;
        self.snd_max_wnd = self.snd_wnd;
        self.snd_wl1 = s.seq;
        self.snd_wl2 = s.ack;
        if s.has(ACK) {
            self.snd_una = s.ack;
            if let Some((seq, sent)) = self.rtt_seq
                && ge(s.ack, seq)
            {
                self.sample(now - sent);
            }
            self.rtt_seq = None;
            self.rto_at = None;
            self.retries = 0;
            self.state = State::Established;
            self.ack_now = true;
            if !s.data.is_empty() || s.has(FIN) {
                self.accept_data(s.seq.wrapping_add(1), s.data, s.has(FIN), now);
            }
        } else {
            // Simultaneous open: both sides sent a SYN; ours goes again, now with an ACK.
            self.state = State::SynReceived;
            self.snd_nxt = self.iss;
        }
        None
    }

    /// The ACK field and the window (RFC 9293 3.10.7.4, fifth check). False: drop the segment.
    fn process_ack(&mut self, s: &Segment, now: u64) -> bool {
        if gt(s.ack, self.snd_max) {
            self.ack_now = true;
            return false;
        }
        let window = s.window as u32;
        if gt(s.ack, self.snd_una) {
            let acked = s.ack.wrapping_sub(self.snd_una);
            self.send.consume((acked as usize).min(self.send.len()));
            self.snd_una = s.ack;
            if lt(self.snd_nxt, self.snd_una) {
                self.snd_nxt = self.snd_una;
            }
            if let Some((seq, sent)) = self.rtt_seq
                && ge(s.ack, seq)
            {
                self.sample(now - sent);
                self.rtt_seq = None;
            }
            self.retries = 0;
            self.rto_at = if self.snd_una == self.snd_max { None } else { Some(now + self.rto) };
            self.grow_window(acked, s.ack);
            self.dup_acks = 0;
            if self.snd_una == self.snd_max {
                self.resend_one = false;
            }
        } else if s.ack == self.snd_una
            && s.data.is_empty()
            && !s.has(FIN)
            && window == self.snd_wnd
            && window != 0
            && self.snd_max != self.snd_una
        {
            self.dup_acks += 1;
            if self.dup_acks == 3 && self.recover.is_none() {
                // Fast retransmit and fast recovery (RFC 5681 3.2, RFC 6582).
                let outstanding = self.snd_max.wrapping_sub(self.snd_una);
                self.ssthresh = (outstanding / 2).max(2 * self.snd_mss);
                self.cwnd = self.ssthresh + 3 * self.snd_mss;
                self.recover = Some(self.snd_max);
                self.resend_one = true;
                self.rtt_seq = None;
            } else if self.dup_acks > 3 && self.recover.is_some() {
                self.cwnd = (self.cwnd + self.snd_mss).min(MAX_CWND);
            }
        }
        if lt(self.snd_wl1, s.seq) || (self.snd_wl1 == s.seq && le(self.snd_wl2, s.ack)) {
            self.snd_wnd = window;
            self.snd_wl1 = s.seq;
            self.snd_wl2 = s.ack;
            self.snd_max_wnd = self.snd_max_wnd.max(window);
        }
        if window == 0 {
            // A peer that answers a probe with a closed window is alive: probing goes on.
            self.retries = 0;
        }
        true
    }

    fn grow_window(&mut self, acked: u32, ack: u32) {
        let mss = self.snd_mss;
        if let Some(recover) = self.recover {
            if ge(ack, recover) {
                self.recover = None;
                self.cwnd = self.ssthresh.max(mss);
            } else {
                // A partial ACK: the next hole is lost too; send it now (RFC 6582 3.2, step 5).
                self.resend_one = true;
                self.cwnd = self.cwnd.saturating_sub(acked).saturating_add(mss).max(mss);
            }
        } else if self.cwnd < self.ssthresh {
            self.cwnd = self.cwnd.saturating_add(acked.min(mss));
        } else {
            self.cwnd = self.cwnd.saturating_add((mss * mss / self.cwnd).max(1));
        }
        self.cwnd = self.cwnd.min(MAX_CWND);
    }

    // RFC 6298 2.2 and 2.3, in milliseconds, with SRTT kept times 8 and RTTVAR times 4.
    fn sample(&mut self, r: u64) {
        let r = r.max(1);
        if !self.measured {
            self.measured = true;
            self.srtt8 = r * 8;
            self.rttvar4 = r * 2;
        } else {
            let delta = (self.srtt8 / 8).abs_diff(r);
            self.rttvar4 = self.rttvar4 - self.rttvar4 / 4 + delta;
            self.srtt8 = self.srtt8 - self.srtt8 / 8 + r;
        }
        self.rto = (self.srtt8 / 8 + self.rttvar4.max(1)).clamp(MIN_RTO_MS, MAX_RTO_MS);
    }

    fn accept_data(&mut self, mut seq: u32, mut data: &[u8], mut fin: bool, now: u64) {
        if lt(seq, self.rcv_nxt) {
            let skip = self.rcv_nxt.wrapping_sub(seq) as usize;
            if skip > data.len() {
                return;
            }
            data = &data[skip..];
            seq = self.rcv_nxt;
        }
        let wnd = self.rcv_window() as usize;
        let offset = seq.wrapping_sub(self.rcv_nxt) as usize;
        if offset + data.len() > wnd {
            data = &data[..wnd.saturating_sub(offset).min(data.len())];
            fin = false;
            self.ack_now = true;
        }
        if data.is_empty() && !fin {
            return;
        }
        if offset > 0 {
            self.hold(seq, data, fin);
            self.acks_owed = (self.acks_owed + 1).min(OUT_OF_ORDER as u32);
            return;
        }
        let n = self.recv.push(data);
        self.rcv_nxt = self.rcv_nxt.wrapping_add(n as u32);
        if fin && n == data.len() {
            self.take_fin(now);
        } else if self.fill(now) || !self.out_of_order.is_empty() {
            // A hole filled, or still one there: say so at once (RFC 5681 4.2).
            self.ack_now = true;
        } else {
            self.unacked += 1;
            if self.unacked >= 2 {
                self.ack_now = true;
            } else if self.ack_due.is_none() {
                self.ack_due = Some(now + DELAYED_ACK_MS);
            }
        }
    }

    fn hold(&mut self, seq: u32, data: &[u8], fin: bool) {
        if self.out_of_order.len() >= OUT_OF_ORDER
            || self.out_of_order.iter().any(|o| o.seq == seq && o.data.len() >= data.len())
        {
            return;
        }
        self.out_of_order.push(OutOfOrder { seq, data: data.to_vec(), fin });
    }

    /// Moves held segments that now follow on into the receive buffer.
    fn fill(&mut self, now: u64) -> bool {
        let mut moved = false;
        while let Some(i) = self.out_of_order.iter().position(|o| le(o.seq, self.rcv_nxt)) {
            let o = self.out_of_order.swap_remove(i);
            let skip = self.rcv_nxt.wrapping_sub(o.seq) as usize;
            if skip > o.data.len() || (skip == o.data.len() && !o.fin) {
                continue;
            }
            let n = self.recv.push(&o.data[skip..]);
            self.rcv_nxt = self.rcv_nxt.wrapping_add(n as u32);
            moved = true;
            if o.fin && skip + n == o.data.len() {
                self.take_fin(now);
                self.out_of_order.clear();
                break;
            }
        }
        moved
    }

    fn take_fin(&mut self, now: u64) {
        self.rcv_nxt = self.rcv_nxt.wrapping_add(1);
        self.fin_received = true;
        self.ack_now = true;
        match self.state {
            State::Established => self.state = State::CloseWait,
            State::FinWait1 if self.fin_acked() => self.enter_time_wait(now),
            State::FinWait1 => self.state = State::Closing,
            State::FinWait2 => self.enter_time_wait(now),
            _ => {}
        }
    }

    /// Timers: TIME_WAIT, the orphan's FIN_WAIT_2, the delayed ACK, retransmission and the
    /// window probe.
    pub(crate) fn tick(&mut self, now: u64) {
        if self.time_wait_until.is_some_and(|t| now >= t) || self.orphan_until.is_some_and(|t| now >= t) {
            self.become_closed();
            return;
        }
        if self.orphan && self.state == State::FinWait2 && self.orphan_until.is_none() {
            self.orphan_until = Some(now + ORPHAN_FIN_WAIT_MS);
        }
        if self.ack_due.is_some_and(|t| now >= t) {
            self.ack_now = true;
            self.ack_due = None;
        }
        if self.rto_at.is_some_and(|t| now >= t) {
            self.timeout(now);
        }
        // A closed window with data waiting: the timer probes it (RFC 9293 3.8.6.1).
        if self.rto_at.is_none() && self.sends_data() && self.snd_wnd == 0 && self.unsent() > 0 && self.flight() == 0 {
            self.rto_at = Some(now + self.rto);
        }
    }

    // RFC 6298 5.4 to 5.7, and RFC 5681 3.1 for the window.
    fn timeout(&mut self, now: u64) {
        self.rto_at = None;
        let opening = matches!(self.state, State::SynSent | State::SynReceived);
        if !opening && self.snd_max == self.snd_una && self.unsent() == 0 {
            return;
        }
        if self.retries >= if opening { SYN_RETRIES } else { DATA_RETRIES } {
            self.error = Some(Error::TimedOut);
            self.become_closed();
            return;
        }
        self.retries += 1;
        self.rto = (self.rto * 2).min(MAX_RTO_MS);
        self.rtt_seq = None;
        if opening {
            self.snd_nxt = self.iss;
        } else if self.snd_wnd == 0 || self.snd_max == self.snd_una {
            // A closed window is probed with one byte (RFC 9293 3.8.6.1), from the oldest byte:
            // whatever went past the window was dropped. It is no sign of congestion.
            self.snd_nxt = self.snd_una;
            self.probe = true;
        } else {
            let outstanding = self.snd_max.wrapping_sub(self.snd_una);
            self.ssthresh = (outstanding / 2).max(2 * self.snd_mss);
            self.cwnd = self.snd_mss;
            self.snd_nxt = self.snd_una;
            self.recover = None;
            self.dup_acks = 0;
            self.resend_one = false;
        }
        self.rto_at = Some(now + self.rto);
    }

    /// When `tick` next has work.
    pub(crate) fn deadline(&self) -> Option<u64> {
        [self.rto_at, self.ack_due, self.time_wait_until, self.orphan_until].into_iter().flatten().min()
    }

    pub(crate) fn send(&mut self, data: &[u8]) -> Result<usize, Error> {
        match self.state {
            State::Established | State::CloseWait if !self.fin_queued => {}
            State::SynSent | State::SynReceived => return Err(Error::WouldBlock),
            State::Closed => return Err(self.error.take().unwrap_or(Error::Closed)),
            _ => return Err(Error::Closed),
        }
        if data.is_empty() {
            return Ok(0);
        }
        match self.send.push(data) {
            0 => Err(Error::WouldBlock),
            n => Ok(n),
        }
    }

    /// What `recv` would give, left where it is (MSG_PEEK). An error stays pending for `recv`.
    pub(crate) fn peek(&self, buf: &mut [u8]) -> Result<usize, Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.recv.peek(0, buf);
        if n > 0 {
            return Ok(n);
        }
        if let Some(e) = self.error {
            return Err(e);
        }
        if self.fin_received || self.state == State::Closed {
            return Ok(0);
        }
        Err(Error::WouldBlock)
    }

    pub(crate) fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.recv.pop(buf);
        if n > 0 {
            // Receiver silly window avoidance (RFC 1122 4.2.3.3): tell the peer about the room
            // made only once it is worth a segment.
            let edge = self.rcv_nxt.wrapping_add(self.rcv_window());
            if self.state != State::Closed
                && gt(edge, self.adv_edge)
                && edge.wrapping_sub(self.adv_edge) >= self.snd_mss
            {
                self.ack_now = true;
            }
            return Ok(n);
        }
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        if self.fin_received || self.state == State::Closed {
            return Ok(0);
        }
        Err(Error::WouldBlock)
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), Error> {
        match self.state {
            State::Established => self.state = State::FinWait1,
            State::CloseWait => self.state = State::LastAck,
            State::SynSent | State::SynReceived | State::Closed => return Err(Error::NotConnected),
            _ => return Ok(()),
        }
        self.fin_queued = true;
        Ok(())
    }

    /// The caller lets go. True: abort with a reset now (RFC 2525 2.17: data the caller never
    /// read is lost, and the peer has to know).
    pub(crate) fn close(&mut self) -> bool {
        self.orphan = true;
        if !self.recv.is_empty() && !matches!(self.state, State::Closed | State::TimeWait) {
            return true;
        }
        match self.state {
            State::SynSent => self.become_closed(),
            State::SynReceived => return true,
            State::Established | State::CloseWait => {
                let _ = self.shutdown();
            }
            _ => {}
        }
        false
    }

    /// Bytes waiting to be read.
    pub(crate) fn unread(&self) -> usize {
        self.recv.len()
    }

    pub(crate) fn events(&self) -> Events {
        let open = matches!(self.state, State::Established | State::CloseWait);
        Events {
            readable: !self.recv.is_empty() || self.fin_received || self.state == State::Closed,
            writable: open && !self.fin_queued && self.send.free() >= BUFFER / 4,
            hangup: self.state == State::Closed || (self.fin_received && self.fin_queued),
            error: self.error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_numbers_compare_across_the_wrap() {
        assert!(lt(0xffff_fff0, 0x10));
        assert!(gt(0x10, 0xffff_fff0));
        assert!(le(5, 5) && ge(5, 5));
        assert!(!lt(0x10, 0xffff_fff0));
    }

    /// Hands every segment `from` has to `to`, as a cable that loses nothing would.
    fn exchange(from: &mut Tcb, to: &mut Tcb, now: u64) {
        while let Some(p) = from.plan() {
            let mut data = vec![0u8; p.len];
            from.copy_out(p.seq, &mut data);
            let ack = if p.flags & ACK != 0 { from.rcv_nxt } else { 0 };
            let seg =
                Segment { seq: p.seq, ack, flags: p.flags, window: from.rcv_window() as u16, mss: p.mss, data: &data };
            from.commit(&p, now);
            assert!(to.input(&seg, now).is_none(), "no reset expected");
        }
    }

    #[test]
    fn a_transfer_across_the_sequence_wrap() {
        let near = (crate::Addr::v4([10, 0, 2, 15]), 40000);
        let far = (crate::Addr::v4([10, 0, 2, 16]), 80);
        let mut a = Tcb::connect(near, far, 0xffff_f000);
        let syn = a.plan().unwrap();
        a.commit(&syn, 0);
        let seg = Segment { seq: syn.seq, ack: 0, flags: syn.flags, window: 65535, mss: syn.mss, data: &[] };
        let mut b = Tcb::passive(far, near, 0xffff_ff00, &seg);
        let out_a: Vec<u8> = (0..300_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let out_b: Vec<u8> = (0..200_000u32).map(|i| (i * 13 + i / 241) as u8).collect();
        let (mut sent_a, mut sent_b) = (0, 0);
        let (mut got_a, mut got_b) = (Vec::new(), Vec::new());
        let mut buf = [0u8; 8192];
        for now in 1..20_000 {
            exchange(&mut b, &mut a, now);
            exchange(&mut a, &mut b, now);
            if a.state == State::Established || a.state == State::CloseWait {
                if sent_a < out_a.len() {
                    sent_a += a.send(&out_a[sent_a..]).unwrap_or(0);
                } else {
                    a.shutdown().unwrap();
                }
            }
            if b.state == State::Established || b.state == State::CloseWait {
                if sent_b < out_b.len() {
                    sent_b += b.send(&out_b[sent_b..]).unwrap_or(0);
                } else {
                    b.shutdown().unwrap();
                }
            }
            while let Ok(n @ 1..) = a.recv(&mut buf) {
                got_a.extend_from_slice(&buf[..n]);
            }
            while let Ok(n @ 1..) = b.recv(&mut buf) {
                got_b.extend_from_slice(&buf[..n]);
            }
            a.tick(now);
            b.tick(now);
            if a.state == State::Closed && b.state == State::Closed {
                break;
            }
        }
        assert!(got_b == out_a && got_a == out_b);
        // Both sides' numbers went past 2^32 and came round.
        assert!(a.snd_una < 0x1000_0000 && b.snd_una < 0x1000_0000);
        assert_eq!((a.state, b.state), (State::Closed, State::Closed));
        assert!(a.error.is_none() && b.error.is_none());
    }

    #[test]
    fn only_a_reset_at_the_exact_next_byte_ends_a_connection() {
        let near = (crate::Addr::v4([10, 0, 2, 15]), 40001);
        let far = (crate::Addr::v4([10, 0, 2, 16]), 80);
        let mut a = Tcb::connect(near, far, 1000);
        let syn = a.plan().unwrap();
        a.commit(&syn, 0);
        let seg = Segment { seq: syn.seq, ack: 0, flags: syn.flags, window: 65535, mss: syn.mss, data: &[] };
        let mut b = Tcb::passive(far, near, 5000, &seg);
        exchange(&mut b, &mut a, 1);
        exchange(&mut a, &mut b, 1);
        assert_eq!((a.state, b.state), (State::Established, State::Established));
        let rst = |seq| Segment { seq, ack: 0, flags: RST, window: 0, mss: None, data: &[] };
        // In the window but not exact: a challenge ACK, and the connection stays.
        assert!(a.input(&rst(a.rcv_nxt + 100), 2).is_none());
        assert_eq!(a.state, State::Established);
        assert!(a.ack_now);
        // Outside the window: ignored.
        a.input(&rst(a.rcv_nxt.wrapping_sub(10)), 2);
        assert_eq!(a.state, State::Established);
        a.input(&rst(a.rcv_nxt), 2);
        assert_eq!((a.state, a.error), (State::Closed, Some(Error::Reset)));
    }

    #[test]
    fn rto_follows_rfc_6298() {
        let mut t = Tcb::connect((crate::Addr::v4([10, 0, 2, 15]), 40000), (crate::Addr::v4([10, 0, 2, 2]), 80), 7);
        t.sample(100);
        // SRTT 100, RTTVAR 50: RTO = 100 + 4 * 50.
        assert_eq!(t.rto, 300);
        t.sample(100);
        // RTTVAR 37.5 (kept as 150/4), SRTT 100.
        assert_eq!(t.rto, 250);
        for _ in 0..50 {
            t.sample(10);
        }
        assert_eq!(t.rto, MIN_RTO_MS);
    }
}
