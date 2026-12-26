//! Intel High Definition Audio codecs: the chip behind a PC's speakers and jacks describes
//! itself as a graph of small parts (converters, mixers, selectors, pins). This finds, for each
//! loudspeaker, headphone and line output, a way from a digital-to-analog converter to it, and
//! says which commands open that way at the volume the maker calls 0 dB. The volume itself is the
//! mixer's ([`crate::mix`]), so every codec sounds the same.
//!
//! Written from the specification (High Definition Audio, revision 1.0a, chapter 7). What it
//! cannot know is what a maker left out of the graph: some laptops need a private command before
//! their amplifier sounds.

use alloc::vec;
use alloc::vec::Vec;

/// The controller's side: sends a command to a codec and waits for the answer.
pub trait Link {
    /// `command` has 20 bits: the verb with its payload.
    fn send(&mut self, codec: u8, node: u8, command: u32) -> Result<u32, Silent>;
}

/// The codec does not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Silent;

/// Verbs with 12 bits, shifted over their 8-bit payload.
mod verb {
    pub const GET_PARAMETER: u32 = 0xf00 << 8;
    pub const GET_CONNECTIONS: u32 = 0xf02 << 8;
    pub const GET_PIN_SENSE: u32 = 0xf09 << 8;
    pub const GET_EAPD: u32 = 0xf0c << 8;
    pub const GET_CONFIG: u32 = 0xf1c << 8;
    pub const SET_CONNECTION: u32 = 0x701 << 8;
    pub const SET_POWER: u32 = 0x705 << 8;
    pub const SET_STREAM: u32 = 0x706 << 8;
    pub const SET_PIN: u32 = 0x707 << 8;
    pub const SET_UNSOLICITED: u32 = 0x708 << 8;
    pub const PIN_SENSE: u32 = 0x709 << 8;
    pub const SET_EAPD: u32 = 0x70c << 8;
    // With 4 bits, over a 16-bit payload.
    pub const SET_FORMAT: u32 = 0x2 << 16;
    pub const SET_AMP: u32 = 0x3 << 16;
}

mod parameter {
    pub const VENDOR: u32 = 0x00;
    pub const NODES: u32 = 0x04;
    pub const FUNCTION: u32 = 0x05;
    pub const WIDGET: u32 = 0x09;
    pub const PIN: u32 = 0x0c;
    pub const AMP_IN: u32 = 0x0d;
    pub const CONNECTIONS: u32 = 0x0e;
    pub const AMP_OUT: u32 = 0x12;
}

/// Widget capabilities.
mod cap {
    pub const AMP_IN: u32 = 1 << 1;
    pub const AMP_OUT: u32 = 1 << 2;
    pub const AMP_OWN: u32 = 1 << 3;
    pub const UNSOLICITED: u32 = 1 << 7;
    pub const CONNECTIONS: u32 = 1 << 8;
    pub const DIGITAL: u32 = 1 << 9;
    pub const POWER: u32 = 1 << 10;
}

/// Pin capabilities.
mod pin {
    pub const TRIGGER: u32 = 1 << 1;
    pub const PRESENCE: u32 = 1 << 2;
    pub const HEADPHONE: u32 = 1 << 3;
    pub const OUTPUT: u32 = 1 << 4;
    pub const EAPD: u32 = 1 << 16;
}

/// Pin control: the headphone amplifier, the output.
const PIN_HEADPHONE: u32 = 0x80;
const PIN_OUT: u32 = 0x40;
/// Two channels of 16 bits, 48 000 a second.
pub const FORMAT: u32 = 0x0011;
/// Longest way from a pin to a converter looked at.
const FAR: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Converter,
    Mixer,
    Selector,
    Pin,
    Other,
}

#[derive(Debug)]
struct Widget {
    node: u8,
    kind: Kind,
    caps: u32,
    /// Where its sound comes from.
    inputs: Vec<u8>,
    amp_in: u32,
    amp_out: u32,
    pin: u32,
    config: u32,
}

/// What an output is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The line output, for loudspeakers with their own amplifier.
    Line,
    /// Built-in loudspeakers.
    Speaker,
    /// The headphone jack.
    Headphone,
}

/// A way to a pin: from it to the converter, each part with the input it takes.
#[derive(Debug)]
struct Route {
    output: Output,
    /// It can say whether something is plugged in.
    senses: bool,
    parts: Vec<(usize, usize)>,
}

/// A codec with something to hear.
#[derive(Debug)]
pub struct Codec {
    address: u8,
    /// Vendor and device.
    pub id: u32,
    function: u8,
    widgets: Vec<Widget>,
    routes: Vec<Route>,
    /// The loudspeakers are silent because a jack is in use.
    quiet: Option<bool>,
}

fn get(link: &mut impl Link, codec: u8, node: u8, what: u32) -> Result<u32, Silent> {
    link.send(codec, node, verb::GET_PARAMETER | what)
}

