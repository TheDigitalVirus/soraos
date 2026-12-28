//! Intel High Definition Audio: the sound controller of PCs (and of QEMU's `ich9-intel-hda`).
//!
//! The controller moves samples from memory to the codecs over a link and carries commands to
//! them; what a codec has inside is `sora_sound::hda`'s affair. Reading a codec takes a few
//! hundred commands, so all of it is done by a thread after boot, which then stays to follow the
//! headphone jack.
//!
//! One output stream plays [`PERIODS`] periods in a ring, with an interrupt after each: the
//! period that was played is filled with the next one from the mixer. Controllers whose codecs
//! have no analog output (the HDMI and DisplayPort sound of graphics cards) are left alone.
//!
//! Written from the specification (High Definition Audio, revision 1.0a). Not done: recording,
//! sound through HDMI and DisplayPort, the private set-up some laptops' codecs need.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::time::Duration;

use sora_abi::audio as abi;
use sora_sound::hda::{Codec, FORMAT, Link, Output, Silent};
use sora_sound::mix::{self, PERIODS};

use crate::arch::cpu;
use crate::drivers::audio::{self, SoundDevice};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::sync::{Mutex, SpinLock, WaitQueue};
use crate::time::Instant;
use crate::{debug, info, sched, warn};

/// Multimedia, HD Audio.
const CLASS: u32 = 0x04_03;

// Controller registers.
const GCAP: usize = 0x00;
const GCTL: usize = 0x08;
const STATESTS: usize = 0x0e;
const INTCTL: usize = 0x20;
const INTSTS: usize = 0x24;
const CORBLBASE: usize = 0x40;
const CORBUBASE: usize = 0x44;
const CORBWP: usize = 0x48;
const CORBRP: usize = 0x4a;
const CORBCTL: usize = 0x4c;
const CORBSIZE: usize = 0x4e;
const RIRBLBASE: usize = 0x50;
const RIRBUBASE: usize = 0x54;
const RIRBWP: usize = 0x58;
const RINTCNT: usize = 0x5a;
const RIRBCTL: usize = 0x5c;
const RIRBSTS: usize = 0x5d;
const RIRBSIZE: usize = 0x5e;
/// Stream descriptors: the first, and the size of one.
const STREAMS: usize = 0x80;
const STREAM: usize = 0x20;
const REGISTERS: usize = 0x2000;

// Stream descriptor registers.
const SD_CTL: usize = 0x00;
const SD_STS: usize = 0x03;
const SD_LPIB: usize = 0x04;
const SD_CBL: usize = 0x08;
const SD_LVI: usize = 0x0c;
const SD_FMT: usize = 0x12;
const SD_BDPL: usize = 0x18;
const SD_BDPU: usize = 0x1c;

const GCTL_RUN: u32 = 1 << 0;
/// Codecs may speak unasked (a jack changed).
const GCTL_UNSOLICITED: u32 = 1 << 8;
/// The addresses may have 64 bits.
const GCAP_64: u16 = 1 << 0;
const INT_ALL: u32 = 1 << 31;
const INT_CONTROLLER: u32 = 1 << 30;
const RING_RUN: u8 = 1 << 1;
const RIRB_INTERRUPT: u8 = 1 << 0;
const POINTER_RESET: u16 = 1 << 15;
const SD_RESET: u8 = 1 << 0;
const SD_RUN: u8 = 1 << 1;
const SD_INTERRUPT: u8 = 1 << 2;
/// A period was played; the other two are errors.
const SD_PLAYED: u8 = 1 << 2;
const SD_EVENTS: u8 = 7 << 2;

/// Number of the stream on the link.
const TAG: u8 = 1;
const PERIOD_BYTES: usize = abi::PERIOD as usize * abi::FRAME;
/// The buffer list follows the periods. Both must start at multiples of 128 bytes.
const LIST: usize = PERIODS * PERIOD_BYTES;
const _: () = assert!(PERIOD_BYTES.is_multiple_of(128));
/// Entries of the command and answer rings (the size every controller has).
const RING: u16 = 256;
/// Where the answers are in the rings' memory, after the commands.
const ANSWERS: usize = RING as usize * 4;
/// Longest a codec takes to answer.
const ANSWER: Duration = Duration::from_millis(200);

