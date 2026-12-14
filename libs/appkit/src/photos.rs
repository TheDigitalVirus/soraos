//! Fotos: abre BMP, PNG e PPM/PGM da pasta pessoal; ajusta à janela (ou 1:1) e passa para a
//! imagem anterior/próxima da mesma pasta.

use sora_ui::{Align, Canvas, Color, Fonts, Rect, Theme, Weight};


/// Junta `dir` e `name` (caminhos relativos à pasta pessoal; `dir` vazio = raiz dela).
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// Pasta acima (`a/b` → `a`).
fn parent(dir: &str) -> String {
    dir.rsplit_once('/').map_or_else(String::new, |(p, _)| p.to_string())
}

use crate::host::Host;
use crate::image::{self, Image};
use crate::input::{Input, hid};
use crate::{Flow, Window};

const W: i32 = 640;
const H: i32 = 480;
const BAR_H: i32 = 36;

pub fn is_image(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    [".bmp", ".png", ".ppm", ".pgm", ".pbm"].iter().any(|e| l.ends_with(e))
}

pub struct Photos {
    /// Imagens da pasta atual (caminhos completos), em ordem.
    siblings: Vec<String>,
    idx: usize,
    image: Option<Image>,
    /// Imagem já escalada para o quadro atual: (largura, altura, pixels).
    shown: Option<(u32, u32, Vec<u8>)>,
    actual_size: bool,
    error: Option<String>,
    /// Deslocamento (pan) em 1:1.
    pan: (i32, i32),
    drag: Option<(i32, i32)>,
}

impl Default for Photos {
    fn default() -> Self {
        Self::new()
    }
}

impl Photos {
    pub fn new() -> Self {
        Self { siblings: Vec::new(), idx: 0, image: None, shown: None, actual_size: false, error: None, pan: (0, 0), drag: None }
    }

    pub fn current(&self) -> Option<&str> {
        self.siblings.get(self.idx).map(String::as_str)
    }

    pub fn image_size(&self) -> Option<(u32, u32)> {
        self.image.as_ref().map(|i| (i.w, i.h))
    }

    fn view() -> Rect {
        Rect::new(0, 0, W, H - BAR_H)
    }

    fn scan_dir(&mut self, host: &dyn Host, dir: &str) {
        let mut names: Vec<String> = host
            .list(dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| !e.is_dir && is_image(&e.name))
            .map(|e| join(dir, &e.name))
            .collect();
        names.sort();
        self.siblings = names;
    }

    fn open(&mut self, path: &str, host: &dyn Host) {
        self.shown = None;
        self.pan = (0, 0);
        let dir = parent(path);
        if !self.siblings.iter().any(|s| s == path) {
            self.scan_dir(host, &dir);
            if !self.siblings.iter().any(|s| s == path) {
                self.siblings.push(path.to_string());
                self.siblings.sort();
            }
        }
        self.idx = self.siblings.iter().position(|s| s == path).unwrap_or(0);
        match host.read(path).and_then(|b| image::decode(&b)) {
            Ok(img) => {
                host.log(&format!("fotos: {path} {}x{}", img.w, img.h));
                self.image = Some(img);
                self.error = None;
            }
            Err(e) => {
                host.log(&format!("fotos: erro em {path}: {e}"));
                self.image = None;
                self.error = Some(e);
            }
        }
    }

    fn step(&mut self, delta: isize, host: &dyn Host) {
        if self.siblings.len() < 2 {
            return;
        }
        let n = self.siblings.len() as isize;
        let i = (self.idx as isize + delta).rem_euclid(n) as usize;
        let path = self.siblings[i].clone();
        self.open(&path, host);
    }
}

