//! A client of PulseAudio's native protocol (pulsecore/protocol-native.c, 16.1, the server's side),
//! as libpulse speaks it: what it asks, answered, and its playback streams, which the server mixes
//! (`mix_into`). The server offers protocol version VERSION and no shared memory: every block of
//! audio comes in its frame. One sink, `helix`; no sources, so recording fails as with none.
//!
//! What it does not do, and answers so: recording, uploaded samples, modules, cards, and moving
//! streams. An unknown command is answered with PA_ERR_NOTSUPPORTED, not by closing.

use std::collections::{BTreeMap, VecDeque};

use super::convert::{self, Resampler};
use super::frame::{self, Frame, Framer};
use super::tagstruct::{Reader, SampleSpec, Writer};

/// The protocol version this server speaks. Nothing libpulse 16.1 parses changes between 32 and 35
/// for a sink without ports, which is the only one there is.
pub const VERSION: u32 = 32;
pub const SINK_NAME: &str = "helix";
/// PA_VOLUME_NORM: 100 %.
pub const VOLUME_NORM: u32 = 0x10000;
const INVALID: u32 = u32::MAX;
/// The server's own output: 48000 Hz, 16 bits, stereo (front left, front right).
const SINK_SPEC: SampleSpec = SampleSpec { format: convert::format::S16LE, channels: 2, rate: 48_000 };
const SINK_MAP: [u8; 2] = [1, 2];

/// pa_command (pulsecore/native-common.h).
pub mod command {
    pub const ERROR: u32 = 0;
    pub const REPLY: u32 = 2;
    pub const CREATE_PLAYBACK_STREAM: u32 = 3;
    pub const DELETE_PLAYBACK_STREAM: u32 = 4;
    pub const CREATE_RECORD_STREAM: u32 = 5;
    pub const AUTH: u32 = 8;
    pub const SET_CLIENT_NAME: u32 = 9;
    pub const LOOKUP_SINK: u32 = 10;
    pub const DRAIN_PLAYBACK_STREAM: u32 = 12;
    pub const GET_PLAYBACK_LATENCY: u32 = 14;
    pub const GET_SERVER_INFO: u32 = 20;
    pub const GET_SINK_INFO: u32 = 21;
    pub const GET_SINK_INFO_LIST: u32 = 22;
    pub const SUBSCRIBE: u32 = 35;
    pub const SET_SINK_VOLUME: u32 = 36;
    pub const SET_SINK_INPUT_VOLUME: u32 = 37;
    pub const SET_SINK_MUTE: u32 = 39;
    pub const CORK_PLAYBACK_STREAM: u32 = 41;
    pub const FLUSH_PLAYBACK_STREAM: u32 = 42;
    pub const TRIGGER_PLAYBACK_STREAM: u32 = 43;
    pub const SET_PLAYBACK_STREAM_NAME: u32 = 46;
    pub const PREBUF_PLAYBACK_STREAM: u32 = 60;
    pub const REQUEST: u32 = 61;
    pub const UNDERFLOW: u32 = 63;
    pub const SET_SINK_INPUT_MUTE: u32 = 69;
    pub const SET_PLAYBACK_STREAM_BUFFER_ATTR: u32 = 72;
    pub const UPDATE_PLAYBACK_STREAM_SAMPLE_RATE: u32 = 74;
    pub const UPDATE_PLAYBACK_STREAM_PROPLIST: u32 = 81;
    pub const UPDATE_CLIENT_PROPLIST: u32 = 82;
    pub const REMOVE_PLAYBACK_STREAM_PROPLIST: u32 = 84;
    pub const REMOVE_CLIENT_PROPLIST: u32 = 85;
    pub const STARTED: u32 = 86;
    /// The lists answered empty: sources, modules, clients, sink inputs, source outputs, samples,
    /// cards.
    pub const EMPTY_LISTS: [u32; 7] = [24, 26, 28, 30, 32, 34, 89];
}

/// pa_error_code (pulse/def.h).
pub mod error {
    pub const ACCESS: u32 = 1;
    pub const INVALID: u32 = 3;
    pub const NOENTITY: u32 = 5;
    pub const VERSION: u32 = 17;
    pub const NOTSUPPORTED: u32 = 19;
}

