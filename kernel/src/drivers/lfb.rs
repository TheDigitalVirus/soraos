//! Linear framebuffer displays: no acceleration, no hardware cursor. Three sources:
//!
//! * **simplefb** — a `simple-framebuffer` device-tree node (set up by firmware: the UEFI loader
//!   builds one from GOP, the Raspberry Pi firmware writes one). Fixed mode. Formats
//!   `a8r8g8b8`/`x8r8g8b8` only (the pixel format of the whole system); others (`r5g6b5`,
//!   `x8b8g8r8`, ...) are refused with a log line rather than converted: conversion would need a
//!   shadow buffer and a per-present pass over the damage, doubling memory traffic for the one
//!   case where firmware can almost always be asked for 32-bit XRGB instead.
//! * **firmware** — the framebuffer in `Platform` (x86_64: the mode the loader found in UEFI
//!   GOP), usually a PCI aperture. Fixed mode. Reading device memory is very slow and the
//!   compositor blends over what it drew, so the display's framebuffer is a shadow in RAM and
//!   "present" copies the damaged rows to the aperture, mapped write-combining (swapping red and
//!   blue for an RGBX panel).
//! * **ramfb** — QEMU's guest-configured framebuffer: the kernel allocates the pages and writes
//!   their address and the mode to the fw_cfg file `etc/ramfb`. Mode changes re-write it.
//!
//! Elsewhere "present" has nothing to copy. It always completes at once (the sequence number is presented when
//! `present` returns, so `PRESENT_DONE` never drops and pacing is the compositor's timer). For a
//! simplefb in RAM without `dma-coherent`, the damaged lines are cleaned to the point of
//! coherency so a non-coherent display engine (real hardware) sees them; ramfb is read by QEMU
//! through the host's coherent view of guest RAM.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};

use super::display::{self, DisplayDevice, DisplayError, Framebuffer, ModeInfo, PixelFormat, Rect};
use super::fw_cfg::{self, FwCfg, FwFile};
use super::observer::Observer;
use crate::arch::cpu;
use crate::dtb::{self, Node};
use crate::sync::{Mutex, SpinLock};
use crate::{bootargs, info, platform, warn};

/// DRM fourcc `XR24`: ramfb's 32-bit `0xXXRRGGBB`.
const FOURCC_XRGB8888: u32 = 0x3432_5258;
/// Default ramfb mode (as virtio-gpu's), unless `res=WxH` asks for another.
const DEFAULT_MODE: (u32, u32) = (1280, 800);
/// Largest side accepted from a device tree or for ramfb.
const MAX_SIDE: u32 = 8192;

enum Source {
    Simplefb,
    /// `aperture` is what the screen shows; the display's own framebuffer shadows it.
    Firmware {
        aperture: Framebuffer,
        swap_rb: bool,
    },
    Ramfb {
        fw: &'static FwCfg,
        file: FwFile,
    },
}

pub struct LinearFb {
    source: Source,
    fb: SpinLock<Arc<Framebuffer>>,
    /// Presents done (= submitted: they complete synchronously).
    seq: AtomicU64,
    /// Clean damaged lines to the point of coherency on present.
    clean: bool,
    /// Serialises mode changes.
    modeset: Mutex<()>,
}

