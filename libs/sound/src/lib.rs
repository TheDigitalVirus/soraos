//! # sora-sound — the parts of the sound system that need no hardware
//!
//! Pure (`no_std` + `alloc`, no `unsafe`, whole numbers only: the kernel uses it), tested on the
//! host:
//!
//! * [`mix`] — the queue of each program that plays sound, mixing them, volumes without clicks,
//!   and the clock that says which frame is being heard;
//! * [`hda`] — Intel High Definition Audio codecs: from the graph a codec describes to the
//!   commands that make its speakers and jacks sound.
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod hda;
pub mod mix;