/// What the sink is now, from the server, for what a client asks.
#[derive(Clone, Copy, Debug)]
pub struct Sink {
    /// What is written to the device and not heard yet.
    pub latency_usec: u64,
    pub running: bool,
    /// The server's volume (S2), as PulseAudio's (VOLUME_NORM is 100 %), and whether it is muted.
    pub volume: u32,
    pub muted: bool,
    /// The time now (CLOCK_REALTIME), as a timeval.
    pub now: (u32, u32),
    /// The host's and the user's names, for GET_SERVER_INFO.
    pub cookie: u32,
}

/// A client asked to change the sink's volume or mute: the server applies it (S2's volume).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkChange {
    Volume(u32),
    Muted(bool),
}

struct Stream {
    spec: SampleSpec,
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    queue: VecDeque<u8>,
    resampler: Resampler,
    corked: bool,
    playing: bool,
    triggered: bool,
    /// UNDERFLOW said, and not fed since.
    underran: bool,
    /// Bytes asked of the client (REQUEST, and `missing` at creating) not come yet.
    granted: i64,
    write_index: i64,
    read_index: i64,
    playing_for: u64,
    underrun_for: u64,
    /// DRAIN_PLAYBACK_STREAM's tags, answered once all of it is played.
    drains: Vec<u32>,
}

pub struct Connection {
    framer: Framer,
    out: Vec<u8>,
    version: u32,
    authorized: bool,
    client: u32,
    streams: BTreeMap<u32, Stream>,
    pub sink_change: Option<SinkChange>,
}

impl Connection {
    /// A connection, client number `client`.
    pub fn new(client: u32) -> Connection {
        Connection {
            framer: Framer::default(),
            out: Vec::new(),
            version: 0,
            authorized: false,
            client,
            streams: BTreeMap::new(),
            sink_change: None,
        }
    }

    /// What to send the client, taken.
    pub fn output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    /// Whether a stream of it plays or waits to (the device stays open while one does).
    pub fn playing(&self) -> bool {
        self.streams.values().any(|s| !s.corked && (s.playing || !s.queue.is_empty()))
    }

    /// What came from the client: each whole frame, handled. Err: the connection goes (a protocol
    /// error, as PulseAudio closes it).
    pub fn receive(&mut self, bytes: &[u8], sink: &Sink, ids: &mut u32) -> Result<(), String> {
        self.framer.push(bytes);
        while let Some(f) = self.framer.next_frame()? {
            match f {
                Frame::Packet(p) => self.packet(&p, sink, ids)?,
                Frame::Block { channel, data, .. } => self.block(channel, &data),
            }
        }
        Ok(())
    }

    fn send(&mut self, w: Writer) {
        self.out.extend_from_slice(&frame::packet(&w.0));
    }

    fn reply(tag: u32) -> Writer {
        let mut w = Writer::default();
        w.u32(command::REPLY).u32(tag);
        w
    }

    fn error(&mut self, tag: u32, code: u32) {
        let mut w = Writer::default();
        w.u32(command::ERROR).u32(tag).u32(code);
        self.send(w);
    }

    /// Audio for stream `channel`: queued (what does not fit its maxlength is dropped, as an
    /// overflow), and no longer asked for.
    fn block(&mut self, channel: u32, data: &[u8]) {
        let Some(s) = self.streams.get_mut(&channel) else { return };
        let room = (s.maxlength as usize).saturating_sub(s.queue.len());
        s.queue.extend(&data[..data.len().min(room)]);
        s.write_index += data.len() as i64;
        s.granted = (s.granted - data.len() as i64).max(0);
        s.underran = false;
    }

