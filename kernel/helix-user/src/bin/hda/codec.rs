//! HD Audio (docs/ampliacion.md, H1): the part of the `hda` driver that touches no hardware, by
//! Intel's High Definition Audio Specification 1.0a. How each verb is written (7.3), the stream
//! format (3.7.1), a codec's graph of widgets and the search for an output path through it, the
//! verbs that set that path up, the buffer descriptor list (3.6.2), and the count of what the DMA
//! went through. Built into the driver (no_std, with alloc) and, with hda/tests.rs, on the host:
//!
//!   rustc --edition 2024 --test kernel/helix-user/src/bin/hda/tests.rs -o <file> && <file>
//!
//! None of it comes from Linux's snd-hda-intel or its codec tables, nor from QEMU.

use alloc::vec;
use alloc::vec::Vec;

// --- Commands (7.3.1): the codec's address, the node, and a verb with its payload. ---

/// A verb with a 12-bit identifier and an 8-bit payload.
pub const fn verb(cad: u8, nid: u8, id: u16, payload: u8) -> u32 {
    (cad as u32 & 0xf) << 28 | (nid as u32) << 20 | (id as u32 & 0xfff) << 8 | payload as u32
}

/// A verb with a 4-bit identifier and a 16-bit payload (the converter's format, the amplifiers).
pub const fn verb4(cad: u8, nid: u8, id: u8, payload: u16) -> u32 {
    (cad as u32 & 0xf) << 28 | (nid as u32) << 20 | (id as u32 & 0xf) << 16 | payload as u32
}

/// The verbs used (7.3.3).
pub mod id {
    pub const GET_PARAMETER: u16 = 0xf00;
    pub const SET_CONNECTION_SELECT: u16 = 0x701;
    pub const GET_CONNECTION_LIST_ENTRY: u16 = 0xf02;
    pub const GET_POWER_STATE: u16 = 0xf05;
    pub const SET_POWER_STATE: u16 = 0x705;
    pub const SET_CONVERTER_STREAM_CHANNEL: u16 = 0x706;
    pub const SET_PIN_WIDGET_CONTROL: u16 = 0x707;
    pub const SET_EAPD_BTL: u16 = 0x70c;
    pub const GET_CONFIG_DEFAULT: u16 = 0xf1c;
    /// The 4-bit ones.
    pub const SET_CONVERTER_FORMAT: u8 = 0x2;
    pub const SET_AMP_GAIN_MUTE: u8 = 0x3;
}

/// The parameters GET_PARAMETER reads (7.3.4).
pub mod param {
    pub const VENDOR_ID: u8 = 0x00;
    pub const NODE_COUNT: u8 = 0x04;
    pub const FUNCTION_GROUP_TYPE: u8 = 0x05;
    pub const AUDIO_WIDGET_CAPS: u8 = 0x09;
    pub const PCM: u8 = 0x0a;
    pub const STREAM_FORMATS: u8 = 0x0b;
    pub const PIN_CAPS: u8 = 0x0c;
    pub const AMP_IN_CAPS: u8 = 0x0d;
    pub const CONNECTION_LIST_LENGTH: u8 = 0x0e;
    pub const AMP_OUT_CAPS: u8 = 0x12;
}

pub const fn get_parameter(cad: u8, nid: u8, which: u8) -> u32 {
    verb(cad, nid, id::GET_PARAMETER, which)
}

/// SET_AMP_GAIN_MUTE for both channels (7.3.3.7): the output amplifier or the input one at
/// `index`, muted or not, at step `gain`.
pub const fn set_amp(cad: u8, nid: u8, output: bool, index: u8, mute: bool, gain: u8) -> u32 {
    let which = if output { 1 << 15 } else { 1 << 14 };
    let payload = which | 1 << 13 | 1 << 12 | (index as u16 & 0xf) << 8 | (mute as u16) << 7 | (gain as u16 & 0x7f);
    verb4(cad, nid, id::SET_AMP_GAIN_MUTE, payload)
}

/// The power state D0, fully on (7.3.3.10).
pub const D0: u8 = 0;

