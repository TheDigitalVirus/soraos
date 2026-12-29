//! useradd: a new account and its folder. `useradd [-a] NAME` (`-a`: an administrator; the
//! first account is one anyway, and takes what was in `/data/home`). Its password is set with
//! `passwd NAME`. `useradd --finish` does what a power cut left undone. Only root can do this.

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
    let (mut dir, mut data, mut admin, mut name) = (authd::DIR, "/data", false, None);
    let mut finish = false;
    while let Some(a) = args.next() {
        match a {
            "--dir" => dir = args.next().unwrap_or(dir),
            "--data" => data = args.next().unwrap_or(data),
            "--finish" => finish = true,
            "-a" => admin = true,
            _ if name.is_none() && !a.starts_with('-') => name = Some(a),
            _ => name = Some(""),
        }
    }
    if finish && name.is_none() {
        return report(&mut io, authd::homes::finish(dir, data));
    }
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        let _ = io.err().write_str("usage: useradd [-a] NAME\n");
        return 2;
    };
    let done = authd::accounts(dir).and_then(|mut accounts| {
        accounts
            .add(name, name, admin)
            .map_err(|e| alloc::format!("{name}: {e:?}"))?;
        authd::homes::note(dir, name, &accounts)?;
        authd::save_accounts(dir, &accounts)?;
        authd::homes::finish(dir, data)
    });
    report(&mut io, done)
}

fn report(io: &mut Io, done: Result<(), alloc::string::String>) -> i32 {
    match done {
        Ok(()) => 0,
        Err(why) => {
            let _ = writeln!(io.err(), "useradd: {why}");
            1
        }
    }
}
