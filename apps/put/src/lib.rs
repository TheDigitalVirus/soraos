//! `put arquivo [texto...]` — grava o texto (com `\n`) no arquivo. Sem texto,
//! grava as linhas digitadas até o fim da entrada.

use sora_sdk::{App, env, fs, println, process, term};

struct Put;

impl App for Put {
    fn run() -> Result<(), String> {
        let args = env::args();
        let Some(path) = args.get(1) else {
            println!("uso: put arquivo [texto...]");
            process::exit(2);
        };
        let text = if args.len() > 2 {
            format!("{}\n", args[2..].join(" "))
        } else {
            let mut all = String::new();
            while let Some(line) = term::read_line() {
                all.push_str(&line);
                all.push('\n');
            }
            all
        };
        if let Err(e) = fs::write(path, text.as_bytes()) {
            println!("put: {e}");
            process::exit(1);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Put);
