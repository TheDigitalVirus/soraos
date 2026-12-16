//! Peças do desktop: papel de parede, barra de tarefas e lançador de aplicativos.
//!
//! Funções puras de desenho: recebem o estado e devolvem as áreas clicáveis (`Hit`), que o app
//! `desktop` usa para tratar o mouse. O mesmo código roda nos testes nativos (`examples/preview`).

use crate::kit::{Align, Canvas, Color, Fonts, Icon, Rect, Theme, Weight};

/// Altura da barra e margem até a borda da tela.
pub const BAR_H: i32 = 48;
pub const BAR_MARGIN: i32 = 8;

/// Alvo de um clique.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Botão do lançador (grade).
    Launcher,
    /// Botão da janela `n` na barra.
    Task(usize),
    Power,
    /// Aplicativo `n` do lançador.
    App(usize),
    Search,
}

/// Uma janela aberta, como aparece na barra.
pub struct Task {
    pub title: String,
    pub icon: Icon,
    pub active: bool,
}

/// Bandeja: carga, teclado, hora.
pub struct Tray {
    /// Uso da CPU e da memória (0.0 a 1.0); negativo esconde os medidores.
    pub cpu: f32,
    pub mem: f32,
    pub layout: String,
    pub time: String,
    pub date: String,
}

/// Aplicativo do lançador.
pub struct AppEntry {
    pub name: String,
    pub icon: Icon,
    /// Cor do ícone (o fundo do quadrado é essa cor bem escura).
    pub tint: Color,
}

/// Papel de parede (BGRA8, `w * h * 4`): degradê do tema com um brilho no canto superior direito,
/// anéis de órbita ao redor de um planeta e um satélite (o mesmo motivo da animação de boot).
pub fn wallpaper(w: u32, h: u32, theme: &Theme) -> Vec<u8> {
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let mut cv = Canvas::new(&mut px, w, h);
    let (w, h) = (w as i32, h as i32);
    // Degradê vertical com um brilho que cresce para a direita, no alto da tela.
    for y in 0..h {
        let ty = y as f32 / h as f32;
        let base = theme.wall_top.mix(theme.wall_bottom, ty);
        for x in 0..w {
            let u = (x as f32 / w as f32).powf(1.5) * (1.0 - ty).powf(0.7) * 0.7;
            cv.blend(x, y, base.mix(theme.wall_glow, u), 255);
        }
    }
    // Estrelas (só no escuro): pontos fixos, de uma sequência pseudoaleatória determinística.
    if theme.dark {
        let mut seed = 0x9e37_79b9u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..(w * h / 9000).max(20) {
            let (x, y) = ((next() % w as u32) as i32, (next() % (h as u32 * 3 / 4)) as i32);
            let a = 40 + (next() % 90) as u8;
            cv.blend(x, y, theme.text, a);
        }
    }
    // Planeta com anéis de órbita (elipses inclinadas pelo achatamento) e um satélite.
    let (cx, cy) = (w as f32 * 0.76, h as f32 * 0.34);
    let unit = (h.min(w) as f32) * 0.16;
    for (i, (rx, flat, alpha)) in [(1.0f32, 0.34f32, 70u8), (1.7, 0.34, 46), (2.5, 0.34, 28)].into_iter().enumerate() {
        let r = unit * rx;
        let steps = (r * 6.0) as i32;
        for k in 0..steps {
            let a = k as f32 / steps as f32 * std::f32::consts::TAU;
            // Anéis levemente inclinados.
            let (sx, sy) = (a.cos() * r, a.sin() * r * flat);
            let tilt = -0.28f32;
            let x = cx + sx * tilt.cos() - sy * tilt.sin();
            let y = cy + sx * tilt.sin() + sy * tilt.cos();
            cv.fill_rect(Rect::new(x as i32, y as i32, 2, 2), theme.orbit.alpha(alpha));
        }
        if i == 0 {
            // Satélite no primeiro anel.
            let a = 0.9f32;
            let (sx, sy) = (a.cos() * r, a.sin() * r * flat);
            let tilt = -0.28f32;
            let x = cx + sx * tilt.cos() - sy * tilt.sin();
            let y = cy + sx * tilt.sin() + sy * tilt.cos();
            cv.fill_circle(x, y, (unit * 0.07).max(3.0), theme.text);
        }
    }
    cv.fill_circle(cx, cy, unit * 0.34, theme.accent.alpha(46));
    cv.fill_circle(cx, cy, unit * 0.26, theme.accent_bg.mix(theme.accent, 0.35));
    px
}

