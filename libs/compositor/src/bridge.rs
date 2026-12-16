//! Protocolo entre o kernel e o compositor de ring 3 (`compd`), em mensagens de dados do IPC.
//!
//! Sempre little-endian; o primeiro byte é o tipo. Os pixels de uma janela não viajam aqui: o kernel
//! manda um objeto de memória compartilhada (`Shared`, pixels `0xAARRGGBB` opacos, `w*h` palavras)
//! **imediatamente antes** da mensagem `Create`, e depois só avisa `Commit` a cada quadro.

use alloc::string::String;
use alloc::vec::Vec;

/// Kernel → compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToComp {
    /// Índices de [`crate::LAUNCHER`] dos apps instalados.
    Init { apps: Vec<u8> },
    /// Novo cliente (um processo de app); `key` o identifica.
    Connect { key: u32, app: String },
    /// Nova janela do cliente `key`; os `count` objetos compartilhados (um por buffer, pixels
    /// `0xAARRGGBB`, `width*height` palavras) vieram antes, em ordem.
    /// `resizable`: o usuário pode redimensionar/maximizar (só apps que tratam o evento `resize`).
    Create { key: u32, window: u32, width: u32, height: u32, title: String, count: u8, resizable: bool },
    /// A janela passou a ter `width`×`height` (o app respondeu ao `Resize` do compositor): troca os
    /// buffers por `count` objetos novos desse tamanho (enviados antes, como em `Create`). Os
    /// buffers antigos são descartados.
    Resize { key: u32, window: u32, width: u32, height: u32, count: u8 },
    /// O conteúdo da janela mudou: está no buffer `buffer`, que passa a ser do compositor até o
    /// `Released` correspondente (o kernel não escreve nele nesse intervalo). `samples` (até 64) pedem ao
    /// compositor que, logo depois de desenhar, confira no framebuffer os pixels `(x, y)` do
    /// conteúdo (`x | y << 16`) contra o que está no objeto compartilhado.
    Commit { key: u32, window: u32, buffer: u8, samples: Vec<u32> },
    /// Troca os buffers da janela por `count` objetos novos (enviados antes, como em `Create`): o
    /// app passou a escrever direto neles (swapchain mapeado). Os buffers antigos são descartados.
    Rebuffer { key: u32, window: u32, count: u8 },
    Destroy { key: u32, window: u32 },
    /// O processo do cliente terminou.
    Disconnect { key: u32 },
    /// Preferências do usuário (tema escuro, fuso em minutos a leste de UTC, relógio de 24 h): o
    /// compositor repinta e atualiza o relógio.
    Settings { dark: bool, tz_minutes: i32, clock_24h: bool },
    /// Encerra o compositor.
    Quit,
}

/// Compositor → kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromComp {
    /// Pronto: tela `width`×`height`.
    Ready { width: u32, height: u32 },
    /// Evento para o app (tipos como `EventKind` do kernel: 2 ponteiro move, 3 botão, 4 solta, 5 fechar).
    Deliver { key: u32, window: u32, kind: u8, code: u32, x: i32, y: i32 },
    /// O compositor deu à janela um tamanho novo de conteúdo (maximizar, restaurar, arrastar a
    /// borda): o kernel avisa o app, que responde com `surface.resize` e um quadro do tamanho novo.
    Resize { key: u32, window: u32, width: u32, height: u32 },
    /// O lançador pediu para iniciar o app.
    Launch { name: String },
    /// O menu pediu para desligar.
    PowerOff,
    /// Estado depois de um quadro: quantas operações de janela (`Create`/`Commit`/`Destroy`/
    /// `Disconnect`) já foram desenhadas, onde está o ponteiro e as janelas de apps (de trás para a
    /// frente). Serve para o kernel conferir o que está na tela e responder consultas de geometria.
    Frame { ops: u32, px: i32, py: i32, wins: Vec<WinGeom> },
    /// Resultado da conferência pedida em `Commit`: pixels que bateram e que divergiram (os que
    /// não dá para ver — janela coberta, canto arredondado, cursor — não contam).
    Verified { key: u32, window: u32, ok: u32, bad: u32 },
    /// O compositor terminou de ler o buffer `buffer` (release): o kernel pode reescrevê-lo.
    Released { key: u32, window: u32, buffer: u8 },
}

/// Uma janela de app como o compositor a vê (retângulos em coordenadas da tela).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinGeom {
    pub key: u32,
    pub window: u32,
    pub mapped: bool,
    pub minimized: bool,
    pub focused: bool,
    /// Moldura (com barra de título): x, y, largura, altura.
    pub frame: [i32; 4],
    /// Área de conteúdo: x, y, largura, altura.
    pub content: [i32; 4],
    pub title: String,
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.u32(v as u32)
    }
    fn str(&mut self, s: &str) -> &mut Self {
        let b = &s.as_bytes()[..s.len().min(255)];
        self.u8(b.len() as u8);
        self.0.extend_from_slice(b);
        self
    }
}

