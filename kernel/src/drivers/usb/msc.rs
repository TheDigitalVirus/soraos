//! USB mass storage (pendrives, USB disks and card readers) as block devices `usb0`, `usb1`, ...
//! in the order they are found: SCSI commands over the bulk-only transport.
//!
//! One command at a time per disk, straight to and from the caller's buffer, up to 64 KiB.
//! A command the disk refuses fails, after its reason has been read. A transport that goes
//! wrong (a command that does not come back, a status that is not one) takes the disk out of
//! service: its slot is disabled first, so nothing is written into a buffer given back.
//!
//! These are somebody's disks: a blank one is not formatted unless `data=` names it
//! ([`BlockDevice::may_format`]).
//!
//! Not done: more than the first logical unit, UAS, reset recovery, hot-plug.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;

use super::desc::StorageInterface;
use super::xhci::{Controller, Device, SHORT_PACKET, STALLED, SUCCESS};
use crate::arch::cpu;
use crate::drivers::block::{self, BlockDevice, BlockError};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::PAGE_SIZE;
use crate::sync::Mutex;
use crate::{info, sched, warn};

const MAX_TRANSFER: usize = 64 * 1024;

// SCSI operations.
const TEST_UNIT_READY: u8 = 0x00;
const REQUEST_SENSE: u8 = 0x03;
const INQUIRY: u8 = 0x12;
const MODE_SENSE_6: u8 = 0x1a;
const READ_CAPACITY_10: u8 = 0x25;
const READ_10: u8 = 0x28;
const WRITE_10: u8 = 0x2a;
const SYNCHRONIZE_CACHE_10: u8 = 0x35;
const READ_16: u8 = 0x88;
const WRITE_16: u8 = 0x8a;
/// "Service action in", of which action 0x10 is READ CAPACITY (16).
const SERVICE_IN: u8 = 0x9e;

// Sense keys.
const ILLEGAL_REQUEST: u8 = 5;
const UNIT_ATTENTION: u8 = 6;
/// Additional sense code: no medium in the drive.
const NO_MEDIUM: u8 = 0x3a;

// Where things are in a disk's own page: the command and status wrappers, and the data of
// the commands the driver sends for itself.
const CBW: usize = 0;
const CSW: usize = 64;
const DATA: usize = 512;
const CBW_LEN: usize = 31;
const CSW_LEN: usize = 13;
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;

/// Why a command failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// The disk refused it; why, as sense key and additional code.
    Refused { key: u8, code: u8 },
    /// The disk cannot be talked to any more.
    Gone,
}

/// The data of a command: kernel memory, borrowed by the caller for as long as the command.
#[derive(Clone, Copy)]
enum Data {
    None,
    In(usize, usize),
    Out(usize, usize),
}

/// The command block for reading or writing `blocks` blocks at `lba`: the 10-byte one where
/// the numbers fit, else the 16-byte one. Returns it and its length.
fn rw_command(write: bool, lba: u64, blocks: u32) -> ([u8; 16], usize) {
    let mut c = [0u8; 16];
    match (u32::try_from(lba), u16::try_from(blocks)) {
        // The last block of the request must still be addressable.
        (Ok(at), Ok(n)) if lba + u64::from(blocks) <= 1 << 32 => {
            c[0] = if write { WRITE_10 } else { READ_10 };
            c[2..6].copy_from_slice(&at.to_be_bytes());
            c[7..9].copy_from_slice(&n.to_be_bytes());
            (c, 10)
        }
        _ => {
            c[0] = if write { WRITE_16 } else { READ_16 };
            c[2..10].copy_from_slice(&lba.to_be_bytes());
            c[10..14].copy_from_slice(&blocks.to_be_bytes());
            (c, 16)
        }
    }
}

