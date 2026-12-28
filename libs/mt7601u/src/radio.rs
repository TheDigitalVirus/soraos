//! The radio: the chip's start-up after its firmware, the channel, and the frames that come
//! in. Adapted from the same OpenBSD driver as the rest (`mtw_init`, `mt7601_*`,
//! `mtw_rx_frame`); the notice is at the top of the crate.
//!
//! Networks are found by their beacons; what is sent is in [`crate::link`].

use crate::{Bus, Error, efuse, read32, reg, tables, write32};

/// Channels of the 2.4 GHz band this driver visits.
pub const CHANNELS: core::ops::RangeInclusive<u8> = 1..=13;
/// Longest transfer of the data endpoint.
pub const RX_BUFFER: usize = 4096;

const WPDMA_GLO_CFG: u16 = 0x0208;
const PBF_CFG_CMB: u16 = 0x0020;
const US_CYC_CNT: u16 = 0x02a4;
const RF_CSR: u16 = 0x0500;
const RF_BYPASS0: u16 = 0x0504;
const RF_SETTING0: u16 = 0x050c;
const LDO_CFG0: u16 = 0x006c;
const FCE_L2_STUFF: u16 = 0x080c;
const MAC_SYS_CTRL: u16 = 0x1004;
const MAC_ADDR: u16 = 0x1008;
const BBP_CSR: u16 = 0x101c;
const BCN_TIME_CFG: u16 = 0x1114;
const MAC_STATUS: u16 = 0x1200;
const TX_PWR_CFG0: u16 = 0x1314;
const TX_BAND_CFG: u16 = 0x132c;
const TXOP_CTRL_CFG: u16 = 0x1340;
const TX_RTS_CFG: u16 = 0x1344;
const TX_ALC_CFG0: u16 = 0x13b0;
const TX_PWR_CFG7: u16 = 0x13d4;
const TX_PWR_CFG9: u16 = 0x13dc;
const RX_FILTER: u16 = 0x1400;
const LEGACY_BASIC_RATE: u16 = 0x1408;
const H2M_MAILBOX: u16 = 0x7010;
const WCID_ENTRY: u16 = 0x1800;
const WCID_ATTR: u16 = 0xa800;
const IVEIV: u16 = 0xa000;
const SKEY: u16 = 0xac00;
const SKEY_MODE: u16 = 0xb000;

const MAC_TX_EN: u32 = 1 << 2;
const MAC_RX_EN: u32 = 1 << 3;
const DMA_BUSY: u32 = 1 << 1 | 1 << 3;
const BBP_KICK: u32 = 1 << 17;
const BBP_READ: u32 = 1 << 16;
const RF_KICK: u32 = 1 << 31;
const RF_WRITE: u32 = 1 << 30;
const USB_RX_EN: u32 = 1 << 22;
const USB_TX_EN: u32 = 1 << 23;
const USB_RX_AGG: u32 = 1 << 21 | 2 << 8 | 128;
const USB_CLEAR: u32 = 1 << 19 | 1 << 20 | 1 << 25;

/// Microcontroller commands.
const CMD_RADIO: u8 = 20;
const CMD_CHANNEL_CALIBRATE: u8 = 31;

/// eFUSE words.
const EEPROM_FREQ_OFFSET: u16 = 0x1d;
const EEPROM_LNA: u16 = 0x22;
const EEPROM_RSSI: u16 = 0x23;
const EEPROM_POWER: u16 = 0x29;
const EEPROM_RATE_POWER: u16 = 0x6f;

/// A frame as it came in.
pub struct Received<'a> {
    /// The 802.11 frame, without its check sequence.
    pub frame: &'a [u8],
    /// Signal strength, in dBm.
    pub signal: i8,
    /// The chip decrypted it (and took its check value off).
    pub decrypted: bool,
    /// Decrypted, but the 8 bytes of CCMP header are still before the data.
    pub has_iv: bool,
}

