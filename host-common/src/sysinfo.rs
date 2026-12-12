//! Tipos e fio de `sora:app/sysinfo` (ADR-026): navegar a árvore do sistema (somente leitura,
//! menos a pasta pessoal), volumes, e estatísticas de CPU/memória/rede/processos.
//!
//! O fio (kernel ↔ runtime ring 3) é binário little-endian, sem alinhamento:
//! texto = `u16 tamanho + UTF-8`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Entrada de listagem da árvore do sistema.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Segundos desde 1970; 0 = desconhecido.
    pub mtime: u64,
}

/// Uso de um volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Volume {
    pub total: u64,
    pub free: u64,
    pub read_only: bool,
}

/// Estado de um processo.
pub const STATE_RUNNING: u8 = 0;
pub const STATE_SLEEPING: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub state: u8,
    pub threads: u32,
    /// CPU usada na última janela, em décimos de por cento (0..=1000 por CPU).
    pub cpu_permille: u32,
    pub memory: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    pub uptime_ms: u64,
    pub mem_total: u64,
    pub mem_apps: u64,
    pub mem_kernel: u64,
    pub mem_free: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub switches: u64,
    pub cpus: u32,
    pub cpu_permille: u32,
}

/// Normaliza um caminho da árvore: sempre absoluto, sem `.`/`..`/barras duplas. `None` se escapar.
pub fn normalize(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            p => out.push(p),
        }
    }
    Some(alloc::format!("/{}", out.join("/")))
}

/// Pasta pessoal na árvore do sistema (a única parte gravável).
pub const HOME: &str = "/data/home";

/// `true` se `path` (normalizado) está dentro da pasta pessoal (ou é ela).
pub fn in_home(path: &str) -> bool {
    path == HOME || path.strip_prefix(HOME).is_some_and(|r| r.starts_with('/'))
}

fn put_text(out: &mut Vec<u8>, s: &str) {
    let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(b.len() as u16).to_le_bytes());
    out.extend_from_slice(b);
}

struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn text(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        Some(core::str::from_utf8(self.take(n)?).ok()?.to_string())
    }
}

pub fn encode_entries(v: &[VEntry]) -> Vec<u8> {
    let mut o = Vec::new();
    for e in v {
        o.push(u8::from(e.is_dir));
        o.extend_from_slice(&e.size.to_le_bytes());
        o.extend_from_slice(&e.mtime.to_le_bytes());
        put_text(&mut o, &e.name);
    }
    o
}

pub fn decode_entries(b: &[u8]) -> Option<Vec<VEntry>> {
    let mut r = Rd(b);
    let mut v = Vec::new();
    while !r.0.is_empty() {
        let is_dir = r.u8()? != 0;
        let size = r.u64()?;
        let mtime = r.u64()?;
        v.push(VEntry { name: r.text()?, is_dir, size, mtime });
    }
    Some(v)
}

pub fn encode_volume(v: &Volume) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend_from_slice(&v.total.to_le_bytes());
    o.extend_from_slice(&v.free.to_le_bytes());
    o.push(u8::from(v.read_only));
    o
}

pub fn decode_volume(b: &[u8]) -> Option<Volume> {
    let mut r = Rd(b);
    Some(Volume { total: r.u64()?, free: r.u64()?, read_only: r.u8()? != 0 })
}

pub fn encode_procs(v: &[ProcInfo]) -> Vec<u8> {
    let mut o = Vec::new();
    for p in v {
        o.extend_from_slice(&p.pid.to_le_bytes());
        o.push(p.state);
        o.extend_from_slice(&p.threads.to_le_bytes());
        o.extend_from_slice(&p.cpu_permille.to_le_bytes());
        o.extend_from_slice(&p.memory.to_le_bytes());
        put_text(&mut o, &p.name);
    }
    o
}

pub fn decode_procs(b: &[u8]) -> Option<Vec<ProcInfo>> {
    let mut r = Rd(b);
    let mut v = Vec::new();
    while !r.0.is_empty() {
        let pid = r.u32()?;
        let state = r.u8()?;
        let threads = r.u32()?;
        let cpu_permille = r.u32()?;
        let memory = r.u64()?;
        v.push(ProcInfo { pid, state, threads, cpu_permille, memory, name: r.text()? });
    }
    Some(v)
}

pub fn encode_stats(s: &Stats) -> Vec<u8> {
    let mut o = Vec::new();
    for v in [s.uptime_ms, s.mem_total, s.mem_apps, s.mem_kernel, s.mem_free, s.net_rx, s.net_tx, s.switches] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.extend_from_slice(&s.cpus.to_le_bytes());
    o.extend_from_slice(&s.cpu_permille.to_le_bytes());
    o
}

pub fn decode_stats(b: &[u8]) -> Option<Stats> {
    let mut r = Rd(b);
    Some(Stats {
        uptime_ms: r.u64()?,
        mem_total: r.u64()?,
        mem_apps: r.u64()?,
        mem_kernel: r.u64()?,
        mem_free: r.u64()?,
        net_rx: r.u64()?,
        net_tx: r.u64()?,
        switches: r.u64()?,
        cpus: r.u32()?,
        cpu_permille: r.u32()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(normalize("/a//b/./c/../d").unwrap(), "/a/b/d");
        assert_eq!(normalize("").unwrap(), "/");
        assert!(normalize("/../x").is_none());
        assert!(in_home("/data/home") && in_home("/data/home/a") && !in_home("/data/homer") && !in_home("/data"));
    }

    #[test]
    fn wire_roundtrip() {
        let e = alloc::vec![
            VEntry { name: "Relatório.txt".into(), is_dir: false, size: 7, mtime: 1_700_000_000 },
            VEntry { name: "Documents".into(), is_dir: true, size: 0, mtime: 0 },
        ];
        assert_eq!(decode_entries(&encode_entries(&e)).unwrap(), e);
        let p = alloc::vec![ProcInfo { pid: 7, name: "init".into(), state: 1, threads: 2, cpu_permille: 55, memory: 1 << 20 }];
        assert_eq!(decode_procs(&encode_procs(&p)).unwrap(), p);
        let v = Volume { total: 10, free: 4, read_only: true };
        assert_eq!(decode_volume(&encode_volume(&v)).unwrap(), v);
        let s = Stats { uptime_ms: 9, mem_total: 8, mem_apps: 7, mem_kernel: 6, mem_free: 5, net_rx: 4, net_tx: 3, switches: 2, cpus: 1, cpu_permille: 321 };
        assert_eq!(decode_stats(&encode_stats(&s)).unwrap(), s);
        assert!(decode_entries(&[1, 2, 3]).is_none());
    }
}
