//! `cat [arquivo...]` — escreve arquivos na saída padrão; sem argumentos (ou com `-`), copia a entrada.

use sora_sdk::{App, cli, env, errln, fs, process};

struct Cat;

impl App for Cat {
    fn run() -> Result<(), String> {
        let args = env::args();
        let mut failed = false;
        if args.len() < 2 {
            copy_stdin();
            return Ok(());
        }
        for path in &args[1..] {
            if path == "-" {
                copy_stdin();
                continue;
            }
            match fs::read(path) {
                Ok(data) => {
                    if !cli::write(1, &data) {
                        break; // quem lê fechou o pipe
                    }
                }
                Err(e) => {
                    errln!("cat: {e}");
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

fn copy_stdin() {
    while let Some(chunk) = cli::read_chunk() {
        if !cli::write(1, &chunk) {
            break;
        }
    }
}

sora_sdk::export_app!(Cat);
