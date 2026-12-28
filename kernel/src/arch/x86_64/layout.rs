//! Kernel virtual address space layout (4-level paging, canonical upper half).
//!
//! ```text
//! 0x0000_0000_0000_0000 .. 0x0000_7fff_ffff_f000   user
//! 0xffff_8000_0000_0000 .. +64 TiB                 direct map of all RAM (PA + base), RW, NX
//! 0xffff_c000_0000_0000 .. +1 TiB                  ioremap window (device MMIO)
//! 0xffff_d000_0000_0000 .. +1 TiB                  kernel stacks (64 KiB slots, 32 KiB guard)
//! 0xffff_e000_0000_0000 .. +1 TiB                  vmap window (general kernel mappings)
//! 0xffff_ffff_8000_0000 .. +1 GiB                  kernel image (W^X per section)
//! ```

pub const DIRECT_MAP_BASE: usize = 0xffff_8000_0000_0000;
pub const DIRECT_MAP_SIZE: usize = 0x0000_4000_0000_0000;
pub const IOREMAP_BASE: usize = 0xffff_c000_0000_0000;
pub const VMAP_BASE: usize = 0xffff_e000_0000_0000;
pub const KSTACK_BASE: usize = 0xffff_d000_0000_0000;
pub const KERNEL_VBASE: usize = 0xffff_ffff_8000_0000;
/// Top of the user half (exclusive). The last page below the hole stays unmapped: `sysret` to
/// a non-canonical address faults in ring 0.
pub const USER_END: usize = 0x0000_7fff_ffff_f000;
/// Where the loader places the image (physical); `linker-x86_64.ld` says the same.
pub const KERNEL_LOAD: usize = 0x20_0000;
