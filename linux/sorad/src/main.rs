use std::path::PathBuf;
use std::process::ExitCode;

use sorad::Runtime;

fn usage() -> ExitCode {
    eprintln!(
        "uso: sorad run <diretório-do-app | arquivo.wasm> [--fuel N] [--frames DIR] [--home DIR] [--disk IMG]... [--disk-rw IMG]... [-- args...]"
    );
    eprintln!(
        "  --home DIR    pasta pessoal de sora:app/fs (padrão: $SORA_HOME, ~/.local/share/soraos/home ou %LOCALAPPDATA%\\soraos\\home)"
    );
    eprintln!(
        "  --disk IMG    imagem de disco para sora:app/storage (pode repetir; somente leitura)"
    );
    eprintln!(
        "  --disk-rw IMG como --disk, mas aceita storage.write (capability disk-write)"
    );
    eprintln!("  --frames DIR  grava o último quadro de cada superfície em DIR/<app>-<n>.ppm");
    eprintln!("  -- args...    argumentos para o app (wasi:cli/environment.get-arguments)");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    // Windows: liga o processamento de ANSI no console (o subconjunto de
    // `sora:app/term` passa direto para o terminal).
    #[cfg(windows)]
    let _ = crossterm::ansi_support::supports_ansi();

    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Tudo depois de `--` vai para o app.
    let app_args = match args.iter().position(|a| a == "--") {
        Some(i) => args.split_off(i).into_iter().skip(1).collect(),
        None => Vec::new(),
    };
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
    runtime.args = app_args;
    if let Some(i) = args.iter().position(|a| a == "--fuel") {
        match args.get(i + 1).and_then(|v| v.parse().ok()) {
            Some(f) => runtime.fuel = f,
            None => return usage(),
        }
    }

    let frames_dir = match args.iter().position(|a| a == "--frames") {
        Some(i) => match args.get(i + 1) {
            Some(d) => Some(PathBuf::from(d)),
            None => return usage(),
        },
        None => None,
    };

    let mut i = 0;
    while i < args.len() {
        if args[i] == "--disk" || args[i] == "--disk-rw" {
            let rw = args[i] == "--disk-rw";
            let Some(d) = args.get(i + 1) else {
                return usage();
            };
            // Caminho absoluto (o app não depende da pasta atual) e erro claro
            // se a imagem não existir.
            match std::fs::canonicalize(d) {
                Ok(p) if p.is_file() => {
                    if rw {
                        runtime.disks_rw.push(runtime.disks.len());
                    }
                    runtime.disks.push(p);
                }
                Ok(_) => {
                    eprintln!("sorad: --disk {d}: não é um arquivo de imagem");
                    return ExitCode::from(2);
                }
                Err(e) => {
                    eprintln!("sorad: --disk {d}: {e}");
                    return ExitCode::from(2);
                }
            }
            i += 1;
        }
        i += 1;
    }
    if let Some(i) = args.iter().position(|a| a == "--home") {
        match args.get(i + 1) {
            Some(d) => runtime.home = PathBuf::from(d),
            None => return usage(),
        }
    }

    let app_name = sorad::locate_app(&PathBuf::from(path))
        .map(|(m, _)| m.name)
        .unwrap_or_else(|_| "app".into());
    match runtime.run_path(&PathBuf::from(path)) {
        Ok(out) => {
            for f in &out.frames {
                eprintln!(
                    "sorad: superfície {} \"{}\" {}x{}, {} present(s)",
                    f.surface, f.title, f.width, f.height, f.presents
                );
                if let Some(dir) = &frames_dir {
                    let file = dir.join(format!("{app_name}-{}.ppm", f.surface));
                    let written = std::fs::create_dir_all(dir)
                        .and_then(|_| std::fs::write(&file, f.to_ppm()));
                    match written {
                        Ok(()) => eprintln!("sorad: quadro gravado em {}", file.display()),
                        Err(e) => {
                            eprintln!("sorad: não foi possível gravar {}: {e}", file.display())
                        }
                    }
                }
            }
            report(out.result, out.fuel_used)
        }
        Err(e) => {
            eprintln!("sorad: {e:#}");
            ExitCode::from(3)
        }
    }
}

fn report(result: Result<(), String>, fuel_used: u64) -> ExitCode {
    match result {
        Ok(()) => {
            eprintln!("sorad: app terminou com sucesso (fuel usado: {fuel_used})");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("sorad: app retornou erro: {msg}");
            ExitCode::from(1)
        }
    }
}