/// The pin widget control's bits (7.3.3.13): its output, and the headphone amplifier.
pub const PIN_OUT: u8 = 1 << 6;
pub const PIN_HEADPHONES: u8 = 1 << 7;
/// EAPD/BTL's EAPD bit (7.3.3.16): the external amplifier, on.
pub const EAPD: u8 = 1 << 1;

/// A response's codec address and whether it was unsolicited (the RIRB's extended word, 4.4.1.4).
pub const fn response_from(extended: u32) -> (u8, bool) {
    ((extended & 0xf) as u8, extended & 1 << 4 != 0)
}

// --- The stream format (3.7.1): the same 16 bits in SDnFMT and in the converter. ---

/// The bases, the multipliers and the divisors the format can say.
const BASES: [(u32, u16); 2] = [(48_000, 0), (44_100, 1 << 14)];

/// The format of a PCM stream of `rate` Hz, samples of `bits` and `channels`: None if the
/// format cannot say it.
pub fn stream_format(rate: u32, bits: u32, channels: u32) -> Option<u16> {
    let bits = match bits {
        8 => 0,
        16 => 1,
        20 => 2,
        24 => 3,
        32 => 4,
        _ => return None,
    };
    if !(1..=16).contains(&channels) {
        return None;
    }
    for (base, base_bit) in BASES {
        for mult in 1..=4u32 {
            for div in 1..=8u32 {
                if base * mult == rate * div {
                    let rate_bits = base_bit | ((mult - 1) as u16) << 11 | ((div - 1) as u16) << 8;
                    return Some(rate_bits | bits << 4 | (channels - 1) as u16);
                }
            }
        }
    }
    None
}

/// What a stream format says: (rate in Hz, bits of a sample, channels); None for one that is not
/// PCM, or whose fields are reserved.
pub fn read_format(format: u16) -> Option<(u32, u32, u32)> {
    if format & 1 << 15 != 0 || format & 1 << 7 != 0 {
        return None;
    }
    let base = if format & 1 << 14 != 0 { 44_100 } else { 48_000 };
    let mult = (format >> 11 & 7) as u32 + 1;
    let div = (format >> 8 & 7) as u32 + 1;
    let bits = match format >> 4 & 7 {
        0 => 8,
        1 => 16,
        2 => 20,
        3 => 24,
        4 => 32,
        _ => return None,
    };
    if mult > 4 {
        return None;
    }
    Some((base * mult / div, bits, (format & 0xf) as u32 + 1))
}

/// The rates of the PCM parameter's bits R1 to R12 (7.3.4.7).
pub const PCM_RATES: [u32; 12] =
    [8000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 384_000];
/// The PCM parameter's sample sizes: bits 16 to 20.
pub const PCM_16: u32 = 1 << 17;
pub const PCM_32: u32 = 1 << 20;
/// The stream formats parameter's PCM bit (7.3.4.8).
pub const FORMATS_PCM: u32 = 1;

/// The rates a PCM parameter says that the stream format can write too (384 kHz cannot be).
pub fn pcm_rates(pcm: u32) -> impl Iterator<Item = u32> {
    PCM_RATES
        .into_iter()
        .enumerate()
        .filter(move |&(i, rate)| pcm & 1 << i != 0 && stream_format(rate, 16, 2).is_some())
        .map(|(_, rate)| rate)
}

// --- What the kernel understands (sound-protocol.rs): virtio's numbers for formats and rates. ---

/// virtio's S16_LE and S32_LE (virtio 1.2, 5.14.6.6.2).
pub const VIRTIO_S16: u8 = 5;
pub const VIRTIO_S32: u8 = 17;
/// virtio's rates, by their number (5.14.6.6.2).
pub const VIRTIO_RATES: [u32; 14] =
    [5512, 8000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 176_400, 192_000, 384_000];

/// What a converter with this PCM parameter and stream formats offers, in virtio's bits:
/// (formats, rates). S16_LE if it has 16 bits, S32_LE if it has 32; None if it has neither, or
/// no rate, or no PCM.
pub fn offer(pcm: u32, formats: u32) -> Option<(u64, u64)> {
    if formats & FORMATS_PCM == 0 {
        return None;
    }
    let mut f = 0u64;
    if pcm & PCM_16 != 0 {
        f |= 1 << VIRTIO_S16;
    }
    if pcm & PCM_32 != 0 {
        f |= 1 << VIRTIO_S32;
    }
    let r =
        pcm_rates(pcm).filter_map(|rate| VIRTIO_RATES.iter().position(|&v| v == rate)).fold(0u64, |r, i| r | 1 << i);
    (f != 0 && r != 0).then_some((f, r))
}

