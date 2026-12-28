//! virtio-sound: the first output stream of the device, two channels of 16 bits at 48 kHz.
//!
//! The host takes the sound a period at a time: [`PERIODS`] buffers are always on the transmit
//! queue, and each one that comes back (its period has been played) is filled again from the
//! interrupt. Starting and stopping are requests on the control queue, which sleep.

use core::sync::atomic::{AtomicU32, Ordering};
use core::time::Duration;

use sora_abi::audio as abi;
use sora_sound::mix::PERIODS;

use super::dma::DmaBuf;
use super::mmio::feature;
use super::{
    Buf, Driver, Transport, VirtioError, Virtqueue, device_id, irq_ctx, leak, register_irq,
};
use crate::drivers::audio::{self, SoundDevice};
use crate::sync::{Mutex, SpinLock, WaitQueue};
use crate::{info, warn};

pub const DRIVER: Driver = Driver {
    device_id: device_id::SOUND,
    name: "virtio-sound",
    probe,
};

// Queues. The others (1: events, 3: recording) are not used.
const CONTROL: u16 = 0;
const TX: u16 = 2;
/// `virtio_snd_config::streams`.
const CFG_STREAMS: usize = 4;

// Requests.
const PCM_INFO: u32 = 0x0100;
const PCM_SET_PARAMS: u32 = 0x0101;
const PCM_PREPARE: u32 = 0x0102;
const PCM_RELEASE: u32 = 0x0103;
const PCM_START: u32 = 0x0104;
const PCM_STOP: u32 = 0x0105;
const OK: u32 = 0x8000;

/// `virtio_snd_pcm_info`: its size, and where the formats, the rates, the direction and the
/// channels are.
const INFO: usize = 32;
const INFO_FORMATS: usize = 8;
const INFO_RATES: usize = 16;
const INFO_DIRECTION: usize = 24;
const INFO_CHANNELS: usize = 25;
const OUTPUT: u8 = 0;
/// Signed 16-bit samples; 48 000 a second.
const S16: u8 = 5;
const RATE_48000: u8 = 7;
/// Streams looked at.
const STREAMS: u32 = 16;

const PERIOD_BYTES: usize = abi::PERIOD as usize * abi::FRAME;
/// One buffer: the stream's number, the period, the device's answer.
const DATA: usize = 16;
const STATUS: usize = DATA + PERIOD_BYTES;
const SLOT: usize = (STATUS + 8).next_multiple_of(64);

struct VirtioSound {
    t: Transport,
    control: Virtqueue,
    tx: Virtqueue,
    /// Request and answer of the control queue.
    talk: Mutex<DmaBuf>,
    periods: DmaBuf,
    stream: AtomicU32,
    /// Buffers that come back are filled again. Held while that is done, so that none is given
    /// to the device after [`SoundDevice::stop`] turned it off.
    on: SpinLock<bool>,
    back: WaitQueue,
}

fn probe(mut t: Transport) -> Result<(), VirtioError> {
    t.negotiate(feature::RING_EVENT_IDX)?;
    let control = t.setup_queue(CONTROL, 16)?;
    let tx = t.setup_queue(TX, 16)?;
    if (tx.size() as usize) < 3 * PERIODS {
        return Err(VirtioError::QueueUnavailable);
    }
    let streams = t.read_config(|t| t.config_read32(CFG_STREAMS));
    let memory = |n| DmaBuf::new(n).ok_or(VirtioError::NoMemory);
    let d = leak(VirtioSound {
        t,
        control,
        tx,
        talk: Mutex::new(memory(ANSWER + 4 + STREAMS as usize * INFO)?),
        periods: memory(PERIODS * SLOT)?,
        stream: AtomicU32::new(0),
        on: SpinLock::new(false),
        back: WaitQueue::new(),
    });
    register_irq(&d.t, interrupt, d)?;
    d.t.driver_ok();
    match d.find_output(streams.min(STREAMS)) {
        Some(s) => {
            d.stream.store(s, Ordering::Relaxed);
            info!("virtio-sound: output is stream {} of {}", s, streams);
            audio::register(d);
        }
        None => info!(
            "virtio-sound: none of {} streams is an output with 16 bits at 48 kHz",
            streams
        ),
    }
    Ok(())
}

/// Where the answer to a request is in [`VirtioSound::talk`].
const ANSWER: usize = 64;

