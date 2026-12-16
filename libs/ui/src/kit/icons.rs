//! Ícones vetoriais de traço, desenhados numa grade 24x24 e rasterizados no tamanho pedido
//! (cobertura pela distância ao traço: pontas e junções redondas, serrilhado suave).

use crate::kit::{Canvas, Color};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Grid,
    Gear,
    Info,
    Terminal,
    Star,
    Folder,
    Pencil,
    Calculator,
    Cpu,
    Memory,
    Search,
    Power,
    Minimize,
    Maximize,
    Close,
    User,
    Sun,
    Display,
    Network,
    Keyboard,
    Clock,
    Storage,
    Copy,
    Login,
    Home,
    Document,
    Download,
    Image,
    Music,
}

enum P {
    /// Segmento.
    L(f32, f32, f32, f32),
    /// Ponto (ponta redonda).
    Dot(f32, f32),
    /// Círculo (centro, raio).
    C(f32, f32, f32),
    /// Retângulo arredondado (x, y, largura, altura, raio).
    R(f32, f32, f32, f32, f32),
    /// Arco (centro, raio, ângulo inicial e final em graus; 0° = leste, horário).
    A(f32, f32, f32, f32, f32),
    /// Poligonal aberta.
    Line(&'static [(f32, f32)]),
    /// Polígono fechado.
    Poly(&'static [(f32, f32)]),
}

use P::*;

fn shapes(icon: Icon) -> &'static [P] {
    match icon {
        Icon::Grid => &[R(3.0, 3.0, 7.0, 7.0, 1.5), R(14.0, 3.0, 7.0, 7.0, 1.5), R(3.0, 14.0, 7.0, 7.0, 1.5), R(14.0, 14.0, 7.0, 7.0, 1.5)],
        Icon::Gear => &[
            C(12.0, 12.0, 3.0),
            C(12.0, 12.0, 7.0),
            L(12.0, 2.5, 12.0, 5.0),
            L(12.0, 19.0, 12.0, 21.5),
            L(2.5, 12.0, 5.0, 12.0),
            L(19.0, 12.0, 21.5, 12.0),
            L(5.3, 5.3, 7.1, 7.1),
            L(16.9, 16.9, 18.7, 18.7),
            L(18.7, 5.3, 16.9, 7.1),
            L(7.1, 16.9, 5.3, 18.7),
        ],
        Icon::Info => &[C(12.0, 12.0, 10.0), L(12.0, 16.0, 12.0, 12.0), Dot(12.0, 8.0)],
        Icon::Terminal => &[R(2.5, 4.0, 19.0, 16.0, 2.5), Line(&[(7.0, 9.5), (10.5, 12.0), (7.0, 14.5)]), L(12.5, 15.0, 17.0, 15.0)],
        Icon::Star => &[Poly(&[
            (12.0, 2.5),
            (14.9, 8.8),
            (21.7, 9.5),
            (16.6, 14.1),
            (18.1, 20.8),
            (12.0, 17.3),
            (5.9, 20.8),
            (7.4, 14.1),
            (2.3, 9.5),
            (9.1, 8.8),
        ])],
        Icon::Folder => &[Poly(&[(3.0, 5.0), (9.0, 5.0), (11.0, 8.0), (21.0, 8.0), (21.0, 19.0), (3.0, 19.0)])],
        Icon::Pencil => &[Poly(&[(4.0, 20.0), (5.0, 15.0), (16.0, 4.0), (20.0, 8.0), (9.0, 19.0)]), L(13.5, 6.5, 17.5, 10.5)],
        Icon::Calculator => &[
            R(4.5, 2.5, 15.0, 19.0, 2.5),
            L(8.0, 7.0, 16.0, 7.0),
            Dot(8.0, 12.0),
            Dot(12.0, 12.0),
            Dot(16.0, 12.0),
            Dot(8.0, 16.0),
            Dot(12.0, 16.0),
            Dot(16.0, 16.0),
        ],
        Icon::Cpu => &[
            R(5.0, 5.0, 14.0, 14.0, 2.0),
            R(9.0, 9.0, 6.0, 6.0, 1.0),
            L(9.0, 2.0, 9.0, 5.0),
            L(15.0, 2.0, 15.0, 5.0),
            L(9.0, 19.0, 9.0, 22.0),
            L(15.0, 19.0, 15.0, 22.0),
            L(2.0, 9.0, 5.0, 9.0),
            L(2.0, 15.0, 5.0, 15.0),
            L(19.0, 9.0, 22.0, 9.0),
            L(19.0, 15.0, 22.0, 15.0),
        ],
        Icon::Memory => &[R(2.0, 7.0, 20.0, 9.0, 1.5), L(6.0, 16.0, 6.0, 19.0), L(10.0, 16.0, 10.0, 19.0), L(14.0, 16.0, 14.0, 19.0), L(18.0, 16.0, 18.0, 19.0), L(6.0, 11.5, 18.0, 11.5)],
        Icon::Search => &[C(11.0, 11.0, 7.0), L(16.2, 16.2, 21.0, 21.0)],
        Icon::Power => &[A(12.0, 13.0, 8.0, -55.0, 235.0), L(12.0, 3.0, 12.0, 12.0)],
        Icon::Minimize => &[L(6.0, 12.0, 18.0, 12.0)],
        Icon::Maximize => &[R(5.5, 5.5, 13.0, 13.0, 2.0)],
        Icon::Close => &[L(6.0, 6.0, 18.0, 18.0), L(18.0, 6.0, 6.0, 18.0)],
        Icon::User => &[C(12.0, 8.0, 4.0), A(12.0, 21.0, 8.0, 180.0, 360.0)],
        Icon::Sun => &[
            C(12.0, 12.0, 4.0),
            L(12.0, 2.5, 12.0, 4.5),
            L(12.0, 19.5, 12.0, 21.5),
            L(2.5, 12.0, 4.5, 12.0),
            L(19.5, 12.0, 21.5, 12.0),
            L(5.3, 5.3, 6.7, 6.7),
            L(17.3, 17.3, 18.7, 18.7),
            L(18.7, 5.3, 17.3, 6.7),
            L(6.7, 17.3, 5.3, 18.7),
        ],
        Icon::Display => &[R(2.5, 4.0, 19.0, 12.5, 2.0), L(8.0, 20.5, 16.0, 20.5), L(12.0, 16.5, 12.0, 20.5)],
        Icon::Network => &[R(9.0, 2.5, 6.0, 6.0, 1.2), R(2.5, 15.5, 6.0, 6.0, 1.2), R(15.5, 15.5, 6.0, 6.0, 1.2), L(12.0, 8.5, 12.0, 12.0), Line(&[(5.5, 15.5), (5.5, 12.0), (18.5, 12.0), (18.5, 15.5)])],
        Icon::Keyboard => &[R(2.0, 5.5, 20.0, 13.0, 2.0), Dot(6.5, 10.0), Dot(10.0, 10.0), Dot(13.5, 10.0), Dot(17.0, 10.0), L(7.0, 14.5, 17.0, 14.5)],
        Icon::Clock => &[C(12.0, 12.0, 9.5), Line(&[(12.0, 6.5), (12.0, 12.0), (16.0, 14.0)])],
        Icon::Storage => &[Poly(&[(4.0, 12.0), (6.5, 5.0), (17.5, 5.0), (20.0, 12.0)]), R(3.0, 12.0, 18.0, 7.0, 2.0), Dot(7.0, 15.5)],
        Icon::Copy => &[R(8.5, 8.5, 12.0, 12.0, 2.0), Line(&[(15.5, 8.5), (15.5, 6.0), (13.5, 3.5), (6.0, 3.5), (3.5, 6.0), (3.5, 13.5), (6.0, 15.5), (8.5, 15.5)])],
        Icon::Login => &[Line(&[(14.0, 3.5), (18.5, 3.5), (20.5, 5.5), (20.5, 18.5), (18.5, 20.5), (14.0, 20.5)]), Line(&[(10.0, 8.0), (14.0, 12.0), (10.0, 16.0)]), L(14.0, 12.0, 3.5, 12.0)],
        Icon::Home => &[Poly(&[(3.5, 11.0), (12.0, 3.5), (20.5, 11.0), (20.5, 20.5), (14.5, 20.5), (14.5, 14.5), (9.5, 14.5), (9.5, 20.5), (3.5, 20.5)])],
        Icon::Document => &[Poly(&[(5.5, 3.0), (14.0, 3.0), (19.0, 8.0), (19.0, 21.0), (5.5, 21.0)]), Line(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)]), L(8.5, 13.0, 16.0, 13.0), L(8.5, 17.0, 16.0, 17.0)],
        Icon::Download => &[L(12.0, 3.5, 12.0, 15.0), Line(&[(7.0, 10.5), (12.0, 15.5), (17.0, 10.5)]), Line(&[(4.0, 16.5), (4.0, 20.0), (20.0, 20.0), (20.0, 16.5)])],
        Icon::Image => &[R(3.0, 4.0, 18.0, 16.0, 2.5), C(8.5, 9.5, 1.8), Line(&[(3.5, 18.0), (9.0, 13.5), (13.0, 16.5), (16.0, 13.5), (20.5, 17.0)])],
        Icon::Music => &[Line(&[(9.0, 18.0), (9.0, 5.0), (19.0, 3.0), (19.0, 16.0)]), C(6.5, 18.0, 2.5), C(16.5, 16.0, 2.5)],
    }
}

