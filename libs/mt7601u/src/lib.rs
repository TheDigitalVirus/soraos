//! MediaTek MT7601U, a USB 802.11n chip: waking it, loading its firmware and reading its
//! address. Pure: the USB requests, the firmware bytes and the delays come through [`Bus`].
//!
//! Adapted from OpenBSD's `sys/dev/usb/if_mtw.c` and `sys/dev/ic/mtwreg.h` (ISC):
//!
//! ```text
//! Copyright (c) 2008-2010 Damien Bergamini <damien.bergamini@free.fr>
//! Copyright (c) 2013-2014 Kevin Lo
//! Copyright (c) 2021 James Hastings
//!
//! Permission to use, copy, modify, and distribute this software for any
//! purpose with or without fee is hereby granted, provided that the above
//! copyright notice and this permission notice appear in all copies.
//!
//! THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
//! WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
//! MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
//! ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
//! WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
//! ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
//! OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
//! ```
//!
//! [`Radio`] brings the radio up, gives the frames that arrive and joins an access point;
//! [`transmit`] makes a frame ready to send.
//!
//! QEMU does not emulate this chip; the tests in `tests/chip.rs` script one. Linux's
//! `mt7601u` was consulted where noted (no code taken).
//!
//! Left out: every other chip of the family (MT7610U, MT7612U), 802.11n rates and choosing a
//! rate by how the link does.
#![no_std]
#![forbid(unsafe_code)]

mod link;
mod radio;
mod tables;

pub use link::{MAX_FRAME, TX_BUFFER, transmit};
pub use radio::{CHANNELS, RX_BUFFER, Radio, Received};

/// Vendor and product of the sticks that have this chip.
pub const IDS: &[(u16, u16)] = &[
    (0x0e8d, 0x760a),
    (0x0e8d, 0x760b),
    (0x13d3, 0x3431),
    (0x13d3, 0x3434),
    (0x148f, 0x7601),
    (0x148f, 0x760a),
    (0x148f, 0x760b),
    (0x148f, 0x760c),
    (0x148f, 0x760d),
    (0x2001, 0x3d04),
    (0x2717, 0x4106),
    (0x2955, 0x0001),
    (0x2955, 0x1001),
    (0x2a5f, 0x1000),
    (0x7392, 0x7710),
];

/// Vendor requests (`bRequest`).
pub mod request {
    pub const RESET: u8 = 0x01;
    pub const WRITE_2: u8 = 0x02;
    pub const READ_REGION: u8 = 0x07;
    pub const WRITE_CFG: u8 = 0x46;
    pub const READ_CFG: u8 = 0x47;
}

/// Registers.
pub mod reg {
    pub const ASIC_VER: u16 = 0x0000;
    pub const EFUSE_CTRL: u16 = 0x0024;
    pub const EFUSE_DATA0: u16 = 0x0028;
    pub const OSC_CTRL: u16 = 0x0038;
    pub const WLAN_CTRL: u16 = 0x0080;
    pub const MCU_DMA_ADDR: u16 = 0x0230;
    pub const MCU_DMA_LEN: u16 = 0x0234;
    pub const USB_DMA_CFG: u16 = 0x0238;
    pub const MCU_COM_REG1: u16 = 0x0734;
    pub const FCE_PSE_CTRL: u16 = 0x0800;
    pub const TX_CPU_FCE_BASE: u16 = 0x09a0;
    pub const TX_CPU_FCE_MAX_COUNT: u16 = 0x09a4;
    pub const MCU_FW_IDX: u16 = 0x09a8;
    pub const FCE_PDMA: u16 = 0x09c4;
    pub const FCE_SKIP_FS: u16 = 0x0a6c;
    pub const MAC_VER_ID: u16 = 0x1000;
}

const WLAN_EN: u32 = 1 << 0;
const WLAN_CLK_EN: u32 = 1 << 1;
const OSC_EN: u32 = 1 << 31;
const OSC_CAL_REQ: u32 = 1 << 30;
const USB_RX_EN: u32 = 1 << 22;
const USB_TX_EN: u32 = 1 << 23;
const MCU_READY: u32 = 1;
const CHUNK_DONE: u32 = 1 << 31;
const EFUSE_KICK: u32 = 1 << 30;
const EFUSE_ADDRESS: u32 = 0x03ff_0000;
const EFUSE_MODE: u32 = 0x0000_00c0;
const EFUSE_NOT_FOUND: u32 = 0x3f;
/// eFUSE word addresses of the MAC address.
const EEPROM_MAC: u16 = 0x02;

/// The part of the image that goes to the chip by a control request, not by bulk.
pub const IVB_LEN: usize = 0x40;
/// Bytes of the header of the firmware file.
pub const HEADER_LEN: usize = 32;
/// Longest piece of firmware in one bulk transfer.
pub const CHUNK: usize = 0x2000;
/// Bytes a bulk transfer adds to its piece: the descriptor before and the padding after.
pub const OVERHEAD: usize = 8;
/// Descriptor flags: data for the microcontroller.
const TXD_MCU: u16 = 2 << 11;

