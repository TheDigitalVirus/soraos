//! `sora-compositor` — a cola do motor de janelas do vibeOS (`sora-wm`) com o SORAOS (G1).
//!
//! Não faz syscalls nem conhece o kernel: recebe entrada, tempo e pixels dos apps e entrega pixels
//! e eventos. Os pixels dos apps chegam por cópia (`commit`), no lugar do `Vmo` compartilhado do
//! vibeOS; as superfícies emprestadas da H1 serão a fonte disso no kernel.
//!
//! Formato dos pixels: `0xAARRGGBB` pré-multiplicado, como o `sora-gfx`.
#![no_std]
extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod bridge;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use sora_gfx::{Canvas, Rect as GRect};
use sora_proto::{Damage, Request, WindowFlags, WindowKind};
pub use sora_proto::Event;
pub use sora_proto::Button;
pub use sora_wm::{AppEntry, ClientId, Config, Engine, HostAction, Icon};
use sora_wm::{ClientMemory, Fonts};

/// Fontes embutidas (Lato e Source Code Pro, OFL, em `assets/fonts`).
pub mod fonts {
    /// Lato Regular.
    pub static UI: &[u8] = include_bytes!("../../../assets/fonts/Lato-Regular.ttf");
    /// Lato Light.
    pub static LIGHT: &[u8] = include_bytes!("../../../assets/fonts/Lato-Light.ttf");
    /// Source Code Pro.
    pub static MONO: &[u8] = include_bytes!("../../../assets/fonts/SourceCodePro-Regular.ttf");
}

/// Memória dos clientes: o último quadro entregue por janela (cópia, não compartilhada).
#[derive(Default)]
struct Buffers {
    /// (cliente, buffer) → pixels.
    map: BTreeMap<(u32, u32), Vec<u32>>,
}

impl ClientMemory for Buffers {
    fn read(&self, client: ClientId, buffer: u32, offset: usize, dst: &mut [u32]) -> bool {
        let Some(px) = self.map.get(&(client.0, buffer)) else { return false };
        match px.get(offset..offset.saturating_add(dst.len())) {
            Some(src) => {
                dst.copy_from_slice(src);
                true
            }
            None => false,
        }
    }
}

/// Apps que o lançador oferece: (nome, ícone, comando). O kernel manda os índices dos instalados.
/// Os primeiros são os da primeira página (a mesma lista do vibeOS que o SORAOS tem); o resto fica
/// atrás do ícone "Other apps" ([`is_primary`]).
pub const LAUNCHER: &[(&str, Icon, &str)] = &[
    ("Terminal", Icon::Terminal, "terminal"),
    ("Arquivos", Icon::Folder, "files"),
    ("Editor", Icon::FileText, "editor"),
    ("Calculadora", Icon::Calculator, "calc"),
    ("Monitor", Icon::Cpu, "monitor"),
    ("Configurações", Icon::Settings, "settings"),
    ("Paint", Icon::Image, "paint"),
    ("Gradiente", Icon::Image, "degrade"),
    ("Cubo 3D", Icon::Cpu, "cube"),
    ("Discos", Icon::Folder, "disks"),
    ("Sistema", Icon::Info, "sysinfo"),
    ("Notas", Icon::FileText, "notes"),
    ("Fotos", Icon::Image, "photos"),
    ("Relógio", Icon::Clock, "clock"),
    ("Instalador", Icon::Folder, "installer"),
];

/// Quantos apps de [`LAUNCHER`] ficam na primeira página.
pub const PRIMARY_APPS: usize = 6;

/// O app de índice `i` de [`LAUNCHER`] está na primeira página do lançador?
pub fn is_primary(i: usize) -> bool {
    i < PRIMARY_APPS
}

/// Entrada do lançador do shell para o app de índice `i` de [`LAUNCHER`].
pub fn launcher_entry(i: usize) -> Option<AppEntry> {
    let (name, icon, command) = LAUNCHER.get(i)?;
    Some(if is_primary(i) { AppEntry::new(name, *icon, command) } else { AppEntry::other(name, *icon, command) })
}