struct Rings {
    /// The next answer to read.
    read: u16,
    /// Answers to commands, not taken yet.
    answer: Option<u32>,
}

struct Controller {
    pci: &'static PciDevice,
    regs: MmioRegion,
    /// Commands (CORB), then answers (RIRB).
    rings: DmaBuf,
    state: SpinLock<Rings>,
    answered: WaitQueue,
    /// Offset of the output stream's registers, and its bit in the interrupt registers.
    sd: usize,
    bit: u32,
    /// The periods and the list of them.
    sound: DmaBuf,
    /// The next period to fill; `None` while stopped.
    next: SpinLock<Option<usize>>,
    codec: Mutex<Option<Codec>>,
    /// For [`SoundDevice::describe`].
    name: SpinLock<String>,
    outputs: AtomicU32,
    jack: AtomicBool,
    /// A codec spoke unasked.
    changed: AtomicBool,
    events: WaitQueue,
}

/// Waits, sleeping, for `done`.
fn until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        sched::sleep(Duration::from_micros(200));
    }
    true
}

impl Controller {
    /// Takes the answers that came in. IRQ-safe.
    fn drain(&self) {
        let mut st = self.state.lock();
        let written = self.regs.read16(RIRBWP) & (RING - 1);
        cpu::io_barrier();
        let mut spoke = false;
        while st.read != written {
            st.read = (st.read + 1) % RING;
            let at = ANSWERS + st.read as usize * 8;
            let (answer, from) = (self.rings.read::<u32>(at), self.rings.read::<u32>(at + 4));
            // Bit 4 of the second word: nobody asked.
            if from & 1 << 4 != 0 {
                spoke = true;
            } else {
                st.answer = Some(answer);
            }
        }
        let answered = st.answer.is_some();
        drop(st);
        if answered {
            self.answered.wake_all();
        }
        if spoke {
            self.changed.store(true, Ordering::Release);
            self.events.wake_all();
        }
    }

    fn fill(&self, period: usize) {
        audio::fill(|b| self.sound.write_bytes(period * PERIOD_BYTES, b));
    }

    /// A period (or more, if the interrupt was late) has been played.
    fn played(&self) {
        let mut next = self.next.lock();
        let Some(n) = next.as_mut() else { return };
        let at = self.regs.read32(self.sd + SD_LPIB) as usize / abi::FRAME;
        for _ in 0..mix::played(*n, at) {
            self.fill(*n);
            *n = (*n + 1) % PERIODS;
        }
    }

    fn reset_stream(&self) {
        let ctl = self.sd + SD_CTL;
        self.regs.write8(ctl, 0);
        until(Duration::from_millis(5), || {
            self.regs.read8(ctl) & SD_RUN == 0
        });
        self.regs.write8(ctl, SD_RESET);
        until(Duration::from_millis(5), || {
            self.regs.read8(ctl) & SD_RESET != 0
        });
        self.regs.write8(ctl, 0);
        until(Duration::from_millis(5), || {
            self.regs.read8(ctl) & SD_RESET == 0
        });
    }
}

/// The way commands go: one at a time, each with its answer.
struct Commands<'a>(&'a Controller);

impl Link for Commands<'_> {
    fn send(&mut self, codec: u8, node: u8, command: u32) -> Result<u32, Silent> {
        let c = self.0;
        c.state.lock().answer = None;
        let at = (c.regs.read16(CORBWP) + 1) % RING;
        let word = (codec as u32) << 28 | (node as u32) << 20 | command;
        c.rings.write::<u32>(at as usize * 4, word);
        cpu::io_barrier();
        c.regs.write16(CORBWP, at);
        let mut answer = None;
        let mut take = || {
            answer = c.state.lock().answer.take();
            answer.is_some()
        };
        if !c.answered.wait_timeout(&mut take, ANSWER) {
            // Not heard of, or only the interrupt lost?
            c.drain();
            take();
        }
        answer.ok_or(Silent)
    }
}

impl SoundDevice for Controller {
    fn describe(&self) -> abi::Device {
        let mut d = audio::device_info(
            abi::HDA,
            &self.name.lock(),
            self.outputs.load(Ordering::Relaxed),
        );
        d.jack = self.jack.load(Ordering::Relaxed) as u32;
        d
    }

