//! The server against a client written as libpulse 16.1 writes its requests and reads the replies
//! (pulse/context.c, introspect.c, stream.c): field by field, the same order and the same checks,
//! as Wine's winepulse.drv uses it (connect, the sinks and sources, a float stream at 48000 Hz).

use super::*;
use crate::pulse::frame::{Frame, Framer, packet};

/// A card that plays and does not record (G2: no source).
fn sink() -> Sink {
    Sink {
        latency_usec: 42_000,
        running: true,
        volume: VOLUME_NORM,
        muted: false,
        now: (100, 0),
        cookie: 7,
        capture: false,
        capture_latency_usec: 0,
    }
}

/// libpulse's side: requests out, replies in, as Frames.
struct Client {
    server: Connection,
    sink: Sink,
    ids: u32,
    tag: u32,
    framer: Framer,
}

impl Client {
    fn new() -> Client {
        Client { server: Connection::new(1), sink: sink(), ids: 0, tag: 0, framer: Framer::default() }
    }

    /// A request (its command and a new tag, then `body`), sent; its tag.
    fn ask(&mut self, cmd: u32, body: impl FnOnce(&mut Writer)) -> u32 {
        self.tag += 1;
        let mut w = Writer::default();
        w.u32(cmd).u32(self.tag);
        body(&mut w);
        let sink = self.sink;
        self.server.receive(&packet(&w.0), &sink, &mut self.ids).unwrap();
        self.tag
    }

    /// The packets the server sent since, each as (command, tag, the rest); G2: the blocks of
    /// audio it sent go to `blocks`, (channel, bytes).
    fn heard(&mut self) -> Vec<(u32, u32, Vec<u8>)> {
        self.framer.push(&self.server.output());
        let mut out = Vec::new();
        while let Some(f) = self.framer.next_frame().unwrap() {
            match f {
                Frame::Packet(p) => {
                    let mut r = Reader::new(&p);
                    let (cmd, tag) = (r.u32().unwrap(), r.u32().unwrap());
                    out.push((cmd, tag, p[10..].to_vec()));
                }
                Frame::Block { channel, data, .. } => out.push((u32::MAX, channel, data)),
            }
        }
        out
    }

    /// The one reply to `tag`.
    fn reply(&mut self, tag: u32) -> Vec<u8> {
        let heard = self.heard();
        let (cmd, t, rest) = heard.into_iter().find(|(_, t, _)| *t == tag).expect("a reply");
        assert_eq!((cmd, t), (command::REPLY, tag), "{rest:?}");
        rest
    }

    /// pa_context_connect: AUTH (version 35, no shm, a cookie), then SET_CLIENT_NAME.
    fn connect(&mut self) {
        let t = self.ask(command::AUTH, |w| {
            w.u32(35).arbitrary(&[0x55; 256]);
        });
        let r = self.reply(t);
        let mut r = Reader::new(&r);
        let version = r.u32().unwrap();
        assert!(r.eof());
        assert_eq!(version, VERSION, "no shm (0x80000000) nor memfd (0x40000000) flag");
        let t = self.ask(command::SET_CLIENT_NAME, |w| {
            w.proplist(&[("application.name", b"wine-preloader\0"), ("application.process.id", b"42\0")]);
        });
        let r = self.reply(t);
        let mut r = Reader::new(&r);
        assert!(r.u32().is_some_and(|i| i != u32::MAX) && r.eof(), "the client's index");
    }

    /// pa_stream_connect_playback, as create_stream writes it for protocol version VERSION.
    fn create(&mut self, spec: SampleSpec, attr: [u32; 4], corked: bool) -> u32 {
        let [max, t, pre, min] = attr;
        let channels = spec.channels;
        self.ask(command::CREATE_PLAYBACK_STREAM, |w| {
            w.sample_spec(spec)
                .channel_map(&[1, 2][..channels as usize])
                .u32(u32::MAX)
                .string(None)
                .u32(max)
                .boolean(corked)
                .u32(t)
                .u32(pre)
                .u32(min)
                .u32(0)
                .cvolume(&vec![VOLUME_NORM; channels as usize]);
            for flag in [false, false, false, true, true, false, false] {
                w.boolean(flag); // no remap, no remix, fix format, FIX_RATE, FIX_CHANNELS, ...
            }
            w.boolean(false).boolean(true).proplist(&[("media.name", b"audio stream #1\0")]);
            w.boolean(false).boolean(true); // volume set, early requests
            w.boolean(true).boolean(false).boolean(false); // START_UNMUTED, ...
            w.boolean(false).boolean(false); // relative volume, passthrough
            w.u8(0); // no extended formats
        })
    }
}