    fn packet(&mut self, p: &[u8], sink: &Sink, ids: &mut u32) -> Result<(), String> {
        use command::*;
        let mut r = Reader::new(p);
        let (Some(cmd), Some(tag)) = (r.u32(), r.u32()) else { return Err("a packet without its command".into()) };
        let bad = || format!("command {cmd} does not read as protocol version {} has it", VERSION);
        if cmd != AUTH && !self.authorized {
            self.error(tag, error::ACCESS);
            return Ok(());
        }
        match cmd {
            AUTH => {
                let version = r.u32().ok_or_else(bad)? & 0xffff;
                r.arbitrary().ok_or_else(bad)?; // the cookie: the socket's owner decides who comes
                if version < 13 {
                    self.error(tag, error::VERSION);
                    return Ok(());
                }
                self.version = version.min(VERSION);
                self.authorized = true;
                let mut w = Self::reply(tag);
                w.u32(VERSION); // no shared memory, no memfd
                self.send(w);
            }
            SET_CLIENT_NAME => {
                r.proplist().ok_or_else(bad)?;
                let mut w = Self::reply(tag);
                w.u32(self.client);
                self.send(w);
            }
            GET_SERVER_INFO => {
                let mut w = Self::reply(tag);
                w.string(Some("pulseaudio"))
                    .string(Some("16.1.0 (helix-sound)"))
                    .string(Some("helix"))
                    .string(Some("helix"))
                    .sample_spec(SINK_SPEC)
                    .string(Some(SINK_NAME))
                    .string(None)
                    .u32(sink.cookie)
                    .channel_map(&SINK_MAP);
                self.send(w);
            }
            GET_SINK_INFO_LIST => {
                let mut w = Self::reply(tag);
                self.sink_info(&mut w, sink);
                self.send(w);
            }
            GET_SINK_INFO | LOOKUP_SINK => {
                let index = if cmd == GET_SINK_INFO { r.u32().ok_or_else(bad)? } else { INVALID };
                let name = r.string().ok_or_else(bad)?;
                if !is_sink(index, name) {
                    self.error(tag, error::NOENTITY);
                } else if cmd == LOOKUP_SINK {
                    let mut w = Self::reply(tag);
                    w.u32(0);
                    self.send(w);
                } else {
                    let mut w = Self::reply(tag);
                    self.sink_info(&mut w, sink);
                    self.send(w);
                }
            }
            CREATE_PLAYBACK_STREAM => self.create(&mut r, tag, ids).map_err(|_| bad())?,
            CREATE_RECORD_STREAM => self.error(tag, error::NOENTITY),
            DELETE_PLAYBACK_STREAM => {
                let index = r.u32().ok_or_else(bad)?;
                match self.streams.remove(&index) {
                    Some(_) => self.send(Self::reply(tag)),
                    None => self.error(tag, error::NOENTITY),
                }
            }
            CORK_PLAYBACK_STREAM | FLUSH_PLAYBACK_STREAM | TRIGGER_PLAYBACK_STREAM | PREBUF_PLAYBACK_STREAM => {
                let index = r.u32().ok_or_else(bad)?;
                let corked = if cmd == CORK_PLAYBACK_STREAM { r.boolean().ok_or_else(bad)? } else { false };
                let Some(s) = self.streams.get_mut(&index) else {
                    self.error(tag, error::NOENTITY);
                    return Ok(());
                };
                match cmd {
                    CORK_PLAYBACK_STREAM => s.corked = corked,
                    FLUSH_PLAYBACK_STREAM => {
                        s.queue.clear();
                        s.read_index = s.write_index;
                        s.resampler.reset();
                    }
                    TRIGGER_PLAYBACK_STREAM => s.triggered = true,
                    _ => s.playing = false,
                }
                self.send(Self::reply(tag));
                self.request(index);
            }
            DRAIN_PLAYBACK_STREAM => {
                let index = r.u32().ok_or_else(bad)?;
                match self.streams.get_mut(&index) {
                    Some(s) if s.queue.is_empty() => self.send(Self::reply(tag)),
                    Some(s) => s.drains.push(tag),
                    None => self.error(tag, error::NOENTITY),
                }
            }
            GET_PLAYBACK_LATENCY => {
                let index = r.u32().ok_or_else(bad)?;
                let (sec, usec) = r.timeval().ok_or_else(bad)?;
                let Some(s) = self.streams.get(&index) else {
                    self.error(tag, error::NOENTITY);
                    return Ok(());
                };
                let mut w = Self::reply(tag);
                w.usec(sink.latency_usec)
                    .usec(0)
                    .boolean(s.playing && !s.corked && sink.running)
                    .timeval(sec, usec)
                    .timeval(sink.now.0, sink.now.1)
                    .s64(s.write_index)
                    .s64(s.read_index)
                    .u64(s.underrun_for)
                    .u64(s.playing_for);
                self.send(w);
            }
            SET_PLAYBACK_STREAM_BUFFER_ATTR => {
                let index = r.u32().ok_or_else(bad)?;
                let asked = [r.u32(), r.u32(), r.u32(), r.u32()];
                let [Some(max), Some(t), Some(pre), Some(min)] = asked else { return Err(bad()) };
                r.boolean().ok_or_else(bad)?; // adjust latency
                r.boolean().ok_or_else(bad)?; // early requests
                let Some(s) = self.streams.get_mut(&index) else {
                    self.error(tag, error::NOENTITY);
                    return Ok(());
                };
                (s.maxlength, s.tlength, s.prebuf, s.minreq) = attributes(s.spec, max, t, pre, min);
                let mut w = Self::reply(tag);
                w.u32(s.maxlength).u32(s.tlength).u32(s.prebuf).u32(s.minreq).usec(usec_of(s.spec, s.tlength));
                self.send(w);
                self.request(index);
            }
            UPDATE_PLAYBACK_STREAM_SAMPLE_RATE => {
                let index = r.u32().ok_or_else(bad)?;
                let rate = r.u32().ok_or_else(bad)?;
                match self.streams.get_mut(&index) {
                    Some(s) if (1..=384_000).contains(&rate) => {
                        s.spec.rate = rate;
                        s.resampler.set_rate(rate);
                        self.send(Self::reply(tag));
                    }
                    Some(_) => self.error(tag, error::INVALID),
                    None => self.error(tag, error::NOENTITY),
                }
            }
            SET_SINK_VOLUME => {
                let index = r.u32().ok_or_else(bad)?;
                let name = r.string().ok_or_else(bad)?;
                let volumes = r.cvolume().ok_or_else(bad)?;
                if !is_sink(index, name) || volumes.is_empty() {
                    self.error(tag, error::NOENTITY);
                } else {
                    self.sink_change = Some(SinkChange::Volume(*volumes.iter().max().unwrap()));
                    self.send(Self::reply(tag));
                }
            }
            SET_SINK_MUTE => {
                let index = r.u32().ok_or_else(bad)?;
                let name = r.string().ok_or_else(bad)?;
                let muted = r.boolean().ok_or_else(bad)?;
                if !is_sink(index, name) {
                    self.error(tag, error::NOENTITY);
                } else {
                    self.sink_change = Some(SinkChange::Muted(muted));
                    self.send(Self::reply(tag));
                }
            }
            // Taken and done nothing with: a stream's own volume, names and properties, and the
            // events a subscription would bring (there are none to bring).
            SUBSCRIBE
            | SET_SINK_INPUT_VOLUME
            | SET_SINK_INPUT_MUTE
            | SET_PLAYBACK_STREAM_NAME
            | UPDATE_PLAYBACK_STREAM_PROPLIST
            | UPDATE_CLIENT_PROPLIST
            | REMOVE_PLAYBACK_STREAM_PROPLIST
            | REMOVE_CLIENT_PROPLIST => self.send(Self::reply(tag)),
            c if command::EMPTY_LISTS.contains(&c) => self.send(Self::reply(tag)),
            _ => self.error(tag, error::NOTSUPPORTED),
        }
        Ok(())
    }

