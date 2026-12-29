//! passwd: sets a password, through `authd`. `passwd` changes your own (the old one is
//! asked); root may name anyone. What is typed is not shown.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use core::fmt::Write;

use sora_rt::cli::Io;
use sora_rt::process;
use sora_rt::secret::{reserve_wiped, wipe};
use sora_users::auth::{PASSWORD_MAX, PASSWORD_MIN, Reply, Request};

sora_rt::entry!(main);

/// What was typed and not yet taken as a line.
struct Typed {
    rest: Vec<u8>,
}

impl Typed {
    /// The next line, without echo; `None` at the end of the input or on Ctrl-C.
    fn line(&mut self, io: &mut Io, prompt: &str) -> Option<Vec<u8>> {
        let _ = io.out.write_str(prompt);
        io.out.flush();
        let mut line = Vec::new();
        reserve_wiped(&mut line, PASSWORD_MAX + 1);
        loop {
            while !self.rest.is_empty() {
                match self.rest.remove(0) {
                    b'\r' | b'\n' => {
                        let _ = io.out.write_str("\n");
                        return Some(line);
                    }
                    3 | 4 => return None,
                    8 | 127 => {
                        line.pop();
                    }
                    // One past the limit is kept, so that it is refused and not cut.
                    b if line.len() <= PASSWORD_MAX => line.push(b),
                    _ => {}
                }
            }
            let mut buf = [0; 64];
            let n = io.input.as_mut()?.read(&mut buf).ok()?;
            if n == 0 {
                return None;
            }
            reserve_wiped(&mut self.rest, n);
            self.rest.extend_from_slice(buf.get(..n)?);
        }
    }
}

fn main() -> i32 {
    let mut io = Io::take();
    let mut args = process::args().skip(1);
    let (mut dir, mut service, mut name) = (authd::DIR, authd::SERVICE, None);
    while let Some(a) = args.next() {
        match a {
            "--dir" => dir = args.next().unwrap_or(dir),
            "--service" => service = args.next().unwrap_or(service),
            _ => name = Some(a),
        }
    }
    let Ok(me) = process::whoami() else {
        return 1;
    };
    let accounts = match authd::accounts(dir) {
        Ok(a) => a,
        Err(why) => {
            let _ = writeln!(io.err(), "passwd: {why}");
            return 1;
        }
    };
    let Some(name) = name.or_else(|| accounts.user_name(sora_users::Uid(me.uid))) else {
        let _ = io.err().write_str("passwd: whose? (passwd NAME)\n");
        return 2;
    };
    let mut typed = Typed { rest: Vec::new() };
    let mut old = Vec::new();
    if me.uid != 0 {
        old = match typed.line(&mut io, "Current password: ") {
            Some(l) => l,
            None => return 1,
        };
    }
    let new = typed.line(&mut io, "New password: ");
    let again = typed.line(&mut io, "New password again: ");
    wipe(&mut typed.rest);
    let (Some(mut new), Some(mut again)) = (new, again) else {
        wipe(&mut old);
        return 1;
    };
    let status = if new != again {
        let _ = io.err().write_str("passwd: the two are not the same\n");
        1
    } else {
        let request = Request::SetPassword {
            name,
            old: &old,
            new: &new,
        };
        let text = match authd::ask(service, &request) {
            Ok(Reply::Changed) => None,
            Ok(Reply::Wait(s)) => {
                let _ = writeln!(io.err(), "passwd: wait {s} s and try again");
                return 1;
            }
            Ok(Reply::Denied) => Some("wrong password, or no such account"),
            Ok(Reply::Forbidden) => Some("only your own password can be changed"),
            Ok(Reply::Unfit) => Some("the new password is too short or too long"),
            _ => Some("cannot reach authd"),
        };
        match text {
            None => 0,
            Some(t) => {
                let _ = writeln!(io.err(), "passwd: {t}");
                if t.starts_with("the new") {
                    let _ = writeln!(io.err(), "({PASSWORD_MIN} to {PASSWORD_MAX} bytes)");
                }
                1
            }
        }
    };
    for secret in [&mut old, &mut new, &mut again] {
        wipe(secret);
    }
    status
}