fn arc(out: &mut Vec<[f32; 4]>, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) {
    let steps = (((a1 - a0).abs() / 8.0).ceil() as usize).max(2);
    let pt = |a: f32| (cx + r * a.to_radians().cos(), cy + r * a.to_radians().sin());
    let mut prev = pt(a0);
    for i in 1..=steps {
        let p = pt(a0 + (a1 - a0) * i as f32 / steps as f32);
        out.push([prev.0, prev.1, p.0, p.1]);
        prev = p;
    }
}

fn segments(icon: Icon) -> Vec<[f32; 4]> {
    let mut out = Vec::new();
    for s in shapes(icon) {
        match *s {
            L(a, b, c, d) => out.push([a, b, c, d]),
            Dot(x, y) => out.push([x, y, x, y]),
            C(cx, cy, r) => arc(&mut out, cx, cy, r, 0.0, 360.0),
            A(cx, cy, r, a0, a1) => arc(&mut out, cx, cy, r, a0, a1),
            R(x, y, w, h, r) => {
                out.push([x + r, y, x + w - r, y]);
                out.push([x + w, y + r, x + w, y + h - r]);
                out.push([x + w - r, y + h, x + r, y + h]);
                out.push([x, y + h - r, x, y + r]);
                arc(&mut out, x + w - r, y + r, r, -90.0, 0.0);
                arc(&mut out, x + w - r, y + h - r, r, 0.0, 90.0);
                arc(&mut out, x + r, y + h - r, r, 90.0, 180.0);
                arc(&mut out, x + r, y + r, r, 180.0, 270.0);
            }
            Line(pts) => {
                for w in pts.windows(2) {
                    out.push([w[0].0, w[0].1, w[1].0, w[1].1]);
                }
            }
            Poly(pts) => {
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    out.push([a.0, a.1, b.0, b.1]);
                }
            }
        }
    }
    out
}

