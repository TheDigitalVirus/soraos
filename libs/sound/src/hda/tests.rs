//! Codecs made up after real ones: the commands sent must let a stream through to the pins, as
//! a simulation of the graph sees it.

use std::collections::BTreeMap;
use std::vec::Vec;

use super::*;

/// A widget of a pretend codec, and what the commands made of it.
#[derive(Clone, Default)]
struct Part {
    kind: u32,
    caps: u32,
    inputs: Vec<u8>,
    amp_in: u32,
    amp_out: u32,
    pin: u32,
    config: u32,
    plugged: bool,
    // State.
    select: u32,
    power: u32,
    stream: u32,
    format: u32,
    pin_control: u32,
    eapd: u32,
    unsolicited: u32,
    /// Closed until opened: the state after a reset.
    out_gain: Option<u32>,
    in_gain: BTreeMap<u32, u32>,
}

#[derive(Default)]
struct Pretend {
    parts: BTreeMap<u8, Part>,
    /// Default amplifier capabilities of the audio function.
    amps: (u32, u32),
    commands: usize,
    /// Answers with these long connection lists.
    long: bool,
    silent_after: Option<usize>,
}

const DAC: u32 = 0;
const ADC: u32 = 1;
const MIX: u32 = 2;
const SEL: u32 = 3;
const PIN: u32 = 4;

impl Pretend {
    fn add(&mut self, node: u8, kind: u32, caps: u32, inputs: &[u8]) -> &mut Part {
        let list = if inputs.is_empty() {
            0
        } else {
            cap::CONNECTIONS
        };
        let p = Part {
            kind,
            caps: caps | list,
            inputs: inputs.to_vec(),
            power: 3,
            ..Part::default()
        };
        self.parts.insert(node, p);
        self.parts.get_mut(&node).unwrap()
    }

    fn pin(&mut self, node: u8, config: u32, pin: u32, caps: u32, inputs: &[u8]) -> &mut Part {
        let p = self.add(node, PIN, caps, inputs);
        (p.config, p.pin) = (config, pin);
        p
    }

    /// The gain (in steps from 0 dB) an amplifier lets sound through with, `None` if closed.
    fn open(&self, p: &Part, gain: Option<u32>, own: u32, usual: u32) -> Option<i32> {
        let caps = if p.caps & cap::AMP_OWN != 0 {
            own
        } else {
            usual
        };
        let g = gain?;
        assert!(
            g & 0x7f <= caps >> 8 & 0x7f,
            "a gain the amplifier does not have"
        );
        if g & 0x80 != 0 {
            return None;
        }
        Some((g & 0x7f) as i32 - (caps & 0x7f) as i32)
    }

    /// Follows the sound back from `node`: the streams it carries, with the gain on the way.
    fn heard(&self, node: u8, depth: usize) -> Vec<(u32, i32)> {
        let Some(p) = self.parts.get(&node) else {
            return Vec::new();
        };
        if depth > 10 {
            return Vec::new();
        }
        if p.caps & cap::POWER != 0 && p.power != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        match p.kind {
            DAC if p.stream >> 4 != 0 && p.format == FORMAT => out.push((p.stream >> 4, 0)),
            MIX | SEL | PIN => {
                for (k, &i) in p.inputs.iter().enumerate() {
                    if p.kind != MIX && p.select != k as u32 {
                        continue;
                    }
                    let gain = if p.caps & cap::AMP_IN != 0 && p.kind != PIN {
                        let g = p.in_gain.get(&(k as u32)).copied();
                        match self.open(p, g, p.amp_in, self.amps.0) {
                            Some(g) => g,
                            None => continue,
                        }
                    } else {
                        0
                    };
                    out.extend(
                        self.heard(i, depth + 1)
                            .into_iter()
                            .map(|(s, g)| (s, g + gain)),
                    );
                }
            }
            _ => {}
        }
        if p.caps & cap::AMP_OUT != 0 {
            match self.open(p, p.out_gain, p.amp_out, self.amps.1) {
                Some(g) => out.iter_mut().for_each(|x| x.1 += g),
                None => out.clear(),
            }
        }
        if p.kind == PIN
            && (p.pin_control & PIN_OUT == 0 || (p.pin & pin::EAPD != 0 && p.eapd & 2 == 0))
        {
            out.clear();
        }
        out
    }
}