/// First and count of the nodes under `node`.
fn children(link: &mut impl Link, codec: u8, node: u8) -> Result<core::ops::Range<u32>, Silent> {
    let v = get(link, codec, node, parameter::NODES)?;
    let (first, n) = (v >> 16 & 0xff, v & 0xff);
    Ok(first..(first + n).min(0x100))
}

impl Widget {
    fn read(link: &mut impl Link, codec: u8, node: u8, amps: (u32, u32)) -> Result<Widget, Silent> {
        let caps = get(link, codec, node, parameter::WIDGET)?;
        let kind = match caps >> 20 & 15 {
            0 => Kind::Converter,
            2 => Kind::Mixer,
            3 => Kind::Selector,
            4 => Kind::Pin,
            _ => Kind::Other,
        };
        let mut w = Widget {
            node,
            kind,
            caps,
            inputs: Vec::new(),
            amp_in: amps.0,
            amp_out: amps.1,
            pin: 0,
            config: 0,
        };
        if kind == Kind::Other {
            return Ok(w);
        }
        if caps & cap::AMP_OWN != 0 {
            w.amp_in = get(link, codec, node, parameter::AMP_IN)?;
            w.amp_out = get(link, codec, node, parameter::AMP_OUT)?;
        }
        if caps & cap::CONNECTIONS != 0 {
            w.inputs = inputs(link, codec, node)?;
        }
        if kind == Kind::Pin {
            w.pin = get(link, codec, node, parameter::PIN)?;
            w.config = link.send(codec, node, verb::GET_CONFIG)?;
        }
        Ok(w)
    }

    /// The output a pin is wired to, if any.
    fn output(&self) -> Option<Output> {
        // Nothing is connected to it.
        const NOTHING: u32 = 1;
        if self.kind != Kind::Pin || self.pin & pin::OUTPUT == 0 || self.config >> 30 == NOTHING {
            return None;
        }
        match self.config >> 20 & 15 {
            0 => Some(Output::Line),
            1 => Some(Output::Speaker),
            2 => Some(Output::Headphone),
            _ => None,
        }
    }

    fn analog(&self) -> bool {
        self.caps & cap::DIGITAL == 0
    }
}

/// A node's connection list, ranges spelled out.
fn inputs(link: &mut impl Link, codec: u8, node: u8) -> Result<Vec<u8>, Silent> {
    let v = get(link, codec, node, parameter::CONNECTIONS)?;
    let (n, long) = (v & 0x7f, v & 0x80 != 0);
    let (per, bits) = if long { (2, 16) } else { (4, 8) };
    let mut out = Vec::new();
    let mut last = 0u32;
    for i in (0..n).step_by(per as usize) {
        let word = link.send(codec, node, verb::GET_CONNECTIONS | i)?;
        for k in 0..per.min(n - i) {
            let e = word >> (bits * k) & ((1 << bits) - 1);
            let top = 1 << (bits - 1);
            let id = e & (top - 1);
            // The top bit: every node from the last one to this.
            let from = if e & top != 0 { last + 1 } else { id };
            out.extend(
                (from..=id)
                    .take(0x100 - out.len().min(0x100))
                    .map(|x| x as u8),
            );
            last = id;
        }
    }
    Ok(out)
}

impl Codec {
    /// Reads the codec at `address` and finds its outputs. `None`: it has none that can be used
    /// (a modem, a digital output only).
    pub fn read(link: &mut impl Link, address: u8) -> Result<Option<Codec>, Silent> {
        let id = get(link, address, 0, parameter::VENDOR)?;
        for f in children(link, address, 0)? {
            let f = f as u8;
            const AUDIO: u32 = 1;
            if get(link, address, f, parameter::FUNCTION)? & 0xff != AUDIO {
                continue;
            }
            link.send(address, f, verb::SET_POWER)?;
            let amps = (
                get(link, address, f, parameter::AMP_IN)?,
                get(link, address, f, parameter::AMP_OUT)?,
            );
            let mut widgets = Vec::new();
            for n in children(link, address, f)? {
                widgets.push(Widget::read(link, address, n as u8, amps)?);
            }
            let routes = routes(&widgets);
            if !routes.is_empty() {
                return Ok(Some(Codec {
                    address,
                    id,
                    function: f,
                    widgets,
                    routes,
                    quiet: None,
                }));
            }
        }
        Ok(None)
    }

