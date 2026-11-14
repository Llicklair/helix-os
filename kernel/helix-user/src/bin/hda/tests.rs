//! The host's tests of the hda driver's pure part (hda/codec.rs), with the standard library and
//! no QEMU (docs/ampliacion.md, H1):
//!
//!   rustc --edition 2024 --test kernel/helix-user/src/bin/hda/tests.rs -o <file> && <file>
//!
//! The codecs here are made up from the specification's widget model (High Definition Audio 1.0a,
//! chapter 7): a small output codec as QEMU's hda-output is described (a converter and a line-out
//! pin), a desktop codec shaped as the usual Realtek ones are (four converters for 7.1, output
//! mixers between them and the pins, a loopback mixer, S/PDIF), a laptop-like one with only
//! headphones connected, one with a selector and a connection list with a range, and display
//! audio (HDMI) alone. No codec table of Linux or QEMU is copied.

extern crate alloc;

#[path = "codec.rs"]
#[allow(dead_code)]
mod codec;

use codec::*;

// Audio widget capabilities: the type, and the bits.
const OUTPUT: u32 = 0 << 20;
const INPUT: u32 = 1 << 20;
const MIXER: u32 = 2 << 20;
const SELECTOR: u32 = 3 << 20;
const PIN: u32 = 4 << 20;
const POWER_WIDGET: u32 = 5 << 20;
const STEREO: u32 = caps::STEREO;
const IN_AMP: u32 = caps::IN_AMP;
const OUT_AMP: u32 = caps::OUT_AMP;
const OVERRIDE: u32 = caps::AMP_OVERRIDE;
const CONNS: u32 = caps::CONNECTIONS;
const DIGITAL: u32 = caps::DIGITAL;
const POWER: u32 = caps::POWER;

/// 16 bits, 44.1 and 48 kHz (R6, R7); and with 20, 24 and 32 bits, 96 and 192 kHz too.
const PCM_SIMPLE: u32 = PCM_16 | 1 << 5 | 1 << 6;
const PCM_WIDE: u32 = PCM_16 | 1 << 18 | 1 << 19 | PCM_32 | 1 << 5 | 1 << 6 | 1 << 8 | 1 << 10;

/// A configuration default: connectivity, location, device, connection type, color, misc,
/// association and sequence.
const fn config(port: u32, device: u32, association: u32, sequence: u32) -> u32 {
    port << 30 | 0x01 << 24 | device << 20 | 1 << 16 | 4 << 12 | association << 4 | sequence
}
const JACK: u32 = 0;
const NONE: u32 = 1;
const FIXED: u32 = 2;
const LINE_OUT: u32 = 0;
const SPEAKER: u32 = 1;
const HP_OUT: u32 = 2;
const SPDIF_OUT: u32 = 4;
const DIGITAL_OUT: u32 = 5;
const MIC_IN: u32 = 0xa;
const LINE_IN: u32 = 8;

/// Amplifier capabilities: mute, step size, steps, offset.
const fn amp(mute: bool, size: u32, steps: u32, offset: u32) -> u32 {
    (mute as u32) << 31 | size << 16 | steps << 8 | offset
}

fn widget(nid: u8, caps: u32) -> Widget {
    Widget { nid, caps, ..Widget::default() }
}
fn converter(nid: u8, caps: u32, pcm: u32) -> Widget {
    Widget { nid, caps: OUTPUT | STEREO | caps, pcm, formats: FORMATS_PCM, ..Widget::default() }
}
fn pin(nid: u8, pin_caps: u32, config: u32, connections: &[u8]) -> Widget {
    Widget {
        nid,
        caps: PIN | STEREO | if connections.is_empty() { 0 } else { CONNS },
        pin_caps,
        config,
        connections: connections.to_vec(),
        ..Widget::default()
    }
}
fn mixer(nid: u8, connections: &[u8], amp_in: u32) -> Widget {
    Widget {
        nid,
        caps: MIXER | STEREO | CONNS | IN_AMP,
        amp_in,
        connections: connections.to_vec(),
        ..Widget::default()
    }
}

const OUT: u32 = pin_caps::OUTPUT;
const IN: u32 = 1 << 5;
const HP: u32 = pin_caps::HEADPHONES;
const EAPD_CAP: u32 = pin_caps::EAPD;