/// The command wrapper that carries `cdb`.
fn wrapper(tag: u32, len: usize, towards_host: bool, cdb: &[u8]) -> [u8; CBW_LEN] {
    let mut w = [0u8; CBW_LEN];
    w[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
    w[4..8].copy_from_slice(&tag.to_le_bytes());
    w[8..12].copy_from_slice(&(len as u32).to_le_bytes());
    w[12] = if towards_host { 0x80 } else { 0 };
    w[14] = cdb.len() as u8;
    w[15..15 + cdb.len()].copy_from_slice(cdb);
    w
}

/// The status wrapper of the command `tag`: how much of the data did not move, and the status.
fn status(s: &[u8; CSW_LEN], tag: u32) -> Option<(usize, u8)> {
    let word = |at: usize| u32::from_le_bytes([s[at], s[at + 1], s[at + 2], s[at + 3]]);
    (word(0) == CSW_SIGNATURE && word(4) == tag).then(|| (word(8) as usize, s[12]))
}

/// The way to a disk: its device and endpoints.
struct Link {
    ctrl: &'static Controller,
    dev: Device,
    /// Device context indexes of the bulk endpoints.
    in_dci: u8,
    out_dci: u8,
    page: DmaBuf,
    tag: u32,
    dead: bool,
}

impl Link {
    /// The disk is not talked to again. Its transfers are stopped before this returns.
    fn give_up(&mut self, why: &str) -> Fault {
        if !self.dead {
            warn!(
                "usb: slot {}: {why}: the disk is out of service",
                self.dev.slot
            );
            self.dead = true;
            self.ctrl.abandon(self.dev.slot);
        }
        Fault::Gone
    }

    /// Runs one bulk transfer; returns its completion code and what did not move of the
    /// last part that ran.
    fn bulk(&mut self, dci: u8, segments: &[(u64, u32)]) -> Result<(u32, usize), Fault> {
        match self.ctrl.bulk(self.dev.slot, dci, segments) {
            Ok(e) => Ok((e.code(), e.residue())),
            Err(why) => Err(self.give_up(why)),
        }
    }

    fn clear_halt(&mut self, dci: u8) -> Result<(), Fault> {
        match self.ctrl.clear_halt(&mut self.dev, dci) {
            Ok(()) => Ok(()),
            Err(why) => Err(self.give_up(why)),
        }
    }

    /// Sends `cdb` with its data; returns how many bytes of the data moved.
    fn exchange(&mut self, cdb: &[u8], data: Data) -> Result<Result<usize, ()>, Fault> {
        if self.dead {
            return Err(Fault::Gone);
        }
        let (va, len, towards_host) = match data {
            Data::None => (0, 0, false),
            Data::In(va, len) => (va, len, true),
            Data::Out(va, len) => (va, len, false),
        };
        self.tag = self.tag.wrapping_add(1);
        let w = wrapper(self.tag, len, towards_host, cdb);
        self.page.write_bytes(CBW, &w);
        let at = self.page.pa(CBW).as_u64();
        let (out, inp) = (self.out_dci, self.in_dci);
        if self.bulk(out, &[(at, CBW_LEN as u32)])?.0 != SUCCESS {
            return Err(self.give_up("a command is not taken"));
        }
        if len > 0 {
            let mut segments = [(0u64, 0u32); MAX_TRANSFER / PAGE_SIZE + 1];
            let n = match block::segments(va, len, &mut segments) {
                Ok(n) => n,
                Err(_) => return Err(self.give_up("a buffer that is not the kernel's")),
            };
            let dci = if towards_host { inp } else { out };
            match self.bulk(dci, &segments[..n])?.0 {
                SUCCESS | SHORT_PACKET => {}
                // The disk ends the data early this way; the status says why.
                STALLED => self.clear_halt(dci)?,
                _ => return Err(self.give_up("a transfer failed")),
            }
        }
        let at = self.page.pa(CSW).as_u64();
        let mut tries = 0;
        let got = loop {
            self.page.write_bytes(CSW, &[0; CSW_LEN]);
            match self.bulk(inp, &[(at, CSW_LEN as u32)])? {
                (SUCCESS | SHORT_PACKET, residue) => break CSW_LEN.saturating_sub(residue),
                (STALLED, _) if tries == 0 => self.clear_halt(inp)?,
                _ => return Err(self.give_up("no status")),
            }
            tries += 1;
        };
        cpu::io_barrier();
        let mut s = [0u8; CSW_LEN];
        self.page.read_bytes(CSW, &mut s);
        match status(&s, self.tag) {
            Some((residue, 0)) if got == CSW_LEN => Ok(Ok(len.saturating_sub(residue))),
            Some((_, 1)) if got == CSW_LEN => Ok(Err(())),
            _ => Err(self.give_up("a bad status")),
        }
    }

    /// As [`Self::exchange`], asking a disk that refuses why.
    fn command(&mut self, cdb: &[u8], data: Data) -> Result<usize, Fault> {
        match self.exchange(cdb, data)? {
            Ok(n) => Ok(n),
            Err(()) => {
                let sense = Data::In(self.page.va(DATA), 18);
                let request = [REQUEST_SENSE, 0, 0, 0, 18, 0];
                let got = self.exchange(&request, sense)?.unwrap_or(0);
                let mut s = [0u8; 18];
                self.page.read_bytes(DATA, &mut s);
                Err(if got >= 14 {
                    Fault::Refused {
                        key: s[2] & 0x0f,
                        code: s[12],
                    }
                } else {
                    Fault::Refused { key: 0, code: 0 }
                })
            }
        }
    }

    /// A command of the driver's own that reads up to `buf.len()` bytes (at most half a page).
    fn read_into(&mut self, cdb: &[u8], buf: &mut [u8]) -> Result<usize, Fault> {
        self.page.write_bytes(DATA, &alloc::vec![0; buf.len()]);
        let data = Data::In(self.page.va(DATA), buf.len());
        let n = self.command(cdb, data)?;
        cpu::io_barrier();
        self.page.read_bytes(DATA, buf);
        Ok(n)
    }

    /// Waits for a disk that is still getting ready, for some seconds.
    fn ready(&mut self) -> Result<(), &'static str> {
        for _ in 0..50 {
            match self.command(&[TEST_UNIT_READY, 0, 0, 0, 0, 0], Data::None) {
                Ok(_) => return Ok(()),
                Err(Fault::Refused {
                    code: NO_MEDIUM, ..
                }) => return Err("no medium in it"),
                Err(Fault::Refused { .. }) => sched::sleep(Duration::from_millis(100)),
                Err(Fault::Gone) => return Err("the disk is gone"),
            }
        }
        Err("does not get ready")
    }

    /// What the disk is and how big it is.
    fn identify(&mut self) -> Result<Identity, &'static str> {
        let mut inquiry = [0u8; 36];
        let n = self
            .read_into(&[INQUIRY, 0, 0, 0, 36, 0], &mut inquiry)
            .map_err(|_| "INQUIRY failed")?;
        // Disks, and "reduced block command" disks.
        if n < 36 || !matches!(inquiry[0] & 0x1f, 0 | 0x0e) {
            return Err("not a disk");
        }
        let text = |b: &[u8]| {
            let s: String = b
                .iter()
                .map(|&c| {
                    if (b' '..=b'~').contains(&c) {
                        c as char
                    } else {
                        ' '
                    }
                })
                .collect();
            String::from(s.trim())
        };
        let model = format!("{} {}", text(&inquiry[8..16]), text(&inquiry[16..32]));
        self.ready()?;
        let mut c = [0u8; 32];
        let ten = [READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        if self
            .read_into(&ten, &mut c[..8])
            .map_err(|_| "no capacity")?
            < 8
        {
            return Err("no capacity");
        }
        let mut last = u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]]));
        let mut block = u32::from_be_bytes([c[4], c[5], c[6], c[7]]) as usize;
        if last == u64::from(u32::MAX) {
            // Larger than the 10-byte command can say.
            let mut sixteen = [0u8; 16];
            (sixteen[0], sixteen[1], sixteen[13]) = (SERVICE_IN, 0x10, 32);
            if self
                .read_into(&sixteen, &mut c)
                .map_err(|_| "no capacity")?
                < 12
            {
                return Err("no capacity");
            }
            last = u64::from_be_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            block = u32::from_be_bytes([c[8], c[9], c[10], c[11]]) as usize;
        }
        if !block.is_power_of_two() || !(512..=4096).contains(&block) {
            return Err("unsupported block size");
        }
        let blocks = last
            .checked_add(1)
            .filter(|b| b.checked_mul(block as u64).is_some());
        let blocks = blocks.ok_or("bad capacity")?;
        // The write-protect bit of the mode parameters; a disk need not answer this.
        let mut mode = [0u8; 192];
        let request = [MODE_SENSE_6, 0, 0x3f, 0, 192, 0];
        let read_only = match self.read_into(&request, &mut mode) {
            Ok(n) => n >= 4 && mode[2] & 0x80 != 0,
            Err(Fault::Refused { .. }) => false,
            Err(Fault::Gone) => return Err("the disk is gone"),
        };
        Ok(Identity {
            model,
            block_size: block,
            blocks,
            read_only,
        })
    }
}