/// The stream format for the kernel's SET_PARAMS (virtio's format and rate numbers): None if it
/// is not one this driver offers.
pub fn format_for(virtio_format: u8, virtio_rate: u8, channels: u8) -> Option<u16> {
    let bits = match virtio_format {
        VIRTIO_S16 => 16,
        VIRTIO_S32 => 32,
        _ => return None,
    };
    let rate = *VIRTIO_RATES.get(virtio_rate as usize)?;
    stream_format(rate, bits, channels as u32)
}

// --- A codec's graph (7.2 and 7.3.4.6). ---

/// What a widget is: the type in its audio widget capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Output,
    Input,
    Mixer,
    Selector,
    Pin,
    Power,
    VolumeKnob,
    Beep,
    Other,
}

impl Kind {
    pub fn of(caps: u32) -> Kind {
        match caps >> 20 & 0xf {
            0 => Kind::Output,
            1 => Kind::Input,
            2 => Kind::Mixer,
            3 => Kind::Selector,
            4 => Kind::Pin,
            5 => Kind::Power,
            6 => Kind::VolumeKnob,
            7 => Kind::Beep,
            _ => Kind::Other,
        }
    }
}

/// The audio widget capabilities' bits used.
pub mod caps {
    pub const STEREO: u32 = 1;
    pub const IN_AMP: u32 = 1 << 1;
    pub const OUT_AMP: u32 = 1 << 2;
    pub const AMP_OVERRIDE: u32 = 1 << 3;
    pub const FORMAT_OVERRIDE: u32 = 1 << 4;
    pub const CONNECTIONS: u32 = 1 << 8;
    pub const DIGITAL: u32 = 1 << 9;
    pub const POWER: u32 = 1 << 10;
}

/// The pin capabilities' bits used (7.3.4.9).
pub mod pin_caps {
    pub const HEADPHONES: u32 = 1 << 3;
    pub const OUTPUT: u32 = 1 << 4;
    pub const HDMI: u32 = 1 << 7;
    pub const EAPD: u32 = 1 << 16;
    pub const DISPLAY_PORT: u32 = 1 << 24;
}

/// An amplifier's capabilities (7.3.4.10): whether it mutes, and its 0 dB step.
pub const AMP_MUTE: u32 = 1 << 31;

/// The step of an amplifier that is 0 dB: its offset, never past its last step.
pub fn zero_db(amp: u32) -> u8 {
    let offset = amp & 0x7f;
    let steps = amp >> 8 & 0x7f;
    offset.min(steps) as u8
}

/// A widget, as the driver read it. Its amplifiers' capabilities and its converter's formats
/// are the ones that hold for it: its own if it overrides them, the group's if not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Widget {
    pub nid: u8,
    pub caps: u32,
    pub pin_caps: u32,
    pub config: u32,
    pub amp_in: u32,
    pub amp_out: u32,
    pub pcm: u32,
    pub formats: u32,
    /// Its connection list, ranges expanded: the nodes its inputs come from, by index.
    pub connections: Vec<u8>,
}

impl Widget {
    pub fn kind(&self) -> Kind {
        Kind::of(self.caps)
    }
    pub fn digital(&self) -> bool {
        self.caps & caps::DIGITAL != 0
    }
    /// Its channels: the count in its capabilities (ChanCountExt and its lowest bit), plus one.
    pub fn channels(&self) -> u32 {
        ((self.caps >> 13 & 7) << 1 | self.caps & caps::STEREO) + 1
    }
}

/// A codec's audio function group, with its widgets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    /// The codec's address on the link, and the group's node.
    pub cad: u8,
    pub nid: u8,
    pub widgets: Vec<Widget>,
}

impl Group {
    pub fn widget(&self, nid: u8) -> Option<&Widget> {
        self.widgets.iter().find(|w| w.nid == nid)
    }
}

/// The function group type of an audio function group (7.3.4.4).
pub const AUDIO_GROUP: u32 = 1;

