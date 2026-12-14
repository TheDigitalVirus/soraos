//! `echo [-n] texto...` — escreve os argumentos na saída padrão.

use sora_sdk::{App, env, out, outln};

struct Echo;

impl App for Echo {
    fn run() -> Result<(), String> {
        let args = env::args();
        match args.get(1).map(String::as_str) {
            Some("-n") => out!("{}", args[2..].join(" ")),
            _ => outln!("{}", args[1..].join(" ")),
        }
        Ok(())
    }
}

sora_sdk::export_app!(Echo);