/// QEMU's output-only codec, as described: a stereo converter (node 2) and a line-out pin
/// (node 3) on a jack, connected to it. With `amps`, the converter has an output amplifier whose
/// 0 dB is its last step, as when QEMU's mixer is on.
fn simple_output(amps: bool) -> Group {
    let mut dac = converter(2, if amps { OUT_AMP | OVERRIDE } else { 0 }, PCM_SIMPLE);
    if amps {
        dac.amp_out = amp(true, 0, 0x4a, 0x4a);
    }
    Group { cad: 0, nid: 1, widgets: vec![dac, pin(3, OUT, config(JACK, LINE_OUT, 1, 0), &[2])] }
}

/// A desktop codec shaped as the usual Realtek ones: converters 0x02 to 0x05 (front, surround,
/// center/LFE, side) with their volume, and 0x25; 0x06 an S/PDIF converter; 0x08 and 0x09
/// recording converters behind selectors 0x22 and 0x23; 0x0b the loopback mixer of the inputs;
/// 0x0c to 0x0f and 0x26 output mixers (a converter and the loopback); pins 0x14 to 0x17 line
/// outs on the back, 0x18 and 0x19 microphones, 0x1a line in, 0x1b the front headphones, 0x1d
/// with nothing connected, 0x1e S/PDIF out. The nodes with a power control: the converters.
fn desktop() -> Group {
    let volume = amp(false, 2, 0x57, 0x57);
    let mute_only = amp(true, 0, 0, 0);
    let mut w = vec![];
    for nid in [2u8, 3, 4, 5, 0x25] {
        let mut c = converter(nid, OUT_AMP | POWER, PCM_WIDE);
        c.amp_out = volume;
        w.push(c);
    }
    w.push(converter(6, DIGITAL, PCM_WIDE));
    for (adc, sel) in [(8u8, 0x23u8), (9, 0x22)] {
        let mut a = widget(adc, INPUT | STEREO | CONNS);
        a.connections = vec![sel];
        w.push(a);
    }
    for sel in [0x22u8, 0x23] {
        let mut s = widget(sel, SELECTOR | STEREO | CONNS | IN_AMP);
        s.amp_in = mute_only;
        s.connections = vec![0x18, 0x19, 0x1a, 0x1b, 0x0b];
        w.push(s);
    }
    w.push(mixer(0x0b, &[0x18, 0x19, 0x1a, 0x1b, 0x14, 0x15, 0x16, 0x17], amp(true, 5, 0x1f, 0x17)));
    for (m, dac) in [(0x0cu8, 2u8), (0x0d, 3), (0x0e, 4), (0x0f, 5), (0x26, 0x25)] {
        w.push(mixer(m, &[dac, 0x0b], mute_only));
    }
    let outs = [0x0c, 0x0d, 0x0e, 0x0f, 0x26];
    for (nid, seq) in [(0x14u8, 0u32), (0x15, 1), (0x16, 2), (0x17, 3)] {
        let mut p = pin(nid, OUT | IN | HP | EAPD_CAP, config(JACK, LINE_OUT, 1, seq), &outs);
        p.caps |= OUT_AMP;
        p.amp_out = mute_only;
        w.push(p);
    }
    for (nid, device) in [(0x18u8, MIC_IN), (0x19, MIC_IN), (0x1a, LINE_IN)] {
        w.push(pin(nid, OUT | IN, config(JACK, device, 4, 0), &outs));
    }
    let mut hp = pin(0x1b, OUT | IN | HP, config(JACK, HP_OUT, 2, 0), &outs);
    hp.caps |= OUT_AMP;
    hp.amp_out = mute_only;
    w.push(hp);
    w.push(pin(0x1d, IN, config(NONE, 7, 0xf, 0), &[]));
    let mut spdif = pin(0x1e, OUT, config(JACK, SPDIF_OUT, 3, 0), &[6]);
    spdif.caps |= DIGITAL;
    w.push(spdif);
    // Ordered by node, as a codec lists them.
    w.sort_by_key(|x| x.nid);
    Group { cad: 0, nid: 1, widgets: w }
}

