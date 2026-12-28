//! The xHCI controller (USB 3 and 2), and the devices on its root ports.
//!
//! Devices are found at boot, by one thread: root ports first, then the ports of the hubs.
//! Afterwards the interrupt handler turns each report of a keyboard or mouse into events and
//! gives the buffer back to the controller; a thread per controller repeats a held key, as a
//! USB keyboard does not do that itself. Disks move data with [`Controller::bulk`], one
//! transfer at a time on an endpoint, into the caller's memory. Commands and control
//! transfers, which a disk needs to get out of an error, go one at a time.
//!
//! The memory of the controller's own structures stays with it for good. What it is given of
//! a slot is taken back only once the slot is disabled, and a caller's buffer only once the
//! transfer has ended or the slot is disabled, so nothing here can let it write into memory
//! that was reused.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::time::Duration;

use super::desc::{self, Boot, HidInterface};
use super::hid;
use super::hub::{self, Location};
use super::msc;
use super::net;
use super::ring::{self, RING_TRBS, Ring, Trb};
use super::stream::Stream;
use super::wifi;
use crate::arch::cpu;
use crate::drivers::input::{self, DeviceKind, InputDeviceInfo, InputEvent};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::{PAGE_SIZE, mmio::MmioRegion};
use crate::sync::{Mutex, SpinLock, WaitQueue};
use crate::time::{self, Instant};
use crate::{info, platform, sched, warn};

/// Serial bus, USB, xHCI.
pub const CLASS: u32 = 0x0c_03_30;

// Capability registers.
const CAPLENGTH: usize = 0x00;
const HCSPARAMS1: usize = 0x04;
const HCSPARAMS2: usize = 0x08;
const HCCPARAMS1: usize = 0x10;
const DBOFF: usize = 0x14;
const RTSOFF: usize = 0x18;
const HCC_AC64: u32 = 1;
const HCC_CSZ: u32 = 1 << 2;
const HCC_PPC: u32 = 1 << 3;

// Operational registers.
const USBCMD: usize = 0x00;
const USBSTS: usize = 0x04;
const PAGESIZE: usize = 0x08;
const CRCR: usize = 0x18;
const DCBAAP: usize = 0x30;
const CONFIG: usize = 0x38;
const PORTSC: usize = 0x400;
const CMD_RS: u32 = 1;
const CMD_HCRST: u32 = 1 << 1;
const CMD_INTE: u32 = 1 << 2;
const STS_HCH: u32 = 1;
const STS_EINT: u32 = 1 << 3;
const STS_CNR: u32 = 1 << 11;

// Port status and control.
const PORT_CCS: u32 = 1;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_PP: u32 = 1 << 9;
const PORT_PRC: u32 = 1 << 21;
/// Bits that act when 1 is written (the change bits, and "disable the port"): never written
/// back as read.
const PORT_RW1C: u32 = 0x00fe_0000 | PORT_PED;

// Interrupter 0, in the runtime registers.
const IMAN: usize = 0x20;
const ERSTSZ: usize = 0x28;
const ERSTBA: usize = 0x30;
const ERDP: usize = 0x38;
const IMAN_IP: u32 = 1;
const IMAN_IE: u32 = 1 << 1;
/// "Event handler busy", cleared by writing 1.
const ERDP_EHB: u64 = 1 << 3;

// TRB types: commands, then events.
const ENABLE_SLOT: u32 = 9;
const DISABLE_SLOT: u32 = 10;
const ADDRESS_DEVICE: u32 = 11;
const CONFIGURE_ENDPOINT: u32 = 12;
const EVALUATE_CONTEXT: u32 = 13;
const RESET_ENDPOINT: u32 = 14;
const SET_DEQUEUE: u32 = 16;
#[cfg(feature = "selftest")]
const NO_OP: u32 = 23;
const TRANSFER_EVENT: u32 = 32;
const COMMAND_EVENT: u32 = 33;

// Completion codes.
pub(super) const SUCCESS: u32 = 1;
/// A transfer the device refused: its endpoint is halted.
pub(super) const STALLED: u32 = 6;
pub(super) const SHORT_PACKET: u32 = 13;

/// A transfer TRB cannot cross a multiple of this.
const TRB_BOUNDARY: u64 = 64 * 1024;
/// TRBs of one bulk transfer, at most.
const MAX_TD: usize = 24;

/// The legacy support extended capability.
const CAP_LEGACY: u32 = 1;
const BIOS_OWNED: u32 = 1 << 16;
const OS_OWNED: u32 = 1 << 24;

/// Device slots enabled, at most.
const MAX_SLOTS: u32 = 32;
/// Reports queued on an endpoint.
const QUEUED: usize = 8;
/// Space, and the most bytes, of one report.
const REPORT: usize = 64;
/// Most of a configuration descriptor that is read.
const MAX_CONFIG: usize = PAGE_SIZE;

/// A command or control transfer that takes longer is taken for lost.
const TIMEOUT: Duration = Duration::from_secs(5);
/// A disk may take this long over a transfer.
const BULK_TIMEOUT: Duration = Duration::from_secs(30);
/// After power-on or reset, how long devices have to show on the ports.
const DEBOUNCE: Duration = Duration::from_millis(100);
/// Auto-repeat of a held key: after this long, then this often (about 30 a second).
const REPEAT_DELAY: Duration = Duration::from_millis(500);
const REPEAT_PERIOD: Duration = Duration::from_millis(33);

/// `BUS_USB` in evdev device ids.
const BUS_USB: u16 = 3;

/// Polls `cond` until it holds, or `timeout` passes.
fn wait_for(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sched::sleep(Duration::from_millis(1));
    }
}

fn write64(regs: MmioRegion, off: usize, v: u64) {
    regs.write32(off, v as u32);
    regs.write32(off + 4, (v >> 32) as u32);
}

/// What the enumerating thread waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Nothing,
    /// The command whose TRB is here.
    Command(u64),
    /// A transfer on the default endpoint of this slot.
    Control(u8),
}

enum Decoder {
    Keyboard(hid::Keyboard),
    Mouse(hid::Mouse),
}

/// The interrupt IN endpoint of a keyboard or mouse.
struct Endpoint {
    slot: u8,
    dci: u8,
    ring: Ring,
    /// `QUEUED` buffers of `REPORT` bytes.
    reports: DmaBuf,
    /// Bytes asked for each time.
    len: usize,
    /// The queued TRBs (bus address) with their buffers, oldest first.
    queued: VecDeque<(u64, usize)>,
    /// The input device.
    id: u8,
    decoder: Decoder,
    /// When the held key repeats next.
    repeat_at: Option<Instant>,
    /// After a transfer error: nothing more is queued.
    stopped: bool,
}

impl Endpoint {
    fn queue(&mut self, buffer: usize) {
        let t = Trb::new(
            ring::NORMAL,
            self.reports.pa(REPORT * buffer).as_u64(),
            self.len as u32,
            ring::ISP | ring::IOC,
        );
        let at = self.ring.push(t);
        self.queued.push_back((at, buffer));
    }

    fn publish(&self, events: &hid::Events) {
        let kind = match self.decoder {
            Decoder::Keyboard(_) => DeviceKind::Keyboard,
            Decoder::Mouse(_) => DeviceKind::Mouse,
        };
        let now = time::now_ns();
        let mut batch = [InputEvent::default(); hid::MAX_EVENTS];
        let list = events.as_slice();
        for (out, &(ev_type, code, value)) in batch.iter_mut().zip(list) {
            *out = InputEvent {
                time_ns: now,
                device: self.id,
                kind: kind as u8,
                ev_type,
                code,
                _reserved: 0,
                value,
                raw: value,
            };
        }
        input::publish(&batch[..list.len()]);
    }

