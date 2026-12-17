//! env: prints the environment it inherited, one `NAME=value` per line (see
//! `sora_rt::env`). To run a program with a changed environment, the shell has
//! `NAME=value program`.

#![no_std]
#![no_main]

extern crate alloc;

use core::fmt::Write;

use sora_rt::cli::Io;

sora_rt::entry!(main);

fn main() -> i32 {
    let mut io = Io::take();
    if sora_rt::process::args().nth(1).is_some() {
        let _ = io.err().write_str("usage: env (prints the environment)\n");
        return 2;
    }
    for (k, v) in sora_rt::env::vars() {
        let _ = writeln!(io.out, "{k}={v}");
    }
    0
}