/// A laptop-like codec where only the headphones are connected: its speaker pin says «no
/// physical connection», its line out has no path (its only connection is a recording
/// converter), and the headphones (0x21, which drive headphones) reach converter 0x03 through
/// mixer 0x0d.
fn headphones_only() -> Group {
    let mut w = vec![converter(2, 0, PCM_SIMPLE), converter(3, 0, PCM_SIMPLE)];
    let mut adc = widget(8, INPUT | STEREO | CONNS);
    adc.connections = vec![0x12];
    w.push(adc);
    w.push(mixer(0x0c, &[2], amp(true, 0, 0, 0)));
    w.push(mixer(0x0d, &[3], amp(true, 0, 0, 0)));
    w.push(pin(0x12, IN, config(FIXED, MIC_IN, 3, 0), &[]));
    w.push(pin(0x14, OUT | EAPD_CAP, config(NONE, SPEAKER, 1, 0), &[0x0c]));
    w.push(pin(0x17, OUT, config(JACK, LINE_OUT, 1, 0), &[8]));
    w.push(pin(0x21, OUT | HP | EAPD_CAP, config(JACK, HP_OUT, 2, 0), &[0x0c, 0x0d]));
    // The one with nothing behind it would be found first: make 0x0c lead nowhere.
    w[3].connections = vec![0x12];
    Group { cad: 0, nid: 1, widgets: w }
}

/// Display audio, as on a graphics chip: a digital converter and an HDMI pin, nothing analog.
fn hdmi(cad: u8) -> Group {
    let mut p = pin(5, OUT | pin_caps::HDMI, config(JACK, DIGITAL_OUT, 1, 0), &[2]);
    p.caps |= DIGITAL;
    Group { cad, nid: 1, widgets: vec![converter(2, DIGITAL, PCM_SIMPLE), p] }
}

#[test]
fn verbs_are_written_as_the_specification_lays_them_out() {
    // 12-bit verbs: address 31:28, node 27:20, verb 19:8, payload 7:0.
    assert_eq!(get_parameter(0, 0, param::NODE_COUNT), 0x000f_0004);
    assert_eq!(get_parameter(2, 0x14, param::AUDIO_WIDGET_CAPS), 0x214f_0009);
    assert_eq!(verb(0, 0x14, id::SET_PIN_WIDGET_CONTROL, PIN_OUT), 0x0147_0740);
    assert_eq!(verb(1, 0x1b, id::SET_PIN_WIDGET_CONTROL, PIN_OUT | PIN_HEADPHONES), 0x11b7_07c0);
    assert_eq!(verb(0, 0x0b, id::GET_CONNECTION_LIST_ENTRY, 4), 0x00bf_0204);
    assert_eq!(verb(0, 1, id::SET_POWER_STATE, D0), 0x0017_0500);
    assert_eq!(verb(0, 0x14, id::SET_EAPD_BTL, EAPD), 0x0147_0c02);
    assert_eq!(verb(0, 0x22, id::SET_CONNECTION_SELECT, 3), 0x0227_0103);
    assert_eq!(verb(0, 0x14, id::GET_CONFIG_DEFAULT, 0), 0x014f_1c00);
    // 4-bit verbs: verb 19:16, payload 15:0.
    assert_eq!(verb4(0, 2, id::SET_CONVERTER_FORMAT, 0x0011), 0x0022_0011);
    // The amplifiers: output 15, input 14, left 13, right 12, index 11:8, mute 7, gain 6:0.
    assert_eq!(set_amp(0, 0x0c, false, 1, true, 0), 0x00c3_7180);
    assert_eq!(set_amp(0, 2, true, 0, false, 0x57), 0x0023_b057);
    assert_eq!(set_amp(0, 0x0b, false, 0xf, false, 0x7f), 0x00b3_7f7f);
    assert_eq!(stream_verbs(0, 2, 0x0011, 1), [0x0022_0011, 0x0027_0610]);
    assert_eq!(stream_verbs(3, 0x25, 0x4031, 15), [0x3252_4031, 0x3257_06f0]);
    // A response's extended word: the codec in 3:0, unsolicited in 4.
    assert_eq!(response_from(0x0000_0002), (2, false));
    assert_eq!(response_from(0x0000_0010), (0, true));
}

