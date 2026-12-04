//! `echo texto...` — escreve os argumentos no terminal.

use sora_sdk::{App, env, println};

struct Echo;

impl App for Echo {
    fn run() -> Result<(), String> {
        println!("{}", env::args()[1..].join(" "));
        Ok(())
    }
}

sora_sdk::export_app!(Echo);
