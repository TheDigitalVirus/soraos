//! `hexdump [arquivo]` — mostra o conteúdo em hexadecimal (16 bytes por linha); sem arquivo
//! (ou com `-`), lê a entrada padrão.

use sora_sdk::{App, cli, env, errln, fs, process};

struct Hexdump;

impl App for Hexdump {
    fn run() -> Result<(), String> {
        let args = env::args();
        let data = match args.get(1).map(String::as_str) {
            None | Some("-") => {
                let mut all = Vec::new();
                while let Some(c) = cli::read_chunk() {
                    all.extend_from_slice(&c);
                }
                all
            }
            Some(path) => match fs::read(path) {
                Ok(d) => d,
                Err(e) => {
                    errln!("hexdump: {e}");
                    process::exit(1);
                }
            },
        };
        let mut text = String::new();
        for (i, chunk) in data.chunks(16).enumerate() {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
            let ascii: String = chunk
                .iter()
                .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
                .collect();
            text.push_str(&format!("{:08x}  {:<48}|{ascii}|\n", i * 16, hex.join(" ")));
            if text.len() > 16 * 1024 {
                if !cli::write(1, text.as_bytes()) {
                    return Ok(());
                }
                text.clear();
            }
        }
        cli::write(1, text.as_bytes());
        Ok(())
    }
}

sora_sdk::export_app!(Hexdump);
