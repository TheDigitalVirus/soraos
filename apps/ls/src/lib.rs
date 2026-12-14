//! `ls [pasta]` — lista uma pasta da pasta pessoal (pastas terminam em `/`).

use sora_sdk::{App, env, errln, fs, process};

struct Ls;

impl App for Ls {
    fn run() -> Result<(), String> {
        let args = env::args();
        let path = args.get(1).map(String::as_str).unwrap_or("");
        match fs::list(path) {
            Ok(entries) => {
                let mut text = String::new();
                for e in entries {
                    if e.is_dir {
                        text.push_str(&format!("{}/\n", e.name));
                    } else {
                        text.push_str(&format!("{:<13}{:>10}\n", e.name, e.size));
                    }
                }
                sora_sdk::cli::write(1, text.as_bytes());
                Ok(())
            }
            Err(e) => {
                errln!("ls: {e}");
                process::exit(1)
            }
        }
    }
}

sora_sdk::export_app!(Ls);