struct R<'a>(&'a [u8]);

impl R<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (&v, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let (b, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_le_bytes(*b))
    }
    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u8()? as usize;
        let b = self.0.get(..n)?;
        self.0 = &self.0[n..];
        String::from_utf8(b.to_vec()).ok()
    }
    fn done(&self) -> bool {
        self.0.is_empty()
    }
}

impl ToComp {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::new());
        match self {
            ToComp::Init { apps } => {
                w.u8(1).u8(apps.len().min(255) as u8);
                w.0.extend_from_slice(&apps[..apps.len().min(255)]);
            }
            ToComp::Connect { key, app } => {
                w.u8(2).u32(*key).str(app);
            }
            ToComp::Create { key, window, width, height, title, count, resizable } => {
                w.u8(3).u32(*key).u32(*window).u32(*width).u32(*height).str(title).u8(*count).u8(u8::from(*resizable));
            }
            ToComp::Resize { key, window, width, height, count } => {
                w.u8(10).u32(*key).u32(*window).u32(*width).u32(*height).u8(*count);
            }
            ToComp::Commit { key, window, buffer, samples } => {
                w.u8(4).u32(*key).u32(*window).u8(*buffer);
                let n = samples.len().min(64);
                w.u8(n as u8);
                for pos in &samples[..n] {
                    w.u32(*pos);
                }
            }
            ToComp::Destroy { key, window } => {
                w.u8(5).u32(*key).u32(*window);
            }
            ToComp::Disconnect { key } => {
                w.u8(6).u32(*key);
            }
            ToComp::Quit => {
                w.u8(7);
            }
            ToComp::Rebuffer { key, window, count } => {
                w.u8(8).u32(*key).u32(*window).u8(*count);
            }
            ToComp::Settings { dark, tz_minutes, clock_24h } => {
                w.u8(9).u8(u8::from(*dark)).u32(*tz_minutes as u32).u8(u8::from(*clock_24h));
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<ToComp> {
        let mut r = R(b);
        let m = match r.u8()? {
            1 => {
                let n = r.u8()? as usize;
                let apps = r.0.get(..n)?.to_vec();
                r.0 = &r.0[n..];
                ToComp::Init { apps }
            }
            2 => ToComp::Connect { key: r.u32()?, app: r.str()? },
            3 => ToComp::Create {
                key: r.u32()?,
                window: r.u32()?,
                width: r.u32()?,
                height: r.u32()?,
                title: r.str()?,
                count: r.u8()?,
                resizable: r.u8()? != 0,
            },
            10 => ToComp::Resize { key: r.u32()?, window: r.u32()?, width: r.u32()?, height: r.u32()?, count: r.u8()? },
            4 => {
                let (key, window, buffer, n) = (r.u32()?, r.u32()?, r.u8()?, r.u8()? as usize);
                let mut samples = Vec::with_capacity(n);
                for _ in 0..n {
                    samples.push(r.u32()?);
                }
                ToComp::Commit { key, window, buffer, samples }
            }
            5 => ToComp::Destroy { key: r.u32()?, window: r.u32()? },
            6 => ToComp::Disconnect { key: r.u32()? },
            7 => ToComp::Quit,
            8 => ToComp::Rebuffer { key: r.u32()?, window: r.u32()?, count: r.u8()? },
            9 => ToComp::Settings { dark: r.u8()? != 0, tz_minutes: r.u32()? as i32, clock_24h: r.u8()? != 0 },
            _ => return None,
        };
        r.done().then_some(m)
    }
}

impl FromComp {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::new());
        match self {
            FromComp::Ready { width, height } => {
                w.u8(1).u32(*width).u32(*height);
            }
            FromComp::Deliver { key, window, kind, code, x, y } => {
                w.u8(2).u32(*key).u32(*window).u8(*kind).u32(*code).u32(*x as u32).u32(*y as u32);
            }
            FromComp::Launch { name } => {
                w.u8(3).str(name);
            }
            FromComp::Resize { key, window, width, height } => {
                w.u8(8).u32(*key).u32(*window).u32(*width).u32(*height);
            }
            FromComp::PowerOff => {
                w.u8(4);
            }
            FromComp::Verified { key, window, ok, bad } => {
                w.u8(6).u32(*key).u32(*window).u32(*ok).u32(*bad);
            }
            FromComp::Released { key, window, buffer } => {
                w.u8(7).u32(*key).u32(*window).u8(*buffer);
            }
            FromComp::Frame { ops, px, py, wins } => {
                w.u8(5).u32(*ops).i32(*px).i32(*py);
                let n = wins.len().min(255);
                w.u8(n as u8);
                for g in &wins[..n] {
                    w.u32(g.key).u32(g.window);
                    w.u8(g.mapped as u8 | (g.minimized as u8) << 1 | (g.focused as u8) << 2);
                    for v in g.frame.iter().chain(&g.content) {
                        w.i32(*v);
                    }
                    w.str(&g.title);
                }
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<FromComp> {
        let mut r = R(b);
        let m = match r.u8()? {
            1 => FromComp::Ready { width: r.u32()?, height: r.u32()? },
            2 => FromComp::Deliver {
                key: r.u32()?,
                window: r.u32()?,
                kind: r.u8()?,
                code: r.u32()?,
                x: r.u32()? as i32,
                y: r.u32()? as i32,
            },
            3 => FromComp::Launch { name: r.str()? },
            8 => FromComp::Resize { key: r.u32()?, window: r.u32()?, width: r.u32()?, height: r.u32()? },
            4 => FromComp::PowerOff,
            7 => FromComp::Released { key: r.u32()?, window: r.u32()?, buffer: r.u8()? },
            6 => FromComp::Verified { key: r.u32()?, window: r.u32()?, ok: r.u32()?, bad: r.u32()? },
            5 => {
                let (ops, px, py) = (r.u32()?, r.i32()?, r.i32()?);
                let n = r.u8()? as usize;
                let mut wins = Vec::with_capacity(n);
                for _ in 0..n {
                    let (key, window, bits) = (r.u32()?, r.u32()?, r.u8()?);
                    let mut rects = [0i32; 8];
                    for v in rects.iter_mut() {
                        *v = r.i32()?;
                    }
                    wins.push(WinGeom {
                        key,
                        window,
                        mapped: bits & 1 != 0,
                        minimized: bits & 2 != 0,
                        focused: bits & 4 != 0,
                        frame: [rects[0], rects[1], rects[2], rects[3]],
                        content: [rects[4], rects[5], rects[6], rects[7]],
                        title: r.str()?,
                    });
                }
                FromComp::Frame { ops, px, py, wins }
            }
            _ => return None,
        };
        r.done().then_some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn round_trip() {
        let to = [
            ToComp::Init { apps: vec![0, 2, 5] },
            ToComp::Connect { key: 7, app: "paint".to_string() },
            ToComp::Create { key: 7, window: 3, width: 200, height: 100, title: "Olá".to_string(), count: 3, resizable: true },
            ToComp::Resize { key: 7, window: 3, width: 640, height: 480, count: 2 },
            ToComp::Commit { key: 7, window: 3, buffer: 2, samples: vec![5 | 9 << 16, 1] },
            ToComp::Rebuffer { key: 7, window: 3, count: 3 },
            ToComp::Settings { dark: false, tz_minutes: -180, clock_24h: true },
            ToComp::Destroy { key: 7, window: 3 },
            ToComp::Disconnect { key: 7 },
            ToComp::Quit,
        ];
        for m in to {
            assert_eq!(ToComp::decode(&m.encode()), Some(m));
        }
        let from = [
            FromComp::Ready { width: 1280, height: 800 },
            FromComp::Deliver { key: 1, window: 2, kind: 3, code: 1, x: -4, y: 99 },
            FromComp::Launch { name: "shell".to_string() },
            FromComp::PowerOff,
            FromComp::Resize { key: 2, window: 1, width: 1270, height: 700 },
            FromComp::Verified { key: 3, window: 1, ok: 12, bad: 0 },
            FromComp::Released { key: 3, window: 1, buffer: 1 },
            FromComp::Frame {
                ops: 9,
                px: -1,
                py: 700,
                wins: vec![WinGeom {
                    key: 4,
                    window: 2,
                    mapped: true,
                    minimized: false,
                    focused: true,
                    frame: [1, 2, 300, 200],
                    content: [3, 40, 296, 160],
                    title: "Pintura".to_string(),
                }],
            },
        ];
        for m in from {
            assert_eq!(FromComp::decode(&m.encode()), Some(m));
        }
    }

    #[test]
    fn malformed_is_rejected() {
        assert_eq!(ToComp::decode(&[]), None);
        assert_eq!(ToComp::decode(&[99]), None);
        assert_eq!(ToComp::decode(&[4, 1, 0]), None); // curto
        assert_eq!(ToComp::decode(&[7, 0]), None); // lixo no fim
        assert_eq!(FromComp::decode(&[3, 5, b'a']), None); // texto cortado
    }
}
