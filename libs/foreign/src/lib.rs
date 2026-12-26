//! Reading the disks of other systems: partition tables ([`part`]) and the FAT12/16/32, ext2/3/4
//! and NTFS file systems ([`Volume`]). Read only by construction: a [`Source`] cannot be written.
//!
//! The kernel mounts what this crate opens under `/disks` (`kernel/src/fs/foreign.rs`), so the
//! bytes of disks nobody vouches for reach kernel code. Hence the rules here:
//!
//! - **No input makes it panic.** There is no `unsafe`, and the lints below refuse indexing,
//!   slicing and unchecked arithmetic outside the tests: a field past the end of its structure or
//!   a sum that overflows is [`Error::Corrupt`] ([`bytes`]). `tests/corrupt.rs` damages real
//!   volumes at random.
//! - **Work and memory are bounded.** No allocation is sized by a number from the disk without a
//!   limit, large ones can fail ([`Error::NoMemory`]), and every walk over linked structures
//!   (cluster chains, block trees, index nodes, logical partitions, symbolic links) ends.
//! - **No wrong data without a word**, but for the damage that a format gives no way to notice:
//!   ADR-051 lists it. What is not understood (an encrypted file, data kept elsewhere, an unknown
//!   feature bit) is an error, not zeros or noise. So is what is missing: a limit, or a part of a
//!   folder that cannot be read, never makes it look like a smaller one. `tests/changed.rs` changes
//!   one thing at a time in real volumes, `tests/bits.rs` every bit of the sector that says where
//!   all is, and `tests/corrupt.rs` every bit of what leads to a listing or to a file.
//! - **Names are safe to use** ([`name`]): none is `..` or holds a `/` or a control character, and
//!   two files of a folder never come out with one name.
//!
//! Journals are not replayed: a volume that was not shut down cleanly ([`Info::dirty`]) may show
//! its last changes half done.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable
    )
)]

extern crate alloc;

mod bytes;
mod ext;
mod fat;
pub mod name;
mod ntfs;
pub mod part;
mod volume;

pub use volume::{Entry, Hint, Info, Kind, Object, Options, Volume, identify};

/// Where the bytes of a disk or a volume come from.
pub trait Source {
    /// Its size in bytes.
    fn size(&self) -> u64;
    /// Fills `buf` with the bytes from `at` on: all of them, or an error.
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The device could not read it.
    Io,
    /// The structures on the disk make no sense.
    Corrupt(&'static str),
    /// Something this crate does not read.
    Unsupported(&'static str),
    /// No file system it knows.
    Unknown,
    NotFound,
    NotDir,
    IsDir,
    /// Symbolic links that lead nowhere, or too many of them.
    Loop,
    NoMemory,
}

pub type Result<T, E = Error> = core::result::Result<T, E>;