#[test]
fn stream_formats() {
    // Base 14, multiplier 13:11, divisor 10:8, bits 6:4, channels - 1 in 3:0.
    let cases = [
        (48_000, 16, 2, 0x0011),
        (44_100, 16, 2, 0x4011),
        (96_000, 16, 2, 0x0811),
        (192_000, 16, 2, 0x1811),
        (88_200, 32, 2, 0x4841),
        (176_400, 24, 2, 0x5831),
        (32_000, 16, 2, 0x0a11),
        (22_050, 16, 2, 0x4111),
        (16_000, 16, 1, 0x0210),
        (11_025, 16, 2, 0x4311),
        (8000, 8, 2, 0x0501),
        (48_000, 20, 8, 0x0027),
        (24_000, 16, 2, 0x0111),
    ];
    for (rate, bits, channels, format) in cases {
        assert_eq!(stream_format(rate, bits, channels), Some(format), "{rate} Hz, {bits} bits, {channels}");
        assert_eq!(read_format(format), Some((rate, bits, channels)), "{format:#06x}");
    }
    // What the format cannot say.
    assert_eq!(stream_format(384_000, 16, 2), None);
    assert_eq!(stream_format(5512, 16, 2), None);
    assert_eq!(stream_format(64_000, 16, 2).and_then(read_format), Some((64_000, 16, 2)));
    assert_eq!(stream_format(48_000, 12, 2), None);
    assert_eq!(stream_format(48_000, 16, 0), None);
    assert_eq!(stream_format(48_000, 16, 17), None);
    // Not PCM, a reserved bit, reserved bits or multiplier.
    assert_eq!(read_format(0x8011), None);
    assert_eq!(read_format(0x0091), None);
    assert_eq!(read_format(0x0051), None);
    assert_eq!(read_format(0x2011), None);
    // Every rate of the PCM parameter but 384 kHz, both ways.
    for rate in PCM_RATES.into_iter().filter(|&r| r != 384_000) {
        let f = stream_format(rate, 16, 2).unwrap();
        assert_eq!(read_format(f), Some((rate, 16, 2)));
    }
}

#[test]
fn what_is_offered_to_the_kernel() {
    // 16 bits at 44.1 and 48 kHz: S16_LE, and virtio's rates 6 and 7.
    assert_eq!(offer(PCM_SIMPLE, FORMATS_PCM), Some((1 << VIRTIO_S16, 1 << 6 | 1 << 7)));
    // 32 bits too, and 96 and 192 kHz; 384 kHz (R12) is left out: the format cannot say it.
    let all = PCM_WIDE | 1 << 11;
    assert_eq!(offer(all, FORMATS_PCM), Some((1 << VIRTIO_S16 | 1 << VIRTIO_S32, 1 << 6 | 1 << 7 | 1 << 10 | 1 << 12)));
    let rates: Vec<u32> = pcm_rates(0xfff).collect();
    assert_eq!(rates, vec![8000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000]);
    // Only 20 and 24 bits, no PCM, no rate: nothing.
    assert_eq!(offer(1 << 18 | 1 << 19 | 1 << 6, FORMATS_PCM), None);
    assert_eq!(offer(PCM_SIMPLE, 1 << 2), None);
    assert_eq!(offer(PCM_16, FORMATS_PCM), None);
    // Back from the kernel's SET_PARAMS.
    assert_eq!(format_for(VIRTIO_S16, 7, 2), Some(0x0011));
    assert_eq!(format_for(VIRTIO_S16, 6, 2), Some(0x4011));
    assert_eq!(format_for(VIRTIO_S32, 12, 2), Some(0x1841));
    assert_eq!(format_for(3, 7, 2), None);
    assert_eq!(format_for(VIRTIO_S16, 0, 2), None);
    assert_eq!(format_for(VIRTIO_S16, 13, 2), None);
    assert_eq!(format_for(VIRTIO_S16, 14, 2), None);
}

#[test]
fn connection_lists() {
    // Short form: four entries of 8 bits a response, the first in the lowest byte.
    assert_eq!(connection_list(5), (5, 4));
    assert_eq!(connections(5, &[0x0f0e_0d0c, 0x0000_0026]), vec![0x0c, 0x0d, 0x0e, 0x0f, 0x26]);
    // A range: 0x0a, then 0x0e with bit 7 is 0x0b to 0x0e.
    assert_eq!(connections(3, &[0x0014_8e0a]), vec![0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x14]);
    // A first entry with the range bit is just its node.
    assert_eq!(connections(2, &[0x0000_0385]), vec![0x05, 0x03]);
    // Long form (bit 7 of the length): two entries of 16 bits; ranges by bit 15.
    assert_eq!(connection_list(0x83), (3, 2));
    assert_eq!(connections(0x83, &[0x8013_0010, 0x0000_0002]), vec![0x10, 0x11, 0x12, 0x13, 0x02]);
    // Nodes past 255 do not fit a verb: left out.
    assert_eq!(connections(0x82, &[0x0105_0002]), vec![0x02]);
    // Fewer responses than the length says: what there is.
    assert_eq!(connections(6, &[0x0403_0201]), vec![1, 2, 3, 4]);
    assert_eq!(connections(0, &[]), Vec::<u8>::new());
    assert_eq!(subordinates(0x0002_0025), (2, 0x25));
}

