//! `mem` — memória do sistema (total, em uso, livre; apps e kernel), do `sora:app/sysinfo`.

use sora_sdk::{App, outln, sysinfo};

struct Mem;

fn mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / (1 << 20) as f64)
}

impl App for Mem {
    fn run() -> Result<(), String> {
        let s = sysinfo::stats();
        let used = s.mem_total.saturating_sub(s.mem_free);
        outln!("{:<8}{:>12}{:>12}{:>12}", "", "total", "usado", "livre");
        outln!("{:<8}{:>12}{:>12}{:>12}", "Mem:", mib(s.mem_total), mib(used), mib(s.mem_free));
        outln!("{:<8}{:>12}", "apps:", mib(s.mem_apps));
        outln!("{:<8}{:>12}", "kernel:", mib(s.mem_kernel));
        Ok(())
    }
}

sora_sdk::export_app!(Mem);