fn bar_rect(w: i32, h: i32) -> Rect {
    Rect::new(BAR_MARGIN, h - BAR_H - BAR_MARGIN, w - 2 * BAR_MARGIN, BAR_H)
}

/// Retângulo da barra de tarefas para uma tela `w`x`h`.
pub fn taskbar_rect(w: i32, h: i32) -> Rect {
    bar_rect(w, h)
}

fn load_color(t: &Theme, v: f32) -> Color {
    if v < 0.6 {
        t.accent
    } else if v < 0.85 {
        t.warn
    } else {
        t.danger
    }
}

fn meter(cv: &mut Canvas, t: &Theme, x: i32, y: i32, icon: Icon, v: f32) {
    icon.draw(cv, x, y + 1, 16, 1.8, t.dim);
    let track = Rect::new(x + 19, y - 1, 4, 20);
    cv.fill_rrect(track, 2, t.surface3);
    let fh = ((track.h as f32 * v.clamp(0.0, 1.0)).round() as i32).max(2);
    cv.fill_rrect(Rect::new(track.x, track.bottom() - fh, 4, fh), 2, load_color(t, v));
}

/// Desenha a barra de tarefas; devolve as áreas clicáveis.
pub fn draw_taskbar(
    cv: &mut Canvas,
    fonts: &mut Fonts,
    t: &Theme,
    tasks: &[Task],
    tray: &Tray,
    launcher_open: bool,
) -> Vec<(Rect, Hit)> {
    let mut hits = Vec::new();
    let bar = bar_rect(cv.width(), cv.height());
    cv.shadow(bar, 14, 10, 3, Color::rgba(0, 0, 0, 150));
    cv.fill_rrect(bar, 14, t.bar_border);
    cv.fill_rrect(bar.inset(1), 13, t.bar);

    // Botão do lançador.
    let lb = Rect::new(bar.x + 6, bar.y + 5, 42, 38);
    if launcher_open {
        cv.fill_rrect(lb, 10, t.accent_bg);
    }
    Icon::Grid.draw(cv, lb.x + 11, lb.y + 8, 20, 1.8, t.accent);
    hits.push((lb, Hit::Launcher));
    cv.fill_rect(Rect::new(lb.right() + 7, bar.y + 12, 1, bar.h - 24), t.border);

    // Janelas.
    let mut x = lb.right() + 15;
    let tray_w = 292;
    let max_x = bar.right() - tray_w;
    for (i, task) in tasks.iter().enumerate() {
        let title = fonts.fit(Weight::Regular, 13.0, &task.title, 120);
        let w = (14 + 18 + 8 + fonts.measure(Weight::Regular, 13.0, &title) + 14).min(190);
        if x + w > max_x {
            break;
        }
        let r = Rect::new(x, bar.y + 5, w, 38);
        if task.active {
            cv.fill_rrect(r, 10, t.accent_bg);
        }
        task.icon.draw(cv, r.x + 12, r.y + 10, 18, 1.8, if task.active { t.accent } else { t.dim });
        fonts.draw_in(cv, Rect::new(r.x + 38, r.y, r.w - 44, r.h), Align::Left, Weight::Regular, 13.0, &title, t.text);
        let uw = if task.active { 22 } else { 5 };
        cv.fill_rrect(Rect::new(r.x + (r.w - uw) / 2, r.bottom() - 3, uw, 3), 1, if task.active { t.accent } else { t.dim });
        hits.push((r, Hit::Task(i)));
        x += w + 6;
    }

    // Bandeja (da direita para a esquerda).
    let pw = Rect::new(bar.right() - 44, bar.y + 5, 38, 38);
    Icon::Power.draw(cv, pw.x + 9, pw.y + 9, 20, 1.8, t.dim);
    hits.push((pw, Hit::Power));
    let clock = Rect::new(pw.x - 82, bar.y + 4, 76, 40);
    fonts.draw_in(cv, Rect::new(clock.x, clock.y + 2, clock.w, 20), Align::Center, Weight::Regular, 14.0, &tray.time, t.text);
    fonts.draw_in(cv, Rect::new(clock.x, clock.y + 20, clock.w, 16), Align::Center, Weight::Regular, 11.0, &tray.date, t.dim);
    let kb = Rect::new(clock.x - 56, bar.y + 12, 46, 24);
    cv.stroke_rrect(kb, 6, 1, t.border);
    fonts.draw_in(cv, kb, Align::Center, Weight::Regular, 12.0, &tray.layout, t.dim);
    // Medidores só quando o sistema informa (negativo = indisponível).
    if tray.cpu >= 0.0 && tray.mem >= 0.0 {
        meter(cv, t, kb.x - 52, bar.y + 15, Icon::Memory, tray.mem);
        meter(cv, t, kb.x - 52 - 54, bar.y + 15, Icon::Cpu, tray.cpu);
    }
    hits
}

