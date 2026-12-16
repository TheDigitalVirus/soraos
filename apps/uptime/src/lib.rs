//! `uptime` — há quanto tempo o sistema está ligado, CPUs e uso, do `sora:app/sysinfo`.

use sora_sdk::{App, outln, sysinfo};

struct Uptime;

fn fmt(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 {
        format!("{d} d {h}:{m:02}:{s:02}")
    } else {
        format!("{h}:{m:02}:{s:02}")
    }
}

impl App for Uptime {
    fn run() -> Result<(), String> {
        let s = sysinfo::stats();
        outln!(
            "ligado há {}; {} CPU(s); uso {:.1}%; {} trocas de contexto",
            fmt(s.uptime_ms / 1000),
            s.cpus,
            f64::from(s.cpu_permille) / 10.0,
            s.switches
        );
        Ok(())
    }
}

sora_sdk::export_app!(Uptime);