const FLOAT: SampleSpec = SampleSpec { format: convert::format::FLOAT32LE, channels: 2, rate: 48_000 };

#[test]
fn it_connects_and_says_its_sink_as_libpulse_reads_it() {
    let mut c = Client::new();
    c.connect();
    // pa_context_get_server_info
    let t = c.ask(command::GET_SERVER_INFO, |_| {});
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    for _ in 0..4 {
        assert!(r.string().unwrap().is_some());
    }
    assert_eq!(r.sample_spec(), Some(SINK_SPEC));
    assert_eq!(r.string(), Some(Some("helix")));
    assert_eq!(r.string(), Some(None), "no default source");
    assert!(r.u32().is_some() && r.channel_map() == Some(vec![1, 2]) && r.eof());
    // pa_context_get_sink_info_list, as context_get_sink_info_callback reads one sink.
    let t = c.ask(command::GET_SINK_INFO_LIST, |_| {});
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    assert_eq!(r.u32(), Some(0));
    assert_eq!(r.string(), Some(Some("helix")));
    assert_eq!(r.string(), Some(Some("Hélix")));
    assert_eq!(r.sample_spec(), Some(SINK_SPEC));
    assert_eq!(r.channel_map(), Some(vec![1, 2]));
    assert_eq!(r.u32(), Some(u32::MAX));
    assert_eq!(r.cvolume(), Some(vec![VOLUME_NORM; 2]));
    assert_eq!(r.boolean(), Some(false));
    assert_eq!((r.u32(), r.string()), (Some(u32::MAX), Some(None)));
    assert_eq!(r.usec(), Some(42_000));
    assert_eq!(r.string(), Some(Some("helix-sound")));
    assert!(r.u32().is_some());
    assert!(r.proplist().is_some() && r.usec().is_some());
    assert!(r.volume().is_some() && r.u32().is_some() && r.u32().is_some() && r.u32().is_some());
    assert_eq!((r.u32(), r.string()), (Some(0), Some(None)), "no ports");
    let n_formats = r.u8().unwrap();
    assert!(n_formats >= 1, "libpulse fails a sink with no formats");
    assert_eq!(r.format_info(), Some(1), "PCM");
    assert!(r.eof(), "one sink, and nothing after it");
    // pa_context_get_source_info_list: none.
    let t = c.ask(24, |_| {});
    assert!(c.reply(t).is_empty());
    // A record stream, well asked for: no source to record from.
    let t = create_record(&mut c, FLOAT, 480 * 8);
    let heard = c.heard();
    assert_eq!(heard[0].0, command::ERROR);
    assert_eq!((heard[0].1, Reader::new(&heard[0].2).u32()), (t, Some(error::NOENTITY)));
}

#[test]
fn a_stream_is_created_as_pa_create_stream_callback_reads_it() {
    let mut c = Client::new();
    c.connect();
    // Wine's pulse_probe_settings: maxlength and tlength -1, minreq one frame, prebuf 0.
    let t = c.create(FLOAT, [u32::MAX, u32::MAX, 0, 8], true);
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    let channel = r.u32().unwrap();
    let input = r.u32().unwrap();
    let missing = r.u32().unwrap();
    assert!(channel != u32::MAX && input != u32::MAX);
    let (max, tlength, prebuf, minreq) = (r.u32().unwrap(), r.u32().unwrap(), r.u32().unwrap(), r.u32().unwrap());
    assert_eq!(missing, tlength);
    assert!(
        tlength > 0 && minreq > 0 && minreq <= tlength && max >= tlength && prebuf == 0,
        "{max} {tlength} {prebuf} {minreq}"
    );
    assert_eq!(tlength % 8, 0, "whole frames");
    assert_eq!(r.sample_spec(), Some(FLOAT), "the client's own spec back");
    assert_eq!(r.channel_map(), Some(vec![1, 2]));
    assert_eq!((r.u32(), r.string(), r.boolean()), (Some(0), Some(Some("helix")), Some(false)));
    assert!(r.usec().is_some());
    assert_eq!(r.format_info(), Some(1));
    assert!(r.eof());
}

/// `n` frames of float stereo, each sample `v`.
fn floats(n: usize, v: f32) -> Vec<u8> {
    (0..2 * n).flat_map(|_| v.to_le_bytes()).collect()
}