/// Geometria do lançador: sobe da barra, alinhado à esquerda.
pub fn launcher_rect(w: i32, h: i32) -> Rect {
    let _ = w;
    let bar = bar_rect(w, h);
    let lh = 494.min(bar.y - 12);
    Rect::new(BAR_MARGIN, bar.y - 6 - lh, 570, lh)
}

const COLS: i32 = 5;

/// Desenha o lançador. `selected` é o índice destacado; `query` o texto da busca (vazio mostra o
/// aviso). Só `apps` já filtrados entram aqui.
pub fn draw_launcher(
    cv: &mut Canvas,
    fonts: &mut Fonts,
    t: &Theme,
    r: Rect,
    query: &str,
    apps: &[AppEntry],
    selected: usize,
    user: (&str, &str),
) -> Vec<(Rect, Hit)> {
    let mut hits = Vec::new();
    cv.shadow(r, 18, 14, 4, Color::rgba(0, 0, 0, 170));
    cv.fill_rrect(r, 18, t.border);
    cv.fill_rrect(r.inset(1), 17, t.surface);

    // Busca (sempre com o foco: borda de destaque).
    let sb = Rect::new(r.x + 26, r.y + 24, r.w - 52, 42);
    cv.fill_rrect(sb, 11, t.accent);
    cv.fill_rrect(sb.inset(2), 9, t.field);
    Icon::Search.draw(cv, sb.x + 14, sb.y + 12, 18, 1.8, t.dim);
    let (txt, col) = if query.is_empty() { ("Search apps", t.dim) } else { (query, t.text) };
    let tx = sb.x + 44;
    fonts.draw_in(cv, Rect::new(tx, sb.y, sb.w - 56, sb.h), Align::Left, Weight::Regular, 15.0, txt, col);
    {
        // Cursor de texto.
        let cx = tx + if query.is_empty() { 0 } else { fonts.measure(Weight::Regular, 15.0, query) + 1 };
        cv.fill_rect(Rect::new(cx, sb.y + 11, 2, 20), t.accent);
    }
    hits.push((sb, Hit::Search));

    fonts.draw(cv, Weight::Regular, 12.0, r.x + 27, r.y + 98, "Applications", t.dim);

    let (tile_w, tile_h) = (104, 104);
    let gx = r.x + 30;
    let gy = r.y + 112;
    for (i, app) in apps.iter().enumerate() {
        let (col, row) = (i as i32 % COLS, i as i32 / COLS);
        let tr = Rect::new(gx + col * tile_w, gy + row * tile_h, tile_w - 4, tile_h - 2);
        if i == selected {
            cv.fill_rrect(tr, 14, t.accent);
            cv.fill_rrect(tr.inset(2), 12, t.accent_bg);
        }
        let ic = Rect::new(tr.x + (tr.w - 52) / 2, tr.y + 6, 52, 52);
        cv.fill_rrect(ic, 14, app.tint.mix(t.surface, 0.82));
        app.icon.draw(cv, ic.x + 13, ic.y + 13, 26, 1.8, app.tint);
        let name = fonts.fit(Weight::Regular, 12.5, &app.name, tr.w - 4);
        fonts.draw_in(cv, Rect::new(tr.x, tr.y + 62, tr.w, 22), Align::Center, Weight::Regular, 12.5, &name, t.text);
        hits.push((tr, Hit::App(i)));
    }

    // Rodapé: usuário e desligar.
    let fy = r.bottom() - 60;
    cv.fill_rect(Rect::new(r.x + 1, fy, r.w - 2, 1), t.border);
    cv.fill_circle(r.x as f32 + 46.0, fy as f32 + 30.0, 16.0, t.accent);
    Icon::User.draw(cv, r.x + 36, fy + 20, 20, 1.8, t.on_accent);
    fonts.draw(cv, Weight::Regular, 14.0, r.x + 72, fy + 27, user.0, t.text);
    fonts.draw(cv, Weight::Regular, 12.0, r.x + 72, fy + 45, user.1, t.dim);
    let pw = Rect::new(r.right() - 56, fy + 12, 36, 36);
    Icon::Power.draw(cv, pw.x + 8, pw.y + 8, 20, 1.8, t.dim);
    hits.push((pw, Hit::Power));
    hits
}