impl Link for Pretend {
    fn send(&mut self, codec: u8, node: u8, command: u32) -> Result<u32, Silent> {
        assert_eq!(codec, 2);
        assert!(command < 1 << 20);
        self.commands += 1;
        if self.silent_after.is_some_and(|n| self.commands > n) {
            return Err(Silent);
        }
        let (v, p) = (command >> 8, command & 0xff);
        let (first, last) = (
            self.parts.keys().next().copied().unwrap_or(2),
            self.parts.keys().last().copied().unwrap_or(1),
        );
        if v == 0xf00 {
            return Ok(match (node, p) {
                (0, parameter::VENDOR) => 0x10ec_0269,
                (0, parameter::NODES) => 0x0001_0001,
                (1, parameter::FUNCTION) => 1,
                (1, parameter::NODES) => {
                    (first as u32) << 16 | (last + 1).saturating_sub(first) as u32
                }
                (1, parameter::AMP_IN) => self.amps.0,
                (1, parameter::AMP_OUT) => self.amps.1,
                _ => {
                    // A number without a widget: one of the maker's own.
                    let Some(w) = self.parts.get(&node) else {
                        return Ok(if p == parameter::WIDGET { 0xf << 20 } else { 0 });
                    };
                    match p {
                        parameter::WIDGET => w.kind << 20 | w.caps | 1,
                        parameter::AMP_IN => w.amp_in,
                        parameter::AMP_OUT => w.amp_out,
                        parameter::PIN => w.pin,
                        parameter::CONNECTIONS => w.inputs.len() as u32 | (self.long as u32) << 7,
                        _ => 0,
                    }
                }
            });
        }
        let long = self.long;
        let Some(w) = self.parts.get_mut(&node) else {
            return Ok(0);
        };
        match (command >> 16, v) {
            (0x2, _) => w.format = command & 0xffff,
            (0x3, _) => {
                assert!(command & 0x3000 == 0x3000, "both sides");
                let g = command & 0xff;
                if command & 0x8000 != 0 {
                    w.out_gain = Some(g);
                }
                if command & 0x4000 != 0 {
                    w.in_gain.insert(command >> 8 & 15, g);
                }
            }
            (_, 0xf02) => {
                let (per, bits) = if long { (2, 16) } else { (4, 8) };
                return Ok((0..per)
                    .map(|k| {
                        (w.inputs.get(p as usize + k).copied().unwrap_or(0) as u32) << (bits * k)
                    })
                    .sum());
            }
            (_, 0xf09) => return Ok((w.plugged as u32) << 31),
            (_, 0xf0c) => return Ok(w.eapd),
            (_, 0xf1c) => return Ok(w.config),
            (_, 0x701) => w.select = p,
            (_, 0x705) => w.power = p,
            (_, 0x706) => w.stream = p,
            (_, 0x707) => w.pin_control = p,
            (_, 0x708) => w.unsolicited = p,
            (_, 0x709) => {}
            (_, 0x70c) => w.eapd = p,
            _ => panic!("command {command:05x}"),
        }
        Ok(0)
    }
}

/// An amplifier: `steps` + 1 gains, the one numbered `zero` being 0 dB, that can be closed.
fn amps(zero: u32, steps: u32) -> u32 {
    1 << 31 | 3 << 16 | steps << 8 | zero
}

/// Default configurations: jack or fixed, and what.
const LINE_JACK: u32 = 0x0101_4010;
const SPEAKER: u32 = 0x9017_0110;
const HEADPHONES: u32 = 0x0221_1020;
const MICROPHONE: u32 = 0x01a1_9040;
const UNUSED: u32 = 0x4111_11f0;

/// QEMU's `hda-duplex`.
fn qemu() -> Pretend {
    let mut c = Pretend {
        amps: (amps(0x4a, 0x4a), amps(0x4a, 0x4a)),
        ..Pretend::default()
    };
    c.add(2, DAC, cap::AMP_OUT, &[]);
    c.pin(3, LINE_JACK, pin::OUTPUT, 0, &[2]);
    c.add(4, ADC, cap::AMP_IN, &[5]);
    c.pin(5, MICROPHONE, 1 << 5, 0, &[]);
    c
}