struct Identity {
    model: String,
    block_size: usize,
    blocks: u64,
    read_only: bool,
}

struct Disk {
    name: String,
    serial: String,
    id: Identity,
    link: Mutex<Link>,
}

/// Identifies the disk behind a mass storage interface and registers it. The endpoints are
/// configured already.
pub(super) fn attach(
    ctrl: &'static Controller,
    dev: Device,
    interface: &StorageInterface,
    serial: String,
) -> Result<(), &'static str> {
    let mut link = Link {
        ctrl,
        in_dci: 2 * interface.bulk_in.number + 1,
        out_dci: 2 * interface.bulk_out.number,
        page: DmaBuf::new(PAGE_SIZE).ok_or("no memory")?,
        tag: 0,
        dead: false,
        dev,
    };
    let id = link.identify()?;
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("usb{}", NEXT.fetch_add(1, Ordering::Relaxed));
    info!(
        "usb: {} \"{}\" {} MiB ({} x {} B blocks){} {}",
        name,
        id.model,
        (id.blocks * id.block_size as u64) >> 20,
        id.blocks,
        id.block_size,
        if id.read_only { " write-protected" } else { "" },
        link.dev.place()
    );
    block::register(Arc::new(Disk {
        name,
        serial,
        id,
        link: Mutex::new(link),
    }));
    Ok(())
}