    /// A transfer ended: decodes the report, publishes what changed and queues the buffer
    /// again. Returns whether there is a buffer to tell the controller about.
    fn complete(&mut self, e: Trb) -> bool {
        if self.stopped || self.queued.front().is_none_or(|q| q.0 != e.param) {
            return false;
        }
        let Some((_, buffer)) = self.queued.pop_front() else {
            return false;
        };
        if e.code() != SUCCESS && e.code() != SHORT_PACKET {
            // Unplugged, most likely. No key may stay down.
            warn!(
                "usb: slot {}: endpoint {} stopped (code {})",
                self.slot,
                self.dci,
                e.code()
            );
            self.stopped = true;
            let released = match &mut self.decoder {
                Decoder::Keyboard(k) => k.report(&[0; 8]),
                Decoder::Mouse(m) => m.report(&[0; 3]),
            };
            self.publish(&released);
            self.repeat_at = None;
            return false;
        }
        let mut report = [0u8; REPORT];
        let n = self.len.saturating_sub(e.residue());
        cpu::io_barrier();
        self.reports.read_bytes(REPORT * buffer, &mut report[..n]);
        let events = match &mut self.decoder {
            Decoder::Keyboard(k) => {
                let before = k.repeating();
                let events = k.report(&report[..n]);
                if k.repeating() != before {
                    self.repeat_at = k.repeating().map(|_| Instant::now() + REPEAT_DELAY);
                }
                events
            }
            Decoder::Mouse(m) => m.report(&report[..n]),
        };
        self.publish(&events);
        self.queue(buffer);
        true
    }
}

/// A bulk endpoint of a disk.
struct Pipe {
    slot: u8,
    dci: u8,
    ring: Ring,
    max_packet: usize,
    /// The TRBs (bus addresses) of the transfer under way.
    waiting: Vec<u64>,
    completion: Option<Trb>,
}

struct State {
    commands: Ring,
    /// The next event, and the cycle bit that marks it written.
    event: usize,
    cycle: bool,
    wanted: Wanted,
    completion: Option<Trb>,
    endpoints: Vec<Endpoint>,
    pipes: Vec<Pipe>,
    /// The endpoints of network adapters: several transfers under way on each.
    streams: Vec<Stream>,
    /// The slots that are enabled, a bit each.
    slots: u64,
    /// Keyboards and mice, and disks, found behind a hub.
    #[cfg(feature = "selftest")]
    behind_hubs: (u32, u32),
}

pub(super) struct Controller {
    pci: &'static PciDevice,
    op: MmioRegion,
    rt: MmioRegion,
    doorbells: MmioRegion,
    /// Bytes of one context.
    context: usize,
    ports: usize,
    /// The device context base address array.
    dcbaa: DmaBuf,
    /// The event ring, and the table that says where it is.
    events: DmaBuf,
    erst: DmaBuf,
    /// Scratchpad pages and their array: the controller's own.
    scratch: Vec<DmaBuf>,
    /// The data of control transfers, during enumeration.
    data: DmaBuf,
    state: SpinLock<State>,
    /// Held for one command or control transfer at a time.
    admin: Mutex<()>,
    done: WaitQueue,
    /// Counts changes of which keys repeat, for the thread that repeats them.
    repeats: AtomicU64,
    repeat_wq: WaitQueue,
    dead: AtomicBool,
    /// Interrupts taken: a controller whose interrupts do not arrive shows here.
    interrupts: AtomicU64,
}

/// A device with a slot: where it is, its default endpoint and its contexts.
pub(super) struct Device {
    pub(super) slot: u8,
    location: Location,
    speed: u32,
    ep0: &'static mut Ring,
    input: &'static DmaBuf,
    output: &'static DmaBuf,
}

impl Device {
    /// "on port 6", or "on port 6, hub port 2.1".
    pub(super) fn place(&self) -> String {
        place(&self.location)
    }
}

fn place(at: &Location) -> String {
    let mut s = format!("on port {}", at.root);
    for tier in 0..at.tiers {
        let sep = if tier == 0 { ", hub port " } else { "." };
        s += &format!("{sep}{}", at.route >> (4 * tier) & 0xf);
    }
    s
}

/// A port with a device on it, still to be looked at.
enum Port {
    /// Root port, from 0.
    Root(usize),
    /// Port (from 1) of the hub of this index.
    Below(usize, u8),
}

/// What enumeration found in a slot.
enum Found {
    /// Something with a driver.
    Driven,
    /// A hub, and its ports with a device.
    Hub(Device, Vec<u8>),
    Nothing,
}

/// An interrupt endpoint's `bInterval` as the controller wants it: a power of two of 125 us.
fn interval(speed: u32, b_interval: u8) -> u32 {
    match speed {
        1 | 2 => (u32::from(b_interval.max(1)) * 8).ilog2().clamp(3, 10),
        _ => u32::from(b_interval.clamp(1, 16) - 1),
    }
}

fn leak_page() -> Result<&'static DmaBuf, &'static str> {
    Ok(Box::leak(Box::new(
        DmaBuf::new(PAGE_SIZE).ok_or("no memory")?,
    )))
}

impl Controller {
    fn ring_doorbell(&self, slot: u8, target: u8) {
        cpu::io_barrier();
        self.doorbells
            .write32(4 * usize::from(slot), u32::from(target));
    }

    /// Takes the events the controller has written (IRQ-safe).
    fn take_events(&self) {
        let (mut wake, mut rescheduled, mut network) = (false, false, false);
        {
            let mut s = self.state.lock();
            let mut taken = 0;
            while taken < RING_TRBS
                && let Some(e) = Trb::read(&self.events, s.event, s.cycle)
            {
                taken += 1;
                s.event += 1;
                if s.event == RING_TRBS {
                    s.event = 0;
                    s.cycle = !s.cycle;
                }
                match e.kind() {
                    COMMAND_EVENT if s.wanted == Wanted::Command(e.param) => {
                        s.completion = Some(e);
                        s.wanted = Wanted::Nothing;
                        wake = true;
                    }
                    TRANSFER_EVENT if e.endpoint() == 1 => {
                        if s.wanted == Wanted::Control(e.slot()) {
                            s.completion = Some(e);
                            s.wanted = Wanted::Nothing;
                            wake = true;
                        }
                    }
                    TRANSFER_EVENT => {
                        let of = |slot, dci| slot == e.slot() && dci == e.endpoint();
                        if let Some(p) = s.endpoints.iter_mut().find(|p| of(p.slot, p.dci)) {
                            let at = p.repeat_at;
                            if p.complete(e) {
                                self.ring_doorbell(p.slot, p.dci);
                            }
                            rescheduled |= p.repeat_at != at;
                        } else if let Some(p) = s.pipes.iter_mut().find(|p| of(p.slot, p.dci))
                            // The first event of the transfer under way ends it.
                            && p.waiting.contains(&e.param)
                        {
                            p.completion = Some(e);
                            p.waiting.clear();
                            wake = true;
                        } else if let Some(st) = s.streams.iter_mut().find(|p| of(p.slot, p.dci)) {
                            let news = st.complete(e);
                            network |= news;
                            // Who waits for a stream sleeps where commands do.
                            wake |= news;
                        }
                    }
                    // Port status changes: devices are found at boot only.
                    _ => {}
                }
            }
            // Where the driver is now; this also lets the next interrupt come.
            let at = self.events.pa(16 * s.event).as_u64();
            write64(self.rt, ERDP, at | ERDP_EHB);
        }
        if wake {
            self.done.wake_all();
        }
        if network {
            crate::drivers::net::wake();
        }
        if rescheduled {
            self.repeats.fetch_add(1, Ordering::Release);
            self.repeat_wq.wake_all();
        }
    }

