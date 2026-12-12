//! `sora:app/sysinfo` na Linux Edition (ADR-026): árvore do sistema virtual com a pasta pessoal
//! real em `/data/home`, volumes por `statvfs` e estatísticas lidas de `/proc`.
//!
//! Árvore: `/` (`bin`, `data`, `etc`), `/bin` = apps instalados (`apps_dirs`), `/etc` vazio,
//! `/data` = só `home`, `/data/home/...` = a pasta pessoal de verdade (única parte gravável).

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use sora_host_common::Capability;
use sora_host_common::fs as rules;
use sora_host_common::sysinfo::{HOME, in_home, normalize};

use crate::AppState;
use crate::sora::app::sysinfo as wit;

const IFACE: &str = "sora:app/sysinfo";

fn entry(name: &str, is_dir: bool, size: u64, mtime: u64) -> wit::Entry {
    wit::Entry { name: name.into(), is_dir, size, mtime }
}

fn secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

impl AppState {
    /// Caminho real de um caminho `/data/home/...` (validado pelas regras do `fs`).
    fn home_real(&self, norm: &str) -> Result<PathBuf, String> {
        let rel = norm.strip_prefix(HOME).unwrap_or("");
        let parts = rules::parse(rel).map_err(|e| e.to_string())?;
        let mut p = self.ctx.home.clone();
        p.extend(parts);
        Ok(p)
    }
}

fn dir_list(dir: &Path, only_valid: bool) -> Result<Vec<wit::Entry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|_| format!("não existe: {}", dir.display()))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if only_valid && !rules::valid_name(&name) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        out.push(entry(&name, meta.is_dir(), if meta.is_dir() { 0 } else { meta.len() }, secs(&meta)));
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn statvfs(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` é uma string C válida e `st` é uma estrutura de saída que o `statvfs` preenche.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: ponteiros válidos acima; o resultado só é lido se a chamada devolver 0.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let bs = st.f_frsize as u64;
    Some((st.f_blocks as u64 * bs, st.f_bavail as u64 * bs))
}

fn proc_u64(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|r| r.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0)
}

impl wit::Host for AppState {
    fn list(&mut self, path: String) -> wasmtime::Result<Result<Vec<wit::Entry>, String>> {
        self.require(Capability::Sysinfo, IFACE)?;
        let Some(p) = normalize(&path) else {
            return Ok(Err(format!("caminho inválido: {path}")));
        };
        Ok(match p.as_str() {
            "/" => Ok(vec![entry("bin", true, 0, 0), entry("data", true, 0, 0), entry("etc", true, 0, 0)]),
            "/etc" => Ok(Vec::new()),
            "/data" => Ok(vec![entry("home", true, 0, 0)]),
            "/bin" => {
                let mut names = std::collections::BTreeSet::new();
                for dir in &self.ctx.apps_dirs {
                    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                        if e.path().join("app.toml").is_file() {
                            names.insert(e.file_name().to_string_lossy().into_owned());
                        }
                    }
                }
                Ok(names.into_iter().map(|n| entry(&n, false, 0, 0)).collect())
            }
            _ if in_home(&p) => self.home_real(&p).and_then(|d| dir_list(&d, true)),
            _ => Err(format!("não existe: {p}")),
        })
    }

    fn volume_info(&mut self, path: String) -> wasmtime::Result<Result<wit::Volume, String>> {
        self.require(Capability::Sysinfo, IFACE)?;
        let Some(p) = normalize(&path) else {
            return Ok(Err(format!("caminho inválido: {path}")));
        };
        Ok(if p == "/data" || in_home(&p) {
            let (total, free) = statvfs(&self.ctx.home).unwrap_or((0, 0));
            Ok(wit::Volume { total, free, read_only: false })
        } else if p == "/" || p == "/bin" || p == "/etc" {
            let total = self
                .ctx
                .apps_dirs
                .iter()
                .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum();
            Ok(wit::Volume { total, free: 0, read_only: true })
        } else {
            Err(format!("não existe: {p}"))
        })
    }

    fn rename(&mut self, source: String, target: String) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Sysinfo, IFACE)?;
        let (Some(f), Some(t)) = (normalize(&source), normalize(&target)) else {
            return Ok(Err("caminho inválido".into()));
        };
        if !in_home(&f) || !in_home(&t) || f == HOME || t == HOME {
            return Ok(Err("só a pasta pessoal pode ser alterada".into()));
        }
        Ok((|| {
            let (src, dst) = (self.home_real(&f)?, self.home_real(&t)?);
            if !src.exists() {
                return Err(format!("não existe: {f}"));
            }
            if dst.exists() {
                return Err(format!("já existe: {t}"));
            }
            std::fs::rename(&src, &dst).map_err(|e| format!("erro de E/S: {e}"))
        })())
    }

    fn snapshot(&mut self) -> wasmtime::Result<wit::Stats> {
        self.require(Capability::Sysinfo, IFACE)?;
        let uptime = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| t.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()))
            .unwrap_or(0.0);
        let mem = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let total = proc_u64(&mem, "MemTotal:") << 10;
        let avail = proc_u64(&mem, "MemAvailable:") << 10;
        let net = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
        let (mut rx, mut tx) = (0u64, 0u64);
        for l in net.lines().skip(2) {
            let Some((_, v)) = l.split_once(':') else { continue };
            let f: Vec<u64> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if f.len() >= 9 {
                rx += f[0];
                tx += f[8];
            }
        }
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        Ok(wit::Stats {
            uptime_ms: (uptime * 1000.0) as u64,
            mem_total: total,
            mem_apps: total.saturating_sub(avail),
            mem_kernel: 0,
            mem_free: avail,
            net_rx: rx,
            net_tx: tx,
            switches: proc_u64(&stat, "ctxt"),
            cpus: std::thread::available_parallelism().map_or(1, |n| n.get() as u32),
            cpu_permille: 0,
        })
    }

    fn procs(&mut self) -> wasmtime::Result<Vec<wit::ProcInfo>> {
        self.require(Capability::Sysinfo, IFACE)?;
        let mut out = Vec::new();
        for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
            // `pid (nome) estado ...`: o nome pode ter espaços e parênteses; corta no último `)`.
            let (Some(a), Some(b)) = (stat.find('('), stat.rfind(')')) else { continue };
            let rest: Vec<&str> = stat[b + 1..].split_whitespace().collect();
            let state = u8::from(rest.first() != Some(&"R"));
            let threads = rest.get(17).and_then(|s| s.parse().ok()).unwrap_or(1);
            let rss_pages: u64 = rest.get(21).and_then(|s| s.parse().ok()).unwrap_or(0);
            out.push(wit::ProcInfo {
                name: stat[a + 1..b].to_string(),
                pid,
                state,
                threads,
                cpu_permille: 0,
                memory: rss_pages * 4096,
            });
        }
        out.sort_by_key(|p| p.pid);
        Ok(out)
    }
}