/// A laptop's, after the Realtek ones: converters, mixers that also take the microphone's
/// sound, pins that choose between the mixers.
fn laptop() -> Pretend {
    let mut c = Pretend::default();
    for n in [2, 3] {
        c.add(n, DAC, cap::AMP_OUT | cap::AMP_OWN | cap::POWER, &[])
            .amp_out = amps(0x57, 0x57);
    }
    c.add(6, DAC, cap::DIGITAL, &[]);
    c.add(8, ADC, cap::AMP_IN, &[0x23]);
    c.add(0x0b, MIX, cap::AMP_IN | cap::AMP_OWN, &[0x18, 0x19])
        .amp_in = amps(0x17, 0x1f);
    for (n, dac) in [(0x0c, 2), (0x0d, 3)] {
        c.add(
            n,
            MIX,
            cap::AMP_IN | cap::AMP_OWN | cap::POWER,
            &[dac, 0x0b],
        )
        .amp_in = amps(0, 0);
    }
    let jack = pin::OUTPUT | pin::HEADPHONE | pin::PRESENCE | 1 << 5;
    c.pin(
        0x14,
        SPEAKER,
        pin::OUTPUT | pin::EAPD,
        cap::AMP_OUT | cap::AMP_OWN | cap::POWER,
        &[0x0c, 0x0d],
    )
    .amp_out = amps(0, 0);
    c.pin(
        0x18,
        MICROPHONE,
        1 << 5 | pin::PRESENCE,
        cap::AMP_IN | cap::UNSOLICITED,
        &[],
    );
    c.pin(0x19, UNUSED, 1 << 5, 0, &[]);
    c.pin(0x1a, UNUSED, jack, cap::AMP_OUT, &[0x0c, 0x0d]);
    c.pin(
        0x21,
        HEADPHONES,
        jack | pin::EAPD,
        cap::AMP_OUT | cap::AMP_OWN | cap::POWER | cap::UNSOLICITED,
        &[0x0c, 0x0d],
    )
    .amp_out = amps(0, 0);
    c.pin(0x1e, 0x0144_1130, pin::OUTPUT, cap::DIGITAL, &[6]);
    c.add(0x23, MIX, cap::AMP_IN, &[0x18, 0x19]);
    c
}

/// Pins that choose straight between converters, through a selector for one of them.
fn choosing() -> Pretend {
    let mut c = Pretend {
        amps: (0, 0x0003_1f1f),
        ..Pretend::default()
    };
    for n in [0x10, 0x11] {
        c.add(n, DAC, cap::AMP_OUT | cap::POWER, &[]);
    }
    c.add(
        0x17,
        SEL,
        cap::AMP_OUT | cap::AMP_IN | cap::AMP_OWN,
        &[0x20, 0x10],
    )
    .amp_in = amps(3, 9);
    c.add(0x20, MIX, 0, &[0x1a]);
    c.pin(
        0x19,
        HEADPHONES,
        pin::OUTPUT | pin::HEADPHONE | pin::PRESENCE | pin::TRIGGER,
        cap::POWER | cap::UNSOLICITED,
        &[0x20, 0x11, 0x10],
    );
    c.pin(0x1a, MICROPHONE, 1 << 5, 0, &[]);
    c.pin(
        0x1d,
        LINE_JACK,
        pin::OUTPUT | pin::PRESENCE,
        cap::POWER,
        &[0x17],
    );
    c.pin(
        0x1f,
        SPEAKER,
        pin::OUTPUT | pin::EAPD,
        cap::POWER,
        &[0x20, 0x11, 0x10],
    );
    c
}

fn opened(c: &mut Pretend) -> Codec {
    let mut codec = Codec::read(c, 2).unwrap().expect("outputs");
    codec.open(c, 5).unwrap();
    codec
}

#[test]
fn a_stream_reaches_every_output_at_0_db() {
    let c = &mut qemu();
    assert_eq!(opened(c).outputs().collect::<Vec<_>>(), [Output::Line]);
    assert_eq!(c.heard(3, 0), [(5, 0)]);

    let c = &mut laptop();
    assert_eq!(
        opened(c).outputs().collect::<Vec<_>>(),
        [Output::Speaker, Output::Headphone]
    );
    assert_eq!(c.heard(0x14, 0), [(5, 0)]);
    assert_eq!(c.heard(0x21, 0), [(5, 0)]);
    // Not what is not wired, digital or an input.
    for n in [0x1a, 0x1e, 0x18, 0x19] {
        assert_eq!(c.parts[&n].pin_control, 0, "{n:x}");
    }
    // The microphone is not heard through the loudspeakers.
    assert_eq!(c.parts[&0x0c].in_gain[&1], 0x80);

    let c = &mut choosing();
    assert_eq!(opened(c).outputs().count(), 3);
    for n in [0x19, 0x1d, 0x1f] {
        assert_eq!(c.heard(n, 0), [(5, 0)], "{n:x}");
    }
}