impl VirtioSound {
    /// Sends `words` and returns the answer's code; `more` bytes of data follow it.
    fn ask(&self, talk: &DmaBuf, words: &[u32], more: usize) -> u32 {
        for (i, w) in words.iter().enumerate() {
            talk.write::<u32>(4 * i, *w);
        }
        talk.write::<u32>(ANSWER, 0);
        let bufs = [
            Buf::out(talk.pa(0), 4 * words.len() as u32),
            Buf::inp(talk.pa(ANSWER), (4 + more) as u32),
        ];
        match self.control.request(&bufs) {
            Ok(_) => talk.read::<u32>(ANSWER),
            Err(_) => 0,
        }
    }

    /// The first stream that plays what the mixer makes.
    fn find_output(&self, streams: u32) -> Option<u32> {
        let talk = self.talk.lock();
        // First stream, how many, size of one answer.
        if streams == 0
            || self.ask(
                &talk,
                &[PCM_INFO, 0, streams, INFO as u32],
                streams as usize * INFO,
            ) != OK
        {
            return None;
        }
        (0..streams).find(|i| {
            let at = ANSWER + 4 + *i as usize * INFO;
            let read64 =
                |o| talk.read::<u32>(at + o) as u64 | (talk.read::<u32>(at + o + 4) as u64) << 32;
            let (least, most) = (
                talk.read::<u8>(at + INFO_CHANNELS),
                talk.read::<u8>(at + INFO_CHANNELS + 1),
            );
            talk.read::<u8>(at + INFO_DIRECTION) == OUTPUT
                && read64(INFO_FORMATS) & 1 << S16 != 0
                && read64(INFO_RATES) & 1 << RATE_48000 != 0
                && (least..=most).contains(&2)
        })
    }

    /// Fills buffer `slot` with the next period and gives it to the device.
    fn queue(&self, slot: usize) {
        let at = slot * SLOT;
        audio::fill(|b| self.periods.write_bytes(at + DATA, b));
        let bufs = [
            Buf::out(self.periods.pa(at), 4),
            Buf::out(self.periods.pa(at + DATA), PERIOD_BYTES as u32),
            Buf::inp(self.periods.pa(at + STATUS), 8),
        ];
        // There is always room: three descriptors for each of the buffers.
        let _ = self.tx.add(&bufs, slot);
    }

    /// Buffers the device has.
    fn out(&self) -> usize {
        (self.tx.size() - self.tx.num_free()) as usize / 3
    }
}

impl SoundDevice for VirtioSound {
    fn describe(&self) -> abi::Device {
        audio::device_info(abi::VIRTIO, "virtio-sound", abi::LINE)
    }

    fn start(&self) -> Result<(), &'static str> {
        let talk = self.talk.lock();
        let s = self.stream.load(Ordering::Relaxed);
        // Buffer and period in bytes, no features; two channels, the format, the rate.
        let form = 2 | (S16 as u32) << 8 | (RATE_48000 as u32) << 16;
        let params = [
            PCM_SET_PARAMS,
            s,
            (PERIODS * PERIOD_BYTES) as u32,
            PERIOD_BYTES as u32,
            0,
            form,
        ];
        if self.ask(&talk, &params, 0) != OK {
            return Err("the format was refused");
        }
        if self.ask(&talk, &[PCM_PREPARE, s], 0) != OK {
            return Err("it did not get ready");
        }
        {
            let mut on = self.on.lock();
            *on = true;
            for slot in 0..PERIODS {
                self.periods.write::<u32>(slot * SLOT, s);
                self.queue(slot);
            }
        }
        self.tx.kick();
        if self.ask(&talk, &[PCM_START, s], 0) != OK {
            drop(talk);
            self.stop();
            return Err("it did not start");
        }
        Ok(())
    }

    fn stop(&self) {
        *self.on.lock() = false;
        let s = self.stream.load(Ordering::Relaxed);
        {
            let talk = self.talk.lock();
            for request in [PCM_STOP, PCM_RELEASE] {
                self.ask(&talk, &[request, s], 0);
            }
        }
        // A release gives every buffer back.
        if !self
            .back
            .wait_timeout(|| self.out() == 0, Duration::from_secs(1))
        {
            warn!("virtio-sound: {} buffers did not come back", self.out());
        }
    }
}

fn interrupt(_intid: u32, ctx: usize) {
    // SAFETY: registered by `probe` with a leaked `VirtioSound`.
    let d: &VirtioSound = unsafe { irq_ctx(ctx) };
    d.t.ack_interrupt();
    d.control.complete_irq();
    loop {
        while let Some((slot, _)) = d.tx.pop_used() {
            let on = d.on.lock();
            if *on {
                d.queue(slot);
            }
        }
        if d.tx.enable_irq() {
            break;
        }
    }
    d.tx.kick();
    if !*d.on.lock() {
        d.back.wake_all();
    }
}
