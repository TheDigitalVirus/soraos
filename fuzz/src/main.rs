//! `cargo run -p sora-fuzz --profile fuzz -- [alvo|all] [iterações] [semente]`
//!
//! Sai com código 1 se houver achados (pânicos). Alocação gigante e
//! travamento abortam na hora, com a linha de reprodução.

use sora_fuzz::{Seeds, Target, run};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let which = args.first().map(String::as_str).unwrap_or("all");
    let iters: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
    let seed: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_secs())
    });
    let targets: Vec<Target> = if which == "all" {
        Target::ALL.to_vec()
    } else {
        match Target::parse(which) {
            Some(t) => vec![t],
            None => {
                let names: Vec<_> = Target::ALL.iter().map(|t| t.name()).collect();
                eprintln!(
                    "alvo desconhecido: {which} (use all ou {})",
                    names.join(", ")
                );
                std::process::exit(2);
            }
        }
    };
    let seeds = Seeds::new();
    let mut total = 0;
    println!("fuzz: semente {seed}, {iters} iterações por alvo");
    for t in targets {
        let s = run(t, &seeds, iters, seed);
        println!(
            "  {:9} {:>7} iterações ({:>3}% aceitas) em {:>6.1} s — {} achado(s)",
            t.name(),
            s.iterations,
            s.accepted * 100 / s.iterations.max(1),
            s.elapsed.as_secs_f64(),
            s.findings.len()
        );
        for f in &s.findings {
            println!(
                "    ACHADO {}: {}\n      reproduzir: cargo run -p sora-fuzz --profile fuzz -- {} {} {}",
                f.target,
                f.message,
                f.target,
                f.iter + 1,
                f.seed
            );
        }
        total += s.findings.len();
    }
    if total > 0 {
        std::process::exit(1);
    }
}