/// What the eFUSE says of this stick's radio.
#[derive(Clone, Copy, Default)]
pub struct Radio {
    lna: u8,
    rssi_offset: i8,
    frequency: u8,
    power: [u8; 14],
    rate_power: [u32; 5],
    sequence: u8,
}

fn bbp_wait<B: Bus>(bus: &mut B) -> Result<u32, Error> {
    for _ in 0..100 {
        let v = read32(bus, BBP_CSR)?;
        if v & BBP_KICK == 0 {
            return Ok(v);
        }
        bus.delay_ms(1);
    }
    Err(Error::Timeout("the baseband"))
}

fn bbp_write<B: Bus>(bus: &mut B, register: u8, value: u8) -> Result<(), Error> {
    bbp_wait(bus)?;
    write32(
        bus,
        BBP_CSR,
        BBP_KICK | u32::from(register) << 8 | u32::from(value),
    )
}

fn bbp_read<B: Bus>(bus: &mut B, register: u8) -> Result<u8, Error> {
    bbp_wait(bus)?;
    write32(bus, BBP_CSR, BBP_READ | BBP_KICK | u32::from(register) << 8)?;
    Ok(bbp_wait(bus)? as u8)
}

fn rf_wait<B: Bus>(bus: &mut B) -> Result<u32, Error> {
    for _ in 0..100 {
        let v = read32(bus, RF_CSR)?;
        if v & RF_KICK == 0 {
            return Ok(v);
        }
        bus.delay_ms(1);
    }
    Err(Error::Timeout("the radio"))
}

fn rf_address(bank: u8, register: u8) -> u32 {
    RF_KICK | u32::from(bank) << 14 | u32::from(register) << 8
}

fn rf_write<B: Bus>(bus: &mut B, bank: u8, register: u8, value: u8) -> Result<(), Error> {
    rf_wait(bus)?;
    write32(
        bus,
        RF_CSR,
        RF_WRITE | rf_address(bank, register) | u32::from(value),
    )
}

fn rf_read<B: Bus>(bus: &mut B, bank: u8, register: u8) -> Result<u8, Error> {
    rf_wait(bus)?;
    write32(bus, RF_CSR, rf_address(bank, register))?;
    Ok(rf_wait(bus)? as u8)
}

fn fill<B: Bus>(bus: &mut B, from: u16, value: u32, words: u16) -> Result<(), Error> {
    (0..words).try_for_each(|i| write32(bus, from + 4 * i, value))
}

/// Waits until the bits `mask` of `register` are all clear.
fn idle<B: Bus>(bus: &mut B, register: u16, mask: u32, what: &'static str) -> Result<u32, Error> {
    for _ in 0..200 {
        let v = read32(bus, register)?;
        if v & mask == 0 {
            return Ok(v);
        }
        bus.delay_ms(1);
    }
    Err(Error::Timeout(what))
}

impl Radio {
    /// A command of two or four words to the microcontroller, which answers nothing that is
    /// waited for.
    fn command<B: Bus>(&mut self, bus: &mut B, command: u8, words: &[u32]) -> Result<(), Error> {
        let mut m = [0u8; 4 + 16 + 4];
        let len = words.len() * 4;
        let flags = 1 << 14 | 2 << 11 | u16::from(command) << 4 | u16::from(self.sequence & 0xf);
        self.sequence = self.sequence.wrapping_add(1);
        m[..2].copy_from_slice(&(len as u16).to_le_bytes());
        m[2..4].copy_from_slice(&flags.to_le_bytes());
        for (to, w) in m[4..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *to = w.to_le_bytes();
        }
        bus.command(&m[..len + 8])?;
        // Linux waits for the answer; OpenBSD goes on at once.
        bus.delay_ms(5);
        Ok(())
    }

    fn calibrate<B: Bus>(&mut self, bus: &mut B, function: u32, value: u32) -> Result<(), Error> {
        self.command(bus, CMD_CHANNEL_CALIBRATE, &[function, value])
    }

