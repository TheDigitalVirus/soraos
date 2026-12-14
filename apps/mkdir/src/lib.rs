//! `mkdir pasta...` — cria pastas na pasta pessoal.

use sora_sdk::{App, env, errln, fs, process};

struct Mkdir;

impl App for Mkdir {
    fn run() -> Result<(), String> {
        let mut failed = false;
        for path in &env::args()[1..] {
            if let Err(e) = fs::mkdir(path) {
                errln!("mkdir: {e}");
                failed = true;
            }
        }
        if failed {
            process::exit(1);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Mkdir);
