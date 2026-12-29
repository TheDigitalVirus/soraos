//! # sora-users — who may do what with a file, and stored passwords
//!
//! A pure library (`no_std`, no `alloc`, no syscalls):
//!
//! * [`Uid`], [`Gid`], [`Mode`]: a file's owner, group and mode ([`Perm`]), as in Unix, without
//!   set-user-ID and set-group-ID.
//! * [`Cred`]: who a process is. It never changes; to be someone else is to be another process.
//! * [`Cred::allowed`] and the `may_*` methods: the rules, the same as Linux's (compared with a
//!   running Linux for every mode: `tests/linux.rs`).
//! * [`password::PasswordHash`]: a password as it is stored, Argon2id with its salt and its price.
//!
//! These rules are about files. Everything else (powering off, the network, the screen, other
//! processes) is a matter of handles and their rights: being [`Uid::ROOT`] gives none.

#![no_std]
#![forbid(unsafe_code)]

mod chmod;
pub mod password;
mod perm;

pub use chmod::{ChmodError, chmod};
pub use perm::{Access, Cred, Gid, Kind, MAX_GROUPS, Mode, Perm, Uid};
