//! Gera `/tmp/comp/*.png`: janelas com a moldura do vibeOS sobre o papel de parede.
use sora_compositor::{AppEntry, Compositor, Config, Icon};

fn save(name: &str, px: &[u32], w: u32, h: u32) {
    let mut rgba = Vec::with_capacity(px.len() * 4);
    for &p in px {
        rgba.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, 255]);
    }
    std::fs::create_dir_all("/tmp/comp").unwrap();
    let f = std::fs::File::create(format!("/tmp/comp/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(f, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&rgba).unwrap();
}

fn content(w: u32, h: u32, c: u32) -> Vec<u32> {
    let mut v = vec![c; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if (x / 32 + y / 32) % 2 == 0 {
                v[(y * w + x) as usize] = c.wrapping_add(0x00101010);
            }
        }
    }
    v
}

fn main() {
    let (w, h) = (1280, 800);
    let cfg = Config {
        dark: true,
        apps: vec![AppEntry::new("Terminal", Icon::Terminal, "shell"), AppEntry::new("Editor", Icon::Edit, "edit")],
        ..Config::default()
    };
    let mut c = Compositor::new(cfg, w, h).expect("fontes");
    let mut now = 0u64;
    let a = c.connect(now, "Terminal").unwrap();
    let b = c.connect(now, "Editor").unwrap();
    c.create_window(now, a, 1, "Terminal", 520, 320);
    c.create_window(now, b, 1, "Editor", 480, 300);
    for (cl, ev) in c.drain_events() {
        eprintln!("evento p/ cliente {}: {:?}", cl.0, ev);
    }
    c.commit(now, a, 1, 520, 320, &content(520, 320, 0xff1e2524));
    c.commit(now, b, 1, 480, 300, &content(480, 300, 0xff2a3a4a));
    let mut px = vec![0u32; (w * h) as usize];
    for _ in 0..6 {
        now += 100;
        c.engine.tick(now);
        let r = c.render(now, &mut px, w, h);
        eprintln!("quadro: {} retângulos", r.len());
        c.drain_events();
    }
    save("dark", &px, w as u32, h as u32);
}