/// The nodes under a node, from its NODE_COUNT parameter (7.3.4.3): first, count.
pub fn subordinates(node_count: u32) -> (u8, u8) {
    ((node_count >> 16 & 0xff) as u8, (node_count & 0xff) as u8)
}

/// How a connection list is read (7.3.4.11): (its length, entries per GET_CONNECTION_LIST_ENTRY
/// response). The offsets asked are 0, per, 2 * per... while below the length.
pub fn connection_list(length_param: u32) -> (usize, usize) {
    let long = length_param & 1 << 7 != 0;
    ((length_param & 0x7f) as usize, if long { 2 } else { 4 })
}

/// A connection list, out of its GET_CONNECTION_LIST_ENTRY responses in order (7.3.3.3), with
/// its ranges expanded: an entry with the range bit stands for every node after the one before
/// it, up to itself. Nodes past 255 are left out (a node in a verb has 8 bits).
pub fn connections(length_param: u32, responses: &[u32]) -> Vec<u8> {
    let (length, per) = connection_list(length_param);
    let (bits, range_bit, mask) = if per == 2 { (16, 1u32 << 15, 0x7fffu32) } else { (8, 1 << 7, 0x7f) };
    let mut out: Vec<u8> = Vec::new();
    let mut last: Option<u32> = None;
    for i in 0..length {
        let Some(&r) = responses.get(i / per) else { break };
        let entry = r >> (bits * (i % per)) & ((1u32 << bits) - 1);
        let nid = entry & mask;
        match last {
            Some(from) if entry & range_bit != 0 && from < nid => {
                for n in from + 1..=nid {
                    if n <= 0xff {
                        out.push(n as u8);
                    }
                }
            }
            _ => {
                if nid <= 0xff {
                    out.push(nid as u8);
                }
            }
        }
        last = Some(nid);
    }
    out
}

// --- Pins (7.3.3.31): what their configuration default says. ---

/// The kinds of output a path ends at, in the order they are preferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Device {
    LineOut,
    Speaker,
    Headphones,
}

/// The pin's default device, if it is one of the outputs a path may end at.
pub fn output_device(config: u32) -> Option<Device> {
    match config >> 20 & 0xf {
        0 => Some(Device::LineOut),
        1 => Some(Device::Speaker),
        2 => Some(Device::Headphones),
        _ => None,
    }
}

/// Whether the pin is connected to anything: its port connectivity is not «no physical
/// connection» (01).
pub fn connected(config: u32) -> bool {
    config >> 30 != 1
}

/// Where a pin goes among the candidates: its device, the codec, its default association (0,
/// which is reserved, last), its sequence, and its node.
fn pin_order(cad: u8, w: &Widget) -> (Device, u8, u8, u8, u8) {
    let device = output_device(w.config).unwrap_or(Device::Headphones);
    let association = (w.config >> 4 & 0xf) as u8;
    (device, cad, if association == 0 { 16 } else { association }, (w.config & 0xf) as u8, w.nid)
}

/// Whether a widget is a pin a path may end at.
pub fn output_pin(w: &Widget) -> bool {
    w.kind() == Kind::Pin
        && !w.digital()
        && w.pin_caps & pin_caps::OUTPUT != 0
        && w.pin_caps & (pin_caps::HDMI | pin_caps::DISPLAY_PORT) == 0
        && connected(w.config)
        && output_device(w.config).is_some()
}

// --- The output path. ---

/// A node of a path, and the index in its connection list of the node before it (None for the
/// converter, where the path starts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hop {
    pub nid: u8,
    pub input: Option<u8>,
}

/// A path from an output converter to a pin, in a codec: the converter first, the pin last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    pub cad: u8,
    pub device: Device,
    pub hops: Vec<Hop>,
}

impl Path {
    pub fn converter(&self) -> u8 {
        self.hops[0].nid
    }
    pub fn pin(&self) -> u8 {
        self.hops[self.hops.len() - 1].nid
    }
}

/// The most connections followed from a pin to its converter.
pub const MOST_HOPS: usize = 5;

/// Whether a widget is an output converter a path may start at: analog, PCM, with 16 or 32 bits
/// and a rate the format can say.
fn usable_converter(w: &Widget) -> bool {
    w.kind() == Kind::Output && !w.digital() && w.channels() >= 2 && offer(w.pcm, w.formats).is_some()
}

