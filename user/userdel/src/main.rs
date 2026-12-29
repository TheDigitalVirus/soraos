//! userdel: removes an account and its password. `userdel NAME`. Its files stay: the number
//! is never given to anyone else. The last administrator cannot be removed.

#![no_std]
#![no_main]

extern crate alloc;

use core::fmt::Write;

use sora_rt::cli::Io;
use sora_rt::process;

sora_rt::entry!(main);

fn main() -> i32 {
    let mut io = Io::take();
    let mut args = process::args().skip(1);
    let (mut dir, mut name) = (authd::DIR, None);
    while let Some(a) = args.next() {
        match a {
            "--dir" => dir = args.next().unwrap_or(dir),
            _ => name = Some(a),
        }
    }
    let Some(name) = name else {
        let _ = io.err().write_str("usage: userdel NAME\n");
        return 2;
    };
    let done = authd::accounts(dir).and_then(|mut accounts| {
        let mut shadow = authd::shadow(dir)?;
        accounts
            .remove(name)
            .map_err(|e| alloc::format!("{name}: {e:?}"))?;
        // The password first: a half-done removal must not leave one behind.
        shadow.remove(name);
        authd::save_shadow(dir, &shadow)?;
        authd::save_accounts(dir, &accounts)
    });
    match done {
        Ok(()) => 0,
        Err(why) => {
            let _ = writeln!(io.err(), "userdel: {why}");
            1
        }
    }
}
