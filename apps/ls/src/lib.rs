//! `ls [pasta]` — lista uma pasta da pasta pessoal (pastas terminam em `/`).

use sora_sdk::{App, env, fs, println, process};

struct Ls;

impl App for Ls {
    fn run() -> Result<(), String> {
        let args = env::args();
        let path = args.get(1).map(String::as_str).unwrap_or("");
        match fs::list(path) {
            Ok(entries) => {
                for e in entries {
                    if e.is_dir {
                        println!("{}/", e.name);
                    } else {
                        println!("{:<13}{:>10}", e.name, e.size);
                    }
                }
                Ok(())
            }
            Err(e) => {
                println!("ls: {e}");
                process::exit(1)
            }
        }
    }
}

sora_sdk::export_app!(Ls);