/// The shortest path from `pin` back to a converter, through mixers and selectors, breadth
/// first in the order of each node's connections.
fn path_to(g: &Group, pin: u8) -> Option<Vec<Hop>> {
    // Each node reached: (node, the node it feeds toward the pin and its input's index, depth).
    let mut reached: Vec<(u8, u8, u8, usize)> = vec![(pin, pin, 0, 0)];
    let mut next = 0;
    while next < reached.len() {
        let (at, _, _, depth) = reached[next];
        next += 1;
        let Some(w) = g.widget(at) else { continue };
        if depth >= MOST_HOPS {
            continue;
        }
        for (i, &from) in w.connections.iter().enumerate() {
            if reached.iter().any(|r| r.0 == from) {
                continue;
            }
            let Some(f) = g.widget(from) else { continue };
            match f.kind() {
                Kind::Output if usable_converter(f) => {
                    // Found: back from the converter to the pin.
                    let mut hops = vec![Hop { nid: from, input: None }];
                    let (mut node, mut index) = (at, i as u8);
                    loop {
                        hops.push(Hop { nid: node, input: Some(index) });
                        if node == pin {
                            return Some(hops);
                        }
                        let r = reached.iter().find(|r| r.0 == node)?;
                        (node, index) = (r.1, r.2);
                    }
                }
                Kind::Mixer | Kind::Selector => reached.push((from, at, i as u8, depth + 1)),
                _ => {}
            }
        }
    }
    None
}

/// The output path, across the codecs' audio groups: the first candidate pin, in order, with a
/// path to a converter.
pub fn find_path(groups: &[Group]) -> Option<Path> {
    let mut pins: Vec<(usize, &Widget)> = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        pins.extend(g.widgets.iter().filter(|w| output_pin(w)).map(|w| (gi, w)));
    }
    pins.sort_by_key(|&(gi, w)| pin_order(groups[gi].cad, w));
    pins.into_iter().find_map(|(gi, w)| {
        let g = &groups[gi];
        let hops = path_to(g, w.nid)?;
        Some(Path { cad: g.cad, device: output_device(w.config)?, hops })
    })
}

/// The verbs that set the path up, in order: power to D0 where the node has a power control;
/// the input of the path chosen on selectors and on pins with more than one connection; output
/// amplifiers unmuted at 0 dB; on a mixer, the path's input at 0 dB and the others muted; on a
/// selector, its input amplifier unmuted at 0 dB; the pin's output on (and its headphone
/// amplifier, if it is headphones that have one), and EAPD where the pin has it. No volume: that
/// is above the driver (helix-sound).
pub fn path_verbs(g: &Group, p: &Path) -> Vec<u32> {
    let cad = g.cad;
    let mut v = Vec::new();
    let nodes: Vec<(&Widget, Option<u8>)> =
        p.hops.iter().filter_map(|h| g.widget(h.nid).map(|w| (w, h.input))).collect();
    for &(w, _) in &nodes {
        if w.caps & caps::POWER != 0 {
            v.push(verb(cad, w.nid, id::SET_POWER_STATE, D0));
        }
    }
    for &(w, input) in &nodes {
        let kind = w.kind();
        if let Some(i) = input
            && matches!(kind, Kind::Selector | Kind::Pin)
            && w.connections.len() > 1
        {
            v.push(verb(cad, w.nid, id::SET_CONNECTION_SELECT, i));
        }
        if w.caps & caps::OUT_AMP != 0 {
            v.push(set_amp(cad, w.nid, true, 0, false, zero_db(w.amp_out)));
        }
        if w.caps & caps::IN_AMP != 0 {
            match (kind, input) {
                (Kind::Mixer, Some(i)) => {
                    for j in 0..w.connections.len().min(16) as u8 {
                        if j == i {
                            v.push(set_amp(cad, w.nid, false, j, false, zero_db(w.amp_in)));
                        } else if w.amp_in & AMP_MUTE != 0 {
                            v.push(set_amp(cad, w.nid, false, j, true, zero_db(w.amp_in)));
                        }
                    }
                }
                (Kind::Selector, Some(i)) => v.push(set_amp(cad, w.nid, false, i, false, zero_db(w.amp_in))),
                _ => {}
            }
        }
    }
    if let Some(&(pin, _)) = nodes.last() {
        let headphones = p.device == Device::Headphones && pin.pin_caps & pin_caps::HEADPHONES != 0;
        v.push(verb(cad, pin.nid, id::SET_PIN_WIDGET_CONTROL, PIN_OUT | if headphones { PIN_HEADPHONES } else { 0 }));
        if pin.pin_caps & pin_caps::EAPD != 0 {
            v.push(verb(cad, pin.nid, id::SET_EAPD_BTL, EAPD));
        }
    }
    v
}