    fn start(&self) -> Result<(), &'static str> {
        self.reset_stream();
        let (regs, sd) = (self.regs, self.sd);
        for p in 0..PERIODS {
            let pa = self.sound.pa(p * PERIOD_BYTES).as_u64();
            let at = LIST + 16 * p;
            self.sound.write::<u64>(at, pa);
            self.sound.write::<u32>(at + 8, PERIOD_BYTES as u32);
            // An interrupt when it has been played.
            self.sound.write::<u32>(at + 12, 1);
        }
        regs.write32(sd + SD_CBL, (PERIODS * PERIOD_BYTES) as u32);
        regs.write16(sd + SD_LVI, PERIODS as u16 - 1);
        regs.write16(sd + SD_FMT, FORMAT as u16);
        let list = self.sound.pa(LIST).as_u64();
        regs.write32(sd + SD_BDPL, list as u32);
        regs.write32(sd + SD_BDPU, (list >> 32) as u32);
        // The stream's number is in the third byte of the control register.
        regs.write8(sd + SD_CTL + 2, TAG << 4);
        regs.write8(sd + SD_STS, SD_EVENTS);
        {
            let mut next = self.next.lock();
            for p in 0..PERIODS {
                self.fill(p);
            }
            *next = Some(0);
        }
        cpu::io_barrier();
        regs.write8(sd + SD_CTL, SD_RUN | SD_INTERRUPT);
        Ok(())
    }

    fn stop(&self) {
        *self.next.lock() = None;
        let ctl = self.sd + SD_CTL;
        self.regs.write8(ctl, 0);
        if !until(Duration::from_millis(20), || {
            self.regs.read8(ctl) & SD_RUN == 0
        }) {
            warn!("hda: {}: the stream does not stop", self.pci.address);
        }
        self.regs.write8(self.sd + SD_STS, SD_EVENTS);
    }
}

fn interrupt(_intid: u32, ctx: usize) {
    // SAFETY: registered by `start` with a permanently leaked `Controller`.
    let c: &Controller = unsafe { &*(ctx as *const Controller) };
    let status = c.regs.read32(INTSTS);
    if status & INT_ALL == 0 || status == u32::MAX {
        // Another device on the same line, or the controller is gone.
        return;
    }
    if status & INT_CONTROLLER != 0 {
        // Both reasons it can have: an answer, too many answers.
        c.regs.write8(RIRBSTS, c.regs.read8(RIRBSTS));
        c.drain();
    }
    if status & c.bit != 0 {
        let sts = c.regs.read8(c.sd + SD_STS);
        c.regs.write8(c.sd + SD_STS, sts & SD_EVENTS);
        if sts & SD_PLAYED != 0 {
            c.played();
        }
    }
}

