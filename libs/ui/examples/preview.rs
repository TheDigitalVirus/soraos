//! Gera PNGs do desktop (papel de parede, barra, lançador) para conferir o visual.
//! `cargo run --example preview -- /tmp/out`

use sora_ui::kit::shell::{self, AppEntry, Task, Tray};
use sora_ui::kit::{Canvas, Color, Fonts, Icon, Theme};

fn save(path: &str, px: &[u8], w: u32, h: u32) {
    let mut rgb = Vec::with_capacity(px.len() / 4 * 3);
    for p in px.chunks_exact(4) {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&rgb).unwrap();
}

fn apps() -> Vec<AppEntry> {
    let a = |n: &str, i: Icon, c: u32| AppEntry { name: n.into(), icon: i, tint: Color::hex(c) };
    vec![
        a("About", Icon::Info, 0x2fc4ae),
        a("Widgets", Icon::Grid, 0x6c9cf0),
        a("Terminal", Icon::Terminal, 0xf0a44c),
        a("Agent", Icon::Star, 0xf06c8c),
        a("Files", Icon::Folder, 0xa58cf0),
        a("Editor", Icon::Pencil, 0x8fd86c),
        a("Calculator", Icon::Calculator, 0x3fd0b8),
        a("System Monitor", Icon::Cpu, 0x6c9cf0),
        a("Settings", Icon::Gear, 0xf0a44c),
    ]
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "/tmp".into());
    let (w, h) = (1280u32, 800u32);
    let mut fonts = Fonts::new();
    for (name, theme) in [("dark", Theme::dark()), ("light", Theme::light())] {
        let tray = Tray { cpu: 0.9, mem: 0.1, layout: "US".into(), time: "16:29".into(), date: "Thu 3 Dec".into() };
        // 1. Só a barra, sem janelas.
        let mut px = shell::wallpaper(w, h, &theme);
        {
            let mut cv = Canvas::new(&mut px, w, h);
            shell::draw_taskbar(&mut cv, &mut fonts, &theme, &[], &tray, false);
        }
        save(&format!("{out}/{name}-bar.png"), &px, w, h);
        // 2. Barra com janelas + lançador aberto.
        let mut px = shell::wallpaper(w, h, &theme);
        {
            let mut cv = Canvas::new(&mut px, w, h);
            let tasks = vec![
                Task { title: "Settings".into(), icon: Icon::Gear, active: true },
                Task { title: "About SORAOS".into(), icon: Icon::Info, active: false },
            ];
            shell::draw_taskbar(&mut cv, &mut fonts, &theme, &tasks, &tray, true);
            let r = shell::launcher_rect(w as i32, h as i32);
            shell::draw_launcher(&mut cv, &mut fonts, &theme, r, "", &apps(), 0, ("SORAOS", "Azul-noite"));
        }
        save(&format!("{out}/{name}-launcher.png"), &px, w, h);
    }
}
