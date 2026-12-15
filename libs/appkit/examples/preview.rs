//! Gera quadros dos apps em `target/preview/*.raw` (RGBA) para conferir o visual:
//! `cargo run --example preview`.

use sora_appkit::host::{ProcInfo, Stats, VEntry, Volume};
use sora_appkit::{Canvas, Fonts, Host, Theme, Window};

struct H;
impl Host for H {
    fn wall_secs(&self) -> u64 {
        1_765_540_000
    }
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn vfs_list(&self, p: &str) -> Result<Vec<VEntry>, String> {
        let e = |n: &str, d: bool, s: u64, m: u64| VEntry { name: n.into(), is_dir: d, size: s, mtime: m };
        Ok(match p {
            "/data/home" => vec![
                e("Documents", true, 0, 0),
                e("Downloads", true, 0, 0),
                e("Pictures", true, 0, 0),
                e("Relatório final.txt", false, 4200, 1_765_530_000),
                e("notas.txt", false, 420 * 1024, 1_765_000_000),
            ],
            "/bin" => vec![e("calc", false, 420 * 1024, 0), e("files", false, 380 * 1024, 0)],
            _ => vec![],
        })
    }
    fn vfs_volume(&self, p: &str) -> Result<Volume, String> {
        Ok(Volume { total: 256 << 20, free: 256 << 20, read_only: !p.starts_with("/data") })
    }
    fn sys_stats(&self) -> Stats {
        Stats { uptime_ms: 3_725_000, mem_total: 497 << 20, mem_apps: 10 << 20, mem_kernel: 8 << 20, mem_free: 479 << 20, cpus: 1, cpu_permille: 130, switches: 41_000, ..Stats::default() }
    }
    fn sys_procs(&self) -> Vec<ProcInfo> {
        (1..8).map(|i| ProcInfo { pid: i, name: format!("proc{i}"), state: (i % 2) as u8, threads: 1, cpu_permille: 10 * i, memory: (i as u64) << 20 }).collect()
    }
}

fn dump<W: Window>(name: &str, mut w: W, dark: bool) {
    let mut h = H;
    w.start(&mut h);
    for _ in 0..30 {
        w.tick(&mut h);
    }
    let (wd, ht) = w.size();
    let mut px = vec![0u8; (wd * ht * 4) as usize];
    let theme = if dark { Theme::dark() } else { Theme::light() };
    w.draw(&mut Canvas::new(&mut px, wd, ht), &mut Fonts::new(), &theme, &h);
    std::fs::create_dir_all("target/preview").unwrap();
    std::fs::write(format!("target/preview/{name}-{wd}x{ht}.raw"), px).unwrap();
}

fn main() {
    dump("files", sora_appkit::files::Files::new(), true);
    let mut e = sora_appkit::editor::Editor::new();
    e.set_text("Olá, SORAOS!\n\nUm editor de texto com números de linha,\nquebra de linha e zoom.\n");
    dump("editor", e, true);
    dump("monitor", sora_appkit::monitor::Monitor::new(), true);
    dump("gradient", sora_appkit::gradient::Gradient::new(), false);
    // Instalador (I5g): a primeira tela com um endereço digitado.
    let mut i = sora_appkit::installer::Installer::new();
    let mut h = H;
    for c in "https://soraos.exemplo.org/os".chars() {
        i.event(sora_appkit::Input::Key { code: 0, ch: Some(c), shift: false, ctrl: false, alt: false }, &mut h);
    }
    dump("installer", i, true);
}