#[test]
fn a_jack_in_use_silences_the_loudspeakers() {
    let c = &mut laptop();
    c.parts.get_mut(&0x21).unwrap().plugged = true;
    let mut codec = opened(c);
    assert_eq!((c.heard(0x14, 0).len(), c.heard(0x21, 0).len()), (0, 1));
    // Told when it changes.
    assert_eq!(c.parts[&0x21].unsolicited & 0x80, 0x80);
    assert_eq!(c.parts[&0x14].unsolicited, 0);
    assert_eq!(c.parts[&0x21].pin_control, PIN_OUT | PIN_HEADPHONE);
    let n = c.commands;
    assert_eq!(codec.sense(c), Ok(true));
    assert_eq!(
        c.commands,
        n + 1,
        "nothing changed: one question, no commands"
    );
    c.parts.get_mut(&0x21).unwrap().plugged = false;
    assert_eq!(codec.sense(c), Ok(false));
    assert_eq!((c.heard(0x14, 0).len(), c.heard(0x21, 0).len()), (1, 1));
    // The line output does it too; the headphone jack stays on.
    let c = &mut choosing();
    c.parts.get_mut(&0x1d).unwrap().plugged = true;
    opened(c);
    assert_eq!([0x19, 0x1d, 0x1f].map(|n| c.heard(n, 0).len()), [1, 1, 0]);
    // A jack whose switch is not wired says nothing.
    let c = &mut laptop();
    let j = c.parts.get_mut(&0x21).unwrap();
    (j.plugged, j.config) = (true, HEADPHONES | 1 << 8);
    opened(c);
    assert_eq!(c.heard(0x14, 0).len(), 1);
}

#[test]
fn long_lists_and_ranges_are_read() {
    let c = &mut choosing();
    c.long = true;
    opened(c);
    assert_eq!(c.heard(0x1f, 0), [(5, 0)]);
    // 2, 5 to 8, 3: the range is one entry with its top bit.
    struct List(u32, Vec<u32>);
    impl Link for List {
        fn send(&mut self, _: u8, _: u8, command: u32) -> Result<u32, Silent> {
            Ok(match command {
                0xf000e => self.0,
                c => self.1[(c & 0xff) as usize / if self.0 & 0x80 != 0 { 2 } else { 4 }],
            })
        }
    }
    let want = Ok(vec![2, 5, 6, 7, 8, 3]);
    assert_eq!(inputs(&mut List(4, vec![0x0388_0502]), 0, 0), want);
    assert_eq!(
        inputs(&mut List(0x84, vec![0x0005_0002, 0x0003_8008]), 0, 0),
        want
    );
    assert_eq!(
        inputs(&mut List(5, vec![0x0388_0502, 0x63]), 0, 0)
            .unwrap()
            .last(),
        Some(&0x63)
    );
    assert_eq!(inputs(&mut List(0, vec![]), 0, 0), Ok(vec![]));
    // Backwards, and far too long: no more nodes than there can be.
    assert_eq!(inputs(&mut List(2, vec![0x8209]), 0, 0), Ok(vec![9]));
    assert!(
        inputs(&mut List(0x7f, vec![0xff01_ff01; 32]), 0, 0)
            .unwrap()
            .len()
            <= 0x100
    );
}

#[test]
fn a_codec_without_outputs_is_passed_over() {
    let c = &mut qemu();
    c.parts.get_mut(&3).unwrap().config = UNUSED;
    assert!(Codec::read(c, 2).unwrap().is_none());
    // An output that leads nowhere, or round in circles.
    let c = &mut qemu();
    c.parts.get_mut(&3).unwrap().inputs = vec![9, 5, 4];
    assert!(Codec::read(c, 2).unwrap().is_none());
    let c = &mut Pretend::default();
    c.add(2, MIX, 0, &[3, 2, 4]);
    c.add(3, SEL, 0, &[2, 4]);
    c.pin(4, SPEAKER, pin::OUTPUT, 0, &[2, 3, 4]);
    assert!(Codec::read(c, 2).unwrap().is_none());
    assert!(Codec::read(&mut Pretend::default(), 2).unwrap().is_none());
}

#[test]
fn a_silent_codec_is_an_error() {
    let c = &mut laptop();
    opened(c);
    let all = c.commands;
    for n in 0..all {
        let c = &mut laptop();
        c.silent_after = Some(n);
        let r = Codec::read(c, 2).and_then(|x| x.expect("outputs").open(c, 5));
        assert_eq!(r, Err(Silent), "after {n} of {all}");
    }
}

#[test]
fn nonsense_does_not_hang_or_panic() {
    // Every answer is random.
    struct Noise(u64);
    impl Link for Noise {
        fn send(&mut self, _: u8, _: u8, _: u32) -> Result<u32, Silent> {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            Ok((self.0 >> 20) as u32)
        }
    }
    for seed in 1..40 {
        let l = &mut Noise(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        if let Ok(Some(mut c)) = Codec::read(l, 0) {
            c.open(l, 1).unwrap();
        }
    }
}
