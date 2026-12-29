//! whoami: the name of the user this runs as (the number, if no account has it).

#![no_std]
#![no_main]

extern crate alloc;

use core::fmt::Write;

use sora_rt::cli::Io;
use sora_rt::process;

sora_rt::entry!(main);

fn main() -> i32 {
    let mut io = Io::take();
    let dir = match (process::args().nth(1), process::args().nth(2)) {
        (Some("--dir"), Some(d)) => d,
        _ => authd::DIR,
    };
    let Ok(me) = process::whoami() else {
        return 1;
    };
    let accounts = authd::accounts(dir).unwrap_or_default();
    match accounts.user_name(sora_users::Uid(me.uid)) {
        Some(name) => {
            let _ = writeln!(io.out, "{name}");
        }
        None if me.uid == 0 => {
            let _ = writeln!(io.out, "root");
        }
        None => {
            let _ = writeln!(io.out, "{}", me.uid);
        }
    }
    0
}