    /// The sink's fields, as sink_fill_tagstruct writes them for this protocol version.
    fn sink_info(&self, w: &mut Writer, sink: &Sink) {
        let volume = if sink.muted { 0 } else { sink.volume };
        w.u32(0)
            .string(Some(SINK_NAME))
            .string(Some("Hélix"))
            .sample_spec(SINK_SPEC)
            .channel_map(&SINK_MAP)
            .u32(INVALID) // its module
            .cvolume(&[volume, volume])
            .boolean(sink.muted)
            .u32(INVALID) // its monitor source: none
            .string(None)
            .usec(sink.latency_usec)
            .string(Some("helix-sound"))
            .u32(0x2); // PA_SINK_LATENCY
        w.proplist(&[("device.description", b"H\xc3\xa9lix\0"), ("device.class", b"sound\0")]).usec(0);
        w.volume(VOLUME_NORM)
            .u32(if sink.running { 0 } else { 1 }) // PA_SINK_RUNNING, PA_SINK_IDLE
            .u32(VOLUME_NORM + 1) // its volume steps
            .u32(INVALID); // its card
        w.u32(0).string(None); // no ports, so no active one
        w.u8(1).format_info_pcm();
    }

    /// CREATE_PLAYBACK_STREAM, as protocol version VERSION has it.
    fn create(&mut self, r: &mut Reader, tag: u32, ids: &mut u32) -> Result<(), ()> {
        let v = self.version;
        let spec = r.sample_spec().ok_or(())?;
        let map = r.channel_map().ok_or(())?;
        let sink_index = r.u32().ok_or(())?;
        let sink_name = r.string().ok_or(())?;
        let maxlength = r.u32().ok_or(())?;
        let corked = r.boolean().ok_or(())?;
        let (tlength, prebuf, minreq) = (r.u32().ok_or(())?, r.u32().ok_or(())?, r.u32().ok_or(())?);
        r.u32().ok_or(())?; // sync id
        r.cvolume().ok_or(())?;
        // No remap, no remix, fix format, rate and channels, no move, variable rate.
        for _ in 0..7 {
            r.boolean().ok_or(())?;
        }
        r.boolean().ok_or(())?; // muted
        r.boolean().ok_or(())?; // adjust latency
        r.proplist().ok_or(())?;
        // Volume set, early requests; muted set, don't inhibit auto-suspend, fail on suspend;
        // relative volume; passthrough.
        let more = 2 * usize::from(v >= 14) + 3 * usize::from(v >= 15) + usize::from(v >= 17) + usize::from(v >= 18);
        for _ in 0..more {
            r.boolean().ok_or(())?;
        }
        let formats = if v >= 21 { r.u8().ok_or(())? } else { 0 };
        for _ in 0..formats {
            r.format_info().ok_or(())?;
        }
        if !r.eof() {
            return Err(());
        }
        if !is_sink(sink_index, sink_name) {
            self.error(tag, error::NOENTITY);
            return Ok(());
        }
        // Only PCM as its sample spec says (the extended formats are for passthrough).
        if formats > 0 || !convert::taken(spec) || map.len() != spec.channels as usize {
            self.error(tag, if formats > 0 { error::NOTSUPPORTED } else { error::INVALID });
            return Ok(());
        }
        let (maxlength, tlength, prebuf, minreq) = attributes(spec, maxlength, tlength, prebuf, minreq);
        *ids += 1;
        let index = *ids;
        *ids += 1;
        let input = *ids;
        self.streams.insert(
            index,
            Stream {
                spec,
                maxlength,
                tlength,
                prebuf,
                minreq,
                queue: VecDeque::new(),
                resampler: Resampler::new(spec),
                corked,
                playing: false,
                triggered: false,
                underran: false,
                granted: tlength as i64,
                write_index: 0,
                read_index: 0,
                playing_for: 0,
                underrun_for: 0,
                drains: Vec::new(),
            },
        );
        let mut w = Self::reply(tag);
        w.u32(index)
            .u32(input)
            .u32(tlength) // what it may write now
            .u32(maxlength)
            .u32(tlength)
            .u32(prebuf)
            .u32(minreq)
            .sample_spec(spec)
            .channel_map(&map)
            .u32(0)
            .string(Some(SINK_NAME))
            .boolean(false) // not suspended
            .usec(usec_of(spec, tlength))
            .format_info_pcm();
        self.send(w);
        Ok(())
    }