#[test]
fn qemu_output_codec() {
    for amps in [false, true] {
        let g = simple_output(amps);
        let p = find_path(&[g.clone()]).expect("a path");
        assert_eq!(
            p,
            Path {
                cad: 0,
                device: Device::LineOut,
                hops: vec![Hop { nid: 2, input: None }, Hop { nid: 3, input: Some(0) }]
            }
        );
        assert_eq!((p.converter(), p.pin()), (2, 3));
        let mut want = vec![];
        if amps {
            // The converter's amplifier at 0 dB, which is its last step: unmuted, 0x4a.
            want.push(set_amp(0, 2, true, 0, false, 0x4a));
        }
        // One connection: nothing to select. The pin's output on; no EAPD.
        want.push(verb(0, 3, id::SET_PIN_WIDGET_CONTROL, PIN_OUT));
        assert_eq!(path_verbs(&g, &p), want, "amps {amps}");
    }
}

#[test]
fn desktop_codec() {
    let g = desktop();
    let p = find_path(&[g.clone()]).expect("a path");
    // The back's front-channel line out (association 1, sequence 0), through output mixer 0x0c
    // (its first connection), from converter 0x02 (the mixer's first).
    assert_eq!(p.device, Device::LineOut);
    assert_eq!(
        p.hops,
        vec![Hop { nid: 2, input: None }, Hop { nid: 0x0c, input: Some(0) }, Hop { nid: 0x14, input: Some(0) }]
    );
    let v = path_verbs(&g, &p);
    let want = vec![
        // Power: the converter has a power control.
        verb(0, 2, id::SET_POWER_STATE, D0),
        // The converter's volume at 0 dB (its offset, 0x57).
        set_amp(0, 2, true, 0, false, 0x57),
        // The mixer: the converter in at 0 dB, the loopback muted.
        set_amp(0, 0x0c, false, 0, false, 0),
        set_amp(0, 0x0c, false, 1, true, 0),
        // The pin: its input selected (five connections), its amplifier unmuted.
        verb(0, 0x14, id::SET_CONNECTION_SELECT, 0),
        set_amp(0, 0x14, true, 0, false, 0),
        // Its output on (a line out: no headphone amplifier even if it has one), and EAPD.
        verb(0, 0x14, id::SET_PIN_WIDGET_CONTROL, PIN_OUT),
        verb(0, 0x14, id::SET_EAPD_BTL, EAPD),
    ];
    assert_eq!(v, want);

    // With the line outs gone (connected to nothing), the headphones: same mixer and converter,
    // and the headphone amplifier on.
    let mut g2 = desktop();
    for w in g2.widgets.iter_mut().filter(|w| (0x14..=0x17).contains(&w.nid)) {
        w.config = config(NONE, LINE_OUT, 1, 0);
    }
    let p2 = find_path(&[g2.clone()]).expect("a path");
    assert_eq!((p2.device, p2.converter(), p2.pin()), (Device::Headphones, 2, 0x1b));
    let v2 = path_verbs(&g2, &p2);
    assert!(v2.contains(&verb(0, 0x1b, id::SET_PIN_WIDGET_CONTROL, PIN_OUT | PIN_HEADPHONES)));
    assert!(!v2.iter().any(|&x| x >> 8 & 0xfff == id::SET_EAPD_BTL as u32));

    // Its digital converter is never a path's, even for an analog pin that lists it first.
    let mut g3 = desktop();
    g3.widgets.iter_mut().find(|w| w.nid == 0x0c).unwrap().connections = vec![6, 2, 0x0b];
    let p3 = find_path(&[g3]).unwrap();
    assert_eq!(p3.hops[1], Hop { nid: 0x0c, input: Some(1) });
}