fn block(channel: u32, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for w in [data.len() as u32, channel, 0, 0, 0] {
        out.extend_from_slice(&w.to_be_bytes());
    }
    out.extend_from_slice(data);
    out
}

#[test]
fn it_plays_what_was_written_asks_for_more_and_says_when_it_ran_out() {
    let mut c = Client::new();
    c.connect();
    // As Wine's pulse_stream_connect: period 10 ms, tlength three of them, prebuf one frame.
    let period = 480 * 8;
    let t = c.create(FLOAT, [48_000 * 8, 3 * period, 8, period], true);
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    let channel = r.u32().unwrap();
    r.u32();
    let missing = r.u32().unwrap() as usize;
    // Corked: nothing plays, whatever is there.
    c.server.receive(&block(channel, &floats(missing / 8, 0.5)), &sink(), &mut c.ids).unwrap();
    let mut mix = vec![0i64; 2 * 1024];
    c.server.mix_into(&mut mix, 1024);
    assert!(mix.iter().all(|&s| s == 0));
    // Uncorked: STARTED, the samples (0.5 is 16383), and a REQUEST for what was taken.
    let t = c.ask(command::CORK_PLAYBACK_STREAM, |w| {
        w.u32(channel).boolean(false);
    });
    assert!(c.reply(t).is_empty());
    c.server.mix_into(&mut mix, 1024);
    assert_eq!(mix[2], 16383);
    let heard = c.heard();
    assert_eq!(heard[0].0, command::STARTED);
    let request = heard.iter().find(|h| h.0 == command::REQUEST).expect("a REQUEST");
    let mut r = Reader::new(&request.2);
    assert_eq!(r.u32(), Some(channel));
    let asked = r.u32().unwrap() as usize;
    assert!(asked > 0 && asked.is_multiple_of(8), "{asked}");
    // Its time: what was read, and that it plays (stream_get_timing_info_callback's fields).
    let t = c.ask(command::GET_PLAYBACK_LATENCY, |w| {
        w.u32(channel).timeval(99, 0);
    });
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    assert_eq!((r.usec(), r.usec(), r.boolean()), (Some(42_000), Some(0), Some(true)));
    assert_eq!((r.timeval(), r.timeval()), (Some((99, 0)), Some((100, 0))));
    let (write, read) = (r.s64().unwrap(), r.s64().unwrap());
    assert_eq!(write, missing as i64);
    assert!(read > 0 && read <= write);
    assert!(r.u64().is_some() && r.u64().is_some() && r.eof());
    // Nothing more written: it runs out, says UNDERFLOW once, and stops until fed (prebuf).
    let mut mix = vec![0i64; 2 * 1024];
    c.server.mix_into(&mut mix, 1024);
    c.server.mix_into(&mut mix, 1024);
    let underflows = c.heard().iter().filter(|h| h.0 == command::UNDERFLOW).count();
    assert_eq!(underflows, 1);
    // A drain of an empty stream is answered at once; a delete too.
    let t = c.ask(command::DRAIN_PLAYBACK_STREAM, |w| {
        w.u32(channel);
    });
    assert!(c.reply(t).is_empty());
    let t = c.ask(command::DELETE_PLAYBACK_STREAM, |w| {
        w.u32(channel);
    });
    assert!(c.reply(t).is_empty());
    assert!(!c.server.playing());
}

#[test]
fn what_it_does_not_do_it_says() {
    let mut c = Client::new();
    // Before AUTH, nothing.
    let t = c.ask(command::GET_SERVER_INFO, |_| {});
    let heard = c.heard();
    assert_eq!((heard[0].0, heard[0].1), (command::ERROR, t));
    c.connect();
    // Unknown commands (here LOAD_MODULE) are refused, and the connection stays.
    let t = c.ask(51, |w| {
        w.string(Some("module-null-sink")).string(None);
    });
    let heard = c.heard();
    assert_eq!((heard[0].0, Reader::new(&heard[0].2).u32()), (command::ERROR, Some(error::NOTSUPPORTED)));
    let _ = t;
    // A spec it does not take (A-law), and a sink that is not there.
    let t = c.create(SampleSpec { format: 1, channels: 2, rate: 8000 }, [u32::MAX; 4], false);
    assert_eq!(c.heard()[0].1, t);
    let t = c.ask(command::GET_SINK_INFO, |w| {
        w.u32(u32::MAX).string(Some("somewhere-else"));
    });
    let heard = c.heard();
    assert_eq!((heard[0].0, heard[0].1), (command::ERROR, t));
    // A volume for the sink goes to the server.
    let t = c.ask(command::SET_SINK_VOLUME, |w| {
        w.u32(0).string(None).cvolume(&[0x8000, 0x8000]);
    });
    assert!(c.reply(t).is_empty());
    assert_eq!(c.server.sink_change, Some(SinkChange::Volume(0x8000)));
}