/// Resets the controller and sets up its rings. Returns it with the codecs that answered.
fn start(d: &'static PciDevice) -> Result<(&'static Controller, u16), &'static str> {
    d.enable().map_err(|_| "cannot be enabled")?;
    if d.ids.vendor == 0x8086 {
        // Traffic class 0, the one that is always there.
        const TCSEL: u16 = 0x44;
        let v = d.read32(TCSEL);
        if v & 7 != 0 {
            d.write32(TCSEL, v & !7);
        }
    }
    let size = d.bar(0).map_or(0, |b| b.size.min(REGISTERS as u64)) as usize;
    let regs = d
        .map_bar_range(0, 0, size)
        .map_err(|_| "BAR0 does not map")?;
    let cap = regs.read16(GCAP);
    let (inputs, outputs) = ((cap >> 8 & 15) as usize, (cap >> 12) as usize);
    let sd = STREAMS + STREAM * inputs;
    if outputs == 0 || sd + STREAM > size {
        return Err("it has no output stream");
    }
    let memory = |n| DmaBuf::new(n).ok_or("no memory");
    let (rings, sound) = (
        memory(ANSWERS + RING as usize * 8)?,
        memory(LIST + 16 * PERIODS)?,
    );
    let high = |b: &DmaBuf| b.pa(b.len()).as_u64() >> 32 != 0;
    if cap & GCAP_64 == 0 && (high(&rings) || high(&sound)) {
        return Err("it reaches only the first 4 GiB");
    }

    // Before the reset: some controllers say during it which codecs there are.
    regs.write16(STATESTS, 0x7fff);
    regs.write32(GCTL, 0);
    if !until(Duration::from_millis(100), || {
        regs.read32(GCTL) & GCTL_RUN == 0
    }) {
        return Err("it does not reset");
    }
    sched::sleep(Duration::from_millis(1));
    regs.write32(GCTL, GCTL_RUN);
    if !until(Duration::from_millis(100), || {
        regs.read32(GCTL) & GCTL_RUN != 0
    }) {
        return Err("it does not come out of reset");
    }
    // The codecs have 25 frames (521 us) to say that they are there; some take longer.
    let codecs = || regs.read16(STATESTS) & 0x7fff;
    sched::sleep(Duration::from_millis(1));
    until(Duration::from_millis(50), || codecs() != 0);
    let found = codecs();
    regs.write16(STATESTS, found);

    // The rings, stopped while they are set up.
    regs.write8(CORBCTL, 0);
    regs.write8(RIRBCTL, 0);
    until(Duration::from_millis(5), || {
        regs.read8(CORBCTL) & RING_RUN == 0 && regs.read8(RIRBCTL) & RING_RUN == 0
    });
    // 256 entries: the only size there is unless the controller lists others.
    for r in [CORBSIZE, RIRBSIZE] {
        regs.write8(r, regs.read8(r) & !3 | 2);
        if regs.read8(r) & 3 != 2 {
            return Err("its rings have not 256 entries");
        }
    }
    let (corb, rirb) = (rings.pa(0).as_u64(), rings.pa(ANSWERS).as_u64());
    regs.write32(CORBLBASE, corb as u32);
    regs.write32(CORBUBASE, (corb >> 32) as u32);
    regs.write32(RIRBLBASE, rirb as u32);
    regs.write32(RIRBUBASE, (rirb >> 32) as u32);
    regs.write16(CORBWP, 0);
    // Not every controller shows the reset bit while it is set: no error if it does not.
    regs.write16(CORBRP, POINTER_RESET);
    until(Duration::from_millis(2), || {
        regs.read16(CORBRP) & POINTER_RESET != 0
    });
    regs.write16(CORBRP, 0);
    until(Duration::from_millis(2), || {
        regs.read16(CORBRP) & POINTER_RESET == 0
    });
    regs.write16(RIRBWP, POINTER_RESET);
    regs.write16(RINTCNT, 1);

    let bit = 1u32 << inputs;
    let c: &'static Controller = Box::leak(Box::new(Controller {
        pci: d,
        regs,
        rings,
        state: SpinLock::new(Rings {
            read: 0,
            answer: None,
        }),
        answered: WaitQueue::new(),
        sd,
        bit,
        sound,
        next: SpinLock::new(None),
        codec: Mutex::new(None),
        name: SpinLock::new(String::new()),
        outputs: AtomicU32::new(0),
        jack: AtomicBool::new(false),
        changed: AtomicBool::new(false),
        events: WaitQueue::new(),
    }));
    d.hook_interrupt(interrupt, c as *const Controller as usize)
        .map_err(|_| "it has no interrupt")?;
    regs.write8(CORBCTL, RING_RUN);
    regs.write8(RIRBCTL, RING_RUN | RIRB_INTERRUPT);
    regs.write32(INTCTL, INT_ALL | INT_CONTROLLER | bit);
    Ok((c, found))
}

/// Turns off a controller that is not going to be used.
fn quiet(c: &Controller) {
    c.regs.write32(INTCTL, 0);
    c.regs.write8(CORBCTL, 0);
    c.regs.write8(RIRBCTL, 0);
    until(Duration::from_millis(5), || {
        c.regs.read8(RIRBCTL) & RING_RUN == 0
    });
    c.regs.write32(GCTL, 0);
    c.pci.disable_bus_master();
}

