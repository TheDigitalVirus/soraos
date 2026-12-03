use std::path::PathBuf;
use std::process::ExitCode;

use sorad::Runtime;

fn usage() -> ExitCode {
    eprintln!("uso: sorad run <diretório-do-app | arquivo.wasm> [--fuel N]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(cmd), Some(path)) = (args.first(), args.get(1)) else {
        return usage();
    };
    if cmd != "run" {
        return usage();
    }

    let mut runtime = match Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("sorad: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(i) = args.iter().position(|a| a == "--fuel") {
        match args.get(i + 1).and_then(|v| v.parse().ok()) {
            Some(f) => runtime.fuel = f,
            None => return usage(),
        }
    }

    match runtime.run_path(&PathBuf::from(path)) {
        Ok(out) => match out.result {
            Ok(()) => {
                eprintln!(
                    "sorad: app terminou com sucesso (fuel usado: {})",
                    out.fuel_used
                );
                ExitCode::SUCCESS
            }
            Err(msg) => {
                eprintln!("sorad: app retornou erro: {msg}");
                ExitCode::from(1)
            }
        },
        Err(e) => {
            eprintln!("sorad: {e:#}");
            ExitCode::from(3)
        }
    }
}
