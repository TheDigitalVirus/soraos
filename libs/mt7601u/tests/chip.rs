//! The driver against a scripted chip: registers, the firmware's upload protocol and the
//! eFUSE, as the driver it was adapted from drives them.

use std::collections::HashMap;

use sora_mt7601u::{Bus, CHUNK, Error, Firmware, HEADER_LEN, IVB_LEN, reg, request, start};

#[derive(Default)]
struct Chip {
    regs: HashMap<u16, u32>,
    /// Instruction memory, as written by bulk transfers.
    memory: Vec<u8>,
    ivb: Vec<u8>,
    running: bool,
    efuse: [u8; 32],
    commands: usize,
    /// The vectors arrive and nothing starts.
    stillborn: bool,
    unplugged: bool,
    waited_ms: u32,
}

const MAC: [u8; 6] = [0x00, 0x0c, 0x43, 0x76, 0x01, 0x99];

impl Chip {
    fn new() -> Self {
        let mut c = Chip::default();
        c.regs.insert(reg::ASIC_VER, 0x7601_0500);
        c.regs.insert(reg::MAC_VER_ID, 0x7601_0500);
        c.efuse[4..10].copy_from_slice(&MAC);
        c
    }
    fn get(&self, r: u16) -> u32 {
        *self.regs.get(&r).unwrap_or(&0)
    }
}

impl Bus for Chip {
    fn read(&mut self, req: u8, value: u16, index: u16, buf: &mut [u8]) -> Result<(), Error> {
        if self.unplugged {
            return Err(Error::Usb);
        }
        assert_eq!(value, 0);
        assert_eq!(buf.len(), 4);
        let v = match req {
            request::READ_REGION => self.get(index),
            request::READ_CFG => {
                assert_eq!(index, reg::MCU_DMA_ADDR);
                if self.running { 1 } else { self.get(index) }
            }
            other => panic!("unknown read request {other}"),
        };
        buf.copy_from_slice(&v.to_le_bytes());
        Ok(())
    }

    fn write(&mut self, req: u8, value: u16, index: u16, data: &[u8]) -> Result<(), Error> {
        if self.unplugged {
            return Err(Error::Usb);
        }
        match req {
            request::WRITE_2 => {
                assert!(data.is_empty());
                let (at, shift) = (index & !3, (index & 2) * 8);
                let v = self.get(at) & !(0xffff << shift) | u32::from(value) << shift;
                self.regs.insert(at, v);
                // The eFUSE answers at once: the block that the address asks for.
                if at == reg::EFUSE_CTRL && v & (1 << 30) != 0 {
                    let block = ((v >> 16) & 0x3ff) as usize;
                    assert_eq!(block % 16, 0);
                    let found = block + 16 <= self.efuse.len();
                    if found {
                        for i in 0..4 {
                            let b = &self.efuse[block + 4 * i..block + 4 * i + 4];
                            let w = u32::from_le_bytes(b.try_into().unwrap());
                            self.regs.insert(reg::EFUSE_DATA0 + 4 * i as u16, w);
                        }
                    }
                    let done = v & !(1 << 30) & !0x3f | if found { 0 } else { 0x3f };
                    self.regs.insert(at, done);
                }
            }
            request::WRITE_CFG => {
                assert_eq!(value, 0);
                self.regs
                    .insert(index, u32::from_le_bytes(data.try_into().unwrap()));
            }
            request::RESET => {
                assert_eq!((value, index), (0x12, 0));
                self.ivb = data.to_vec();
                self.running = !self.stillborn;
            }
            other => panic!("unknown write request {other}"),
        }
        Ok(())
    }

    fn command(&mut self, data: &[u8]) -> Result<(), Error> {
        let len = usize::from(u16::from_le_bytes([data[0], data[1]]));
        assert_eq!(u16::from_le_bytes([data[2], data[3]]), 0x1000);
        assert_eq!(data.len(), len + 8);
        assert_eq!(data[4 + len..], [0; 4]);
        assert_eq!(self.get(reg::MCU_DMA_LEN), (len as u32) << 16);
        // The chip only takes a piece that its counter allows.
        assert_eq!(self.get(reg::MCU_FW_IDX), 1 + self.commands as u32);
        assert_eq!(self.get(reg::FCE_PDMA), 0x44);
        assert_eq!(self.get(reg::TX_CPU_FCE_BASE), 0x40_0230);
        let at = self.get(reg::MCU_DMA_ADDR) as usize;
        self.memory.resize(self.memory.len().max(at + len), 0);
        self.memory[at..at + len].copy_from_slice(&data[4..4 + len]);
        self.commands += 1;
        self.regs.insert(reg::MCU_COM_REG1, 1 << 31);
        Ok(())
    }

