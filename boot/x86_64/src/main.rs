//! SORAOS x86_64 UEFI loader (`EFI/BOOT/BOOTX64.EFI`), milestone P1.5a.
//!
//! What it does today: talks to the firmware (console, memory map, GOP, ACPI RSDP), prints a
//! summary on the UEFI console and COM1, leaves boot services and parks the CPU. The decisions
//! (what a memory map adds up to, whether an RSDP is sane) live in `sora-boot`, which is tested
//! on the host. Loading the kernel and the `BootInfo` hand-off come next (P1.5b).
//!
//! No allocator: the memory-map buffer comes from `AllocatePages`.

#![no_std]
#![no_main]
#![allow(clippy::missing_safety_doc)]

#[path = "../../efi/src/efi.rs"]
mod efi;

use core::ffi::c_void;
use core::fmt::{self, Write};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use efi::{BootServices, Handle, Status, SystemTable};
use sora_boot::{MemDesc, parse_rsdp, rsdp_len, summarize};

static ST: AtomicPtr<SystemTable> = AtomicPtr::new(ptr::null_mut());
static EXITED: AtomicBool = AtomicBool::new(false);

fn st() -> &'static SystemTable {
    // SAFETY: set once at entry to the firmware's system table, which outlives the loader.
    unsafe { &*ST.load(Ordering::Relaxed) }
}

fn bs() -> &'static BootServices {
    // SAFETY: boot services are valid until `ExitBootServices`; callers check `EXITED`.
    unsafe { &*st().boot_services }
}

// ---- COM1 -----------------------------------------------------------------------------------

mod serial {
    const COM1: u16 = 0x3f8;

    #[cfg(target_arch = "x86_64")]
    unsafe fn outb(port: u16, v: u8) {
        // SAFETY: the caller owns the port; a plain I/O write.
        unsafe {
            core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack))
        };
    }

    #[cfg(target_arch = "x86_64")]
    unsafe fn inb(port: u16) -> u8 {
        let v: u8;
        // SAFETY: the caller owns the port; a plain I/O read.
        unsafe {
            core::arch::asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack))
        };
        v
    }

    // The loader only runs on x86_64; these keep `cargo check` of the workspace working elsewhere.
    #[cfg(not(target_arch = "x86_64"))]
    unsafe fn outb(_: u16, _: u8) {}
    #[cfg(not(target_arch = "x86_64"))]
    unsafe fn inb(_: u16) -> u8 {
        0x20
    }

    /// 115200 8N1, FIFO on, interrupts off.
    pub fn init() {
        // SAFETY: COM1 is a legacy port the firmware leaves to us.
        unsafe {
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x80);
            outb(COM1, 0x01);
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x03);
            outb(COM1 + 2, 0xc7);
            outb(COM1 + 4, 0x0b);
        }
    }

    pub fn put(b: u8) {
        // SAFETY: as in `init`. Bounded wait: a machine without COM1 must not hang the boot.
        unsafe {
            let mut spins = 0u32;
            while inb(COM1 + 5) & 0x20 == 0 && spins < 100_000 {
                spins += 1;
            }
            outb(COM1, b);
        }
    }
}

// ---- output ---------------------------------------------------------------------------------

struct Out;

impl Write for Out {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // Before ExitBootServices the firmware console is the channel (OVMF and most firmware
        // mirror it to the serial port: writing COM1 too would interleave the two copies).
        // After it, COM1 is all there is.
        if EXITED.load(Ordering::Relaxed) {
            for b in s.bytes() {
                if b == b'\n' {
                    serial::put(b'\r');
                }
                serial::put(b);
            }
        } else {
            let out = st().con_out;
            if !out.is_null() {
                let mut buf = [0u16; 64];
                let mut n = 0;
                let flush = |buf: &mut [u16; 64], n: &mut usize| {
                    buf[*n] = 0;
                    // SAFETY: the firmware console; NUL-terminated UCS-2.
                    unsafe { ((*out).output_string)(out, buf.as_ptr()) };
                    *n = 0;
                };
                for c in s.chars() {
                    if n + 3 >= buf.len() {
                        flush(&mut buf, &mut n);
                    }
                    if c == '\n' {
                        buf[n] = b'\r' as u16;
                        n += 1;
                    }
                    buf[n] = if (c as u32) < 0x10000 {
                        c as u16
                    } else {
                        b'?' as u16
                    };
                    n += 1;
                }
                flush(&mut buf, &mut n);
            }
        }
        Ok(())
    }
}

