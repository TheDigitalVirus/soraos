//! Block devices: the [`BlockDevice`] trait and a registry the filesystem layer looks devices up
//! in. Requests are synchronous for the caller (it sleeps until the device interrupt completes
//! them); several threads may have requests in flight on the same device at once.
//!
//! Buffers are kernel memory (heap, direct map, kernel stacks or vmap); a request is split into
//! physically contiguous segments internally. User buffers must be copied in first.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::{PAGE_SIZE, VirtAddr, vm};
use crate::sync::SpinLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    /// `lba + blocks` beyond the end of the device.
    OutOfRange,
    /// Buffer length not a multiple of the block size.
    Unaligned,
    ReadOnly,
    /// The device reported an I/O error.
    Io,
    Unsupported,
    NoMemory,
}

pub trait BlockDevice: Send + Sync {
    /// Short unique name (`vda`, `vdb`, ...).
    fn name(&self) -> &str;
    /// Logical block size in bytes (a power of two, >= 512).
    fn block_size(&self) -> usize;
    fn num_blocks(&self) -> u64;
    fn read_only(&self) -> bool;
    /// Whether the boot may format the device when it finds it blank. Not a physical disk,
    /// which is formatted only when `data=` names it.
    fn may_format(&self) -> bool {
        true
    }
    /// The serial number the device gives, if any.
    fn serial(&self) -> &str {
        ""
    }
    /// Reads `buf.len() / block_size()` blocks starting at `lba`.
    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError>;
    /// Writes `buf.len() / block_size()` blocks starting at `lba`.
    fn write_blocks(&self, lba: u64, buf: &[u8]) -> Result<(), BlockError>;
    /// Makes completed writes durable (no-op on write-through devices).
    fn flush(&self) -> Result<(), BlockError>;
}

static DEVICES: SpinLock<Vec<Arc<dyn BlockDevice>>> = SpinLock::new(Vec::new());

pub fn register(dev: Arc<dyn BlockDevice>) {
    DEVICES.lock().push(dev);
}

/// All block devices, in discovery order.
pub fn devices() -> Vec<Arc<dyn BlockDevice>> {
    DEVICES.lock().clone()
}

pub fn find(name: &str) -> Option<Arc<dyn BlockDevice>> {
    DEVICES.lock().iter().find(|d| d.name() == name).cloned()
}

/// Next free `vdX` name.
pub fn next_name() -> alloc::string::String {
    let n = DEVICES.lock().len();
    alloc::format!("vd{}", (b'a' + (n % 26) as u8) as char)
}

/// `prefix` and the letters of device `n`: `a` to `z`, then `aa`, `ab`, ...
pub fn letters(prefix: &str, n: usize) -> String {
    let mut tail = Vec::new();
    let mut n = n + 1;
    while n > 0 {
        n -= 1;
        tail.push((b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    prefix.chars().chain(tail.into_iter().rev()).collect()
}

/// Checks a request against a device's geometry; returns the block count.
pub fn check_range(dev: &dyn BlockDevice, lba: u64, len: usize) -> Result<u64, BlockError> {
    let bs = dev.block_size();
    if !len.is_multiple_of(bs) {
        return Err(BlockError::Unaligned);
    }
    let n = (len / bs) as u64;
    match lba.checked_add(n) {
        Some(end) if end <= dev.num_blocks() => Ok(n),
        _ => Err(BlockError::OutOfRange),
    }
}

/// Reads the bytes from `at` on, which need not start or end with a block.
pub fn read_bytes(dev: &dyn BlockDevice, at: u64, buf: &mut [u8]) -> Result<(), BlockError> {
    let bs = dev.block_size();
    let mut block = Vec::new();
    let mut done = 0;
    while done < buf.len() {
        let at = at + done as u64;
        let (lba, skip) = (at / bs as u64, (at % bs as u64) as usize);
        let left = buf.len() - done;
        let whole = if skip == 0 { left / bs * bs } else { 0 };
        if whole > 0 {
            dev.read_blocks(lba, &mut buf[done..done + whole])?;
            done += whole;
            continue;
        }
        block.resize(bs, 0);
        dev.read_blocks(lba, &mut block)?;
        let n = (bs - skip).min(left);
        buf[done..done + n].copy_from_slice(&block[skip..skip + n]);
        done += n;
    }
    Ok(())
}

/// Physical segments of a kernel buffer, merged when contiguous.
pub fn segments(va: usize, len: usize, out: &mut [(u64, u32)]) -> Result<usize, BlockError> {
    let mut n = 0;
    let mut off = 0;
    while off < len {
        let a = va + off;
        let chunk = (PAGE_SIZE - a % PAGE_SIZE).min(len - off);
        let pa = vm::virt_to_phys(VirtAddr::new(a))
            .ok_or(BlockError::Unsupported)?
            .as_u64();
        if n > 0 && out[n - 1].0 + out[n - 1].1 as u64 == pa {
            out[n - 1].1 += chunk as u32;
        } else {
            if n == out.len() {
                return Err(BlockError::Unsupported);
            }
            out[n] = (pa, chunk as u32);
            n += 1;
        }
        off += chunk;
    }
    Ok(n)
}

/// Splits the `len` bytes at `va` into pieces of at most `max` bytes for `each(offset, address,
/// length)`, whose address is a multiple of `align`: a piece that is not goes through a
/// bounce buffer. `va` must be a live kernel buffer, borrowed mutably unless `write`.
pub fn split_transfer(
    write: bool,
    va: usize,
    len: usize,
    max: usize,
    align: usize,
    mut each: impl FnMut(usize, usize, usize) -> Result<(), BlockError>,
) -> Result<(), BlockError> {
    for off in (0..len).step_by(max) {
        let n = max.min(len - off);
        let at = va + off;
        if at.is_multiple_of(align) {
            each(off, at, n)?;
            continue;
        }
        let bounce = DmaBuf::new(n).ok_or(BlockError::NoMemory)?;
        if write {
            // SAFETY: inside the live buffer the caller passes.
            let src = unsafe { core::slice::from_raw_parts(at as *const u8, n) };
            bounce.write_bytes(0, src);
        }
        each(off, bounce.va(0), n)?;
        if !write {
            // SAFETY: as above, and a read's buffer is borrowed mutably.
            let dst = unsafe { core::slice::from_raw_parts_mut(at as *mut u8, n) };
            bounce.read_bytes(0, dst);
        }
    }
    Ok(())
}