    /// Sleeps until the event that [`State::wanted`] names has come.
    fn wait_completion(&self) -> Result<Trb, &'static str> {
        let ended = || self.state.lock().completion.is_some();
        if !self.done.wait_timeout(ended, TIMEOUT) {
            // Lost interrupt, or lost command?
            self.take_events();
        }
        let mut s = self.state.lock();
        s.wanted = Wanted::Nothing;
        s.completion.take().ok_or("timed out")
    }

    /// Runs a command; returns its completion event.
    fn command(&self, t: Trb) -> Result<Trb, &'static str> {
        if self.dead.load(Ordering::Acquire) {
            return Err("the controller is out of service");
        }
        let _turn = self.admin.lock();
        {
            let mut s = self.state.lock();
            let at = s.commands.push(t);
            s.wanted = Wanted::Command(at);
            s.completion = None;
        }
        self.ring_doorbell(0, 0);
        match self.wait_completion() {
            Ok(e) if e.code() == SUCCESS => Ok(e),
            Ok(e) => {
                warn!("xhci: command {} refused (code {})", t.kind(), e.code());
                Err("command refused")
            }
            Err(e) => {
                warn!("xhci: {}: command {} lost", self.pci.address, t.kind());
                self.out_of_service();
                Err(e)
            }
        }
    }

    fn out_of_service(&self) {
        self.dead.store(true, Ordering::Release);
        self.op.write32(USBCMD, 0);
        self.pci.disable_bus_master();
    }

    /// A control transfer on the default endpoint without data. Returns the completion code
    /// of a failed one.
    fn control(&self, d: &mut Device, setup: [u8; 8]) -> Result<(), u32> {
        self.control_data(d, setup, &[], &mut [])
    }

    /// A control transfer that reads into `buf` (the last two bytes of `setup` are set here).
    pub(super) fn control_in(
        &self,
        d: &mut Device,
        mut setup: [u8; 8],
        buf: &mut [u8],
    ) -> Result<(), u32> {
        [setup[6], setup[7]] = (buf.len() as u16).to_le_bytes();
        self.control_data(d, setup, &[], buf)
    }

    /// A control transfer that sends `data` (the last two bytes of `setup` are set here).
    pub(super) fn control_out(
        &self,
        d: &mut Device,
        mut setup: [u8; 8],
        data: &[u8],
    ) -> Result<(), u32> {
        [setup[6], setup[7]] = (data.len() as u16).to_le_bytes();
        self.control_data(d, setup, data, &mut [])
    }

    /// The one control transfer: `out` is sent, or `into` is filled, through `self.data`,
    /// which `admin` guards as it does the transfer.
    fn control_data(
        &self,
        d: &mut Device,
        setup: [u8; 8],
        out: &[u8],
        into: &mut [u8],
    ) -> Result<(), u32> {
        let input = setup[0] & 0x80 != 0;
        let len = u32::from(u16::from_le_bytes([setup[6], setup[7]]));
        if len as usize > PAGE_SIZE {
            return Err(0);
        }
        // Transfer type: no data, out, in.
        let kind = match (len, input) {
            (0, _) => 0,
            (_, false) => 2,
            (_, true) => 3,
        };
        let dir = |d: bool| u32::from(d) << 16;
        let param = u64::from_le_bytes(setup);
        let turn = self.admin.lock();
        if len > 0 {
            if input {
                self.data.write_bytes(0, &alloc::vec![0; len as usize]);
            } else {
                self.data.write_bytes(0, out);
            }
            cpu::io_barrier();
        }
        d.ep0
            .push(Trb::new(ring::SETUP, param, 8, ring::IDT | kind << 16));
        if len > 0 {
            let at = self.data.pa(0).as_u64();
            d.ep0.push(Trb::new(ring::DATA, at, len, dir(input)));
        }
        // The status stage goes the other way.
        let flags = ring::IOC | dir(len == 0 || !input);
        d.ep0.push(Trb::new(ring::STATUS, 0, 0, flags));
        {
            let mut s = self.state.lock();
            s.wanted = Wanted::Control(d.slot);
            s.completion = None;
        }
        self.ring_doorbell(d.slot, 1);
        let code = match self.wait_completion() {
            Ok(e) if e.code() == SUCCESS || e.code() == SHORT_PACKET => {
                if input && !into.is_empty() {
                    cpu::io_barrier();
                    self.data.read_bytes(0, into);
                }
                return Ok(());
            }
            Ok(e) => e.code(),
            Err(_) => 0,
        };
        drop(turn);
        if code != 0 {
            // The endpoint halted: it must be reset, and moved past what failed.
            let slot = u32::from(d.slot) << 24;
            let _ = self.command(Trb::new(RESET_ENDPOINT, 0, 0, slot | 1 << 16));
            let at = d.ep0.position();
            let _ = self.command(Trb::new(SET_DEQUEUE, at, 0, slot | 1 << 16));
        }
        Err(code)
    }

    /// Reads a descriptor into `buf`.
    fn descriptor(&self, d: &mut Device, kind: u8, index: u8, buf: &mut [u8]) -> Result<(), u32> {
        // Language 0x0409 for strings.
        let lang = if kind == 3 && index != 0 {
            [0x09, 0x04]
        } else {
            [0, 0]
        };
        self.control_in(d, [0x80, 6, index, kind, lang[0], lang[1], 0, 0], buf)
    }

    /// The text of a string descriptor, or nothing.
    fn string(&self, d: &mut Device, index: u8) -> String {
        let mut b = [0u8; 255];
        if index == 0 || self.descriptor(d, 3, index, &mut b).is_err() {
            return String::new();
        }
        let units = b[..usize::from(b[0]).max(2)]
            .as_chunks::<2>()
            .0
            .iter()
            .skip(1)
            .map(|c| u16::from_le_bytes(*c));
        let text: String = char::decode_utf16(units)
            .map(|c| c.ok().filter(|c| !c.is_control()).unwrap_or('?'))
            .collect();
        String::from(text.trim())
    }

    /// Writes dword `i` of context `n` of a device's input context (0: the control context).
    fn put(&self, d: &Device, n: usize, i: usize, v: u32) {
        d.input.write::<u32>(n * self.context + 4 * i, v);
    }

    /// Starts the input context anew, with the slot context as the controller has it now.
    fn input_context(&self, d: &Device, add: u32) {
        d.input.write_bytes(0, &[0; PAGE_SIZE]);
        self.put(d, 0, 1, add);
        for i in 0..4 {
            let v = d.output.read::<u32>(4 * i);
            self.put(d, 1, i, v);
        }
    }

    fn put_endpoint(&self, d: &Device, dci: u8, dw: [u32; 2], dequeue: u64, dw4: u32) {
        let n = usize::from(dci) + 1;
        self.put(d, n, 0, dw[0]);
        self.put(d, n, 1, dw[1]);
        self.put(d, n, 2, dequeue as u32);
        self.put(d, n, 3, (dequeue >> 32) as u32);
        self.put(d, n, 4, dw4);
    }

    fn input_command(&self, d: &Device, kind: u32) -> Result<(), &'static str> {
        let at = d.input.pa(0).as_u64();
        self.command(Trb::new(kind, at, 0, u32::from(d.slot) << 24))
            .map(|_| ())
    }

    /// Resets a port (USB 2 needs it; a USB 3 port enables itself); whether it is enabled.
    fn reset_port(&self, port: usize) -> bool {
        let reg = PORTSC + 0x10 * port;
        let sc = self.op.read32(reg);
        if sc & PORT_PED != 0 {
            return true;
        }
        self.op.write32(reg, (sc & !PORT_RW1C) | PORT_PR);
        let done = wait_for(Duration::from_millis(500), || {
            self.op.read32(reg) & PORT_PRC != 0
        });
        let sc = self.op.read32(reg);
        self.op.write32(reg, (sc & !PORT_RW1C) | PORT_PRC);
        // The device gets 10 ms to recover.
        sched::sleep(Duration::from_millis(10));
        done && self.op.read32(reg) & PORT_PED != 0
    }

    /// Gives the device of `speed` at `location` a slot and an address.
    fn address(&self, location: Location, speed: u32) -> Result<Device, &'static str> {
        let slot = self.command(Trb::new(ENABLE_SLOT, 0, 0, 0))?.slot();
        self.state.lock().slots |= 1u64 << slot;
        let d = Device {
            slot,
            location,
            speed,
            ep0: Box::leak(Box::new(Ring::new().ok_or("no memory")?)),
            input: leak_page()?,
            output: leak_page()?,
        };
        self.dcbaa
            .write::<u64>(8 * usize::from(slot), d.output.pa(0).as_u64());
        // Add the slot context and the default endpoint's.
        self.put(&d, 0, 1, 0b11);
        // Where it is and how fast; one endpoint context.
        let [dw0, dw1, dw2] = location.slot_context(speed);
        self.put(&d, 1, 0, dw0 | 1 << 27);
        self.put(&d, 1, 1, dw1);
        self.put(&d, 1, 2, dw2);
        // The smallest packet a device of this speed may have, until it has said.
        let mps: u32 = match speed {
            hub::FULL | hub::LOW => 8,
            hub::HIGH => 64,
            _ => 512,
        };
        let ep0 = d.ep0.position();
        // Control endpoint, 3 tries; TRBs of 8 bytes on average.
        self.put_endpoint(&d, 1, [0, 3 << 1 | 4 << 3 | mps << 16], ep0, 8);
        if let Err(e) = self.input_command(&d, ADDRESS_DEVICE) {
            self.disable_slot(d.slot);
            return Err(e);
        }
        Ok(d)
    }

    /// Disables a slot and forgets its endpoints; false if the controller would not.
    fn disable_slot(&self, slot: u8) -> bool {
        if self.state.lock().slots & 1u64 << slot == 0 {
            return true;
        }
        let t = Trb::new(DISABLE_SLOT, 0, 0, u32::from(slot) << 24);
        if self.command(t).is_err() {
            return false;
        }
        let (endpoints, pipes, streams) = {
            let mut s = self.state.lock();
            s.slots &= !(1u64 << slot);
            // Freed outside the lock.
            let endpoints: Vec<_> = s.endpoints.extract_if(.., |p| p.slot == slot).collect();
            let pipes: Vec<_> = s.pipes.extract_if(.., |p| p.slot == slot).collect();
            let streams: Vec<_> = s.streams.extract_if(.., |p| p.slot == slot).collect();
            (endpoints, pipes, streams)
        };
        drop((endpoints, pipes, streams));
        true
    }

    /// Stops all transfers of a slot, for good, before the caller takes its memory back.
    pub(super) fn abandon(&self, slot: u8) {
        if !self.disable_slot(slot) {
            self.out_of_service();
        }
    }

    /// Runs one transfer on a bulk endpoint, over `segments` of the caller's memory (bus
    /// address and length); returns its event. An error means that it did not end: the
    /// memory is the controller's until [`Self::abandon`].
    pub(super) fn bulk(
        &self,
        slot: u8,
        dci: u8,
        segments: &[(u64, u32)],
    ) -> Result<Trb, &'static str> {
        if self.dead.load(Ordering::Acquire) {
            return Err("the controller is out of service");
        }
        let mut pieces = [(0u64, 0u32); MAX_TD];
        let mut n = 0;
        for &(mut at, mut len) in segments {
            while len > 0 {
                let piece = u64::from(len).min(TRB_BOUNDARY - at % TRB_BOUNDARY) as u32;
                *pieces.get_mut(n).ok_or("too long a transfer")? = (at, piece);
                n += 1;
                at += u64::from(piece);
                len -= piece;
            }
        }
        let total: usize = pieces[..n].iter().map(|p| p.1 as usize).sum();
        {
            let mut s = self.state.lock();
            let found = s.pipes.iter_mut().find(|p| p.slot == slot && p.dci == dci);
            let p = found.ok_or("no such endpoint")?;
            p.waiting.clear();
            p.completion = None;
            let mut through = 0;
            for (i, &(at, len)) in pieces[..n].iter().enumerate() {
                through += len as usize;
                let last = i + 1 == n;
                // "TD size": the packets still to come after this TRB.
                let left = total.div_ceil(p.max_packet) - through / p.max_packet;
                let left = if last { 0 } else { left.min(31) as u32 };
                let flags = ring::ISP | if last { ring::IOC } else { ring::CH };
                let t = p
                    .ring
                    .push(Trb::new(ring::NORMAL, at, len | left << 17, flags));
                p.waiting.push(t);
            }
        }
        self.ring_doorbell(slot, dci);
        let take = || {
            let mut s = self.state.lock();
            let p = s.pipes.iter_mut().find(|p| p.slot == slot && p.dci == dci);
            p.and_then(|p| p.completion.take())
        };
        let mut event = None;
        let ended = || {
            event = take();
            event.is_some()
        };
        if !self.done.wait_timeout(ended, BULK_TIMEOUT) {
            // A lost interrupt?
            self.take_events();
            event = take();
        }
        event.ok_or("a transfer does not end")
    }

    /// The oldest buffer of a stream that the controller is done with: its index and how
    /// many bytes it moved. It is the caller's until it posts it again.
    pub(super) fn stream_take(&self, slot: u8, dci: u8) -> Option<(usize, usize)> {
        let mut s = self.state.lock();
        let p = s
            .streams
            .iter_mut()
            .find(|p| p.slot == slot && p.dci == dci)?;
        p.take()
    }

    /// Sleeps until a stream has a finished buffer (or has stopped), at most `timeout`;
    /// takes the buffer.
    pub(super) fn stream_wait(
        &self,
        slot: u8,
        dci: u8,
        timeout: Duration,
    ) -> Option<(usize, usize)> {
        let ready = || {
            let s = self.state.lock();
            let found = s.streams.iter().find(|p| p.slot == slot && p.dci == dci);
            found.is_none_or(Stream::ready)
        };
        self.done.wait_timeout(ready, timeout);
        self.stream_take(slot, dci)
    }

    /// Queues `len` bytes of buffer `buffer` of a stream (to be filled, or to be sent).
    pub(super) fn stream_post(&self, slot: u8, dci: u8, buffer: usize, len: usize) {
        if self.dead.load(Ordering::Acquire) {
            return;
        }
        {
            let mut s = self.state.lock();
            let found = s
                .streams
                .iter_mut()
                .find(|p| p.slot == slot && p.dci == dci);
            let Some(p) = found else { return };
            p.post(buffer, len);
        }
        self.ring_doorbell(slot, dci);
    }

    /// Whether a stream still runs: a failed transfer ends it.
    pub(super) fn stream_runs(&self, slot: u8, dci: u8) -> bool {
        let s = self.state.lock();
        s.streams
            .iter()
            .any(|p| p.slot == slot && p.dci == dci && !p.stopped)
    }

    /// Configures a network adapter's interfaces and endpoints and starts its driver.
    fn start_adapter(
        &'static self,
        d: &mut Device,
        a: &desc::EcmInterface,
    ) -> Result<(), &'static str> {
        let interrupt = a.interrupt.map(|i| (2 * i.number + 1, i));
        let (rx, tx) = (2 * a.bulk_in.number + 1, 2 * a.bulk_out.number);
        let mut add = 1 | 1u32 << rx | 1u32 << tx;
        let mut last = rx.max(tx);
        if let Some((dci, _)) = interrupt {
            add |= 1 << dci;
            last = last.max(dci);
        }
        self.input_context(d, add);
        let dw0 = d.output.read::<u32>(0);
        self.put(d, 1, 0, (dw0 & !(0x1f << 27)) | u32::from(last) << 27);

        let mut streams = Vec::new();
        for (dci, kind, ep) in [(rx, 6, a.bulk_in), (tx, 2, a.bulk_out)] {
            let ring = Ring::new().ok_or("no memory")?;
            let mps = u32::from(ep.max_packet);
            let dw = [0, 3 << 1 | kind << 3 | u32::from(ep.burst) << 8 | mps << 16];
            self.put_endpoint(d, dci, dw, ring.position(), 1514);
            streams.push((dci, ring, usize::from(ep.max_packet)));
        }
        let mut notify = None;
        if let Some((dci, ep)) = interrupt {
            let ring = Ring::new().ok_or("no memory")?;
            let mps = u32::from(ep.max_packet);
            let dw = [
                interval(d.speed, a.interval) << 16,
                3 << 1 | 7 << 3 | mps << 16,
            ];
            self.put_endpoint(d, dci, dw, ring.position(), mps << 16 | mps);
            notify = Some((dci, ring, usize::from(ep.max_packet)));
        }
        self.input_command(d, CONFIGURE_ENDPOINT)?;
        self.control(d, [0, 9, a.configuration, 0, 0, 0, 0, 0])
            .map_err(|_| "cannot be configured")?;
        if a.alternate != 0 {
            self.control(d, [0x01, 0x0b, a.alternate, 0, a.data, 0, 0, 0])
                .map_err(|_| "the data interface is not selected")?;
        }
        // SET_ETHERNET_PACKET_FILTER: our address and broadcasts. Optional in a device.
        match self.control(d, [0x21, 0x43, 0x0c, 0, a.control, 0, 0, 0]) {
            Ok(()) | Err(STALLED) => {}
            Err(_) => return Err("the packet filter is not set"),
        }
        let mac = desc::mac_address(&self.string(d, a.mac_string))
            .unwrap_or([0x02, 0x53, 0x4f, 0x52, 0x41, d.slot]);
        net::attach(self, d.slot, &d.place(), mac, streams, notify)
    }

    /// Configures a Wi-Fi stick's bulk endpoints and hands it to its driver.
    fn start_wifi(
        &'static self,
        mut device: Device,
        configuration: u8,
        (input, out, data): (desc::BulkEndpoint, desc::BulkEndpoint, desc::BulkEndpoint),
    ) -> Result<(), &'static str> {
        let d = &mut device;
        let (rx, tx, send) = (2 * input.number + 1, 2 * out.number, 2 * data.number);
        self.input_context(d, 1 | 1 << rx | 1 << tx | 1 << send);
        let dw0 = d.output.read::<u32>(0);
        let last = rx.max(tx).max(send);
        self.put(d, 1, 0, (dw0 & !(0x1f << 27)) | u32::from(last) << 27);
        let mut rings = Vec::new();
        for (dci, kind, ep) in [(rx, 6, input), (tx, 2, out), (send, 2, data)] {
            let ring = Ring::new().ok_or("no memory")?;
            let mps = u32::from(ep.max_packet);
            let dw = [0, 3 << 1 | kind << 3 | u32::from(ep.burst) << 8 | mps << 16];
            self.put_endpoint(d, dci, dw, ring.position(), 3072);
            rings.push(ring);
        }
        self.input_command(d, CONFIGURE_ENDPOINT)?;
        self.control(d, [0, 9, configuration, 0, 0, 0, 0, 0])
            .map_err(|_| "cannot be configured")?;
        let (Some(send_ring), Some(tx_ring), Some(rx_ring)) = (rings.pop(), rings.pop(), rings.pop())
        else {
            return Err("an endpoint is missing");
        };
        let bytes = wifi::RX_BUFFERS * sora_mt7601u::RX_BUFFER;
        let memory = Box::leak(Box::new(DmaBuf::new(bytes).ok_or("no memory")?));
        self.add_stream(Stream::new(
            d.slot,
            rx,
            rx_ring,
            usize::from(input.max_packet),
            memory,
            sora_mt7601u::RX_BUFFER,
            wifi::RX_BUFFERS,
        ));
        self.state.lock().pipes.push(Pipe {
            slot: d.slot,
            dci: tx,
            ring: tx_ring,
            max_packet: usize::from(out.max_packet),
            waiting: Vec::with_capacity(MAX_TD),
            completion: None,
        });
        self.state.lock().pipes.push(Pipe {
            slot: d.slot,
            dci: send,
            ring: send_ring,
            max_packet: usize::from(data.max_packet),
            waiting: Vec::with_capacity(MAX_TD),
            completion: None,
        });
        wifi::found(self, device, rx, tx, send, memory);
        Ok(())
    }

    /// Tells the controller that an endpoint has transfers queued.
    pub(super) fn ring(&self, slot: u8, dci: u8) {
        self.ring_doorbell(slot, dci);
    }

    /// Gives a stream a buffer the driver starts with.
    pub(super) fn stream_free(&self, slot: u8, dci: u8, buffer: usize) {
        let mut s = self.state.lock();
        if let Some(p) = s
            .streams
            .iter_mut()
            .find(|p| p.slot == slot && p.dci == dci)
        {
            p.free(buffer);
        }
    }

    /// Adds a stream over buffers that are never freed (see [`Stream`]).
    pub(super) fn add_stream(&self, stream: Stream) {
        self.state.lock().streams.push(stream);
    }

    /// The first configuration of a device that is an Ethernet adapter.
    fn ethernet(&self, d: &mut Device, configurations: u8) -> Option<desc::EcmInterface> {
        for index in 0..configurations.min(4) {
            let mut head = [0u8; 9];
            self.descriptor(d, 2, index, &mut head).ok()?;
            let total = usize::from(u16::from_le_bytes([head[2], head[3]])).clamp(9, MAX_CONFIG);
            let mut cfg = alloc::vec![0u8; total];
            self.descriptor(d, 2, index, &mut cfg).ok()?;
            if let Some(found) = desc::ecm_interface(&cfg) {
                return Some(found);
            }
        }
        None
    }

    /// Gets a bulk endpoint going again after a stall, at both ends.
    pub(super) fn clear_halt(&self, d: &mut Device, dci: u8) -> Result<(), &'static str> {
        let target = u32::from(d.slot) << 24 | u32::from(dci) << 16;
        self.command(Trb::new(RESET_ENDPOINT, 0, 0, target))?;
        let at = {
            let s = self.state.lock();
            let found = s.pipes.iter().find(|p| p.slot == d.slot && p.dci == dci);
            found.ok_or("no such endpoint")?.ring.position()
        };
        self.command(Trb::new(SET_DEQUEUE, at, 0, target))?;
        // CLEAR_FEATURE(ENDPOINT_HALT) of that endpoint address.
        let address = (dci / 2) | ((dci & 1) << 7);
        self.control(d, [0x02, 1, 0, 0, address, 0, 0, 0])
            .map_err(|_| "a halt is not cleared")
    }

    fn hub_feature(&self, d: &mut Device, set: bool, feature: u8, port: u8) -> Result<(), u32> {
        let request = if set { 3 } else { 1 };
        self.control(d, [0x23, request, feature, 0, port, 0, 0, 0])
    }

    fn hub_port(&self, d: &mut Device, port: u8) -> Result<hub::PortStatus, u32> {
        let mut s = [0u8; 4];
        self.control_in(d, [0xa3, 0, 0, 0, port, 0, 0, 0], &mut s)?;
        Ok(hub::port_status(s))
    }

    /// Configures a hub and powers its ports; returns those with a device.
    fn start_hub(&self, d: &mut Device, configuration: u8) -> Result<Vec<u8>, &'static str> {
        if d.speed > hub::HIGH {
            return Err("SuperSpeed hubs are not supported yet");
        }
        let failed = |_| "the hub refuses a request";
        self.control(d, [0, 9, configuration, 0, 0, 0, 0, 0])
            .map_err(failed)?;
        let mut b = [0u8; 71];
        self.control_in(d, [0xa0, 6, 0, 0x29, 0, 0, 0, 0], &mut b)
            .map_err(failed)?;
        let h = hub::descriptor(&b).ok_or("bad hub descriptor")?;
        // The controller has to know a hub: what is behind it is reached through its slot.
        self.input_context(d, 0b1);
        let dw0 = d.output.read::<u32>(0);
        let dw1 = d.output.read::<u32>(4);
        self.put(d, 1, 0, dw0 | 1 << 26);
        self.put(d, 1, 1, dw1 | u32::from(h.ports) << 24);
        if d.speed == hub::HIGH {
            let dw2 = d.output.read::<u32>(8);
            self.put(d, 1, 2, dw2 | h.think_time << 16);
        }
        self.input_command(d, CONFIGURE_ENDPOINT)?;
        // A route says ports 1 to 15.
        let ports = h.ports.min(15);
        for port in 1..=ports {
            self.hub_feature(d, true, hub::PORT_POWER, port)
                .map_err(failed)?;
        }
        sched::sleep(h.power_good + DEBOUNCE);
        let mut connected = Vec::new();
        for port in 1..=ports {
            if self.hub_port(d, port).map_err(failed)?.connected {
                connected.push(port);
            }
        }
        Ok(connected)
    }

    /// Resets a port of a hub and gives the device there a slot and an address.
    fn attach_below(&self, h: &mut Device, port: u8) -> Result<Device, &'static str> {
        let failed = |_| "the hub refuses a request";
        self.hub_feature(h, true, hub::PORT_RESET, port)
            .map_err(failed)?;
        let deadline = Instant::now() + Duration::from_millis(500);
        while !self.hub_port(h, port).map_err(failed)?.reset_done {
            if Instant::now() >= deadline {
                return Err("reset failed");
            }
            sched::sleep(Duration::from_millis(5));
        }
        for feature in [hub::C_PORT_RESET, hub::C_PORT_CONNECTION] {
            self.hub_feature(h, false, feature, port).map_err(failed)?;
        }
        // The device gets 10 ms to recover.
        sched::sleep(Duration::from_millis(10));
        let status = self.hub_port(h, port).map_err(failed)?;
        if !status.enabled {
            return Err("reset failed");
        }
        let at = h
            .location
            .behind(h.slot, h.speed, port, status.speed)
            .ok_or("too many hubs in a row")?;
        self.address(at, status.speed)
    }

    /// Resets a root port and gives the device there a slot and an address.
    fn attach_root(&self, port: usize) -> Result<Device, &'static str> {
        if !self.reset_port(port) {
            return Err("reset failed");
        }
        let speed = self.op.read32(PORTSC + 0x10 * port) >> 10 & 0xf;
        self.address(Location::root(port as u8 + 1), speed)
    }

    /// Reads what a device is and starts its driver: keyboard and mouse interfaces, a disk or
    /// a hub.
    fn enumerate(&'static self, mut device: Device) -> Result<Found, &'static str> {
        let d = &mut device;
        let failed = |_| "a descriptor cannot be read";
        let mut head = [0u8; 8];
        self.descriptor(d, 1, 0, &mut head).map_err(failed)?;
        // A full-speed device's default endpoint takes 8, 16, 32 or 64 bytes.
        if d.speed == 1 && head[7] != 8 {
            if !matches!(head[7], 16 | 32 | 64) {
                return Err("bad packet size");
            }
            self.input_context(d, 0b10);
            let mps = u32::from(head[7]);
            self.put_endpoint(d, 1, [0, 3 << 1 | 4 << 3 | mps << 16], d.ep0.position(), 8);
            self.input_command(d, EVALUATE_CONTEXT)?;
        }
        let mut dev = [0u8; 18];
        self.descriptor(d, 1, 0, &mut dev).map_err(failed)?;
        let vendor = u16::from_le_bytes([dev[8], dev[9]]);
        let product = u16::from_le_bytes([dev[10], dev[11]]);
        let version = u16::from_le_bytes([dev[12], dev[13]]);
        let mut cfg = [0u8; 9];
        self.descriptor(d, 2, 0, &mut cfg).map_err(failed)?;
        let total = usize::from(u16::from_le_bytes([cfg[2], cfg[3]])).clamp(9, MAX_CONFIG);
        let mut cfg = alloc::vec![0u8; total];
        self.descriptor(d, 2, 0, &mut cfg).map_err(failed)?;
        let interfaces = desc::hid_interfaces(&cfg);
        let storage = desc::storage_interface(&cfg);
        let cfg_value = cfg[5];
        let name = self.string(d, dev[15]);
        if sora_mt7601u::IDS.contains(&(vendor, product)) {
            let pair = desc::wifi_bulks(&cfg).ok_or("no bulk endpoints")?;
            let place = d.place();
            info!(
                "usb: {:04x}:{:04x} \"{}\" {}: MT7601U",
                vendor, product, name, place
            );
            self.start_wifi(device, cfg_value, pair)?;
            return Ok(Found::Driven);
        }
        const HUB: u8 = 9;
        if dev[4] != HUB
            && interfaces.is_empty()
            && storage.is_none()
            && let Some(adapter) = self.ethernet(d, dev[17])
        {
            self.start_adapter(d, &adapter)?;
            return Ok(Found::Driven);
        }
        let what = if dev[4] == HUB {
            "a hub"
        } else if interfaces.is_empty() && storage.is_none() {
            "no driver"
        } else {
            ""
        };
        if !what.is_empty() {
            info!(
                "usb: {:04x}:{:04x} \"{}\" {}: {}",
                vendor,
                product,
                name,
                d.place(),
                what
            );
            if dev[4] != HUB {
                return Ok(Found::Nothing);
            }
            let ports = self.start_hub(d, cfg[5])?;
            return Ok(Found::Hub(device, ports));
        }
        let serial = match storage {
            Some(_) => self.string(d, dev[16]),
            None => String::new(),
        };

        // All endpoints in one command; the context count covers the highest.
        let dci = |i: &HidInterface| 2 * i.endpoint + 1;
        // A disk's two bulk endpoints: index, endpoint context type, what the descriptor said.
        let bulk = storage.map(|s| {
            [
                (2 * s.bulk_in.number + 1, 6, s.bulk_in),
                (2 * s.bulk_out.number, 2, s.bulk_out),
            ]
        });
        let dcis = interfaces
            .iter()
            .map(dci)
            .chain(bulk.iter().flatten().map(|b| b.0));
        let add = dcis.clone().fold(1, |a, dci| a | 1u32 << dci);
        let last = dcis.max().unwrap_or(1);
        self.input_context(d, add);
        let dw0 = d.output.read::<u32>(0);
        self.put(d, 1, 0, (dw0 & !(0x1f << 27)) | u32::from(last) << 27);
        let mut rings = Vec::new();
        for i in &interfaces {
            let r = Ring::new().ok_or("no memory")?;
            let interval = interval(d.speed, i.interval);
            let mps = u32::from(i.max_packet);
            // Interrupt IN, 3 tries; at most a packet each interval.
            let dw = [interval << 16, 3 << 1 | 7 << 3 | mps << 16];
            self.put_endpoint(d, dci(i), dw, r.position(), mps << 16 | mps);
            rings.push(r);
        }
        let mut pipes = Vec::new();
        for &(dci, kind, ep) in bulk.iter().flatten() {
            let ring = Ring::new().ok_or("no memory")?;
            let mps = u32::from(ep.max_packet);
            // 3 tries; TRBs of 3 KiB on average.
            let dw = [0, 3 << 1 | kind << 3 | u32::from(ep.burst) << 8 | mps << 16];
            self.put_endpoint(d, dci, dw, ring.position(), 3072);
            pipes.push(Pipe {
                slot: d.slot,
                dci,
                ring,
                max_packet: usize::from(ep.max_packet),
                waiting: Vec::with_capacity(MAX_TD),
                completion: None,
            });
        }
        self.input_command(d, CONFIGURE_ENDPOINT)?;
        self.control(d, [0, 9, cfg[5], 0, 0, 0, 0, 0])
            .map_err(|_| "cannot be configured")?;
        self.state.lock().pipes.append(&mut pipes);
        let mut driven = false;

        for (i, r) in interfaces.iter().zip(rings) {
            // Boot protocol, and reports only when something changes. A device may refuse
            // the second.
            if self
                .control(d, [0x21, 0x0b, 0, 0, i.number, 0, 0, 0])
                .is_err()
            {
                warn!(
                    "usb: {}: interface {} has no boot protocol",
                    d.place(),
                    i.number
                );
                continue;
            }
            match self.control(d, [0x21, 0x0a, 0, 0, i.number, 0, 0, 0]) {
                Ok(()) | Err(STALLED) => {}
                Err(_) => warn!("usb: {}: SET_IDLE failed", d.place()),
            }
            let (kind, what, decoder, keys) = match i.boot {
                Boot::Keyboard => (
                    DeviceKind::Keyboard,
                    "keyboard",
                    Decoder::Keyboard(hid::Keyboard::default()),
                    hid::KEY_COUNT,
                ),
                Boot::Mouse => (
                    DeviceKind::Mouse,
                    "mouse",
                    Decoder::Mouse(hid::Mouse::default()),
                    3,
                ),
            };
            let reports = DmaBuf::new(QUEUED * REPORT).ok_or("no memory")?;
            let id = input::register_device(InputDeviceInfo {
                id: 0,
                kind,
                name: if name.is_empty() {
                    format!("USB {what}")
                } else {
                    name.clone()
                },
                abs: [None, None],
                keys,
                ids: (BUS_USB, vendor, product, version),
            });
            info!(
                "usb: input{} {}: {:04x}:{:04x} \"{}\" {}",
                id,
                what,
                vendor,
                product,
                name,
                d.place()
            );
            let mut p = Endpoint {
                slot: d.slot,
                dci: dci(i),
                ring: r,
                reports,
                len: usize::from(i.max_packet).clamp(3, REPORT),
                queued: VecDeque::with_capacity(QUEUED),
                id,
                decoder,
                repeat_at: None,
                stopped: false,
            };
            for b in 0..QUEUED {
                p.queue(b);
            }
            let (slot, target) = (p.slot, p.dci);
            self.state.lock().endpoints.push(p);
            self.ring_doorbell(slot, target);
            driven = true;
            #[cfg(feature = "selftest")]
            if d.location.tiers > 0 {
                self.state.lock().behind_hubs.0 += 1;
            }
        }
        if let Some(interface) = storage {
            let place = device.place();
            #[cfg(feature = "selftest")]
            let behind_a_hub = device.location.tiers > 0;
            match msc::attach(self, device, &interface, serial) {
                Ok(()) => {
                    driven = true;
                    #[cfg(feature = "selftest")]
                    if behind_a_hub {
                        self.state.lock().behind_hubs.1 += 1;
                    }
                }
                Err(e) => warn!("usb: {}: {}", place, e),
            }
        }
        Ok(if driven {
            Found::Driven
        } else {
            Found::Nothing
        })
    }

    /// Every device on a root port, one after the other, then what is behind the hubs.
    fn scan(&'static self) {
        sched::sleep(DEBOUNCE);
        let connected = |p: &usize| self.op.read32(PORTSC + 0x10 * p) & PORT_CCS != 0;
        let mut ports: VecDeque<Port> = (0..self.ports).filter(connected).map(Port::Root).collect();
        let mut hubs: Vec<Device> = Vec::new();
        while let Some(port) = ports.pop_front() {
            if self.dead.load(Ordering::Acquire) {
                return;
            }
            let (attached, at) = match port {
                Port::Root(n) => (self.attach_root(n), format!("port {}", n + 1)),
                Port::Below(h, n) => {
                    let at = format!("port {n} of the hub {}", hubs[h].place());
                    (self.attach_below(&mut hubs[h], n), at)
                }
            };
            let d = match attached {
                Ok(d) => d,
                Err(e) => {
                    warn!("usb: {}: {}", at, e);
                    continue;
                }
            };
            let slot = d.slot;
            match self.enumerate(d) {
                Ok(Found::Driven) => {}
                Ok(Found::Hub(h, below)) => {
                    let n = hubs.len();
                    ports.extend(below.into_iter().map(|p| Port::Below(n, p)));
                    hubs.push(h);
                }
                Ok(Found::Nothing) => {
                    self.disable_slot(slot);
                }
                Err(e) => {
                    warn!("usb: {}: {}", at, e);
                    self.disable_slot(slot);
                }
            }
        }
    }

    /// When the next key repeats.
    fn next_repeat(&self) -> Option<Instant> {
        let s = self.state.lock();
        s.endpoints.iter().filter_map(|p| p.repeat_at).min()
    }

    /// Repeats held keys, for good.
    fn repeat_keys(&self) {
        loop {
            self.repeat_wq.wait_until(|| self.next_repeat().is_some());
            let seen = self.repeats.load(Ordering::Acquire);
            let Some(due) = self.next_repeat() else {
                continue;
            };
            let changed = || self.repeats.load(Ordering::Acquire) != seen;
            self.repeat_wq.wait_until_deadline(changed, Some(due));
            // Under the lock, so that a repetition cannot follow the key's release.
            let mut s = self.state.lock();
            let now = Instant::now();
            for p in &mut s.endpoints {
                if p.repeat_at.is_some_and(|at| at <= now)
                    && let Decoder::Keyboard(k) = &p.decoder
                {
                    let events = k.repetition();
                    p.publish(&events);
                    p.repeat_at = Some(now + REPEAT_PERIOD);
                }
            }
        }
    }
}