    /// What stream `index` is missing to have its target length, asked of the client if it is at
    /// least its minimum request (PulseAudio's REQUEST).
    fn request(&mut self, index: u32) {
        let Some(s) = self.streams.get_mut(&index) else { return };
        let missing = s.tlength as i64 - s.queue.len() as i64 - s.granted;
        if missing >= s.minreq as i64 && missing > 0 {
            s.granted += missing;
            let mut w = Writer::default();
            w.u32(command::REQUEST).u32(INVALID).u32(index).u32(missing as u32);
            self.send(w);
        }
    }

    /// The next `frames` frames of each stream that plays, added into `mix` (48000 Hz stereo,
    /// interleaved); and what that brings to say: STARTED, UNDERFLOW, the drains that are done,
    /// and the next REQUEST.
    pub fn mix_into(&mut self, mix: &mut [i64], frames: usize) {
        let indexes: Vec<u32> = self.streams.keys().copied().collect();
        for index in indexes {
            let v = self.version;
            let Some(s) = self.streams.get_mut(&index) else { continue };
            let frame = convert::frame_bytes(s.spec) as u64;
            if s.corked {
                continue;
            }
            // What this brings to say, each packet framed, in its order.
            let mut said = Vec::new();
            if !s.playing {
                let enough =
                    s.queue.len() as u64 >= (s.prebuf as u64).max(frame) || (s.triggered && !s.queue.is_empty());
                if !enough {
                    s.underrun_for += frames as u64 * frame;
                    continue;
                }
                s.playing = true;
                s.triggered = false;
                let mut w = Writer::default();
                w.u32(command::STARTED).u32(INVALID).u32(index);
                said.extend_from_slice(&frame::packet(&w.0));
            }
            let (made, took) = s.resampler.pull(&mut s.queue, mix, frames);
            s.read_index += took as i64;
            s.playing_for += took as u64;
            if made < frames {
                if !s.underran {
                    s.underran = true;
                    let mut w = Writer::default();
                    w.u32(command::UNDERFLOW).u32(INVALID).u32(index);
                    if v >= 23 {
                        w.s64(s.read_index);
                    }
                    said.extend_from_slice(&frame::packet(&w.0));
                }
                if s.prebuf > 0 {
                    s.playing = false;
                }
            }
            let drained = if s.queue.is_empty() { std::mem::take(&mut s.drains) } else { Vec::new() };
            self.out.extend_from_slice(&said);
            for tag in drained {
                self.send(Self::reply(tag));
            }
            self.request(index);
        }
    }
}