/// What the driver needs of the machine.
pub trait Bus {
    /// A vendor request that reads (`bmRequestType` 0xc0).
    fn read(&mut self, request: u8, value: u16, index: u16, buf: &mut [u8]) -> Result<(), Error>;
    /// A vendor request that writes (`bmRequestType` 0x40).
    fn write(&mut self, request: u8, value: u16, index: u16, data: &[u8]) -> Result<(), Error>;
    /// A transfer to the first bulk OUT endpoint, the microcontroller's.
    fn command(&mut self, data: &[u8]) -> Result<(), Error>;
    fn delay_ms(&mut self, ms: u32);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// A USB transfer failed.
    Usb,
    /// The chip did not answer in time; the text says what was waited for.
    Timeout(&'static str),
    /// The firmware file is not one.
    Firmware(&'static str),
    /// Another chip of the family.
    NotThisChip(u16),
    /// The eFUSE holds no usable address.
    NoAddress,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Usb => f.write_str("a USB transfer failed"),
            Error::Timeout(what) => write!(f, "timed out waiting for {what}"),
            Error::Firmware(why) => write!(f, "bad firmware: {why}"),
            Error::NotThisChip(id) => write!(f, "chip {id:04x} is not an MT7601"),
            Error::NoAddress => f.write_str("the chip has no MAC address"),
        }
    }
}

/// A firmware file, checked.
pub struct Firmware<'a> {
    /// The code, without the interrupt vectors.
    code: &'a [u8],
    ivb: &'a [u8],
    pub build: u16,
    pub version: u16,
}

impl<'a> Firmware<'a> {
    /// Header (lengths of the two memories, version, build time), then the code, whose
    /// first [`IVB_LEN`] bytes are the interrupt vectors, then the data. The MT7601's file
    /// has no data part, and this driver takes no other.
    pub fn parse(file: &'a [u8]) -> Result<Self, Error> {
        let Some((head, body)) = file.split_at_checked(HEADER_LEN) else {
            return Err(Error::Firmware("shorter than its header"));
        };
        let word = |at| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (code_len, data_len) = (word(0) as usize, word(4));
        if data_len != 0 {
            return Err(Error::Firmware("has a data part"));
        }
        if code_len != body.len() {
            return Err(Error::Firmware("not the length its header says"));
        }
        if code_len <= IVB_LEN || code_len % 4 != 0 || code_len > 0x8_0000 {
            return Err(Error::Firmware("impossible code length"));
        }
        let (ivb, code) = body.split_at(IVB_LEN);
        Ok(Firmware {
            code,
            ivb,
            build: u16::from_le_bytes([head[8], head[9]]),
            version: u16::from_le_bytes([head[10], head[11]]),
        })
    }
}

/// What the chip says of itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Info {
    pub asic: u32,
    pub mac_version: u32,
    pub mac: [u8; 6],
}