impl Window for Photos {
    fn title(&self) -> String {
        "Fotos".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn start(&mut self, host: &mut dyn Host) {
        let args = host.args();
        match args.first() {
            Some(path) => self.open(path, host),
            None => {
                // Sem argumento: primeira imagem da raiz ou de `fotos/`.
                for dir in ["", "fotos"] {
                    self.scan_dir(host, dir);
                    if let Some(first) = self.siblings.first().cloned() {
                        self.open(&first, host);
                        return;
                    }
                }
                host.log("fotos: nenhuma imagem encontrada");
            }
        }
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::Key { code, ctrl: false, alt: false, .. } => {
                match code {
                    hid::ESC => return Flow::Quit,
                    hid::LEFT | hid::PAGE_UP => self.step(-1, host),
                    hid::RIGHT | hid::PAGE_DOWN | hid::SPACE => self.step(1, host),
                    hid::HOME => {
                        if let Some(p) = self.siblings.first().cloned() {
                            self.open(&p, host);
                        }
                    }
                    hid::END => {
                        if let Some(p) = self.siblings.last().cloned() {
                            self.open(&p, host);
                        }
                    }
                    0x1E => {
                        // 1: tamanho real; 0: ajustar.
                        self.actual_size = true;
                        self.shown = None;
                        self.pan = (0, 0);
                    }
                    0x27 | 0x09 => {
                        self.actual_size = false;
                        self.shown = None;
                    }
                    _ => return Flow::Idle,
                }
                Flow::Redraw
            }
            Input::PointerDown { x, y, button: 1 } if self.actual_size => {
                self.drag = Some((x, y));
                Flow::Idle
            }
            Input::PointerMove { x, y } => {
                if let Some((px, py)) = self.drag {
                    self.pan = (self.pan.0 + x - px, self.pan.1 + y - py);
                    self.drag = Some((x, y));
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            Input::PointerUp { .. } => {
                self.drag = None;
                Flow::Idle
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, _host: &dyn Host) {
        let bg = if t.dark { Color::hex(0x101414) } else { Color::hex(0xe8ecec) };
        cv.fill_rect(cv.bounds(), bg);
        let v = Self::view();
        match (&self.image, &self.error) {
            (Some(img), _) => {
                let (dw, dh) = if self.actual_size {
                    (img.w, img.h)
                } else {
                    // Ajusta sem ampliar além de 4×.
                    let s = (v.w as f32 / img.w as f32).min(v.h as f32 / img.h as f32).min(4.0);
                    (((img.w as f32 * s) as u32).max(1), ((img.h as f32 * s) as u32).max(1))
                };
                if self.shown.as_ref().is_none_or(|s| (s.0, s.1) != (dw, dh)) {
                    self.shown = Some((dw, dh, image::scale(img, dw, dh)));
                }
                let (sw, sh, px) = self.shown.as_ref().expect("acabou de ser criada");
                let (ox, oy) = if self.actual_size {
                    ((v.w - *sw as i32) / 2 + self.pan.0, (v.h - *sh as i32) / 2 + self.pan.1)
                } else {
                    ((v.w - *sw as i32) / 2, (v.h - *sh as i32) / 2)
                };
                let old = cv.set_clip(v);
                for y in 0..*sh as i32 {
                    let dy = oy + y;
                    if dy < v.y || dy >= v.bottom() {
                        continue;
                    }
                    for x in 0..*sw as i32 {
                        let dx = ox + x;
                        if dx < v.x || dx >= v.right() {
                            continue;
                        }
                        let p = &px[(y as usize * *sw as usize + x as usize) * 4..][..4];
                        cv.blend(dx, dy, Color::rgba(p[2], p[1], p[0], p[3]), 255);
                    }
                }
                cv.restore_clip(old);
            }
            (None, Some(e)) => {
                fonts.draw_in(cv, Rect::new(20, v.h / 2 - 30, W - 40, 28), Align::Center, Weight::SemiBold, 17.0, "Não foi possível abrir a imagem", t.danger);
                fonts.draw_in(cv, Rect::new(20, v.h / 2 + 4, W - 40, 24), Align::Center, Weight::Regular, 14.0, e, t.dim);
            }
            (None, None) => {
                fonts.draw_in(cv, Rect::new(20, v.h / 2 - 20, W - 40, 28), Align::Center, Weight::SemiBold, 17.0, "Nenhuma imagem", t.text);
                fonts.draw_in(cv, Rect::new(20, v.h / 2 + 10, W - 40, 24), Align::Center, Weight::Regular, 14.0, "Abra um BMP, PNG ou PPM pelo app Arquivos.", t.dim);
            }
        }
        // Barra de informação.
        let bar = Rect::new(0, H - BAR_H, W, BAR_H);
        cv.fill_rect(bar, t.surface2);
        let name = self.current().unwrap_or("—").to_string();
        let info = match &self.image {
            Some(i) => format!("{}×{}   {}/{}", i.w, i.h, self.idx + 1, self.siblings.len()),
            None => String::new(),
        };
        let name = fonts.fit(Weight::Regular, 13.0, &name, W - 260);
        fonts.draw_in(cv, Rect::new(14, bar.y, W - 260, BAR_H), Align::Left, Weight::Regular, 13.0, &name, t.text);
        fonts.draw_in(cv, Rect::new(W - 240, bar.y, 226, BAR_H), Align::Right, Weight::Regular, 13.0, &info, t.dim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::DirEntry;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Mem {
        files: BTreeMap<String, Vec<u8>>,
        args: Vec<String>,
        logs: std::cell::RefCell<Vec<String>>,
    }
    impl Host for Mem {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn args(&self) -> Vec<String> {
            self.args.clone()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn read(&self, p: &str) -> Result<Vec<u8>, String> {
            self.files.get(p).cloned().ok_or_else(|| format!("não existe: {p}"))
        }
        fn list(&self, p: &str) -> Result<Vec<DirEntry>, String> {
            Ok(self
                .files
                .iter()
                .filter_map(|(k, v)| {
                    let rest = if p.is_empty() { Some(k.as_str()) } else { k.strip_prefix(&format!("{p}/")) }?;
                    (!rest.contains('/')).then(|| DirEntry { name: rest.into(), is_dir: false, size: v.len() as u64 })
                })
                .collect())
        }
    }

    fn ppm(r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut v = b"P6 2 2 255\n".to_vec();
        for _ in 0..4 {
            v.extend([r, g, b]);
        }
        v
    }

    fn key(p: &mut Photos, h: &mut Mem, code: u32) {
        p.event(Input::Key { code, ch: None, shift: false, ctrl: false, alt: false }, h);
    }

    #[test]
    fn opens_arg_and_steps_through_folder() {
        let mut h = Mem::default();
        h.files.insert("fotos/a.ppm".into(), ppm(255, 0, 0));
        h.files.insert("fotos/b.ppm".into(), ppm(0, 255, 0));
        h.files.insert("fotos/c.txt".into(), b"nao e imagem".to_vec());
        h.args = vec!["fotos/a.ppm".into()];
        let mut p = Photos::new();
        p.start(&mut h);
        assert_eq!((p.current(), p.image_size()), (Some("fotos/a.ppm"), Some((2, 2))));
        assert_eq!(h.logs.borrow()[0], "fotos: fotos/a.ppm 2x2");
        key(&mut p, &mut h, hid::RIGHT);
        assert_eq!(p.current(), Some("fotos/b.ppm"));
        key(&mut p, &mut h, hid::RIGHT);
        assert_eq!(p.current(), Some("fotos/a.ppm"), "dá a volta");
        key(&mut p, &mut h, hid::LEFT);
        assert_eq!(p.current(), Some("fotos/b.ppm"));
    }

    #[test]
    fn no_args_finds_images_and_bad_file_reports_error() {
        let mut h = Mem::default();
        let mut p = Photos::new();
        p.start(&mut h);
        assert!(p.current().is_none());
        assert_eq!(h.logs.borrow()[0], "fotos: nenhuma imagem encontrada");
        h.files.insert("x.bmp".into(), b"BM nada".to_vec());
        let mut p = Photos::new();
        p.start(&mut h);
        assert_eq!(p.current(), Some("x.bmp"));
        assert!(p.error.is_some() && p.image.is_none());
        // Desenha o erro sem pânico.
        let (w, hh) = p.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut cv = Canvas::new(&mut px, w, hh);
        p.draw(&mut cv, &mut Fonts::new(), &Theme::dark(), &h);
    }

    #[test]
    fn draw_fits_and_actual_size_pans() {
        let mut h = Mem::default();
        h.files.insert("a.ppm".into(), ppm(255, 0, 0));
        h.args = vec!["a.ppm".into()];
        let mut p = Photos::new();
        p.start(&mut h);
        let (w, hh) = p.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        {
            let mut cv = Canvas::new(&mut px, w, hh);
            p.draw(&mut cv, &mut Fonts::new(), &Theme::dark(), &h);
        }
        // Ajustada: a imagem vermelha (ampliada 4×) fica no meio da área de visão.
        let mid = ((Photos::view().h / 2) as usize * w as usize + (w / 2) as usize) * 4;
        assert_eq!(&px[mid..mid + 3], &[0, 0, 255], "BGR do vermelho no centro");
        // 1:1 e arrastar move a imagem.
        key(&mut p, &mut h, 0x1E);
        p.event(Input::PointerDown { x: 10, y: 10, button: 1 }, &mut h);
        p.event(Input::PointerMove { x: 60, y: 40 }, &mut h);
        p.event(Input::PointerUp { x: 60, y: 40, button: 1 }, &mut h);
        assert_eq!(p.pan, (50, 30));
    }
}
