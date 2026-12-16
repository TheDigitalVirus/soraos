//! `ps` — lista os processos (nome, estado, CPU e memória), do `sora:app/sysinfo`.

use sora_sdk::{App, outln, sysinfo};

struct Ps;

fn mem(b: u64) -> String {
    if b >= 1 << 20 { format!("{:.1} MiB", b as f64 / (1 << 20) as f64) } else { format!("{} KiB", b >> 10) }
}

impl App for Ps {
    fn run() -> Result<(), String> {
        let mut procs = sysinfo::procs();
        procs.sort_by_key(|p| p.pid);
        outln!("{:>5}  {:<11} {:>7} {:>10}  NOME", "PID", "ESTADO", "CPU", "MEM");
        for p in procs {
            let state = if p.state == 0 { "Executando" } else { "Dormindo" };
            outln!("{:>5}  {:<11} {:>6.1}% {:>10}  {}", p.pid, state, f64::from(p.cpu_permille) / 10.0, mem(p.memory), p.name);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Ps);