/// Whether a sink named by `index` or `name` is this server's one (by index 0, by name, or the
/// default; nothing named means the default too).
fn is_sink(index: u32, name: Option<&str>) -> bool {
    match (index, name) {
        (INVALID, None) | (0, None) => true,
        (INVALID, Some(n)) => n == SINK_NAME || n == "@DEFAULT_SINK@",
        _ => false,
    }
}

/// A stream's buffer, as the client asked (u32::MAX or 0: the server chooses), made to fit: its
/// target at least two of the mixer's periods (43 ms) and at most 2 s, its minimum request at most
/// half of it, its prebuffer at most all of it, its most at least the target; all whole frames.
fn attributes(spec: SampleSpec, max: u32, t: u32, pre: u32, min: u32) -> (u32, u32, u32, u32) {
    let frame = convert::frame_bytes(spec) as u64;
    let second = spec.rate as u64 * frame;
    let whole = |b: u64| (b / frame).max(1) * frame;
    let asked = |v: u32| (v != u32::MAX && v != 0).then_some(v as u64);
    let least = whole((2 * 1024 * second).div_ceil(48_000));
    let tlength = whole(asked(t).unwrap_or(second / 4).clamp(least, 2 * second));
    let minreq = whole(asked(min).unwrap_or(tlength / 4).min(tlength / 2));
    let prebuf = if pre == u32::MAX { whole(tlength - minreq) } else { (pre as u64).min(tlength) / frame * frame };
    let maxlength = whole(asked(max).unwrap_or(4 * second).max(tlength));
    (maxlength as u32, tlength as u32, prebuf as u32, minreq as u32)
}

/// `bytes` of `spec`, in microseconds.
fn usec_of(spec: SampleSpec, bytes: u32) -> u64 {
    bytes as u64 * 1_000_000 / (spec.rate as u64 * convert::frame_bytes(spec) as u64).max(1)
}

#[cfg(test)]
mod tests;