fn interrupt(_intid: u32, ctx: usize) {
    // SAFETY: registered by `start` with a permanently leaked `Controller`.
    let c: &Controller = unsafe { &*(ctx as *const Controller) };
    c.interrupts.fetch_add(1, Ordering::Relaxed);
    // Acknowledge first: an event written from here on interrupts again.
    if c.op.read32(USBSTS) & STS_EINT != 0 {
        c.op.write32(USBSTS, STS_EINT);
    }
    let iman = c.rt.read32(IMAN);
    if iman & IMAN_IP != 0 {
        c.rt.write32(IMAN, iman);
    }
    // (On a shared INTx line there may be nothing: the ring says.)
    c.take_events();
}

/// Takes the controller from the firmware, which may be using it for the keyboard.
fn take_ownership(regs: MmioRegion, hcc1: u32) {
    let mut off = (hcc1 >> 16) as usize * 4;
    // The list is short; the bound is against one that loops.
    for _ in 0..64 {
        if off == 0 || off + 8 > regs.len() {
            return;
        }
        let v = regs.read32(off);
        if v & 0xff == CAP_LEGACY {
            regs.write32(off, v | OS_OWNED);
            if !wait_for(Duration::from_secs(1), || {
                regs.read32(off) & BIOS_OWNED == 0
            }) {
                warn!("xhci: the firmware does not let go");
                regs.write32(off, regs.read32(off) & !BIOS_OWNED);
            }
            // No more SMIs (bits 0, 4, 13..15 enable them); acknowledge the pending ones.
            const KEEP: u32 = 0x7 << 1 | 0xff << 5 | 0x7 << 17;
            let ctl = regs.read32(off + 4);
            regs.write32(off + 4, (ctl & KEEP) | 0x7 << 29);
            return;
        }
        let next = (v >> 8 & 0xff) as usize * 4;
        if next == 0 {
            return;
        }
        off += next;
    }
}

