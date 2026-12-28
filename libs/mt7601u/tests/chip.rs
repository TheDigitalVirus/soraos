//! The driver against a scripted chip: registers, the firmware's upload protocol and the
//! eFUSE, as the driver it was adapted from drives them.

use std::collections::HashMap;

use sora_mt7601u::{Bus, CHUNK, Error, Firmware, HEADER_LEN, IVB_LEN, Radio, reg, request, start};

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
    /// Radio registers as written, by bank and number.
    rf: HashMap<(u8, u8), u8>,
    bbp: HashMap<u8, u8>,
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
                // The radio and baseband registers, behind one register each.
                if at == 0x0500 && v & (1 << 31) != 0 {
                    let key = (((v >> 14) & 0xf) as u8, (v >> 8) as u8 & 0x3f);
                    let value = if v & (1 << 30) != 0 {
                        self.rf.insert(key, v as u8);
                        v as u8
                    } else {
                        *self.rf.get(&key).unwrap_or(&0)
                    };
                    self.regs
                        .insert(at, v & !(1 << 31) & !0xff | u32::from(value));
                }
                if at == 0x101c && v & (1 << 17) != 0 {
                    let register = (v >> 8) as u8;
                    let value = if v & (1 << 16) != 0 {
                        // Awake; 159 answers the calibration; 47 says the sensor is done.
                        match register {
                            0 => 0x50,
                            159 => 0x0c,
                            47 => *self.bbp.get(&47).unwrap_or(&0) & !0x10,
                            r => *self.bbp.get(&r).unwrap_or(&0),
                        }
                    } else {
                        self.bbp.insert(register, v as u8);
                        v as u8
                    };
                    self.regs
                        .insert(at, v & !(1 << 17) & !0xff | u32::from(value));
                }
                // The eFUSE answers at once: the block that the address asks for.
                if at == reg::EFUSE_CTRL && v & (1 << 30) != 0 {
                    let block = ((v >> 16) & 0x3ff) as usize;
                    assert_eq!(block % 16, 0);
                    let found = block + 16 <= self.efuse.len();
                    // Above what the test fills, the eFUSE is blank.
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
        let flags = u16::from_le_bytes([data[2], data[3]]);
        if flags & (1 << 14) != 0 {
            assert_eq!(flags & 0x3800, 0x1000);
            assert_eq!(data.len(), len + 8);
            assert!(self.running);
            return Ok(());
        }
        assert_eq!(flags, 0x1000);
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

/// Answers the radio's indirect registers as an idle chip would.
fn radio_ready(chip: &mut Chip) {
    chip.regs.insert(0x1200, 0);
}

#[test]
fn the_radio_comes_up_and_tunes() {
    let file = image(1000);
    let mut chip = Chip::new();
    radio_ready(&mut chip);
    let info = start(&mut chip, &Firmware::parse(&file).unwrap()).unwrap();
    let mut radio = Radio::start(&mut chip, info.mac).unwrap();
    // Receiving and sending are on, the address is the chip's.
    assert_eq!(chip.get(0x1004), 0xc);
    assert_eq!(
        chip.get(0x1008),
        u32::from_le_bytes([0x00, 0x0c, 0x43, 0x76])
    );
    // Each channel's four radio values.
    chip.rf.clear();
    radio.tune(&mut chip, 6).unwrap();
    assert_eq!(chip.rf[&(0, 17)], 0xec);
    assert_eq!(chip.rf[&(0, 18)], 0xee);
    assert_eq!(chip.rf[&(0, 19)], 0x08);
    assert_eq!(chip.rf[&(0, 20)], 0x51);
    radio.listen(&mut chip, false).unwrap();
    assert_eq!(chip.get(0x1004), 0x4);
    radio.listen(&mut chip, true).unwrap();
    assert_eq!(chip.get(0x1004), 0xc);
    // Not a channel: nothing changes.
    chip.rf.clear();
    radio.tune(&mut chip, 0).unwrap();
    radio.tune(&mut chip, 40).unwrap();
    assert!(chip.rf.is_empty());
}

/// One frame as the chip hands it over.
fn wrapped(flags: u32, frame: &[u8], rssi: u8) -> Vec<u8> {
    let padded = frame.len().next_multiple_of(4);
    let dma = 28 + padded;
    let mut t = vec![0u8; 4 + dma + 4];
    t[..2].copy_from_slice(&(dma as u16).to_le_bytes());
    t[4..8].copy_from_slice(&flags.to_le_bytes());
    t[10..12].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    t[16] = rssi;
    t[32..32 + frame.len()].copy_from_slice(frame);
    t
}

fn frames(radio: &Radio, transfer: &[u8]) -> Vec<(Vec<u8>, i8)> {
    let mut all = Vec::new();
    radio.receive(transfer, &mut |r| all.push((r.frame.to_vec(), r.signal)));
    all
}

#[test]
fn frames_come_out_of_a_transfer() {
    let radio = Radio::default();
    let beacon: Vec<u8> = (0..41).map(|i| if i == 0 { 0x80 } else { i }).collect();
    let mut two = wrapped(0, &beacon, 40);
    two.extend(wrapped(0, &beacon[..30], 60));
    let got = frames(&radio, &two);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].0, beacon);
    assert_eq!(got[1].0, beacon[..30]);
    assert!(got[0].1 > got[1].1, "a stronger signal reads higher");
    // Damaged frames are left out, the ones after them are not.
    let mut mixed = wrapped(1 << 8, &beacon, 40);
    mixed.extend(wrapped(0, &beacon, 40));
    assert_eq!(frames(&radio, &mixed).len(), 1);
    // A QoS frame whose header the chip padded.
    let mut qos = vec![0x88u8, 0x02];
    qos.extend((2..26).map(|i| i as u8));
    qos.extend([0xaa; 8]);
    let mut padded = qos.clone();
    padded.splice(26..26, [0, 0]);
    let mut t = wrapped(1 << 14, &padded, 40);
    t[10..12].copy_from_slice(&(qos.len() as u16).to_le_bytes());
    assert_eq!(frames(&radio, &t)[0].0, qos);
}

