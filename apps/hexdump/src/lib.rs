//! `hexdump arquivo` — mostra o conteúdo em hexadecimal (16 bytes por linha).

use sora_sdk::{App, env, fs, println, process};

struct Hexdump;

impl App for Hexdump {
    fn run() -> Result<(), String> {
        let args = env::args();
        let Some(path) = args.get(1) else {
            println!("uso: hexdump arquivo");
            process::exit(2);
        };
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                println!("hexdump: {e}");
                process::exit(1);
            }
        };
        for (i, chunk) in data.chunks(16).enumerate() {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
            let ascii: String = chunk
                .iter()
                .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
                .collect();
            println!("{:08x}  {:<48}|{ascii}|", i * 16, hex.join(" "));
        }
        Ok(())
    }
}

sora_sdk::export_app!(Hexdump);
