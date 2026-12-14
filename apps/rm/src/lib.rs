//! `rm caminho...` — remove arquivos ou pastas vazias da pasta pessoal.

use sora_sdk::{App, env, errln, fs, process};

struct Rm;

impl App for Rm {
    fn run() -> Result<(), String> {
        let mut failed = false;
        for path in &env::args()[1..] {
            if let Err(e) = fs::remove(path) {
                errln!("rm: {e}");
                failed = true;
            }
        }
        if failed {
            process::exit(1);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Rm);
