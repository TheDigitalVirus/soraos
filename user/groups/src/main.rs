//! groups: the groups of an account. `groups [NAME]` (your own without a name).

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
    let accounts = match authd::accounts(dir) {
        Ok(a) => a,
        Err(why) => {
            let _ = writeln!(io.err(), "groups: {why}");
            return 1;
        }
    };
    let mine = process::whoami()
        .ok()
        .and_then(|me| accounts.user_name(sora_users::Uid(me.uid)));
    let Some(cred) = name.or(mine).and_then(|n| accounts.cred(n, 0)) else {
        let _ = io.err().write_str("groups: no such account\n");
        return 1;
    };
    for (i, gid) in core::iter::once(cred.gid())
        .chain(cred.groups().iter().copied())
        .enumerate()
    {
        if i > 0 {
            let _ = io.out.write_str(" ");
        }
        match accounts.group_name(gid) {
            Some(g) => {
                let _ = io.out.write_str(g);
            }
            None => {
                let _ = write!(io.out, "{}", gid.0);
            }
        }
    }
    let _ = io.out.write_str("\n");
    0
}