#[test]
fn line_out_then_speaker_then_headphones() {
    // A codec with all three, each with its own converter: the line out, whatever the nodes.
    let mut w = vec![converter(2, 0, PCM_SIMPLE), converter(3, 0, PCM_SIMPLE), converter(4, 0, PCM_SIMPLE)];
    w.push(pin(0x10, OUT | HP, config(JACK, HP_OUT, 1, 0), &[2]));
    w.push(pin(0x11, OUT, config(FIXED, SPEAKER, 1, 0), &[3]));
    w.push(pin(0x12, OUT, config(JACK, LINE_OUT, 2, 0), &[4]));
    let g = Group { cad: 0, nid: 1, widgets: w };
    assert_eq!(find_path(&[g.clone()]).unwrap().pin(), 0x12);
    // Without the line out, the speaker; without it either, the headphones.
    let mut g2 = g.clone();
    g2.widgets.retain(|w| w.nid != 0x12);
    assert_eq!(find_path(&[g2.clone()]).unwrap().pin(), 0x11);
    g2.widgets.retain(|w| w.nid != 0x11);
    let p = find_path(&[g2]).unwrap();
    assert_eq!((p.pin(), p.device), (0x10, Device::Headphones));
    // Two line outs: the lower association, then sequence, wins; association 0 goes last.
    let mut g3 = g.clone();
    g3.widgets.push(pin(0x13, OUT, config(JACK, LINE_OUT, 1, 2), &[2]));
    assert_eq!(find_path(&[g3.clone()]).unwrap().pin(), 0x13);
    g3.widgets.push(pin(0x15, OUT, config(JACK, LINE_OUT, 1, 1), &[3]));
    assert_eq!(find_path(&[g3.clone()]).unwrap().pin(), 0x15);
    let mut g4 = g.clone();
    g4.widgets.push(pin(0x13, OUT, config(JACK, LINE_OUT, 0, 0), &[2]));
    assert_eq!(find_path(&[g4]).unwrap().pin(), 0x12);
}

#[test]
fn headphones_only_codec() {
    let g = headphones_only();
    let p = find_path(&[g.clone()]).expect("a path");
    // The speaker is not connected; the line out reaches no converter; the headphones' first
    // connection (0x0c) leads nowhere, its second (0x0d) to converter 0x03.
    assert_eq!(p.device, Device::Headphones);
    assert_eq!(
        p.hops,
        vec![Hop { nid: 3, input: None }, Hop { nid: 0x0d, input: Some(0) }, Hop { nid: 0x21, input: Some(1) }]
    );
    let v = path_verbs(&g, &p);
    assert_eq!(
        v,
        vec![
            // The mixer's only input at 0 dB; nothing else of it to mute.
            set_amp(0, 0x0d, false, 0, false, 0),
            verb(0, 0x21, id::SET_CONNECTION_SELECT, 1),
            verb(0, 0x21, id::SET_PIN_WIDGET_CONTROL, PIN_OUT | PIN_HEADPHONES),
            verb(0, 0x21, id::SET_EAPD_BTL, EAPD),
        ]
    );
}

#[test]
fn selector_and_a_range() {
    // Pin 0x10's list is 0x0a and a range up to 0x0c: 0x0a a digital converter, 0x0b a
    // selector, 0x0c a recording converter. The selector's are a power widget and converter 3.
    let mut list = pin(0x10, OUT, config(JACK, LINE_OUT, 1, 0), &[]);
    list.caps |= CONNS;
    list.connections = connections(2, &[0x0000_8c0a]);
    assert_eq!(list.connections, vec![0x0a, 0x0b, 0x0c]);
    let mut sel = widget(0x0b, SELECTOR | STEREO | CONNS | IN_AMP | OUT_AMP | OVERRIDE);
    sel.connections = vec![5, 3];
    (sel.amp_in, sel.amp_out) = (amp(false, 3, 0x27, 0x1f), amp(true, 3, 0x3f, 0x3f));
    let g = Group {
        cad: 1,
        nid: 1,
        widgets: vec![
            converter(3, POWER, PCM_SIMPLE),
            widget(5, POWER_WIDGET),
            converter(0x0a, DIGITAL, PCM_SIMPLE),
            sel,
            widget(0x0c, INPUT | STEREO),
            list,
        ],
    };
    let p = find_path(&[g.clone()]).unwrap();
    assert_eq!(p.cad, 1);
    assert_eq!(
        p.hops,
        vec![Hop { nid: 3, input: None }, Hop { nid: 0x0b, input: Some(1) }, Hop { nid: 0x10, input: Some(1) }]
    );
    assert_eq!(
        path_verbs(&g, &p),
        vec![
            verb(1, 3, id::SET_POWER_STATE, D0),
            verb(1, 0x0b, id::SET_CONNECTION_SELECT, 1),
            set_amp(1, 0x0b, true, 0, false, 0x3f),
            set_amp(1, 0x0b, false, 1, false, 0x1f),
            verb(1, 0x10, id::SET_CONNECTION_SELECT, 1),
            verb(1, 0x10, id::SET_PIN_WIDGET_CONTROL, PIN_OUT),
        ]
    );
}