/// Uso HID → código evdev (o motor trata layout, modificadores e atalhos a partir do evdev).
pub fn evdev_from_hid(hid: u32) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
        45, 21, 44,
    ];
    Some(match hid {
        0x04..=0x1D => LETTERS[(hid - 0x04) as usize],
        0x1E..=0x26 => 2 + (hid - 0x1E) as u16, // 1..9
        0x27 => 11,                             // 0
        0x28 => 28,
        0x29 => 1,
        0x2A => 14,
        0x2B => 15,
        0x2C => 57,
        0x2D => 12,
        0x2E => 13,
        0x2F => 26,
        0x30 => 27,
        0x31 => 43,
        0x33 => 39,
        0x34 => 40,
        0x35 => 41,
        0x36 => 51,
        0x37 => 52,
        0x38 => 53,
        0x39 => 58,
        0x3A..=0x43 => 59 + (hid - 0x3A) as u16, // F1..F10
        0x44 => 87,
        0x45 => 88,
        0x49 => 110,
        0x4A => 102,
        0x4B => 104,
        0x4C => 111,
        0x4D => 107,
        0x4E => 109,
        0x4F => 106,
        0x50 => 105,
        0x51 => 108,
        0x52 => 103,
        0xE0 => 29,
        0xE1 => 42,
        0xE2 => 56,
        0xE3 => 125,
        0xE4 => 97,
        0xE5 => 54,
        0xE6 => 100,
        0xE7 => 126,
        _ => return None,
    })
}

/// O compositor: o motor mais a memória dos clientes.
pub struct Compositor {
    /// O motor de janelas (entrada, tempo e renderização passam direto por ele).
    pub engine: Engine,
    mem: Buffers,
    next_buffer: u32,
}

impl Compositor {
    /// Cria o compositor para uma tela `w`×`h`.
    pub fn new(mut cfg: Config, w: i32, h: i32) -> Option<Compositor> {
        cfg.screen = sora_gfx::Size::new(w, h);
        let ui = sora_ui::leak_font(fonts::UI)?;
        let light = sora_ui::leak_font(fonts::LIGHT).unwrap_or(ui);
        let mono = sora_ui::leak_font(fonts::MONO)?;
        let engine = Engine::new(cfg, Fonts { ui, light, mono });
        Some(Compositor { engine, mem: Buffers::default(), next_buffer: 1 })
    }

    /// Conecta um app (já com o `Hello`).
    pub fn connect(&mut self, now: u64, app: &str) -> Option<ClientId> {
        let id = self.engine.client_connected()?;
        let hello = Request::Hello { version: sora_proto::VERSION, app_name: String::from(app), icon: 0 };
        self.engine.client_request(now, id, hello, &self.mem);
        Some(id)
    }

    /// Cria uma janela (`w`×`h` é o tamanho do **conteúdo**; a moldura é do compositor).
    pub fn create_window(&mut self, now: u64, client: ClientId, window: u32, title: &str, w: u32, h: u32) {
        self.create_window_with(now, client, window, title, w, h, true);
    }

    /// Como [`Compositor::create_window`]; `resizable = false` tira o botão de maximizar e as bordas
    /// de arrastar (o app tem tamanho fixo).
    #[allow(clippy::too_many_arguments)]
    pub fn create_window_with(&mut self, now: u64, client: ClientId, window: u32, title: &str, w: u32, h: u32, resizable: bool) {
        let req = Request::CreateWindow {
            window,
            kind: WindowKind::Normal,
            parent: 0,
            flags: if resizable { WindowFlags::RESIZABLE } else { WindowFlags::NONE },
            title: String::from(title),
            width: w,
            height: h,
            min_width: 0,
            min_height: 0,
            max_width: 0,
            max_height: 0,
        };
        self.engine.client_request(now, client, req, &self.mem);
    }

    /// Destrói uma janela.
    pub fn destroy_window(&mut self, now: u64, client: ClientId, window: u32) {
        self.engine.client_request(now, client, Request::DestroyWindow { window }, &self.mem);
    }