macro_rules! say {
    ($($a:tt)*) => {{ let _ = writeln!(Out, $($a)*); }};
}

// ---- memory map -----------------------------------------------------------------------------

const MAP_PAGES_START: usize = 16; // 64 KiB; grown on demand
const PAGE: usize = 4096;

struct MapBuf {
    addr: u64,
    pages: usize,
}

impl MapBuf {
    fn new(pages: usize) -> Result<Self, Status> {
        let mut addr = 0u64;
        // AllocateAnyPages (0), EfiLoaderData (2).
        // SAFETY: boot-services call with a valid out pointer.
        let s = unsafe { (bs().allocate_pages)(0, 2, pages, &mut addr) };
        if s != efi::SUCCESS {
            return Err(s);
        }
        Ok(Self { addr, pages })
    }

    fn ptr(&self) -> *mut u8 {
        self.addr as *mut u8
    }

    fn bytes(&self) -> usize {
        self.pages * PAGE
    }
}

/// Reads the memory map: `(bytes used, map key, descriptor stride)`.
fn get_map(buf: &mut MapBuf) -> Result<(usize, usize, usize), Status> {
    loop {
        let mut size = buf.bytes();
        let (mut key, mut dsize, mut ver) = (0usize, 0usize, 0u32);
        // SAFETY: the buffer is writable for `size` bytes; out pointers are valid.
        let s =
            unsafe { (bs().get_memory_map)(&mut size, buf.ptr(), &mut key, &mut dsize, &mut ver) };
        if s == efi::BUFFER_TOO_SMALL {
            // The new allocation itself adds descriptors: ask for some slack.
            let pages = (size + 32 * dsize.max(48))
                .div_ceil(PAGE)
                .max(buf.pages + 1);
            let nb = MapBuf::new(pages)?;
            // SAFETY: the old buffer was ours and is not referenced any more.
            unsafe { (bs().free_pages)(buf.addr, buf.pages) };
            *buf = nb;
            continue;
        }
        if s != efi::SUCCESS {
            return Err(s);
        }
        if dsize < core::mem::size_of::<efi::MemoryDescriptor>() {
            return Err(efi::LOAD_ERROR);
        }
        return Ok((size, key, dsize));
    }
}

fn descs(buf: &MapBuf, size: usize, dsize: usize) -> impl Iterator<Item = MemDesc> + '_ {
    (0..size / dsize).map(move |i| {
        // SAFETY: the firmware wrote `size / dsize` descriptors of stride `dsize` into `buf`;
        // reads are unaligned-safe because the stride need not be a multiple of the alignment.
        let d = unsafe {
            ptr::read_unaligned(buf.ptr().add(i * dsize) as *const efi::MemoryDescriptor)
        };
        MemDesc {
            ty: d.ty,
            start: d.physical_start,
            pages: d.number_of_pages,
        }
    })
}

// ---- configuration table and GOP ------------------------------------------------------------

fn config_table(guid: &efi::Guid) -> Option<*mut c_void> {
    let t = st();
    (0..t.number_of_table_entries).find_map(|i| {
        // SAFETY: the firmware's configuration table has `number_of_table_entries` entries.
        let e = unsafe { &*t.configuration_table.add(i) };
        (e.vendor_guid == *guid).then_some(e.vendor_table)
    })
}