impl Disk {
    /// Reads or writes, split into commands.
    fn transfer(&self, write: bool, lba: u64, va: usize, len: usize) -> Result<(), BlockError> {
        let bs = self.id.block_size;
        for off in (0..len).step_by(MAX_TRANSFER) {
            let n = MAX_TRANSFER.min(len - off);
            let (cdb, size) = rw_command(write, lba + (off / bs) as u64, (n / bs) as u32);
            let data = if write {
                Data::Out(va + off, n)
            } else {
                Data::In(va + off, n)
            };
            let mut link = self.link.lock();
            let mut tries = 0;
            loop {
                match link.command(&cdb[..size], data) {
                    Ok(moved) if moved == n => break,
                    // The disk reports a change of its own once, instead of the command.
                    Err(Fault::Refused {
                        key: UNIT_ATTENTION,
                        ..
                    }) if tries < 2 => tries += 1,
                    _ => return Err(BlockError::Io),
                }
            }
        }
        Ok(())
    }
}

impl BlockDevice for Disk {
    fn name(&self) -> &str {
        &self.name
    }

    fn block_size(&self) -> usize {
        self.id.block_size
    }

    fn num_blocks(&self) -> u64 {
        self.id.blocks
    }

    fn read_only(&self) -> bool {
        self.id.read_only
    }

    fn may_format(&self) -> bool {
        false
    }

    fn serial(&self) -> &str {
        &self.serial
    }

    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
        block::check_range(self, lba, buf.len())?;
        self.transfer(false, lba, buf.as_mut_ptr() as usize, buf.len())
    }

    fn write_blocks(&self, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
        block::check_range(self, lba, buf.len())?;
        if self.id.read_only {
            return Err(BlockError::ReadOnly);
        }
        self.transfer(true, lba, buf.as_ptr() as usize, buf.len())
    }

    fn flush(&self) -> Result<(), BlockError> {
        if self.id.read_only {
            return Ok(());
        }
        let cdb = [SYNCHRONIZE_CACHE_10, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        match self.link.lock().command(&cdb, Data::None) {
            // A disk without a cache need not know the command.
            Ok(_)
            | Err(Fault::Refused {
                key: ILLEGAL_REQUEST,
                ..
            }) => Ok(()),
            Err(_) => Err(BlockError::Io),
        }
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    crate::ktest!(
        fn usb_storage_wrappers() {
            let w = wrapper(7, 4096, true, &[READ_10, 0, 0, 0, 0, 9, 0, 0, 8, 0]);
            assert_eq!(&w[..4], b"USBC");
            assert_eq!(w[4..15], [7, 0, 0, 0, 0, 16, 0, 0, 0x80, 0, 10]);
            assert_eq!(w[15..25], [READ_10, 0, 0, 0, 0, 9, 0, 0, 8, 0]);
            let mut s = [b'U', b'S', b'B', b'S', 7, 0, 0, 0, 0, 2, 0, 0, 1];
            assert_eq!(status(&s, 7), Some((512, 1)));
            assert_eq!(status(&s, 8), None);
            s[0] = 0;
            assert_eq!(status(&s, 7), None);
        }
    );

    crate::ktest!(
        fn usb_storage_block_commands() {
            let (c, n) = rw_command(false, 0x0102_0304, 0x80);
            assert_eq!(c[..n], [READ_10, 0, 1, 2, 3, 4, 0, 0, 0x80, 0]);
            // The last block the short command reaches, and the one after.
            assert_eq!(rw_command(true, (1 << 32) - 8, 8).1, 10);
            let (c, n) = rw_command(true, (1 << 32) - 7, 8);
            assert_eq!(n, 16);
            assert_eq!(
                c[..14],
                [WRITE_16, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xf9, 0, 0, 0, 8]
            );
        }
    );
}