    /// Entrega um quadro inteiro (`w`×`h`, `pixels.len() == w*h`) da janela e o apresenta.
    pub fn commit(&mut self, now: u64, client: ClientId, window: u32, w: u32, h: u32, pixels: &[u32]) -> bool {
        if pixels.len() != (w as usize) * (h as usize) {
            return false;
        }
        let buffer = self.next_buffer;
        self.next_buffer = self.next_buffer.wrapping_add(1).max(1);
        self.mem.map.insert((client.0, buffer), pixels.to_vec());
        let attach = Request::AttachBuffer { window, buffer, width: w, height: h, stride: w };
        self.engine.client_request(now, client, attach, &self.mem);
        let damage = Damage::from_rect(sora_proto::Rect::new(0, 0, w as i32, h as i32));
        self.engine.client_request(now, client, Request::Commit { window, damage }, &self.mem);
        // O motor já copiou o que precisava: solta os buffers que não usa mais.
        while let Some(a) = self.engine.next_action() {
            if let HostAction::ReleaseBuffer { client, buffer } = a {
                self.mem.map.remove(&(client.0, buffer));
            }
        }
        true
    }

    /// Eventos para os apps, na ordem.
    pub fn drain_events(&mut self) -> Vec<(ClientId, Event)> {
        let mut v = Vec::new();
        while let Some(e) = self.engine.next_event() {
            v.push(e);
        }
        v
    }

    /// Desenha o que mudou em `px` (`w`×`h`) e devolve os retângulos alterados.
    pub fn render(&mut self, now: u64, px: &mut [u32], w: i32, h: i32) -> Vec<GRect> {
        let Some(mut canvas) = Canvas::new(px, w, h, w as usize) else { return Vec::new() };
        self.engine.render(now, &mut canvas).rects().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp() -> Compositor {
        Compositor::new(Config { dark: true, ..Config::default() }, 800, 600).expect("fontes")
    }

    #[test]
    fn window_gets_configure_and_appears_after_first_commit() {
        let mut c = comp();
        let a = c.connect(0, "Terminal").unwrap();
        c.create_window(0, a, 1, "Terminal", 300, 200);
        let ev = c.drain_events();
        assert!(ev.iter().any(|(id, e)| *id == a && matches!(e, Event::Configure { window: 1, width: 300, height: 200, .. })));
        assert!(c.commit(0, a, 1, 300, 200, &[0xff112233; 300 * 200]));
        assert_eq!(c.engine.windows().len(), 1);
        assert_eq!(c.engine.windows()[0].title, "Terminal");
    }

    #[test]
    fn rejects_a_frame_of_the_wrong_size_and_unknown_windows() {
        let mut c = comp();
        let a = c.connect(0, "x").unwrap();
        c.create_window(0, a, 1, "x", 10, 10);
        assert!(!c.commit(0, a, 1, 10, 10, &[0; 99]));
        // janela que não existe: o motor responde com erro de protocolo, não entra em pânico
        assert!(c.commit(0, a, 7, 4, 4, &[0; 16]));
        let errors = c.drain_events().into_iter().filter(|(_, e)| matches!(e, Event::Error { .. })).count();
        assert!(errors >= 1);
    }

    #[test]
    fn render_draws_wallpaper_and_frame() {
        let mut c = comp();
        let a = c.connect(0, "x").unwrap();
        c.create_window(0, a, 1, "x", 200, 100);
        c.commit(0, a, 1, 200, 100, &[0xffff0000; 200 * 100]);
        let mut px = std::vec![0u32; 800 * 600];
        // A janela abre com uma animação: deixa passar um segundo.
        let mut r = Vec::new();
        for t in 1..=20u64 {
            c.engine.tick(t * 50);
            r.extend(c.render(t * 50, &mut px, 800, 600));
        }
        assert!(!r.is_empty());
        assert!(px.iter().any(|&p| p == 0xffff0000), "o conteúdo do app aparece");
        assert!(px.iter().filter(|&&p| p != 0).count() > 800 * 500, "papel de parede cobre a tela");
    }
}