/// What a codec is called: its maker, and the number for those that sell by it.
fn name(id: u32) -> String {
    let maker = match id >> 16 {
        0x10ec => return format!("Realtek ALC{:x}", id & 0xffff),
        0x1af4 => "QEMU",
        0x8086 => "Intel",
        0x1002 => "AMD",
        0x1013 => "Cirrus Logic",
        0x111d | 0x8384 => "IDT",
        0x11d4 => "Analog Devices",
        0x1106 => "VIA",
        0x14f1 => "Conexant",
        0x15ad => "VMware",
        0x1102 => "Creative",
        0x19e5 => "Huawei",
        0x1d17 => "Zhaoxin",
        _ => return format!("HD Audio codec {:04x}:{:04x}", id >> 16, id & 0xffff),
    };
    format!("{maker} HD Audio")
}

fn bits(c: &Codec) -> u32 {
    c.outputs().fold(0, |b, o| {
        b | match o {
            Output::Line => abi::LINE,
            Output::Speaker => abi::SPEAKER,
            Output::Headphone => abi::HEADPHONES,
        }
    })
}

/// Reads the codecs of controller `d` and offers its outputs. Returns it if they are used.
fn bring_up(d: &'static PciDevice) -> Option<&'static Controller> {
    let t0 = Instant::now();
    let (c, found) = match start(d) {
        Ok(x) => x,
        Err(why) => {
            warn!("hda: {}: {}", d.address, why);
            return None;
        }
    };
    for a in (0..15u8).filter(|a| found >> a & 1 != 0) {
        let link = &mut Commands(c);
        let codec = Codec::read(link, a).and_then(|x| match x {
            Some(mut x) => {
                x.open(link, TAG)?;
                let used = x.sense(link)?;
                Ok(Some((x, used)))
            }
            None => Ok(None),
        });
        match codec {
            Ok(Some((x, used))) => {
                let what: Vec<&str> = x
                    .outputs()
                    .map(|o| match o {
                        Output::Line => "line out",
                        Output::Speaker => "loudspeaker",
                        Output::Headphone => "headphones",
                    })
                    .collect();
                info!(
                    "hda: {}: codec {} is {} ({:08x}): {}, in {} ms",
                    d.address,
                    a,
                    name(x.id),
                    x.id,
                    what.join(", "),
                    t0.elapsed().as_millis()
                );
                *c.name.lock() = name(x.id);
                c.outputs.store(bits(&x), Ordering::Relaxed);
                c.jack.store(used, Ordering::Relaxed);
                *c.codec.lock() = Some(x);
                c.regs.write32(GCTL, c.regs.read32(GCTL) | GCTL_UNSOLICITED);
                audio::register(c);
                return Some(c);
            }
            Ok(None) => debug!("hda: {}: codec {} has no analog output", d.address, a),
            Err(Silent) => warn!("hda: {}: codec {} does not answer", d.address, a),
        }
    }
    if found == 0 {
        info!("hda: {}: no codec", d.address);
    }
    quiet(c);
    None
}

/// Follows the jacks: what is plugged in silences the loudspeakers.
fn follow(c: &'static Controller) {
    loop {
        c.events.wait_until(|| c.changed.load(Ordering::Acquire));
        // A plug makes contact several times on its way in.
        sched::sleep(Duration::from_millis(150));
        c.changed.store(false, Ordering::Release);
        let mut codec = c.codec.lock();
        let Some(codec) = codec.as_mut() else { return };
        match codec.sense(&mut Commands(c)) {
            Ok(used) => {
                if c.jack.swap(used, Ordering::Relaxed) != used {
                    info!(
                        "hda: a jack is {}",
                        if used { "in use" } else { "free again" }
                    );
                }
            }
            Err(Silent) => warn!("hda: {}: the codec does not answer", c.pci.address),
        }
    }
}

/// Starts the thread that looks at the sound controllers, if there are any.
pub fn init() {
    fn mine() -> impl Iterator<Item = &'static PciDevice> {
        pci::devices().iter().filter(|d| d.class.0 >> 8 == CLASS)
    }
    if mine().next().is_none() {
        return;
    }
    audio::looking();
    let run = || {
        let mut used = None;
        for d in mine() {
            if used.is_none() && d.claim("hda").is_ok() {
                used = bring_up(d);
            }
        }
        audio::looked();
        if let Some(c) = used {
            follow(c);
        }
    };
    if sched::spawn("hda", run).is_err() {
        warn!("hda: no thread");
        audio::looked();
    }
}