/// Resets a controller, starts it and finds its devices.
fn start(d: &'static PciDevice) -> Result<(), &'static str> {
    d.enable().map_err(|_| "cannot be enabled")?;
    let regs = d.map_bar(0).map_err(|_| "BAR0 does not map")?;
    if regs.len() < 0x40 || regs.read32(CAPLENGTH) == u32::MAX {
        return Err("the controller is gone");
    }
    let caplength = (regs.read32(CAPLENGTH) & 0xff) as usize;
    let version = regs.read32(CAPLENGTH) >> 16;
    let hcs1 = regs.read32(HCSPARAMS1);
    let hcs2 = regs.read32(HCSPARAMS2);
    let hcc1 = regs.read32(HCCPARAMS1);
    let dboff = (regs.read32(DBOFF) & !3) as usize;
    let rtsoff = (regs.read32(RTSOFF) & !0x1f) as usize;
    let ports = (hcs1 >> 24) as usize;
    let slots = (hcs1 & 0xff).min(MAX_SLOTS);
    let op_len = PORTSC + 0x10 * ports;
    let db_len = 4 * (slots as usize + 1);
    let fits = |at: usize, len: usize| at.is_multiple_of(4) && at + len <= regs.len();
    if !fits(caplength, op_len) || !fits(rtsoff, ERDP + 8) || !fits(dboff, db_len) {
        return Err("registers outside BAR0");
    }
    let op = regs.subregion(caplength, op_len);
    let rt = regs.subregion(rtsoff, ERDP + 8);
    if hcc1 & HCC_AC64 == 0 && platform::get().ram.iter().any(|r| r.end() > 1 << 32) {
        return Err("32-bit addresses only, and there is memory above 4 GiB");
    }

    take_ownership(regs, hcc1);
    op.write32(USBCMD, op.read32(USBCMD) & !(CMD_RS | CMD_INTE));
    if !wait_for(Duration::from_millis(100), || {
        op.read32(USBSTS) & STS_HCH != 0
    }) {
        return Err("does not stop");
    }
    op.write32(USBCMD, CMD_HCRST);
    // Some controllers must not be touched for a moment after this.
    sched::sleep(Duration::from_millis(1));
    if !wait_for(Duration::from_secs(1), || {
        op.read32(USBCMD) & CMD_HCRST == 0 && op.read32(USBSTS) & STS_CNR == 0
    }) {
        return Err("does not reset");
    }
    if op.read32(PAGESIZE) & 1 == 0 {
        return Err("no 4 KiB pages");
    }
    op.write32(CONFIG, slots);

    let page = || DmaBuf::new(PAGE_SIZE).ok_or("no memory");
    let dcbaa = page()?;
    // Pages of its own that the controller asks for, listed in entry 0.
    let wanted = (hcs2 >> 27 | (hcs2 >> 21 & 0x1f) << 5) as usize;
    let mut scratch = Vec::new();
    if wanted > 0 {
        if wanted > PAGE_SIZE / 8 {
            return Err("asks for too many scratchpad pages");
        }
        let array = page()?;
        for i in 0..wanted {
            let p = page()?;
            array.write::<u64>(8 * i, p.pa(0).as_u64());
            scratch.push(p);
        }
        dcbaa.write::<u64>(0, array.pa(0).as_u64());
        scratch.push(array);
    }
    let commands = Ring::new().ok_or("no memory")?;
    let events = page()?;
    let erst = page()?;
    erst.write::<u64>(0, events.pa(0).as_u64());
    erst.write::<u32>(8, RING_TRBS as u32);

    let c: &'static Controller = Box::leak(Box::new(Controller {
        pci: d,
        op,
        rt,
        doorbells: regs.subregion(dboff, db_len),
        context: if hcc1 & HCC_CSZ != 0 { 64 } else { 32 },
        ports,
        dcbaa,
        events,
        erst,
        scratch,
        data: page()?,
        state: SpinLock::new(State {
            commands,
            event: 0,
            cycle: true,
            wanted: Wanted::Nothing,
            completion: None,
            endpoints: Vec::new(),
            pipes: Vec::new(),
            streams: Vec::new(),
            slots: 0,
            #[cfg(feature = "selftest")]
            behind_hubs: (0, 0),
        }),
        admin: Mutex::new(()),
        done: WaitQueue::new(),
        repeats: AtomicU64::new(0),
        repeat_wq: WaitQueue::new(),
        dead: AtomicBool::new(false),
        interrupts: AtomicU64::new(0),
    }));
    let kind = d
        .hook_interrupt(interrupt, c as *const Controller as usize)
        .map_err(|_| "no interrupt it can use")?;

    cpu::io_barrier();
    write64(c.op, DCBAAP, c.dcbaa.pa(0).as_u64());
    let commands = c.state.lock().commands.position();
    write64(c.op, CRCR, commands);
    c.rt.write32(ERSTSZ, 1);
    write64(c.rt, ERDP, c.events.pa(0).as_u64());
    write64(c.rt, ERSTBA, c.erst.pa(0).as_u64());
    c.rt.write32(IMAN, IMAN_IP | IMAN_IE);
    c.op.write32(USBCMD, CMD_RS | CMD_INTE);
    if !wait_for(Duration::from_millis(100), || {
        c.op.read32(USBSTS) & STS_HCH == 0
    }) {
        c.out_of_service();
        return Err("does not start");
    }
    if hcc1 & HCC_PPC != 0 {
        for port in 0..c.ports {
            let sc = c.op.read32(PORTSC + 0x10 * port);
            c.op.write32(PORTSC + 0x10 * port, (sc & !PORT_RW1C) | PORT_PP);
        }
    }
    info!(
        "xhci: {}: version {}.{:02x}, {} ports, {} scratchpad pages, {}",
        d.address,
        version >> 8,
        version & 0xff,
        ports,
        wanted,
        kind
    );
    c.scan();
    #[cfg(feature = "selftest")]
    STARTED.lock().push(c);
    let keyboards = c
        .state
        .lock()
        .endpoints
        .iter()
        .any(|p| matches!(p.decoder, Decoder::Keyboard(_)));
    if keyboards && sched::spawn("usb-repeat", move || c.repeat_keys()).is_err() {
        warn!("usb: no thread to repeat keys");
    }
    Ok(())
}