    fn read_efuse<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error> {
        let frequency = efuse(bus, EEPROM_FREQ_OFFSET)? as u8;
        self.frequency = if frequency == 0xff { 0 } else { frequency };
        self.lna = efuse(bus, EEPROM_LNA)? as u8;
        let offset = efuse(bus, EEPROM_RSSI)? as u8 as i8;
        self.rssi_offset = if (-10..=10).contains(&offset) {
            offset
        } else {
            0
        };
        for (i, pair) in self.power.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *pair = efuse(bus, EEPROM_POWER + i as u16)?.to_le_bytes();
        }
        for p in &mut self.power {
            if *p > 27 {
                *p = 5;
            }
        }
        for (i, p) in self.rate_power.iter_mut().enumerate() {
            let at = EEPROM_RATE_POWER + 2 * i as u16;
            *p = u32::from(efuse(bus, at)?) | u32::from(efuse(bus, at + 1)?) << 16;
        }
        Ok(())
    }

    /// Resets the MAC and writes its start-up values.
    fn mac_init<B: Bus>(&self, bus: &mut B, mac: [u8; 6]) -> Result<(), Error> {
        let dma = idle(bus, WPDMA_GLO_CFG, DMA_BUSY, "the DMA engine")?;
        write32(bus, WPDMA_GLO_CFG, dma & 0xff0 | 1 << 6)?;
        write32(bus, MAC_SYS_CTRL, 1 << 1 | 1 << 0)?;
        write32(bus, reg::USB_DMA_CFG, 0)?;
        write32(bus, MAC_SYS_CTRL, 0)?;
        for &(register, value) in tables::MAC {
            write32(bus, register, value)?;
        }
        idle(bus, MAC_STATUS, 3, "the MAC to be idle")?;
        let [a, b, c, d, e, f] = mac;
        write32(bus, MAC_ADDR, u32::from_le_bytes([a, b, c, d]))?;
        write32(bus, MAC_ADDR + 4, u32::from_le_bytes([e, f, 0xff, 0]))?;
        fill(bus, WCID_ATTR, 1, 256)?;
        write32(bus, 0x1648, 0x0083_0083)?;
        let stuff = read32(bus, FCE_L2_STUFF)?;
        write32(bus, FCE_L2_STUFF, stuff & !(1 << 4))?;
        let rts = read32(bus, TX_RTS_CFG)?;
        write32(bus, TX_RTS_CFG, rts & !0x00ff_ff00 | 0x1000 << 8)?;
        write32(bus, BBP_CSR, 0)?;
        write32(bus, H2M_MAILBOX, 0)?;
        fill(bus, WCID_ENTRY, u32::MAX, 512)?;
        let beacon = read32(bus, BCN_TIME_CFG)?;
        write32(bus, BCN_TIME_CFG, beacon & !(1 << 20 | 1 << 19 | 1 << 16))?;
        let cycles = read32(bus, US_CYC_CNT)?;
        write32(bus, US_CYC_CNT, cycles & !0xff | 0x1e)?;
        fill(bus, SKEY, 0, 256)?;
        fill(bus, IVEIV, 0, 256)?;
        fill(bus, SKEY_MODE, 0, 2)?;
        write32(bus, TXOP_CTRL_CFG, 0x583f)?;
        for (i, &p) in self.rate_power.iter().enumerate() {
            if p != u32::MAX {
                write32(bus, TX_PWR_CFG0 + 4 * i as u16, p)?;
            }
        }
        write32(bus, TX_PWR_CFG7, 0)?;
        write32(bus, TX_PWR_CFG9, 0)?;
        let cmb = read32(bus, PBF_CFG_CMB)?;
        write32(bus, PBF_CFG_CMB, cmb & !(1 << 18 | 1 << 14))?;
        let usb = USB_TX_EN | USB_RX_EN | 1 << 21;
        write32(bus, reg::USB_DMA_CFG, usb | USB_CLEAR)?;
        bus.delay_ms(50);
        let usb = read32(bus, reg::USB_DMA_CFG)?;
        write32(bus, reg::USB_DMA_CFG, usb & !USB_CLEAR)
    }

    fn rf_init<B: Bus>(bus: &mut B) -> Result<(), Error> {
        for (bank, values) in [
            (0, tables::RF_BANK0),
            (4, tables::RF_BANK4),
            (5, tables::RF_BANK5),
        ] {
            for &(register, value) in values {
                rf_write(bus, bank, register, value)?;
            }
        }
        Ok(())
    }

    fn bbp_init<B: Bus>(bus: &mut B) -> Result<(), Error> {
        let mut awake = false;
        for _ in 0..20 {
            if !matches!(bbp_read(bus, 0)?, 0 | 0xff) {
                awake = true;
                break;
            }
            bus.delay_ms(1);
        }
        if !awake {
            return Err(Error::Timeout("the baseband to wake"));
        }
        bbp_read(bus, 3)?;
        bbp_write(bus, 3, 0)?;
        bbp_read(bus, 105)?;
        bbp_write(bus, 105, 0)?;
        tables::BBP
            .iter()
            .try_for_each(|&(register, value)| bbp_write(bus, register, value))
    }

    /// Reads the temperature sensor, which the calibration needs done.
    fn temperature<B: Bus>(bus: &mut B) -> Result<(), Error> {
        let bypass = read32(bus, RF_BYPASS0)?;
        let setting = read32(bus, RF_SETTING0)?;
        write32(bus, RF_BYPASS0, 0)?;
        write32(bus, RF_SETTING0, 0x10)?;
        write32(bus, RF_BYPASS0, 0x10)?;
        let bbp = bbp_read(bus, 47)? & !0x7f | 0x10;
        bbp_write(bus, 47, bbp)?;
        bbp_write(bus, 22, 0x40)?;
        let mut done = false;
        for _ in 0..10 {
            if bbp_read(bus, 47)? & 0x10 == 0 {
                done = true;
                break;
            }
            bus.delay_ms(1);
        }
        if !done {
            return Err(Error::Timeout("the temperature sensor"));
        }
        bbp_write(bus, 47, 0x90)?;
        bbp_write(bus, 47, 0x90 | 1 << 2)?;
        bbp_read(bus, 49)?;
        bbp_write(bus, 22, 0)?;
        let bbp = bbp_read(bus, 21)?;
        bbp_write(bus, 21, bbp | 2)?;
        bbp_write(bus, 21, bbp & !2)?;
        write32(bus, RF_BYPASS0, 0)?;
        write32(bus, RF_SETTING0, setting)?;
        write32(bus, RF_BYPASS0, bypass)
    }

    /// Removes the receiver's offset (`mt7601_rxdc_cal`).
    fn rx_offset<B: Bus>(bus: &mut B) -> Result<(), Error> {
        let control = read32(bus, MAC_SYS_CTRL)?;
        write32(bus, MAC_SYS_CTRL, MAC_RX_EN)?;
        bbp_write(bus, 158, 0x8d)?;
        bbp_write(bus, 159, 0xfc)?;
        bbp_write(bus, 158, 0x8c)?;
        bbp_write(bus, 159, 0x4c)?;
        let mut done = false;
        for _ in 0..20 {
            bus.delay_ms(1);
            bbp_write(bus, 158, 0x8c)?;
            if bbp_read(bus, 159)? == 0x0c {
                done = true;
                break;
            }
        }
        if !done {
            return Err(Error::Timeout("the receiver calibration"));
        }
        write32(bus, MAC_SYS_CTRL, 0)?;
        bbp_write(bus, 158, 0x8d)?;
        bbp_write(bus, 159, 0xe0)?;
        write32(bus, MAC_SYS_CTRL, control)
    }

    fn rf_setup<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error> {
        Self::rf_init(bus)?;
        rf_write(bus, 0, 12, self.frequency)?;
        rf_read(bus, 0, 12)?;
        Self::temperature(bus)?;
        rf_read(bus, 0, 7)?;
        self.calibrate(bus, 1, 0)?;
        bus.delay_ms(100);
        rf_read(bus, 0, 7)?;
        rf_write(bus, 0, 4, 0x0a)?;
        rf_write(bus, 0, 4, 0x20)?;
        let v = rf_read(bus, 0, 4)?;
        rf_write(bus, 0, 4, v | 0x80)?;
        self.calibrate(bus, 9, 0)?;
        Self::rx_offset(bus)?;
        for (function, value) in [(6, 1), (6, 0), (4, 0), (5, 0)] {
            self.calibrate(bus, function, value)?;
        }
        let ldo = read32(bus, LDO_CFG0)?;
        write32(bus, LDO_CFG0, ldo & !(1 << 4) | 1 << 2)?;
        self.calibrate(bus, 8, 0)?;
        Self::rx_offset(bus)
    }

    /// The set-up of the band, done once (`mtw_select_chan_group`).
    fn band<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error> {
        let tx = read32(bus, TX_BAND_CFG)?;
        write32(bus, TX_BAND_CFG, tx & !7 | 1 << 2)?;
        let bbp = bbp_read(bus, 4)? & !0x18 | 0x40;
        bbp_write(bus, 4, bbp)?;
        for (register, value) in [
            (69, 0x12),
            (91, 0x07),
            (195, 0x23),
            (196, 0x17),
            (195, 0x24),
            (196, 0x06),
            (195, 0x81),
            (196, 0x12),
            (195, 0x83),
            (196, 0x17),
        ] {
            bbp_write(bus, register, value)?;
        }
        rf_write(bus, 5, 8, 0)?;
        self.calibrate(bus, 6, 0x10001)?;
        // The gain the receiver starts with.
        bbp_write(bus, 66, 0x14)?;
        bbp_write(bus, 195, 0x87)?;
        bbp_write(bus, 196, 0x18)
    }

    /// Brings the radio up on a chip that [`crate::start`] has started, and starts
    /// receiving: the data endpoint must have its buffers posted.
    pub fn start<B: Bus>(bus: &mut B, mac: [u8; 6]) -> Result<Radio, Error> {
        let mut radio = Radio::default();
        radio.read_efuse(bus)?;
        radio.mac_init(bus, mac)?;
        radio.command(bus, CMD_RADIO, &[0x31, 0, 0, 0])?;
        Self::rf_init(bus)?;
        Self::bbp_init(bus)?;
        radio.rf_setup(bus)?;
        radio.band(bus)?;
        radio.tune(bus, 1)?;

        write32(bus, MAC_SYS_CTRL, MAC_TX_EN)?;
        let dma = idle(bus, WPDMA_GLO_CFG, DMA_BUSY, "the DMA engine")?;
        write32(bus, WPDMA_GLO_CFG, dma | 1 << 0 | 1 << 2 | 1 << 6)?;
        write32(bus, reg::USB_DMA_CFG, USB_TX_EN | USB_RX_EN | USB_RX_AGG)?;
        // Every beacon is wanted: drop only what arrived damaged and control frames.
        write32(bus, RX_FILTER, crate::link::FILTER_SEARCH)?;
        write32(bus, LEGACY_BASIC_RATE, 0x17f)?;
        write32(bus, MAC_SYS_CTRL, MAC_RX_EN | MAC_TX_EN)?;
        Ok(radio)
    }

    /// Starts or stops receiving (stopped, the air costs no interrupts).
    pub fn listen<B: Bus>(&mut self, bus: &mut B, on: bool) -> Result<(), Error> {
        let receive = if on { MAC_RX_EN } else { 0 };
        write32(bus, MAC_SYS_CTRL, receive | MAC_TX_EN)
    }

    /// Listens on `channel` (1 to 14) from now on.
    pub fn tune<B: Bus>(&mut self, bus: &mut B, channel: u8) -> Result<(), Error> {
        let index = usize::from(channel).wrapping_sub(1);
        let Some(&[r17, r18, r19, r20]) = tables::CHANNELS.get(index) else {
            return Ok(());
        };
        for (register, value) in [(17, r17), (18, r18), (19, r19), (20, r20)] {
            rf_write(bus, 0, register, value)?;
        }
        let alc = read32(bus, TX_ALC_CFG0)?;
        write32(
            bus,
            TX_ALC_CFG0,
            alc & !0x3f3f | u32::from(self.power[index] & 0x3f),
        )?;
        for register in [62, 63, 64] {
            bbp_write(bus, register, 0x37u8.wrapping_sub(self.lna))?;
        }
        rf_write(bus, 0, 4, 0x0a)?;
        rf_write(bus, 0, 5, 0x20)?;
        let v = rf_read(bus, 0, 4)?;
        rf_write(bus, 0, 4, v | 0x80)?;
        let bbp = bbp_read(bus, 4)? & !0x18 | 0x40;
        bbp_write(bus, 4, bbp)?;
        bbp_write(bus, 178, 0xff)?;
        bus.delay_ms(1);
        Ok(())
    }

    fn signal(&self, raw: u8) -> i8 {
        let delta = i32::from(self.rssi_offset) - i32::from(self.lna);
        (-12 - delta - i32::from(raw)).clamp(-100, -10) as i8
    }

    /// The frames of one transfer of the data endpoint: the chip puts several in one. Stops
    /// at the first length that cannot be.
    pub fn receive(&self, transfer: &[u8], f: &mut dyn FnMut(Received<'_>)) {
        /// Bytes the chip describes a frame with, before it.
        const INFO: usize = 28;
        /// Where a header that is not a multiple of four is padded.
        const L2PAD: u32 = 1 << 14;
        const DAMAGED: u32 = 1 << 8 | 1 << 9 | 1 << 10;
        let mut rest = transfer;
        // Each: 4 bytes of length, `dma` bytes, 4 bytes of trailer.
        while let Some(&[lo, hi, _, _]) = rest.first_chunk::<4>() {
            let dma = usize::from(u16::from_le_bytes([lo, hi]) & 0x3fff);
            if dma < INFO || dma % 4 != 0 || dma + 8 > rest.len() {
                return;
            }
            let (one, after) = rest.split_at(dma + 8);
            rest = after;
            let w = &one[4..4 + dma];
            let flags = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
            let len = usize::from(u16::from_le_bytes([w[6], w[7]]) & 0xfff);
            if flags & DAMAGED != 0 {
                continue;
            }
            let signal = self.signal(w[12]);
            let decrypted = flags & 1 << 16 != 0;
            let has_iv = decrypted && flags & 7 << 19 != 0;
            let body = &w[INFO..];
            if flags & L2PAD == 0 {
                if let Some(frame) = body.get(..len) {
                    f(Received { frame, signal, decrypted, has_iv });
                }
                continue;
            }
            // Two bytes of padding after the header: of 26 or 30 bytes.
            let Some(control) = body.first_chunk::<2>() else {
                continue;
            };
            let four = if control[1] & 3 == 3 { 6 } else { 0 };
            let qos = if control[0] & 0x8c == 0x88 { 2 } else { 0 };
            let header = 24 + four + qos;
            let mut joined = [0u8; 2400];
            if len >= header && len <= joined.len() && len + 2 <= body.len() {
                joined[..header].copy_from_slice(&body[..header]);
                joined[header..len].copy_from_slice(&body[header + 2..len + 2]);
                f(Received {
                    frame: &joined[..len],
                    signal,
                    decrypted,
                    has_iv,
                });
            }
        }
    }
}
