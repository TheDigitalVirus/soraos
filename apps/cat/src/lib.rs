//! `cat arquivo...` — mostra arquivos da pasta pessoal no terminal.

use sora_sdk::{App, env, fs, print, println, process};

struct Cat;

impl App for Cat {
    fn run() -> Result<(), String> {
        let mut failed = false;
        for path in &env::args()[1..] {
            match fs::read(path) {
                Ok(data) => print!("{}", String::from_utf8_lossy(&data)),
                Err(e) => {
                    println!("cat: {e}");
                    failed = true;
                }
            }
        }
        if failed {
            process::exit(1);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Cat);