/// The controllers that started, for the tests.
#[cfg(feature = "selftest")]
static STARTED: SpinLock<Vec<&'static Controller>> = SpinLock::new(Vec::new());

/// Late-init stage `usb`: starts every xHCI controller and what is plugged into it.
pub fn init() {
    for d in pci::devices().iter().filter(|d| d.class.0 == CLASS) {
        if d.claim("xhci").is_err() {
            continue;
        }
        if let Err(e) = start(d) {
            d.disable_bus_master();
            warn!("xhci: {}: {}", d.address, e);
        }
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    crate::ktest!(
        fn usb_keyboard_and_mouse_found() {
            let controllers = STARTED.lock().clone();
            if controllers.is_empty() {
                crate::kprint!("  no xHCI controller, skipped\n");
                return;
            }
            // Enumeration ran on interrupts, not on the fallback for lost ones.
            for c in &controllers {
                assert!(c.interrupts.load(Ordering::Relaxed) > 0, "no interrupt");
                assert!(!c.dead.load(Ordering::Relaxed));
                assert!(c.command(Trb::new(NO_OP, 0, 0, 0)).is_ok());
            }
            // A test machine with a disk behind a hub has a keyboard behind one too.
            for c in &controllers {
                let (inputs, disks) = c.state.lock().behind_hubs;
                assert!(disks == 0 || inputs > 0, "no keyboard behind the hub");
            }
            // QEMU's two, as the test machines have them.
            let usb: Vec<_> = input::devices()
                .into_iter()
                .filter(|d| d.ids.0 == BUS_USB)
                .collect();
            for (kind, keys) in [
                (DeviceKind::Keyboard, hid::KEY_COUNT),
                (DeviceKind::Mouse, 3),
            ] {
                assert!(
                    usb.iter().any(|d| d.kind == kind && d.keys == keys),
                    "no USB {kind:?}"
                );
            }
        }
    );
}
