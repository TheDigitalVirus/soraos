//! Kernel virtual address space layout. The addresses are the architecture's (`arch::layout`,
//! which draws the map); the sizes of the windows are the same everywhere.

pub use crate::arch::layout::{DIRECT_MAP_BASE, DIRECT_MAP_SIZE, IOREMAP_BASE, KERNEL_VBASE};
pub use crate::arch::layout::{KSTACK_BASE, USER_END, VMAP_BASE};

pub const IOREMAP_SIZE: usize = 1 << 40;

pub const KSTACK_AREA_SIZE: usize = 1 << 40;
/// Each kernel stack slot: lower half unmapped guard, upper half stack. 64 KiB alignment is
/// relied upon by the exception-entry overflow check (bit 15 of SP).
pub const KSTACK_SLOT: usize = 64 * 1024;
pub const KSTACK_SIZE: usize = 32 * 1024;

pub const VMAP_SIZE: usize = 1 << 40;
