//! `update` — mostra o estado do sistema (slot A/B, geração) e, com uma URL,
//! baixa e instala uma atualização no slot inativo.
//!
//! ```text
//! update                              estado atual
//! update http://servidor/sysimg.img   instala (vale no próximo boot)
//! ```
//!
//! A imagem baixada é conferida pelo sistema (assinatura, hashes, geração
//! maior que a atual) antes de ser usada.

use sora_sdk::{App, env, println, process, update};

struct Update;

fn show() -> Result<(), String> {
    let s = update::status()?;
    if s.slot == "ramdisk" {
        println!("sistema: ramdisk (sem disco A/B), geração {}", s.generation);
    } else {
        println!("sistema: slot {}, geração {}", s.slot, s.generation);
    }
    if s.fell_back {
        println!("aviso: o slot preferido falhou; o sistema subiu pelo reserva");
    }
    if s.staged != 0 {
        println!("atualização à espera do próximo boot: geração {}", s.staged);
    } else {
        println!("nenhuma atualização à espera");
    }
    Ok(())
}

fn install(url: &str) -> Result<(), String> {
    println!("baixando {url}");
    let i = update::install(url)?;
    println!(
        "instalada no slot {}: geração {} ({} arquivos); vale no próximo boot",
        i.slot, i.generation, i.files
    );
    Ok(())
}

impl App for Update {
    fn run() -> Result<(), String> {
        let args = env::args();
        let r = match args.get(1).map(String::as_str) {
            None => show(),
            Some("-h" | "--help") => {
                println!("uso: update [url]");
                return Ok(());
            }
            Some(url) => install(url),
        };
        if let Err(e) = r {
            println!("update: {e}");
            process::exit(1);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Update);