fn report_acpi() {
    let Some(p) = config_table(&efi::ACPI_20_TABLE_GUID) else {
        say!("acpi: no ACPI 2.0 RSDP in the configuration table");
        return;
    };
    // SAFETY: the RSDP the firmware published; the first 24 bytes always exist, and the whole
    // structure is `length` bytes (checked by `rsdp_len` before the second slice).
    let rsdp = unsafe {
        let head = core::slice::from_raw_parts(p as *const u8, 24);
        match rsdp_len(head) {
            Some(n) => core::slice::from_raw_parts(p as *const u8, n),
            None => head,
        }
    };
    match parse_rsdp(rsdp) {
        Ok(r) => say!(
            "acpi: rsdp at {:#x}, revision {}, rsdt {:#x}, xsdt {:#x}",
            p as usize,
            r.revision,
            r.rsdt,
            r.xsdt
        ),
        Err(e) => say!("acpi: rsdp at {:#x} is invalid ({:?})", p as usize, e),
    }
}

fn report_gop() {
    let mut p: *mut c_void = ptr::null_mut();
    // SAFETY: boot-services call with valid pointers.
    let s = unsafe { (bs().locate_protocol)(&efi::GOP_GUID, ptr::null_mut(), &mut p) };
    if s != efi::SUCCESS || p.is_null() {
        say!("gop: none (headless)");
        return;
    }
    let gop = p as *const efi::Gop;
    // SAFETY: a GOP instance; `mode` and `info` are firmware-owned and valid while it lives.
    unsafe {
        let m = &*(*gop).mode;
        if m.info.is_null() {
            say!("gop: no mode information");
            return;
        }
        let i = &*m.info;
        say!(
            "gop: {}x{} stride {} px format {} base {:#x} size {} KiB",
            i.horizontal_resolution,
            i.vertical_resolution,
            i.pixels_per_scan_line,
            i.pixel_format,
            m.frame_buffer_base,
            m.frame_buffer_size / 1024
        );
    }
}

// ---- entry ----------------------------------------------------------------------------------

#[unsafe(export_name = "efi_main")]
extern "efiapi" fn efi_main(image: Handle, system_table: *mut SystemTable) -> Status {
    ST.store(system_table, Ordering::Relaxed);
    serial::init();
    match boot(image) {
        Ok(()) => efi::SUCCESS,
        Err(s) => {
            say!("boot: FAILED: {}", efi::status_name(s));
            s
        }
    }
}

fn boot(image: Handle) -> Result<(), Status> {
    // The boot manager's 5-minute watchdog must not reset us.
    // SAFETY: boot-services call.
    unsafe { (bs().set_watchdog_timer)(0, 0, 0, ptr::null()) };

    say!("SORAOS boot (x86_64 UEFI)");
    report_gop();
    report_acpi();

    let mut buf = MapBuf::new(MAP_PAGES_START)?;
    let (size, _, dsize) = get_map(&mut buf)?;
    let s = summarize(descs(&buf, size, dsize));
    say!(
        "memory: {} descriptors, {} MiB usable, {} MiB reserved, {} MiB mmio, ram top {:#x}",
        s.descriptors,
        s.usable >> 20,
        s.reserved >> 20,
        s.mmio >> 20,
        s.ram_top
    );
    if s.usable == 0 {
        return Err(efi::LOAD_ERROR);
    }

    // The map key must be fresh: any call (printing included) may change the map.
    let mut tries = 0;
    loop {
        let (_, key, _) = get_map(&mut buf)?;
        // SAFETY: boot-services call; on success no boot service may be used afterwards.
        let r = unsafe { (bs().exit_boot_services)(image, key) };
        if r == efi::SUCCESS {
            break;
        }
        tries += 1;
        if tries > 3 {
            return Err(r);
        }
    }
    EXITED.store(true, Ordering::Relaxed);
    say!("boot: ok");
    park()
}

fn park() -> ! {
    loop {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: nothing is left to run; stop the CPU.
        unsafe {
            core::arch::asm!("cli", "hlt", options(nomem, nostack));
        }
        #[cfg(not(target_arch = "x86_64"))]
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    if let Some(l) = info.location() {
        say!("internal error at {}:{}", l.file(), l.line());
    }
    park()
}
