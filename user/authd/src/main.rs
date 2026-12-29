//! authd: the one program that checks passwords. It answers on the service `auth`, one
//! request at a time (so that asking a lot cannot take all the memory), and names the caller
//! by what the kernel says of it, never by what it says of itself. The rules are
//! `sora_users::auth`'s.
//!
//! `authd [--dir DIR] [--service NAME] [--cheap]`: the other places and the cheap price are
//! for tests; they give a caller nothing it does not have.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;

use sora_rt::abi::signals;
use sora_rt::channel::Channel;
use sora_rt::handle::{AsHandle, wait_item, wait_many};
use sora_rt::secret::wipe;
use sora_rt::service::{self, Listener, Peer};
use sora_rt::time::Instant;
use sora_rt::{println, process, random};
use sora_users::Uid;
use sora_users::auth::{Gate, Reply, Request};
use sora_users::password::{self, Block, Params};

sora_rt::entry!(main);

/// Connections waiting to say something; a further one pushes out the oldest.
const WAITING: usize = 8;

fn main() -> i32 {
    let mut args = process::args().skip(1);
    let (mut dir, mut name, mut params) = (authd::DIR, authd::SERVICE, password::DEFAULT);
    while let Some(a) = args.next() {
        match a {
            "--dir" => dir = args.next().unwrap_or(dir),
            "--service" => name = args.next().unwrap_or(name),
            "--cheap" => params = Params::new(8, 1, 1).unwrap_or(params),
            _ => {
                println!("authd: unknown argument {a}");
                return 2;
            }
        }
    }
    let listener = match service::register(name) {
        Ok(l) => l,
        Err(e) => {
            println!("authd: cannot register '{name}': {e}");
            return 1;
        }
    };
    serve(&listener, dir, Gate::new(params))
}

fn serve(listener: &Listener, dir: &str, mut gate: Gate) -> i32 {
    let mut waiting: Vec<(Channel, Peer)> = Vec::new();
    loop {
        let wanted = signals::READABLE | signals::PEER_CLOSED;
        let mut items = alloc::vec![wait_item(listener, signals::READABLE)];
        items.extend(
            waiting
                .iter()
                .map(|(c, _)| wait_item(c.as_handle(), wanted)),
        );
        if let Err(e) = wait_many(&mut items, None) {
            println!("authd: cannot wait: {e}");
            return 1;
        }
        // From the last, so that removing one leaves the positions before it.
        for i in (0..waiting.len()).rev() {
            if items.get(i + 1).is_some_and(|it| it.observed & wanted != 0) {
                let (channel, peer) = waiting.remove(i);
                answer(&channel, peer, dir, &mut gate);
            }
        }
        while let Ok(connection) = listener.try_accept_peer() {
            if waiting.len() == WAITING {
                waiting.remove(0);
            }
            waiting.push(connection);
        }
    }
}

fn answer(channel: &Channel, peer: Peer, dir: &str, gate: &mut Gate) {
    let mut message = Vec::new();
    let mut handles = Vec::new();
    if channel.read(&mut message, &mut handles).is_err() {
        return;
    }
    if let Some(request) = Request::decode(&message) {
        let reply = decide(Uid(peer.uid), request, dir, gate).unwrap_or_else(|why| {
            println!("authd: {why}");
            Reply::Denied
        });
        let _ = channel.write(&reply.encode(), &mut Vec::new());
    }
    wipe(&mut message);
}

fn decide(
    caller: Uid,
    request: Request<'_>,
    dir: &str,
    gate: &mut Gate,
) -> Result<Reply, alloc::string::String> {
    let accounts = authd::accounts(dir)?;
    let mut shadow = authd::shadow(dir)?;
    let mut salt = [0; password::SALT_LEN];
    if matches!(request, Request::SetPassword { .. }) {
        random::fill(&mut salt).map_err(|e| alloc::format!("no random salt: {e}"))?;
    }
    // Lent for this request only.
    let blocks = gate.blocks(&shadow);
    let mut memory = Vec::new();
    memory
        .try_reserve_exact(blocks)
        .map_err(|_| "not enough memory to check a password")?;
    memory.resize(blocks, Block::ZERO);
    let now = Instant::now().as_nanos();
    let reply = gate.handle(
        caller,
        request,
        now,
        salt,
        &accounts,
        &mut shadow,
        &mut memory,
    );
    if reply == Reply::Changed {
        authd::save_shadow(dir, &shadow)?;
    }
    Ok(reply)
}
