//! `put arquivo [texto...]` — grava o texto (com `\n`) no arquivo. Sem texto, grava a entrada
//! padrão até o fim.

use sora_sdk::{App, cli, env, errln, fs, process};

struct Put;

impl App for Put {
    fn run() -> Result<(), String> {
        let args = env::args();
        let Some(path) = args.get(1) else {
            errln!("uso: put arquivo [texto...]");
            process::exit(2);
        };
        let data: Vec<u8> = if args.len() > 2 {
            format!("{}\n", args[2..].join(" ")).into_bytes()
        } else {
            let mut all = Vec::new();
            while let Some(chunk) = cli::read_chunk() {
                all.extend_from_slice(&chunk);
            }
            all
        };
        if let Err(e) = fs::write(path, &data) {
            errln!("put: {e}");
            process::exit(1);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Put);
