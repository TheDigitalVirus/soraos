//! The kernel's physical frame allocator (P2.3): `sora-frames` over a static bitmap.
//!
//! Frames start in use; `init` frees the RAM the firmware left usable (from 1 MiB up, like the
//! page tables) and reserves everything the machine and the kernel image occupy. RAM above
//! what the bitmap tracks (8 GiB) is not handed out yet.

use sora_boot::info::{BootInfo, Kind};
use sora_frames::{FRAME, Frames, FreeError};
use sora_platform::Platform;

use crate::gdt::Racy;
use crate::paging;
use crate::serial::halt;
use crate::sync::SpinLock;

/// Frames the bitmap tracks: 8 GiB.
const MAX_FRAMES: usize = 1 << 21;
const LOW: u64 = 1 << 20;

static BITS: Racy<[u64; MAX_FRAMES / 64]> = Racy::new([0; MAX_FRAMES / 64]);
static FRAMES: SpinLock<Option<Frames<'static>>> = SpinLock::new(None);

pub struct Report {
    pub free: usize,
    /// RAM that lies above the tracked range and stays unused.
    pub untracked_bytes: u64,
}

fn fatal(msg: &str) -> ! {
    say!("kernel: frames: {}", msg);
    halt()
}

pub fn init(platform: &Platform) -> Report {
    let mut g = FRAMES.lock();
    if g.is_some() {
        fatal("initialised twice");
    }
    // SAFETY: first and only call (checked above): the bitmap is handed to the allocator for good.
    let bits: &'static mut [u64] = unsafe { &mut *BITS.get() };
    let mut f = Frames::new(bits);
    let limit = f.capacity() * FRAME;
    let mut untracked = 0;
    for r in platform.ram.iter() {
        f.add_free(r.base.max(LOW), r.end());
        untracked += r.end().saturating_sub(r.base.max(limit));
    }
    for r in platform.reserved.iter() {
        f.reserve(r.base, r.end());
    }
    let (start, end) = paging::kernel_image();
    f.reserve(start, end);
    let free = f.free_frames();
    *g = Some(f);
    Report {
        free,
        untracked_bytes: untracked,
    }
}

pub fn with<R>(f: impl FnOnce(&mut Frames<'static>) -> R) -> R {
    let mut g = FRAMES.lock();
    f(g.as_mut().unwrap_or_else(|| fatal("not initialised")))
}

fn reserved(p: &Platform, addr: u64) -> bool {
    let (ks, ke) = paging::kernel_image();
    (ks..ke).contains(&addr) || p.reserved.iter().any(|r| r.contains(addr))
}

/// What the loader's map says should be free, checked against what `init` computed, then a
/// stress of alloc/free through the identity mapping.
pub fn selftest(info: &BootInfo, platform: &Platform) {
    let limit = (MAX_FRAMES as u64) * FRAME;
    let expected: u64 = info
        .regions()
        .iter()
        .filter(|r| r.kind() == Some(Kind::Usable))
        .map(|r| r.end().min(limit).saturating_sub(r.start.max(LOW)))
        .sum::<u64>()
        / FRAME;
    let free = with(|f| f.free_frames()) as u64;
    if free != expected {
        say!(
            "kernel: frames: FAILED: {} frames free, the memory map says {}",
            free,
            expected
        );
        halt()
    }

    const N: usize = 512;
    let mut got = [0u64; N];
    for slot in got.iter_mut() {
        let Some(p) = with(|f| f.alloc()) else {
            fatal("FAILED: ran out of frames during the test")
        };
        if p < LOW || !platform.is_ram(p) || reserved(platform, p) {
            say!("kernel: frames: FAILED: handed out {:#x}", p);
            halt()
        }
        // The frame must be real, writable memory through the kernel mapping.
        // SAFETY: `p` is a free RAM frame, identity-mapped RW by `paging`.
        unsafe {
            (p as *mut u64).write_volatile(p ^ 0xa5a5_a5a5_a5a5_a5a5);
            ((p + FRAME - 8) as *mut u64).write_volatile(!p);
        }
        *slot = p;
    }
    for &p in &got {
        // SAFETY: as above; a frame handed out twice would have been overwritten by now.
        let (a, b) = unsafe {
            (
                (p as *const u64).read_volatile(),
                ((p + FRAME - 8) as *const u64).read_volatile(),
            )
        };
        if a != p ^ 0xa5a5_a5a5_a5a5_a5a5 || b != !p {
            say!(
                "kernel: frames: FAILED: frame {:#x} was handed out twice",
                p
            );
            halt()
        }
    }
    for &p in &got {
        if with(|f| f.free(p)).is_err() {
            fatal("FAILED: free refused a frame it handed out")
        }
    }
    if with(|f| f.free(got[0])) != Err(FreeError::NotAllocated) {
        fatal("FAILED: a double free was not detected")
    }
    if with(|f| f.free_frames()) as u64 != free {
        fatal("FAILED: the free count did not come back")
    }
    // A run of 16 frames (what a DMA buffer will ask for).
    let Some(run) = with(|f| f.alloc_contiguous(16)) else {
        fatal("FAILED: no run of 16 contiguous frames")
    };
    if (0..16).any(|i| reserved(platform, run + i * FRAME) || !platform.is_ram(run + i * FRAME)) {
        fatal("FAILED: the contiguous run overlaps reserved memory")
    }
    for i in 0..16 {
        if with(|f| f.free(run + i * FRAME)).is_err() {
            fatal("FAILED: freeing the contiguous run")
        }
    }
    if with(|f| f.free_frames()) as u64 != free {
        fatal("FAILED: the free count did not come back after the run")
    }
}