#[test]
fn shortest_path_loops_and_depth() {
    // The pin reaches converter 2 through two mixers, or directly as its second connection: the
    // direct one. Mixers 0x0c and 0x0d list each other: no loop.
    let mut w = vec![converter(2, 0, PCM_SIMPLE)];
    w.push(mixer(0x0c, &[0x0d], 0));
    w.push(mixer(0x0d, &[0x0c, 2], 0));
    w.push(pin(0x14, OUT, config(JACK, LINE_OUT, 1, 0), &[0x0c, 2]));
    let g = Group { cad: 0, nid: 1, widgets: w };
    assert_eq!(find_path(&[g]).unwrap().hops, vec![Hop { nid: 2, input: None }, Hop { nid: 0x14, input: Some(1) }]);
    // A chain of mixers: five connections from the pin reach the converter, six do not.
    for (length, found) in [(4usize, true), (5, false)] {
        let mut w = vec![converter(2, 0, PCM_SIMPLE)];
        let mixers: Vec<u8> = (0..length as u8).map(|i| 0x20 + i).collect();
        for (i, &m) in mixers.iter().enumerate() {
            let from = if i + 1 < mixers.len() { mixers[i + 1] } else { 2 };
            w.push(mixer(m, &[from], 0));
        }
        w.push(pin(0x14, OUT, config(JACK, LINE_OUT, 1, 0), &[mixers[0]]));
        let p = find_path(&[Group { cad: 0, nid: 1, widgets: w }]);
        assert_eq!(p.is_some(), found, "{length} mixers");
        if let Some(p) = p {
            assert_eq!(p.hops.len(), length + 2);
        }
    }
    // A converter of one channel is not used.
    let mono = Widget { caps: OUTPUT, ..converter(2, 0, PCM_SIMPLE) };
    let g = Group { cad: 0, nid: 1, widgets: vec![mono, pin(3, OUT, config(JACK, LINE_OUT, 1, 0), &[2])] };
    assert_eq!(find_path(&[g]), None);
}

#[test]
fn display_audio_and_several_codecs() {
    // HDMI alone: no path.
    assert_eq!(find_path(&[hdmi(2)]), None);
    // An analog codec at address 0 and display audio at 2: the analog one.
    let p = find_path(&[desktop(), hdmi(2)]).unwrap();
    assert_eq!((p.cad, p.pin()), (0, 0x14));
    // Two analog codecs: line outs first, whichever codec; then by codec.
    let mut second = simple_output(false);
    second.cad = 2;
    let mut first = headphones_only();
    first.cad = 0;
    let p = find_path(&[first.clone(), second.clone()]).unwrap();
    assert_eq!((p.cad, p.device), (2, Device::LineOut));
    let mut third = simple_output(false);
    third.cad = 1;
    assert_eq!(find_path(&[first, second, third]).unwrap().cad, 1);
}

#[test]
fn amplifier_zero_db() {
    assert_eq!(zero_db(amp(false, 2, 0x57, 0x57)), 0x57);
    assert_eq!(zero_db(amp(true, 5, 0x1f, 0x17)), 0x17);
    // An offset past the last step (a codec that says so): the last step.
    assert_eq!(zero_db(amp(false, 1, 0x10, 0x30)), 0x10);
    assert_eq!(zero_db(amp(true, 0, 0, 0)), 0);
}