/// G2: pa_stream_connect_record, as create_stream writes it for protocol version VERSION.
fn create_record(c: &mut Client, spec: SampleSpec, fragsize: u32) -> u32 {
    c.ask(command::CREATE_RECORD_STREAM, |w| {
        w.sample_spec(spec)
            .channel_map(&[1, 2][..spec.channels as usize])
            .u32(u32::MAX)
            .string(None)
            .u32(u32::MAX)
            .boolean(false) // not corked
            .u32(fragsize);
        for flag in [false, false, false, true, true, false, false] {
            w.boolean(flag);
        }
        w.boolean(false).boolean(true).proplist(&[("media.name", b"audio stream #2\0")]).u32(u32::MAX);
        w.boolean(true); // early requests
        w.boolean(false).boolean(false); // don't inhibit auto-suspend, fail on suspend
        w.u8(0); // no extended formats
        w.cvolume(&vec![VOLUME_NORM; spec.channels as usize]);
        for flag in [false, false, false, false, false] {
            w.boolean(flag); // muted, volume set, muted set, relative volume, passthrough
        }
    })
}

#[test]
fn with_a_card_that_records_there_is_a_source_and_its_streams_get_what_is_recorded() {
    let mut c = Client::new();
    c.sink.capture = true;
    c.connect();
    // The default source, and the source as context_get_source_info_callback reads it.
    let t = c.ask(command::GET_SERVER_INFO, |_| {});
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    for _ in 0..4 {
        r.string();
    }
    r.sample_spec();
    r.string();
    assert_eq!(r.string(), Some(Some(SOURCE_NAME)));
    let t = c.ask(command::GET_SOURCE_INFO_LIST, |_| {});
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    assert_eq!((r.u32(), r.string()), (Some(0), Some(Some(SOURCE_NAME))));
    // A record stream in float at 48000 Hz, a fragment of 10 ms (as Wine's).
    let t = create_record(&mut c, FLOAT, 480 * 8);
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    let channel = r.u32().unwrap();
    r.u32();
    let (max, frag) = (r.u32().unwrap(), r.u32().unwrap());
    assert!(frag > 0 && max >= frag && frag % 8 == 0, "{max} {frag}");
    assert_eq!(r.sample_spec(), Some(FLOAT));
    assert_eq!(r.channel_map(), Some(vec![1, 2]));
    assert_eq!((r.u32(), r.string(), r.boolean()), (Some(0), Some(Some(SOURCE_NAME)), Some(false)));
    assert!(r.usec().is_some() && r.format_info() == Some(1) && r.eof());
    assert!(c.server.recording());
    // What the server records comes as blocks of a fragment, on the stream's channel, in float.
    let recorded: Vec<[i16; 2]> = (0..4096).map(|_| [16384, -16384]).collect();
    c.server.record(&recorded);
    let blocks: Vec<_> = c.heard().into_iter().filter(|h| h.0 == u32::MAX).collect();
    assert!(!blocks.is_empty());
    assert!(blocks.iter().all(|(_, ch, data)| *ch == channel && data.len() == frag as usize));
    let first = f32::from_le_bytes(blocks[0].2[8..12].try_into().unwrap());
    assert!((first - 0.5).abs() < 0.001, "{first}");
    // Its time, as stream_get_timing_info_callback reads a record stream's (no underrun counts).
    let t = c.ask(command::GET_RECORD_LATENCY, |w| {
        w.u32(channel).timeval(99, 0);
    });
    let r = c.reply(t);
    let mut r = Reader::new(&r);
    assert!(r.usec().is_some() && r.usec().is_some() && r.boolean() == Some(true));
    assert!(r.timeval().is_some() && r.timeval().is_some());
    let (write, read) = (r.s64().unwrap(), r.s64().unwrap());
    assert_eq!(write, (blocks.len() * frag as usize) as i64);
    assert_eq!(read, write);
    assert!(r.eof());
    // Corked, it gets nothing.
    let t = c.ask(command::CORK_RECORD_STREAM, |w| {
        w.u32(channel).boolean(true);
    });
    assert!(c.reply(t).is_empty());
    assert!(!c.server.recording());
    c.server.record(&recorded);
    assert!(c.heard().iter().all(|h| h.0 != u32::MAX));
}