fn read32<B: Bus>(bus: &mut B, register: u16) -> Result<u32, Error> {
    let mut b = [0u8; 4];
    bus.read(request::READ_REGION, 0, register, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn write32<B: Bus>(bus: &mut B, register: u16, value: u32) -> Result<(), Error> {
    bus.write(request::WRITE_2, value as u16, register, &[])?;
    bus.write(request::WRITE_2, (value >> 16) as u16, register + 2, &[])
}

fn read_cfg<B: Bus>(bus: &mut B, register: u16) -> Result<u32, Error> {
    let mut b = [0u8; 4];
    bus.read(request::READ_CFG, 0, register, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn write_cfg<B: Bus>(bus: &mut B, register: u16, value: u32) -> Result<(), Error> {
    bus.write(request::WRITE_CFG, 0, register, &value.to_le_bytes())
}

/// Reads `register` until it holds neither all zeros nor all ones.
fn wait_present<B: Bus>(bus: &mut B, register: u16, what: &'static str) -> Result<u32, Error> {
    for _ in 0..100 {
        let v = read32(bus, register)?;
        if v != 0 && v != u32::MAX {
            return Ok(v);
        }
        bus.delay_ms(1);
    }
    Err(Error::Timeout(what))
}

/// Powers the radio's side of the chip and its clock.
fn wlan_enable<B: Bus>(bus: &mut B) -> Result<(), Error> {
    let mut v = read32(bus, reg::WLAN_CTRL)?;
    v &= !WLAN_CLK_EN;
    v |= WLAN_EN;
    write32(bus, reg::WLAN_CTRL, v)?;
    bus.delay_ms(2);
    write32(bus, reg::WLAN_CTRL, v | WLAN_CLK_EN)?;
    bus.delay_ms(2);
    let osc = read32(bus, reg::OSC_CTRL)? | OSC_EN;
    write32(bus, reg::OSC_CTRL, osc)?;
    write32(bus, reg::OSC_CTRL, osc | OSC_CAL_REQ)
}

/// Loads the firmware, unless it already runs (the chip keeps it across a warm reboot).
/// Returns whether it was sent.
fn load<B: Bus>(bus: &mut B, fw: &Firmware<'_>) -> Result<bool, Error> {
    if read_cfg(bus, reg::MCU_DMA_ADDR)? == MCU_READY {
        return Ok(false);
    }
    write32(bus, reg::FCE_PDMA, 0)?;
    write32(bus, reg::FCE_PSE_CTRL, 0)?;
    write32(bus, reg::USB_DMA_CFG, USB_TX_EN | USB_RX_EN)?;
    write32(bus, reg::FCE_PSE_CTRL, 1)?;
    write32(bus, reg::TX_CPU_FCE_BASE, 0x40_0230)?;
    write32(bus, reg::TX_CPU_FCE_MAX_COUNT, 1)?;
    write32(bus, reg::MCU_FW_IDX, 1)?;
    write32(bus, reg::FCE_PDMA, 0x44)?;
    write32(bus, reg::FCE_SKIP_FS, 3)?;

    let mut piece = [0u8; CHUNK + OVERHEAD];
    for (i, chunk) in fw.code.chunks(CHUNK).enumerate() {
        let len = chunk.len();
        piece[..2].copy_from_slice(&(len as u16).to_le_bytes());
        piece[2..4].copy_from_slice(&TXD_MCU.to_le_bytes());
        piece[4..4 + len].copy_from_slice(chunk);
        piece[4 + len..len + OVERHEAD].fill(0);
        let at = IVB_LEN + i * CHUNK;
        write_cfg(bus, reg::MCU_DMA_ADDR, at as u32)?;
        write_cfg(bus, reg::MCU_DMA_LEN, (len as u32) << 16)?;
        bus.command(&piece[..len + OVERHEAD])?;
        // One more descriptor for the chip to take (as Linux does; OpenBSD writes the
        // number it read).
        let index = read32(bus, reg::MCU_FW_IDX)?;
        write32(bus, reg::MCU_FW_IDX, index.wrapping_add(1))?;
        // Linux waits here for the chip to have the piece; OpenBSD goes on. Waited for,
        // but not held against a chip that never says it.
        for _ in 0..50 {
            if read32(bus, reg::MCU_COM_REG1)? & CHUNK_DONE != 0 {
                break;
            }
            bus.delay_ms(1);
        }
    }

    // The vectors, which also start the microcontroller.
    bus.write(request::RESET, 0x12, 0, fw.ivb)?;
    bus.delay_ms(10);
    for _ in 0..100 {
        if read_cfg(bus, reg::MCU_DMA_ADDR)? & MCU_READY != 0 {
            return Ok(true);
        }
        bus.delay_ms(10);
    }
    Err(Error::Timeout("the firmware to start"))
}

/// Word `word` of the eFUSE; all ones where nothing was written.
fn efuse<B: Bus>(bus: &mut B, word: u16) -> Result<u16, Error> {
    let byte = u32::from(word) * 2;
    let mut ctrl = read32(bus, reg::EFUSE_CTRL)?;
    ctrl &= !(EFUSE_MODE | EFUSE_ADDRESS);
    ctrl |= (byte & !0xf) << 16 | EFUSE_KICK;
    write32(bus, reg::EFUSE_CTRL, ctrl)?;
    let mut tries = 0;
    loop {
        ctrl = read32(bus, reg::EFUSE_CTRL)?;
        if ctrl & EFUSE_KICK == 0 {
            break;
        }
        tries += 1;
        if tries == 100 {
            return Err(Error::Timeout("the eFUSE"));
        }
        bus.delay_ms(1);
    }
    if ctrl & EFUSE_NOT_FOUND == EFUSE_NOT_FOUND {
        return Ok(0xffff);
    }
    // A block of 16 bytes is in four registers.
    let data = read32(bus, reg::EFUSE_DATA0 + (byte & 0xc) as u16)?;
    Ok(if byte & 2 != 0 {
        (data >> 16) as u16
    } else {
        data as u16
    })
}

fn address<B: Bus>(bus: &mut B) -> Result<[u8; 6], Error> {
    let mut mac = [0u8; 6];
    for (i, pair) in mac.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        pair.copy_from_slice(&efuse(bus, EEPROM_MAC + i as u16)?.to_le_bytes());
    }
    // Neither empty nor a group address.
    if mac == [0; 6] || mac[0] & 1 != 0 {
        return Err(Error::NoAddress);
    }
    Ok(mac)
}

/// Wakes the chip, gives it its firmware and asks who it is.
pub fn start<B: Bus>(bus: &mut B, fw: &Firmware<'_>) -> Result<Info, Error> {
    let asic = wait_present(bus, reg::ASIC_VER, "the chip")?;
    if asic >> 16 != 0x7601 {
        return Err(Error::NotThisChip((asic >> 16) as u16));
    }
    wlan_enable(bus)?;
    load(bus, fw)?;
    let dma = read32(bus, reg::USB_DMA_CFG)?;
    write32(bus, reg::USB_DMA_CFG, dma | USB_RX_EN | USB_TX_EN)?;
    let mac_version = wait_present(bus, reg::MAC_VER_ID, "the MAC")?;
    Ok(Info {
        asic,
        mac_version,
        mac: address(bus)?,
    })
}