    /// The outputs found.
    pub fn outputs(&self) -> impl Iterator<Item = Output> + '_ {
        self.routes.iter().map(|r| r.output)
    }

    /// Opens every way and has the converters play stream `tag` (1..=15).
    pub fn open(&mut self, link: &mut impl Link, tag: u8) -> Result<(), Silent> {
        let a = self.address;
        link.send(a, self.function, verb::SET_POWER)?;
        for r in &self.routes {
            // From the converter to the pin, so nothing is heard before all is set.
            for &(i, input) in r.parts.iter().rev() {
                let w = &self.widgets[i];
                if w.caps & cap::POWER != 0 {
                    link.send(a, w.node, verb::SET_POWER)?;
                }
                match w.kind {
                    Kind::Converter => {
                        link.send(a, w.node, verb::SET_FORMAT | FORMAT)?;
                        link.send(a, w.node, verb::SET_STREAM | ((tag & 15) as u32) << 4)?;
                    }
                    Kind::Mixer if w.caps & cap::AMP_IN != 0 => {
                        // Only the way chosen: the others are inputs heard through (a microphone).
                        for k in 0..w.inputs.len().min(16) {
                            link.send(a, w.node, amp(w.amp_in, false, k, k == input))?;
                        }
                    }
                    Kind::Selector if w.caps & cap::AMP_IN != 0 => {
                        link.send(a, w.node, amp(w.amp_in, false, input, true))?;
                    }
                    _ => {}
                }
                if matches!(w.kind, Kind::Selector | Kind::Pin) && w.inputs.len() > 1 {
                    link.send(a, w.node, verb::SET_CONNECTION | input as u32)?;
                }
                if w.caps & cap::AMP_OUT != 0 {
                    link.send(a, w.node, amp(w.amp_out, true, 0, true))?;
                }
            }
            let p = &self.widgets[r.parts[0].0];
            if p.pin & pin::EAPD != 0 {
                // The external amplifier's power.
                let v = link.send(a, p.node, verb::GET_EAPD)?;
                link.send(a, p.node, verb::SET_EAPD | (v & 0xff) | 2)?;
            }
            if r.senses && p.caps & cap::UNSOLICITED != 0 {
                link.send(a, p.node, verb::SET_UNSOLICITED | 0x80 | 1)?;
            }
        }
        self.quiet = None;
        self.sense(link)?;
        Ok(())
    }

    /// Looks at the jacks: with something in one, the loudspeakers are silent. To be called when
    /// the codec says that something changed. Returns whether a jack is in use.
    pub fn sense(&mut self, link: &mut impl Link) -> Result<bool, Silent> {
        let mut used = false;
        for r in self.routes.iter().filter(|r| r.senses) {
            let p = &self.widgets[r.parts[0].0];
            if p.pin & pin::TRIGGER != 0 {
                link.send(self.address, p.node, verb::PIN_SENSE)?;
            }
            used |= link.send(self.address, p.node, verb::GET_PIN_SENSE)? >> 31 != 0;
        }
        if self.quiet != Some(used) {
            for r in &self.routes {
                let p = &self.widgets[r.parts[0].0];
                let mut v = PIN_OUT;
                if r.output != Output::Speaker && p.pin & pin::HEADPHONE != 0 {
                    v |= PIN_HEADPHONE;
                }
                if used && r.output == Output::Speaker {
                    v = 0;
                }
                link.send(self.address, p.node, verb::SET_PIN | v)?;
            }
            self.quiet = Some(used);
        }
        Ok(used)
    }
}

/// The command that sets an amplifier (its output's, or its input `index`'s) to 0 dB, or closes
/// it.
fn amp(caps: u32, output: bool, index: usize, open: bool) -> u32 {
    const BOTH: u32 = 0x3000;
    let side = if output { 0x8000 } else { 0x4000 };
    let (zero, most, mutes) = (caps & 0x7f, caps >> 8 & 0x7f, caps >> 31 != 0);
    let gain = if open {
        zero.min(most)
    } else if mutes {
        0x80
    } else {
        0
    };
    verb::SET_AMP | side | BOTH | (index as u32 & 15) << 8 | gain
}

fn routes(widgets: &[Widget]) -> Vec<Route> {
    let mut out = Vec::new();
    for (i, w) in widgets.iter().enumerate() {
        let Some(output) = w.output().filter(|_| w.analog()) else {
            continue;
        };
        let Some(parts) = way(widgets, i) else {
            continue;
        };
        // The configuration can say that the jack's switch is not wired.
        let unwired = w.config >> 8 & 1 != 0;
        out.push(Route {
            output,
            senses: output != Output::Speaker && w.pin & pin::PRESENCE != 0 && !unwired,
            parts,
        });
    }
    out
}

/// The shortest way from widget `from` to an analog converter.
fn way(widgets: &[Widget], from: usize) -> Option<Vec<(usize, usize)>> {
    let mut seen = vec![false; widgets.len()];
    seen[from] = true;
    let mut ways = vec![vec![(from, 0)]];
    for _ in 0..FAR {
        let mut next = Vec::new();
        for w in ways {
            let (at, _) = w[w.len() - 1];
            for (k, &node) in widgets[at].inputs.iter().enumerate() {
                let Some(i) = widgets.iter().position(|x| x.node == node) else {
                    continue;
                };
                if core::mem::replace(&mut seen[i], true) || !widgets[i].analog() {
                    continue;
                }
                let mut longer = w.clone();
                longer[w.len() - 1].1 = k;
                longer.push((i, 0));
                match widgets[i].kind {
                    Kind::Converter => return Some(longer),
                    Kind::Mixer | Kind::Selector => next.push(longer),
                    Kind::Pin | Kind::Other => {}
                }
            }
        }
        ways = next;
    }
    None
}

#[cfg(test)]
mod tests;