/// A `simple-framebuffer` node, validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimpleFb {
    pub base: u64,
    pub mode: ModeInfo,
    pub dma_coherent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimpleFbError {
    Disabled,
    NoReg,
    MissingProperty(&'static str),
    /// A format other than `a8r8g8b8`/`x8r8g8b8`.
    Format,
    BadGeometry,
    /// `reg` is smaller than `stride * height`.
    TooSmall,
    /// The base is not page aligned (it could not be mapped into userspace as-is).
    Unaligned,
}

/// Validates a `simple-framebuffer` node.
pub fn parse_simplefb(n: &Node<'_>) -> Result<SimpleFb, SimpleFbError> {
    if n.prop_str("status")
        .is_some_and(|s| s != "okay" && s != "ok")
    {
        return Err(SimpleFbError::Disabled);
    }
    let (base, size) = n.reg().next().ok_or(SimpleFbError::NoReg)?;
    let get = |p: &'static str| n.prop_u32(p).ok_or(SimpleFbError::MissingProperty(p));
    let (width, height, stride) = (get("width")?, get("height")?, get("stride")?);
    let format = match n.prop_str("format") {
        Some("a8r8g8b8") => PixelFormat::Argb8888,
        Some("x8r8g8b8") => PixelFormat::Xrgb8888,
        Some(_) => return Err(SimpleFbError::Format),
        None => return Err(SimpleFbError::MissingProperty("format")),
    };
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || !stride.is_multiple_of(4)
        || (stride as u64) < width as u64 * 4
    {
        return Err(SimpleFbError::BadGeometry);
    }
    if size < stride as u64 * height as u64 {
        return Err(SimpleFbError::TooSmall);
    }
    if !base.is_multiple_of(crate::mm::PAGE_SIZE as u64) {
        return Err(SimpleFbError::Unaligned);
    }
    Ok(SimpleFb {
        base,
        mode: ModeInfo {
            width,
            height,
            stride,
            format,
        },
        dma_coherent: n.prop("dma-coherent").is_some(),
    })
}

fn in_ram(base: u64, len: u64) -> bool {
    dtb::get()
        .memory_regions()
        .any(|(b, s)| base >= b && base.saturating_add(len) <= b.saturating_add(s))
}

/// Registers the first usable `simple-framebuffer` node as the display.
pub fn probe_simplefb() {
    for n in dtb::try_get()
        .into_iter()
        .flat_map(|fdt| fdt.find_compatible("simple-framebuffer"))
    {
        let s = match parse_simplefb(&n) {
            Ok(s) => s,
            Err(SimpleFbError::Disabled) => continue,
            Err(SimpleFbError::Format) => {
                warn!(
                    "simplefb: {}: format \"{}\" not supported (needs a8r8g8b8 or x8r8g8b8)",
                    n.name(),
                    n.prop_str("format").unwrap_or("?")
                );
                continue;
            }
            Err(e) => {
                warn!("simplefb: {}: unusable node: {:?}", n.name(), e);
                continue;
            }
        };
        let len = s.mode.stride as u64 * s.mode.height as u64;
        let ram = in_ram(s.base, len);
        let fb = match Framebuffer::firmware(s.base, s.mode, ram) {
            Ok(f) => f,
            Err(e) => {
                warn!("simplefb: cannot map {:#x}: {:?}", s.base, e);
                continue;
            }
        };
        let d = LinearFb::new(Source::Simplefb, fb, ram && !s.dma_coherent);
        info!(
            "simplefb: display {}x{} (stride {}, {:?}) at {:#x}, {}{}",
            s.mode.width,
            s.mode.height,
            s.mode.stride,
            s.mode.format,
            s.base,
            if ram { "RAM" } else { "write-combining" },
            if d.clean {
                ", cache clean on present"
            } else {
                ""
            }
        );
        display::register(crate::drivers::virtio::leak(d));
        return;
    }
}

/// Validates the firmware framebuffer in `Platform`: its mode (`XRGB8888`, `stride` in bytes)
/// and whether red and blue are the other way round in it.
pub fn parse_firmware(f: &sora_platform::Framebuffer) -> Result<(ModeInfo, bool), SimpleFbError> {
    // EFI_GRAPHICS_PIXEL_FORMAT: 0 is RGBX, 1 is BGRX (our `XRGB8888`). Bit masks and
    // blit-only modes are not supported.
    let swap_rb = match f.format {
        0 => true,
        1 => false,
        _ => return Err(SimpleFbError::Format),
    };
    let (width, height) = (f.width, f.height);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || f.stride < width {
        return Err(SimpleFbError::BadGeometry);
    }
    let stride = f.stride.checked_mul(4).ok_or(SimpleFbError::BadGeometry)?;
    if f.range.size < stride as u64 * height as u64 {
        return Err(SimpleFbError::TooSmall);
    }
    if !f.range.base.is_multiple_of(crate::mm::PAGE_SIZE as u64) {
        return Err(SimpleFbError::Unaligned);
    }
    let mode = ModeInfo {
        width,
        height,
        stride,
        format: PixelFormat::Xrgb8888,
    };
    Ok((mode, swap_rb))
}

/// Registers the firmware framebuffer in `Platform` as the display, if there is one and no
/// display yet.
pub fn probe_firmware() {
    if display::get().is_some() {
        return;
    }
    let Some(f) = platform::get().framebuffer else {
        return;
    };
    let (mode, swap_rb) = match parse_firmware(&f) {
        Ok(m) => m,
        Err(e) => {
            warn!(
                "simplefb: firmware framebuffer {}x{} format {} unusable: {:?}",
                f.width, f.height, f.format, e
            );
            return;
        }
    };
    let aperture = match Framebuffer::firmware(f.range.base, mode, false) {
        Ok(a) => a,
        Err(e) => {
            warn!("simplefb: cannot map {:#x}: {:?}", f.range.base, e);
            return;
        }
    };
    let Some(shadow) = Framebuffer::new(mode.width, mode.height, PixelFormat::Xrgb8888) else {
        warn!(
            "simplefb: no memory for a {}x{} shadow framebuffer",
            mode.width, mode.height
        );
        return;
    };
    info!(
        "simplefb: display {}x{} (stride {}) at {:#x}, firmware framebuffer, {}write-combining",
        mode.width,
        mode.height,
        mode.stride,
        f.range.base,
        if swap_rb { "RGBX, " } else { "" }
    );
    let source = Source::Firmware { aperture, swap_rb };
    display::register(crate::drivers::virtio::leak(LinearFb::new(
        source, shadow, false,
    )));
}

/// Copies the pixels of `r` (already clipped to both) from `shadow` to `aperture`.
fn copy_rect(shadow: &Framebuffer, aperture: &Framebuffer, r: Rect, swap_rb: bool) {
    let (from, to) = (
        shadow.mode().stride as usize,
        aperture.mode().stride as usize,
    );
    for y in r.y as usize..r.bottom() as usize {
        // SAFETY: `r` lies within both framebuffers, which do not overlap; both are mapped for
        // as long as they are borrowed.
        unsafe {
            let src = shadow
                .as_ptr()
                .cast::<u8>()
                .add(y * from + r.x as usize * 4);
            let dst = aperture
                .as_ptr()
                .cast::<u8>()
                .add(y * to + r.x as usize * 4);
            let (src, dst) = (src.cast::<u32>(), dst.cast::<u32>());
            if swap_rb {
                for x in 0..r.w as usize {
                    let p = src.add(x).read();
                    let swapped = (p & 0xff00_ff00) | ((p >> 16) & 0xff) | ((p & 0xff) << 16);
                    dst.add(x).write(swapped);
                }
            } else {
                core::ptr::copy_nonoverlapping(src, dst, r.w as usize);
            }
        }
    }
}

/// `res=WxH` from the command line, if sane.
fn boot_res() -> Option<(u32, u32)> {
    let (w, h) = bootargs::value("res")?.split_once(['x', 'X'])?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    ((16..=MAX_SIDE).contains(&w) && (16..=MAX_SIDE).contains(&h)).then_some((w, h))
}

/// Configures QEMU's ramfb (if present) and registers it as the display.
pub fn probe_ramfb() {
    let Some(fw) = fw_cfg::get() else { return };
    let Some(file) = fw.find("etc/ramfb") else {
        return;
    };
    let (w, h) = boot_res().unwrap_or(DEFAULT_MODE);
    let Some(fb) = Framebuffer::new(w, h, PixelFormat::Xrgb8888) else {
        warn!("ramfb: no memory for a {}x{} framebuffer", w, h);
        return;
    };
    if let Err(e) = ramfb_configure(fw, file, &fb) {
        warn!("ramfb: configuration refused: {:?}", e);
        return;
    }
    let m = fb.mode();
    info!(
        "ramfb: display {}x{} (stride {}), framebuffer {} KiB at {}",
        m.width,
        m.height,
        m.stride,
        fb.page_count() * 4,
        fb.phys_base()
    );
    display::register(crate::drivers::virtio::leak(LinearFb::new(
        Source::Ramfb { fw, file },
        fb,
        false,
    )));
}

/// Points ramfb at `fb` (`RAMFBCfg`: address, fourcc, flags, width, height, stride; big-endian).
fn ramfb_configure(fw: &FwCfg, file: FwFile, fb: &Framebuffer) -> Result<(), fw_cfg::FwCfgError> {
    let m = fb.mode();
    let mut cfg = [0u8; 28];
    cfg[0..8].copy_from_slice(&fb.phys_base().as_u64().to_be_bytes());
    cfg[8..12].copy_from_slice(&FOURCC_XRGB8888.to_be_bytes());
    cfg[16..20].copy_from_slice(&m.width.to_be_bytes());
    cfg[20..24].copy_from_slice(&m.height.to_be_bytes());
    cfg[24..28].copy_from_slice(&m.stride.to_be_bytes());
    // The pixels (zeroed by the allocator) must be in memory before QEMU starts scanning.
    cpu::clean_dcache_to_memory(fb.as_ptr() as usize, fb.size_bytes());
    fw.write(file.select, &cfg)
}

impl LinearFb {
    fn new(source: Source, fb: Framebuffer, clean: bool) -> LinearFb {
        LinearFb {
            source,
            fb: SpinLock::new(Arc::new(fb)),
            seq: AtomicU64::new(0),
            clean,
            modeset: Mutex::new(()),
        }
    }

    /// A fixed-mode display over `fb` (self-tests: a fake firmware framebuffer).
    pub fn fake(fb: Framebuffer, clean: bool) -> LinearFb {
        LinearFb::new(Source::Simplefb, fb, clean)
    }

    /// A shadowed display copying to `aperture` (self-tests).
    pub fn fake_shadowed(shadow: Framebuffer, aperture: Framebuffer, swap_rb: bool) -> LinearFb {
        LinearFb::new(Source::Firmware { aperture, swap_rb }, shadow, false)
    }
}

impl DisplayDevice for LinearFb {
    fn name(&self) -> &'static str {
        match self.source {
            Source::Simplefb | Source::Firmware { .. } => "simplefb",
            Source::Ramfb { .. } => "ramfb",
        }
    }

    fn has_hw_cursor(&self) -> bool {
        false
    }

    fn fixed_mode(&self) -> bool {
        matches!(self.source, Source::Simplefb | Source::Firmware { .. })
    }

    fn direct_scanout(&self) -> bool {
        !matches!(self.source, Source::Firmware { .. })
    }

    fn mode(&self) -> ModeInfo {
        self.fb.lock().mode()
    }

    fn framebuffer(&self) -> Arc<Framebuffer> {
        self.fb.lock().clone()
    }

    fn present(&self, damage: &[Rect]) -> Result<u64, DisplayError> {
        let fb = self.framebuffer();
        let m = fb.mode();
        let base = fb.as_ptr() as usize;
        let mut any = false;
        for r in damage.iter().filter_map(|r| r.clip(m.width, m.height)) {
            any = true;
            if let Source::Firmware { aperture, swap_rb } = &self.source {
                copy_rect(&fb, aperture, r, *swap_rb);
                continue;
            }
            if !self.clean {
                break;
            }
            let row = |y: u32| base + y as usize * m.stride as usize;
            if r.x == 0 && r.w == m.width {
                let len = (r.h as usize - 1) * m.stride as usize + r.w as usize * 4;
                cpu::clean_dcache_to_memory(row(r.y), len);
            } else {
                for y in r.y..r.bottom() {
                    cpu::clean_dcache_to_memory(row(y) + r.x as usize * 4, r.w as usize * 4);
                }
            }
        }
        // Nothing on screen to present: no new sequence number (as for virtio-gpu).
        if !any {
            return Ok(self.seq.load(Ordering::Acquire));
        }
        Ok(self.seq.fetch_add(1, Ordering::AcqRel) + 1)
    }

    fn presented_seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    fn wait_presented(&self) {}

    fn set_cursor(&self, _image: &[u32], _hot_x: u32, _hot_y: u32) -> Result<(), DisplayError> {
        Err(DisplayError::Unsupported)
    }

    fn hide_cursor(&self) -> Result<(), DisplayError> {
        Ok(())
    }

    fn move_cursor(&self, _x: u32, _y: u32) -> Result<(), DisplayError> {
        Ok(())
    }

    fn set_mode(&self, width: u32, height: u32) -> Result<ModeInfo, DisplayError> {
        let Source::Ramfb { fw, file } = self.source else {
            return Err(DisplayError::Unsupported);
        };
        if !(16..=MAX_SIDE).contains(&width) || !(16..=MAX_SIDE).contains(&height) {
            return Err(DisplayError::InvalidArgument);
        }
        let _g = self.modeset.lock();
        let fb =
            Framebuffer::new(width, height, PixelFormat::Xrgb8888).ok_or(DisplayError::NoMemory)?;
        ramfb_configure(fw, file, &fb).map_err(|_| DisplayError::Device)?;
        let m = fb.mode();
        // The old framebuffer stays alive while mapped; QEMU no longer reads it.
        *self.fb.lock() = Arc::new(fb);
        display::update_screen_size(m);
        info!("ramfb: mode set to {}x{}", m.width, m.height);
        Ok(m)
    }

    fn preferred_mode(&self) -> Option<(u32, u32)> {
        None
    }

    fn set_observer(&self, _obs: Option<Observer>) {
        // Nothing to report: presents complete synchronously, the host never asks for a mode.
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::object::display::Display;
    use sora_abi::{display as dabi, signals};
    use sora_fdt::tree::{Tree, TreeNode, reg};

    type Edit<'a> = &'a dyn Fn(&mut TreeNode);

    /// A blob with one `simple-framebuffer` under /chosen; `edit` adjusts the node.
    fn blob(edit: impl FnOnce(&mut TreeNode)) -> Vec<u8> {
        let mut t = Tree::new();
        let ch = t.ensure("/chosen");
        ch.set_u32("#address-cells", 2);
        ch.set_u32("#size-cells", 2);
        ch.set_prop("ranges", &[]);
        let fb = ch.child_or_insert("framebuffer@80000000");
        fb.set_str("compatible", "simple-framebuffer");
        fb.set_prop("reg", &reg(2, 2, &[(0x8000_0000, 1024 * 768 * 4)]));
        fb.set_u32("width", 1024);
        fb.set_u32("height", 768);
        fb.set_u32("stride", 4096);
        fb.set_str("format", "x8r8g8b8");
        edit(fb);
        t.to_blob()
    }

    fn parse(b: &[u8]) -> Result<SimpleFb, SimpleFbError> {
        let f = sora_fdt::Fdt::new(b).unwrap();
        let n = f.find_compatible("simple-framebuffer").next().unwrap();
        parse_simplefb(&n)
    }

    crate::ktest!(
        fn simplefb_node_parsing() {
            let ok = parse(&blob(|_| {})).unwrap();
            assert_eq!(ok.base, 0x8000_0000);
            assert_eq!(
                ok.mode,
                ModeInfo {
                    width: 1024,
                    height: 768,
                    stride: 4096,
                    format: PixelFormat::Xrgb8888
                }
            );
            assert!(!ok.dma_coherent);
            let a = parse(&blob(|n| {
                n.set_str("format", "a8r8g8b8");
                n.set_u32("stride", 4352);
                n.set_prop("reg", &reg(2, 2, &[(0x8000_0000, 4352 * 768)]));
                n.set_prop("dma-coherent", &[]);
                n.set_str("status", "okay");
            }))
            .unwrap();
            assert_eq!(
                (a.mode.format, a.mode.stride, a.dma_coherent),
                (PixelFormat::Argb8888, 4352, true)
            );
            let bad: [(Edit<'_>, SimpleFbError); 11] = [
                (&|n| n.set_str("format", "r5g6b5"), SimpleFbError::Format),
                (&|n| n.set_str("format", "x8b8g8r8"), SimpleFbError::Format),
                (
                    &|n| {
                        n.remove_prop("format");
                    },
                    SimpleFbError::MissingProperty("format"),
                ),
                (
                    &|n| {
                        n.remove_prop("width");
                    },
                    SimpleFbError::MissingProperty("width"),
                ),
                (
                    &|n| {
                        n.remove_prop("reg");
                    },
                    SimpleFbError::NoReg,
                ),
                (&|n| n.set_u32("stride", 4000), SimpleFbError::BadGeometry),
                (&|n| n.set_u32("stride", 4094), SimpleFbError::BadGeometry),
                (&|n| n.set_u32("height", 0), SimpleFbError::BadGeometry),
                (
                    &|n| n.set_prop("reg", &reg(2, 2, &[(0x8000_0000, 4096)])),
                    SimpleFbError::TooSmall,
                ),
                (
                    &|n| n.set_prop("reg", &reg(2, 2, &[(0x8000_0800, 1 << 22)])),
                    SimpleFbError::Unaligned,
                ),
                (
                    &|n| n.set_str("status", "disabled"),
                    SimpleFbError::Disabled,
                ),
            ];
            for (i, (edit, want)) in bad.iter().enumerate() {
                assert_eq!(parse(&blob(|n| edit(n))), Err(*want), "case {}", i);
            }
            // Truncated `reg` (one cell short) is no reg at all, not garbage.
            assert_eq!(
                parse(&blob(|n| n.set_prop("reg", &[0, 0, 0, 1, 0, 0, 0, 0]))),
                Err(SimpleFbError::NoReg)
            );
        }
    );

    crate::ktest!(
        fn linear_fb_fake_device_and_display_object() {
            let fb = Framebuffer::new(320, 200, PixelFormat::Xrgb8888).unwrap();
            let px = fb.as_ptr();
            let d: &'static LinearFb = crate::drivers::virtio::leak(LinearFb::fake(fb, true));
            assert_eq!(d.name(), "simplefb");
            assert!(!d.has_hw_cursor() && d.fixed_mode() && d.direct_scanout());
            let m = d.mode();
            assert_eq!((m.width, m.height, m.stride), (320, 200, 1280));
            // Presents complete at once, cleaning only what is on screen.
            // SAFETY: the framebuffer is 320x200 and only this test uses it.
            unsafe { px.add(5 * 320 + 7).write_volatile(0x00ff_0000) };
            let s1 = d
                .present(&[Rect::new(7, 5, 1, 1), Rect::new(300, 190, 100, 100)])
                .unwrap();
            assert_eq!(d.present(&[]), Ok(s1));
            assert_eq!(d.present(&[Rect::new(320, 0, 5, 5)]), Ok(s1));
            let s2 = d.present(&[Rect::new(0, 0, 320, 200)]).unwrap();
            assert_eq!((s1 + 1, d.presented_seq()), (s2, s2));
            assert_eq!(d.set_mode(640, 480), Err(DisplayError::Unsupported));
            assert_eq!(
                d.set_cursor(&[0; 64 * 64], 0, 0),
                Err(DisplayError::Unsupported)
            );
            assert_eq!((d.hide_cursor(), d.move_cursor(1, 1)), (Ok(()), Ok(())));
            assert_eq!(d.preferred_mode(), None);

            // Through the Display object: truthful flags, clean failures, no pacing stalls.
            let o = Display::new(d);
            o.observe(true);
            let i = o.info();
            let want = dabi::FLAG_NO_HW_CURSOR | dabi::FLAG_FIXED_MODE | dabi::FLAG_DIRECT_SCANOUT;
            assert_eq!(i.flags & want, want);
            assert_eq!((i.width, i.height, i.stride), (320, 200, 1280));
            for _ in 0..3 {
                o.present(&[Rect::new(0, 0, 10, 10)], 0).unwrap();
                assert_ne!(o.signal_state().get() & signals::PRESENT_DONE, 0);
            }
            assert_eq!(
                o.set_cursor(&[0; 64 * 64], 0, 0, 0),
                Err(crate::object::Error::UNSUPPORTED)
            );
            assert_eq!(o.track(true, 0), Err(crate::object::Error::UNSUPPORTED));
            assert!(!o.is_tracking());
            assert_eq!(
                o.set_mode(640, 480).err(),
                Some(crate::object::Error::UNSUPPORTED)
            );
            assert_eq!(o.info().mode_serial, i.mode_serial);
            o.move_cursor(50, 60, 0).unwrap();
            assert_eq!(o.cursor_pos(), (50, 60));
            o.hide_cursor(0).unwrap();
            let v = o.framebuffer_vmo(dabi::CACHE_DEFAULT).unwrap();
            assert!(v.size() >= 320 * 200 * 4);
            o.observe(false);
        }
    );

    crate::ktest!(
        fn firmware_framebuffer_checks() {
            let ok = sora_platform::Framebuffer {
                range: sora_platform::Range {
                    base: 0xc000_0000,
                    size: 1024 * 4 * 600,
                },
                width: 800,
                height: 600,
                stride: 1024,
                format: 1,
            };
            let (m, swap) = parse_firmware(&ok).unwrap();
            assert_eq!((m.width, m.height, m.stride, swap), (800, 600, 4096, false));
            assert!(
                parse_firmware(&sora_platform::Framebuffer { format: 0, ..ok })
                    .unwrap()
                    .1
            );
            let range = |base, size| sora_platform::Range { base, size };
            let bad = [
                (
                    sora_platform::Framebuffer { format: 2, ..ok },
                    SimpleFbError::Format,
                ),
                (
                    sora_platform::Framebuffer { format: 3, ..ok },
                    SimpleFbError::Format,
                ),
                (
                    sora_platform::Framebuffer { width: 0, ..ok },
                    SimpleFbError::BadGeometry,
                ),
                (
                    sora_platform::Framebuffer { stride: 799, ..ok },
                    SimpleFbError::BadGeometry,
                ),
                (
                    sora_platform::Framebuffer {
                        stride: u32::MAX,
                        ..ok
                    },
                    SimpleFbError::BadGeometry,
                ),
                (
                    sora_platform::Framebuffer {
                        range: range(0xc000_0000, 4096),
                        ..ok
                    },
                    SimpleFbError::TooSmall,
                ),
                (
                    sora_platform::Framebuffer {
                        range: range(0xc000_0800, 1 << 24),
                        ..ok
                    },
                    SimpleFbError::Unaligned,
                ),
            ];
            for (i, (f, want)) in bad.iter().enumerate() {
                assert_eq!(parse_firmware(f).err(), Some(*want), "case {}", i);
            }
        }
    );

    crate::ktest!(
        fn firmware_shadow_copies_damage_only() {
            for swap_rb in [false, true] {
                let shadow = Framebuffer::new(64, 32, PixelFormat::Xrgb8888).unwrap();
                let aperture = Framebuffer::new(64, 32, PixelFormat::Xrgb8888).unwrap();
                let (src, dst) = (shadow.as_ptr(), aperture.as_ptr());
                let d: &'static LinearFb = crate::drivers::virtio::leak(LinearFb::fake_shadowed(
                    shadow, aperture, swap_rb,
                ));
                assert!(d.fixed_mode() && !d.direct_scanout() && !d.has_hw_cursor());
                // SAFETY: both framebuffers are 64x32 and only this test uses them.
                unsafe {
                    src.add(2 * 64 + 3).write_volatile(0x0011_2233);
                    src.add(20 * 64 + 40).write_volatile(0x0044_5566);
                    d.present(&[Rect::new(3, 2, 1, 1)]).unwrap();
                    let want = if swap_rb { 0x0033_2211 } else { 0x0011_2233 };
                    assert_eq!(dst.add(2 * 64 + 3).read_volatile(), want);
                    assert_eq!(dst.add(2 * 64 + 4).read_volatile(), 0);
                    // Outside the damage: not copied yet.
                    assert_eq!(dst.add(20 * 64 + 40).read_volatile(), 0);
                    d.present(&[Rect::new(0, 0, 1000, 1000)]).unwrap();
                    let want = if swap_rb { 0x0066_5544 } else { 0x0044_5566 };
                    assert_eq!(dst.add(20 * 64 + 40).read_volatile(), want);
                }
            }
        }
    );

    crate::ktest!(
        fn ramfb_mode_change() {
            let Some(d) = display::get().filter(|d| d.name() == "ramfb") else {
                crate::kprint!("  display is not ramfb, skipped\n");
                return;
            };
            let orig = d.mode();
            let old = d.framebuffer();
            let m = d.set_mode(640, 480).unwrap();
            assert_eq!((m.width, m.height, m.stride), (640, 480, 2560));
            assert_eq!(d.mode(), m);
            assert_eq!(display::screen_size(), Some((640, 480)));
            assert_ne!(d.framebuffer().phys_base(), old.phys_base());
            assert_eq!(d.set_mode(8, 8), Err(DisplayError::InvalidArgument));
            assert_eq!(d.mode(), m);
            let back = d.set_mode(orig.width, orig.height).unwrap();
            assert_eq!((back.width, back.height), (orig.width, orig.height));
            assert!(
                d.present(&[Rect::new(0, 0, back.width, back.height)])
                    .is_ok()
            );
        }
    );
}
