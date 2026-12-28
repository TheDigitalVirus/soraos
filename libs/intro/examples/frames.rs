//! The boot animation as raw video (BGRA) on the standard output, the kernel's part first:
//! `cargo run -p sora-intro --release --example frames 1920 1080 60 1.0 | ffmpeg -f rawvideo
//! -pix_fmt bgra -s 1920x1080 -r 60 -i - boot.mp4` (width, height, frames per second, seconds
//! until the compositor takes over).

use std::io::Write;

use sora_gfx::{Color, Font, Rect, Surface};
use sora_intro::{Fonts, Intro, LENGTH};
use sora_splash::Splash;

struct Screen(Surface<'static>);

impl sora_splash::Surface for Screen {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: u32) {
        let r = Rect::new(x as i32, y as i32, w as i32, h as i32);
        self.0.canvas().fill_rect(r, Color::hex(c));
    }
}

fn main() {
    let args: Vec<f32> = std::env::args()
        .skip(1)
        .map(|a| a.parse().expect("WIDTH HEIGHT FPS SECONDS"))
        .collect();
    let [w, h, fps, takeover] = args[..] else {
        panic!("WIDTH HEIGHT FPS SECONDS");
    };
    let font = |name: &str| {
        let path = format!("{}/../../assets/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
        Font::from_vec(std::fs::read(path).unwrap()).unwrap()
    };
    let (sans, mono) = (font("Lato-Regular.ttf"), font("SourceCodePro-Regular.ttf"));
    let fonts = Fonts {
        sans: &sans,
        mono: &mono,
    };
    let mut screen = Screen(Surface::new(w as i32, h as i32));
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let mut show = |s: &Screen| {
        for p in s.0.pixels() {
            out.write_all(&p.to_le_bytes()).unwrap();
        }
    };
    let mut splash = Splash::new(w as u32, h as u32).expect("screen size");
    splash.paint(&mut screen);
    for i in 0..(takeover * fps) as u32 {
        let ms = (i as f32 * 1000.0 / fps) as u64;
        splash.frame(&mut screen, i, sora_splash::angle(ms));
        show(&screen);
    }
    let mut intro = Intro::new(w as i32, h as i32, (takeover * 1000.0) as u64).unwrap();
    intro.paint(&mut screen.0.canvas());
    let mut took = Vec::new();
    for i in 0..=(LENGTH * fps) as u32 {
        let at = std::time::Instant::now();
        intro.frame(&mut screen.0.canvas(), fonts, i as f32 / fps);
        took.push(at.elapsed().as_micros());
        show(&screen);
    }
    took.sort();
    eprintln!(
        "a frame takes {} us, the slowest {} us",
        took[took.len() / 2],
        took[took.len() - 1]
    );
}
