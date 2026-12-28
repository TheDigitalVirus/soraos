//! Page mapping attributes and errors, shared by every architecture's `mmu`.

use core::fmt;
use core::ops::BitOr;

/// Mapping attributes. Combine with `|`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MapFlags(u32);

impl MapFlags {
    pub const READ: Self = Self(1);
    pub const WRITE: Self = Self(2);
    pub const EXEC: Self = Self(4);
    /// Accessible from user mode (only meaningful in user address spaces).
    pub const USER: Self = Self(8);
    /// Device memory (MMIO). Never executable.
    pub const DEVICE: Self = Self(16);
    /// Normal non-cacheable memory.
    pub const UNCACHED: Self = Self(32);

    pub const RW: Self = Self(1 | 2);
    pub const RX: Self = Self(1 | 4);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl BitOr for MapFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl fmt::Debug for MapFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [
            (Self::READ, 'r'),
            (Self::WRITE, 'w'),
            (Self::EXEC, 'x'),
            (Self::USER, 'u'),
            (Self::DEVICE, 'd'),
            (Self::UNCACHED, 'n'),
        ];
        for (flag, c) in names {
            if self.contains(flag) {
                write!(f, "{c}")?;
            } else {
                f.write_str("-")?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    NoMemory,
    AlreadyMapped,
    NotMapped,
    Misaligned,
    /// The range partially overlaps a block (huge) mapping.
    BlockConflict,
}
