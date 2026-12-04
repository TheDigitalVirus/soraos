//! Shell do SORAOS: lê uma linha, executa o app com esse nome (`sora:app/proc`)
//! no mesmo terminal e mostra o erro, se houver. Igual nas duas edições.
//!
//! Comandos internos: `ajuda` (lista os apps), `sair`.
//! Aspas agrupam palavras: `put nota.txt "olá  mundo"`.

use sora_sdk::{App, env, print, println, proc, term};

struct Shell;

/// Divide a linha em palavras; `"..."` vira uma palavra só.
fn words(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if quoted {
        return Err("aspas sem fechar".into());
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

fn help() {
    println!("comandos internos: ajuda, sair");
    println!("apps: {}", proc::list().join(" "));
}

impl App for Shell {
    fn run() -> Result<(), String> {
        let edition = env::edition().unwrap_or_else(|| "?".into());
        println!("SORAOS shell ({edition}) — digite 'ajuda' para ver os apps.");
        loop {
            print!("sora> ");
            let Some(line) = term::read_line() else {
                println!();
                return Ok(());
            };
            let parts = match words(&line) {
                Ok(p) => p,
                Err(e) => {
                    println!("shell: {e}");
                    continue;
                }
            };
            let Some((cmd, args)) = parts.split_first() else {
                continue;
            };
            match cmd.as_str() {
                "sair" | "exit" => return Ok(()),
                "ajuda" | "help" => help(),
                _ => {
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    if let Err(e) = proc::run(cmd, &args) {
                        println!("{cmd}: {e}");
                    }
                }
            }
        }
    }
}

sora_sdk::export_app!(Shell);