#[test]
fn buffer_descriptor_lists() {
    let pages = [0x1000_0000u64, 0x2345_6000, 0x0040_0000, 0x7fff_f000];
    // A page each.
    assert_eq!(bdl(&pages, 16_384), Some(vec![(pages[0], 4096), (pages[1], 4096), (pages[2], 4096), (pages[3], 4096)]));
    // The last one short.
    assert_eq!(bdl(&pages, 6000), Some(vec![(pages[0], 4096), (pages[1], 1904)]));
    // Within one page: split at a multiple of 128 bytes (10 ms at 48 kHz, two periods).
    assert_eq!(bdl(&pages, 3840), Some(vec![(pages[0], 1920), (pages[0] + 1920, 1920)]));
    assert_eq!(bdl(&pages, 4096), Some(vec![(pages[0], 2048), (pages[0] + 2048, 2048)]));
    assert_eq!(bdl(&pages, 400), Some(vec![(pages[0], 128), (pages[0] + 128, 272)]));
    // Too small to split, nothing, or more than the pages.
    assert_eq!(bdl(&pages, 200), None);
    assert_eq!(bdl(&pages, 0), None);
    assert_eq!(bdl(&pages, 16_385), None);
    // No entry crosses a page, and each starts on 128 bytes.
    for bytes in (4..16_384).step_by(1236) {
        if let Some(e) = bdl(&pages, bytes) {
            assert!(e.len() >= 2);
            assert_eq!(e.iter().map(|x| x.1).sum::<u32>(), bytes);
            for (a, len) in e {
                assert_eq!(a % 128, 0);
                assert!(a % 4096 + len as u64 <= 4096);
            }
        }
    }
}

#[test]
fn what_the_dma_went_through() {
    let (cbl, rate, ticks) = (16_384u32, 192_000u64, 1907u64);
    // About 4 ms between looks: what LPIB says, also across the end of the buffer.
    assert_eq!(advanced(1000, 1768, cbl, 8, rate, ticks), 768);
    assert_eq!(advanced(16_000, 384, cbl, 8, rate, ticks), 768);
    assert_eq!(advanced(500, 500, cbl, 8, rate, ticks), 0);
    // Nothing moved for a long time while the driver looked often: each look sees its own few
    // ticks, so a DMA that stood still is not given turns.
    assert_eq!(advanced(500, 500, cbl, 2, rate, ticks), 0);
    // 100 ms between looks: one whole turn more than LPIB shows.
    let elapsed = 100 * ticks / 1000;
    let expected = elapsed * rate / ticks;
    let seen = (expected % cbl as u64) as u32;
    assert_eq!(advanced(0, seen, cbl, elapsed, rate, ticks), expected);
    // 300 ms: three turns more (57600 bytes).
    let elapsed = 300 * ticks / 1000;
    let expected = elapsed * rate / ticks;
    assert_eq!(advanced(100, 100 + (expected % cbl as u64) as u32, cbl, elapsed, rate, ticks), expected);
    // A clock 10 % off does not change the turns.
    let elapsed = 100 * ticks / 1000;
    let true_bytes = 19_200u64;
    assert_eq!(advanced(0, (true_bytes % cbl as u64) as u32, cbl, elapsed * 11 / 10, rate, ticks), true_bytes);
    assert_eq!(advanced(0, (true_bytes % cbl as u64) as u32, cbl, elapsed * 9 / 10, rate, ticks), true_bytes);
    // Under half the buffer by the clock: what LPIB says, whatever it is.
    assert_eq!(advanced(0, 9000, cbl, 40 * ticks / 1000, rate, ticks), 9000);
    // Under a whole buffer by the clock (70 ms, 13 440 bytes), even with the DMA half a buffer
    // behind it (LPIB moved 4000): no turn is counted, as in the first boot of ONLY=H1.
    assert_eq!(advanced(0, 4000, cbl, 70 * ticks / 1000, rate, ticks), 4000);
    // A position past the buffer (it should not be) counts as within it; no buffer, nothing.
    assert_eq!(advanced(0, cbl + 10, cbl, 1, rate, ticks), 10);
    assert_eq!(advanced(0, 10, 0, 1, rate, ticks), 0);
}

#[test]
fn ring_pieces_of_the_buffer() {
    assert_eq!(ring_pieces(0, 768, 16_384), [(0, 768), (0, 0)]);
    assert_eq!(ring_pieces(16_000, 768, 16_384), [(16_000, 384), (0, 384)]);
    assert_eq!(ring_pieces(16_384 * 3 + 5, 10, 16_384), [(5, 10), (0, 0)]);
    assert_eq!(ring_pieces(7, 16_384, 16_384), [(0, 16_384), (0, 0)]);
    assert_eq!(ring_pieces(7, 50_000, 16_384), [(0, 16_384), (0, 0)]);
    assert_eq!(ring_pieces(7, 0, 16_384), [(0, 0), (0, 0)]);
}
