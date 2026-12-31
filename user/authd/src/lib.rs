//! The account files and the way to ask `authd`, for the programs that manage accounts.
//!
//! `users` and `groups` are read by everyone; `shadow` (the stored passwords) only by root,
//! which `authd` runs as. Each file is replaced whole, so a power cut leaves the old one or
//! the new one.

#![no_std]

extern crate alloc;

pub mod homes;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_rt::abi::signals;
use sora_rt::channel::Channel;
use sora_rt::error::{Error, Result};
use sora_rt::handle::AsHandle;
use sora_rt::secret::wipe;
use sora_rt::time::{Duration, Instant};
use sora_rt::{fs, service};
use sora_users::accounts::{Accounts, Shadow};
use sora_users::auth::{REQUEST_MAX, Reply, Request};

pub const DIR: &str = "/data/etc";
pub const SERVICE: &str = "auth";

/// The text of `dir/name`; a file that is not there is empty.
fn text(dir: &str, name: &str) -> core::result::Result<String, String> {
    let path = format!("{dir}/{name}");
    match fs::read_to_string(&path) {
        Err(Error::NOT_FOUND) => Ok(String::new()),
        r => r.map_err(|e| format!("{path}: {e}")),
    }
}

/// The accounts of `dir`: none yet if the files are not there.
pub fn accounts(dir: &str) -> core::result::Result<Accounts, String> {
    let users = text(dir, "users")?;
    if users.is_empty() {
        return Ok(Accounts::new());
    }
    Accounts::parse(&users, &text(dir, "groups")?).map_err(|e| format!("{dir}: {e:?}"))
}

pub fn shadow(dir: &str) -> core::result::Result<Shadow, String> {
    Shadow::parse(&text(dir, "shadow")?).map_err(|e| format!("{dir}/shadow: {e:?}"))
}

fn replace(dir: &str, name: &str, text: &str) -> core::result::Result<(), String> {
    let path = format!("{dir}/{name}");
    fs::write_atomic(&path, text).map_err(|e| format!("{path}: {e}"))
}

pub fn save_accounts(dir: &str, accounts: &Accounts) -> core::result::Result<(), String> {
    // The groups first: the line in `users` is what makes a person exist.
    replace(dir, "groups", &accounts.groups_text())?;
    replace(dir, "users", &accounts.users_text())
}

pub fn save_shadow(dir: &str, shadow: &Shadow) -> core::result::Result<(), String> {
    // A new one is root's alone from the start.
    match fs::create_as(&format!("{dir}/shadow"), 0o600) {
        Ok(_) | Err(Error::ALREADY_EXISTS) => {}
        Err(e) => return Err(e.to_string()),
    }
    replace(dir, "shadow", &shadow.text())
}

/// Sends `request` to the service `name` and waits for the answer. The message is erased.
pub fn ask(name: &str, request: &Request<'_>) -> Result<Reply> {
    let channel = send(name, request)?;
    let until = Instant::now() + Duration::from_secs(60);
    channel
        .as_handle()
        .wait(signals::READABLE | signals::PEER_CLOSED, Some(until))?;
    receive(&channel)
}

/// The sending half of [`ask`], for a program that may not block: the answer is there when the
/// channel is `READABLE` ([`receive`]).
pub fn send(name: &str, request: &Request<'_>) -> Result<Channel> {
    let channel: Channel = service::connect(name)?;
    let mut message = alloc::vec![0; REQUEST_MAX];
    let sent = match request.encode(&mut message) {
        Some(n) => channel.write(&message[..n], &mut Vec::new()),
        None => Err(Error::INVALID),
    };
    wipe(&mut message);
    sent?;
    Ok(channel)
}

pub fn receive(channel: &Channel) -> Result<Reply> {
    let mut answer = Vec::new();
    channel.read(&mut answer, &mut Vec::new())?;
    Reply::decode(&answer).ok_or(Error::BAD_STATE)
}
