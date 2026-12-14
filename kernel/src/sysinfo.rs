//! `sora:app/sysinfo` no Core (ADR-026): árvore do sistema (somente leitura, menos a pasta
//! pessoal), volumes e estatísticas de CPU/memória/rede/processos.
//!
//! Árvore: `/` mistura a raiz do sysimg (`bin`, `etc`, `fonts`...) com `data`; `/X` fora de `/data`
//! é `/sys/X`; `/data/...` é o disco de dados. Só `/data/home` aceita `rename`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spin::Mutex;
use sora_host_common::sysinfo::{
    ProcInfo, STATE_RUNNING, STATE_SLEEPING, Stats, VEntry, Volume, in_home, normalize,
};

use crate::fs::vfs;

fn map_err(e: vfs::Error, path: &str) -> String {
    match e {
        vfs::Error::NotFound => format!("não existe: {path}"),
        e => format!("erro de E/S: {e:?}"),
    }
}

fn conv(v: Vec<vfs::DirEntry>) -> Vec<VEntry> {
    let mut v: Vec<VEntry> = v
        .into_iter()
        .map(|e| VEntry { name: e.name, is_dir: e.is_dir, size: e.size, mtime: e.mtime })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Lista um caminho da árvore do sistema.
pub fn list(path: &str) -> Result<Vec<VEntry>, String> {
    let p = normalize(path).ok_or_else(|| format!("caminho inválido: {path}"))?;
    if p == "/" {
        let mut v = conv(vfs::list("/sys").map_err(|e| map_err(e, "/"))?);
        v.retain(|e| e.name != "data");
        v.push(VEntry { name: "data".into(), is_dir: true, size: 0, mtime: 0 });
        v.sort_by(|a, b| a.name.cmp(&b.name));
        return Ok(v);
    }
    let real = if p == "/data" || p.starts_with("/data/") { p.clone() } else { format!("/sys{p}") };
    let v = vfs::list(&real).map_err(|e| map_err(e, &p))?;
    // No sysimg as pastas são implícitas: vazio quer dizer que não existe.
    if v.is_empty() && real.starts_with("/sys") {
        return Err(format!("não existe: {p}"));
    }
    Ok(conv(v))
}

pub fn volume(path: &str) -> Result<Volume, String> {
    let p = normalize(path).ok_or_else(|| format!("caminho inválido: {path}"))?;
    if p == "/data" || p.starts_with("/data/") {
        let (total, free) = vfs::data_usage().unwrap_or((0, 0));
        Ok(Volume { total, free, read_only: false })
    } else {
        let total = crate::fs::sysimg::list().iter().map(|e| e.len).sum();
        Ok(Volume { total, free: 0, read_only: true })
    }
}

pub fn rename(from: &str, to: &str) -> Result<(), String> {
    let (Some(f), Some(t)) = (normalize(from), normalize(to)) else {
        return Err("caminho inválido".into());
    };
    if !in_home(&f) || !in_home(&t) || f == "/data/home" || t == "/data/home" {
        return Err("só a pasta pessoal pode ser alterada".into());
    }
    // Mesmas regras de nome do `fs`.
    for p in [&f, &t] {
        let rel = p.strip_prefix("/data/home").unwrap_or("");
        sora_host_common::fs::parse(rel).map_err(|e| format!("{e}"))?;
    }
    if vfs::exists(&t).unwrap_or(false) {
        return Err(format!("já existe: {t}"));
    }
    if !vfs::exists(&f).unwrap_or(false) {
        return Err(format!("não existe: {f}"));
    }
    vfs::rename(&f, &t).map_err(|e| match e {
        vfs::Error::ReadOnly => "este disco de dados não permite renomear".into(),
        e => map_err(e, &f),
    })
}

/// Fotografia anterior, para calcular a CPU numa janela.
struct Prev {
    at_ms: u64,
    total: u64,
    per_task: Vec<(usize, u64)>,
    cpu_permille: u32,
    procs: Vec<(usize, u32)>,
}

static PREV: Mutex<Option<Prev>> = Mutex::new(None);

/// Janela mínima entre cálculos de CPU (vários apps consultando não zeram a janela).
const WINDOW_MS: u64 = 400;

fn refresh_cpu() -> (u32, Vec<(usize, u32)>) {
    let now = crate::time::monotonic_ns() / 1_000_000;
    let (tasks, total) = crate::sched::task_stats();
    let mut g = PREV.lock();
    if let Some(p) = g.as_ref()
        && now.saturating_sub(p.at_ms) < WINDOW_MS
    {
        return (p.cpu_permille, p.procs.clone());
    }
    let (prev_total, prev_tasks): (u64, &[(usize, u64)]) =
        g.as_ref().map_or((0, &[]), |p| (p.total, &p.per_task[..]));
    let dt = total.saturating_sub(prev_total).max(1);
    let share = |id: usize, ticks: u64| -> u32 {
        let before = prev_tasks.iter().find(|t| t.0 == id).map_or(0, |t| t.1);
        // Um tick de uma tarefa vale 1/CPUs do total; o total já soma todas as CPUs.
        (ticks.saturating_sub(before).min(dt) * 1000 / dt) as u32
    };
    let busy: u64 = tasks.iter().filter(|t| !t.idle).map(|t| t.ticks).sum();
    let prev_busy: u64 = tasks
        .iter()
        .filter(|t| !t.idle)
        .map(|t| prev_tasks.iter().find(|p| p.0 == t.id).map_or(0, |p| p.1))
        .sum();
    let cpu = (busy.saturating_sub(prev_busy).min(dt) * 1000 / dt) as u32;
    let procs: Vec<(usize, u32)> = tasks.iter().map(|t| (t.id, share(t.id, t.ticks))).collect();
    *g = Some(Prev {
        at_ms: now,
        total,
        per_task: tasks.iter().map(|t| (t.id, t.ticks)).collect(),
        cpu_permille: cpu,
        procs: procs.clone(),
    });
    (cpu, procs)
}

pub fn stats() -> Stats {
    let (cpu, _) = refresh_cpu();
    let (mem_total, mem_free) = {
        let g = crate::mm::frame::FRAMES.lock();
        g.as_ref().map_or((0, 0), |f| (f.total_frames() as u64 * 4096, f.free_frames() as u64 * 4096))
    };
    let (tasks, _) = crate::sched::task_stats();
    let mem_apps: u64 = tasks.iter().filter_map(|t| crate::process::proc_summary(t.id)).map(|p| p.1).sum();
    let (heap, _) = crate::mm::heap::stats();
    Stats {
        uptime_ms: crate::time::monotonic_ns() / 1_000_000,
        mem_total,
        mem_apps,
        mem_kernel: heap,
        mem_free,
        net_rx: crate::net::device::RX_BYTES.load(Ordering::Relaxed),
        net_tx: crate::net::device::TX_BYTES.load(Ordering::Relaxed),
        switches: crate::sched::switches(),
        cpus: crate::smp::cpu_count().max(1) as u32,
        cpu_permille: cpu,
    }
}

pub fn procs() -> Vec<ProcInfo> {
    let (_, shares) = refresh_cpu();
    let (tasks, _) = crate::sched::task_stats();
    tasks
        .iter()
        .filter(|t| !t.idle)
        .map(|t| {
            let (name, memory) = crate::process::proc_summary(t.id).unwrap_or((t.name.into(), 0));
            ProcInfo {
                pid: t.id as u32,
                name,
                state: if t.running { STATE_RUNNING } else { STATE_SLEEPING },
                threads: 1,
                cpu_permille: shares.iter().find(|s| s.0 == t.id).map_or(0, |s| s.1),
                memory,
            }
        })
        .collect()
}