fn dist2(px: f32, py: f32, s: &[f32; 4]) -> f32 {
    let (dx, dy) = (s[2] - s[0], s[3] - s[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((px - s[0]) * dx + (py - s[1]) * dy) / len2).clamp(0.0, 1.0) };
    let (qx, qy) = (s[0] + t * dx - px, s[1] + t * dy - py);
    qx * qx + qy * qy
}

impl Icon {
    /// Desenha o ícone com o canto superior esquerdo em (x, y), `size` pixels de lado e traço
    /// `stroke` (em unidades da grade 24; 2.0 é o padrão).
    pub fn draw(self, cv: &mut Canvas, x: i32, y: i32, size: i32, stroke: f32, c: Color) {
        let k = size as f32 / 24.0;
        let segs: Vec<[f32; 4]> = segments(self)
            .into_iter()
            .map(|s| [s[0] * k, s[1] * k, s[2] * k, s[3] * k])
            .collect();
        let half = stroke * k / 2.0;
        for py in 0..size {
            for px in 0..size {
                let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                let mut best = f32::MAX;
                for s in &segs {
                    best = best.min(dist2(fx, fy, s));
                }
                let d = best.sqrt() - half;
                let cov = ((0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                if cov > 0 {
                    cv.blend(x + px, y + py, c, cov);
                }
            }
        }
    }
}