/// The converter's verbs for a stream: its format, then its stream number and first channel.
pub fn stream_verbs(cad: u8, converter: u8, format: u16, stream: u8) -> [u32; 2] {
    [
        verb4(cad, converter, id::SET_CONVERTER_FORMAT, format),
        verb(cad, converter, id::SET_CONVERTER_STREAM_CHANNEL, (stream & 0xf) << 4),
    ]
}

// --- The buffer descriptor list (3.6.2). ---

pub const PAGE: u32 = 4096;
/// Where a buffer of the list may start: on a 128-byte boundary.
pub const BDL_ALIGN: u32 = 128;

/// The entries of the list for a cyclic buffer of `bytes` over `pages` (their physical
/// addresses): (address, length), one for each piece of a page, so none crosses one. The list
/// needs two at least: a buffer within one page is split in two at a multiple of 128 bytes.
/// None if the pages are too few, or the buffer too small to split.
pub fn bdl(pages: &[u64], bytes: u32) -> Option<Vec<(u64, u32)>> {
    if bytes == 0 || bytes as u64 > pages.len() as u64 * PAGE as u64 {
        return None;
    }
    let mut entries = Vec::new();
    let mut at = 0;
    while at < bytes {
        let len = (bytes - at).min(PAGE);
        entries.push((pages[(at / PAGE) as usize], len));
        at += len;
    }
    if entries.len() == 1 {
        let (address, len) = entries[0];
        let half = len / 2 / BDL_ALIGN * BDL_ALIGN;
        if half == 0 {
            return None;
        }
        entries = vec![(address, half), (address + half as u64, len - half)];
    }
    Some(entries)
}

// --- What the DMA went through. ---

/// The bytes the stream's DMA went through between two looks at its position in a cyclic buffer
/// of `cbl` bytes: from `last` to `now` (SDnLPIB), with as many whole turns as the clock says if
/// the looks were so far apart that it could have turned: `elapsed` ticks, at `rate` bytes a
/// second and `ticks` ticks a second. Only when the clock says a whole buffer or more: in less,
/// the DMA cannot have turned unseen, and under emulation (QEMU's audio runs on its own timer)
/// the clock and the DMA can be half a buffer apart, which counted a turn that was not there in
/// the first boot of ONLY=H1 (2048 frames of the file lost).
pub fn advanced(last: u32, now: u32, cbl: u32, elapsed: u64, rate: u64, ticks: u64) -> u64 {
    if cbl == 0 {
        return 0;
    }
    let cbl = cbl as u64;
    let (last, now) = (last as u64 % cbl, now as u64 % cbl);
    let seen = (now + cbl - last) % cbl;
    let expected = elapsed.saturating_mul(rate) / ticks.max(1);
    if expected < cbl {
        return seen;
    }
    let turns = (expected.saturating_sub(seen) + cbl / 2) / cbl;
    seen + turns * cbl
}

/// The pieces of the cyclic buffer of `cbl` bytes that `bytes` bytes of the stream from byte
/// `from` cover: (offset, length), one or two; the whole buffer once if they are more.
pub fn ring_pieces(from: u64, bytes: u64, cbl: u32) -> [(u32, u32); 2] {
    let cbl64 = cbl as u64;
    if cbl == 0 || bytes == 0 {
        return [(0, 0); 2];
    }
    if bytes >= cbl64 {
        return [(0, cbl), (0, 0)];
    }
    let start = from % cbl64;
    let first = bytes.min(cbl64 - start);
    [(start as u32, first as u32), (0, (bytes - first) as u32)]
}