    fn delay_ms(&mut self, ms: u32) {
        self.waited_ms += ms;
    }
}

/// A firmware file with `len` bytes of code, vectors included.
fn image(len: usize) -> Vec<u8> {
    let mut f = vec![0u8; HEADER_LEN];
    f[..4].copy_from_slice(&(len as u32).to_le_bytes());
    f[8..10].copy_from_slice(&0x7640u16.to_le_bytes());
    f[10..12].copy_from_slice(&0x0100u16.to_le_bytes());
    f.extend((0..len).map(|i| (i % 251) as u8));
    f
}

#[test]
fn the_firmware_arrives_whole_and_the_chip_says_who_it_is() {
    let file = image(3 * CHUNK + 100);
    let fw = Firmware::parse(&file).unwrap();
    assert_eq!((fw.build, fw.version), (0x7640, 0x0100));
    let mut chip = Chip::new();
    let info = start(&mut chip, &fw).unwrap();
    assert_eq!(info.mac, MAC);
    assert_eq!(info.asic, 0x7601_0500);
    assert_eq!(chip.ivb, file[HEADER_LEN..HEADER_LEN + IVB_LEN]);
    assert_eq!(chip.memory[IVB_LEN..], file[HEADER_LEN + IVB_LEN..]);
    assert_eq!(chip.commands, 4);
    assert!(chip.running);
    assert_ne!(chip.get(reg::WLAN_CTRL) & 3, 0);
}

#[test]
fn a_running_firmware_is_not_sent_again() {
    let file = image(1000);
    let mut chip = Chip::new();
    chip.running = true;
    start(&mut chip, &Firmware::parse(&file).unwrap()).unwrap();
    assert_eq!(chip.commands, 0);
    assert!(chip.ivb.is_empty());
}

#[test]
fn a_firmware_that_does_not_start_is_an_error_after_a_while() {
    let file = image(1000);
    let mut chip = Chip::new();
    chip.stillborn = true;
    let e = start(&mut chip, &Firmware::parse(&file).unwrap()).unwrap_err();
    assert_eq!(e, Error::Timeout("the firmware to start"));
    assert!(chip.waited_ms >= 1000);
}

#[test]
fn another_chip_no_chip_and_no_address() {
    let file = image(1000);
    let fw = Firmware::parse(&file).unwrap();
    let mut chip = Chip::new();
    chip.regs.insert(reg::ASIC_VER, 0x7612_0000);
    assert_eq!(start(&mut chip, &fw), Err(Error::NotThisChip(0x7612)));
    assert_eq!(chip.commands, 0);
    chip.regs.insert(reg::ASIC_VER, u32::MAX);
    assert_eq!(start(&mut chip, &fw), Err(Error::Timeout("the chip")));
    let mut chip = Chip::new();
    chip.efuse = [0; 32];
    assert_eq!(start(&mut chip, &fw), Err(Error::NoAddress));
    let mut chip = Chip::new();
    chip.efuse = [0xff; 32];
    assert_eq!(start(&mut chip, &fw), Err(Error::NoAddress));
    let mut chip = Chip::new();
    chip.unplugged = true;
    assert_eq!(start(&mut chip, &fw), Err(Error::Usb));
}

#[test]
fn files_that_are_not_firmware() {
    let good = image(1000);
    assert!(Firmware::parse(&good).is_ok());
    assert!(Firmware::parse(&good[..10]).is_err());
    assert!(Firmware::parse(&good[..good.len() - 4]).is_err());
    assert!(Firmware::parse(&image(IVB_LEN)).is_err());
    assert!(Firmware::parse(&image(1001)).is_err());
    let mut data_part = good.clone();
    data_part[4] = 4;
    assert!(Firmware::parse(&data_part).is_err());
    // A download that answered with a page instead.
    assert!(Firmware::parse(b"404: Not Found").is_err());
}

/// `SORA_MT7601U_FW=mt7601u.bin cargo test -p sora-mt7601u -- --ignored`: the real file.
#[test]
#[ignore]
fn the_real_firmware() {
    let path = std::env::var("SORA_MT7601U_FW").expect("SORA_MT7601U_FW");
    let file = std::fs::read(path).unwrap();
    let fw = Firmware::parse(&file).unwrap();
    let mut chip = Chip::new();
    start(&mut chip, &fw).unwrap();
    assert_eq!(chip.memory.len(), file.len() - HEADER_LEN);
}