#[test]
fn hostile_transfers_give_nothing_and_do_not_panic() {
    let radio = Radio::default();
    let good = wrapped(0, &[0x80; 32], 40);
    for len in 0..good.len() {
        assert!(frames(&radio, &good[..len]).is_empty(), "cut at {len}");
    }
    // Every byte, every value of it.
    for at in 0..good.len() {
        for v in 0..=255 {
            let mut t = good.clone();
            t[at] = v;
            frames(&radio, &t);
        }
    }
    let mut lying = good.clone();
    lying[10..12].copy_from_slice(&0xfffu16.to_le_bytes());
    assert!(frames(&radio, &lying).is_empty());
    let mut lying = wrapped(1 << 14, &[0x88; 32], 40);
    lying[10..12].copy_from_slice(&33u16.to_le_bytes());
    frames(&radio, &lying);
}

#[test]
fn joining_sets_the_access_point_and_its_keys_and_leaving_erases_them() {
    let mut chip = Chip::new();
    let mut radio = Radio::default();
    let ap = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
    radio.join(&mut chip, ap).unwrap();
    assert_eq!(chip.get(0x1010), 0x3322_1102);
    assert_eq!(chip.get(0x1014), 0x0000_5544);
    assert_eq!((chip.get(0x1808), chip.get(0x180c)), (0x3322_1102, 0x5544));
    // No key yet, and other stations' frames stay out.
    assert_eq!(chip.get(0xa804), 1);
    assert_eq!(chip.get(0x1400) & (1 << 2), 1 << 2);

    let key: [u8; 16] = core::array::from_fn(|i| i as u8 + 1);
    radio.pairwise_key(&mut chip, &key).unwrap();
    assert_eq!((chip.get(0x8020), chip.get(0x802c)), (0x0403_0201, 0x100f_0e0d));
    assert_eq!(chip.get(0x8030), 0);
    assert_eq!((chip.get(0xa008), chip.get(0xa00c)), (0x2000_0001, 0));
    assert_eq!(chip.get(0xa804), 4 << 1 | 1);
    radio.group_key(&mut chip, 2, &key).unwrap();
    assert_eq!(chip.get(0xac40), 0x0403_0201);
    assert_eq!(chip.get(0xb000), 4 << 8);

    radio.leave(&mut chip).unwrap();
    for register in [0x8020, 0x802c, 0xac40, 0xb000, 0x1010] {
        assert_eq!(chip.get(register), 0, "{register:#x}");
    }
    assert_eq!(chip.get(0xa804), 1);
    assert_eq!(chip.get(0x1400) & (1 << 2), 0);
}

#[test]
fn a_frame_is_described_for_the_chip() {
    let mut frame = [0u8; 27];
    frame[0] = 0x08;
    frame[4] = 0x02; // to one station
    let mut out = [0xaau8; sora_mt7601u::TX_BUFFER];
    let n = sora_mt7601u::transmit(&frame, true, false, &mut out).unwrap();
    // Descriptor, frame description, the frame padded to four, four zeros.
    assert_eq!(n, 4 + 20 + 28 + 4);
    let word = u32::from_le_bytes(out[..4].try_into().unwrap());
    assert_eq!(word, 48 | 1 << 19 | 2 << 25);
    assert_eq!(&out[4..12], &[0, 3, 2, 0x40, 1, 1, 27, 0]);
    assert_eq!(&out[26..28], &44u16.to_le_bytes());
    assert_eq!(&out[n - 4..n], &[0; 4]);

    // In the clear: the chip is told it has no key to use.
    sora_mt7601u::transmit(&frame, false, true, &mut out).unwrap();
    assert_eq!(u32::from_le_bytes(out[..4].try_into().unwrap()) & (1 << 24), 1 << 24);
    assert_eq!(&out[6..10], &[0, 0, 1, 0xff]);
    // To everybody: no acknowledgement to wait for, at the lowest rate.
    frame[4] = 0xff;
    sora_mt7601u::transmit(&frame, false, false, &mut out).unwrap();
    assert_eq!((out[6], out[8]), (0, 0));

    assert!(sora_mt7601u::transmit(&[0; 23], false, false, &mut out).is_none());
    assert!(sora_mt7601u::transmit(&[0; 1601], false, false, &mut out).is_none());
    assert!(sora_mt7601u::transmit(&frame, false, false, &mut out[..16]).is_none());
}
