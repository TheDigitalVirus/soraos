//! Execução de um `draw`: busca de vértices, estágio de vértice, montagem de
//! triângulos, recorte, rasterização (com regra top-left, subpixel de 8 bits,
//! interpolação com correção de perspectiva), teste de profundidade, estágio
//! de fragmento e mistura.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use naga::{ScalarKind, TypeInner};

use crate::interp::{Interp, Outcome, compose};
use crate::shader::{Io, Shape, Slot};
use crate::value::{Sc, Val};
use crate::{Compare, Cull, Format, Pipeline, Topology, VertexFormat};

/// Alvo de cor de uma passada (RGBA8 ou BGRA8).
pub struct ColorTarget<'a> {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub data: &'a mut [u8],
}

/// Alvo de profundidade (f32 por pixel).
pub struct DepthTarget<'a> {
    pub data: &'a mut [f32],
}

/// De onde vêm os dados de um draw.
pub struct DrawInput<'a> {
    /// Buffer e deslocamento de cada slot de vértice.
    pub vertex: &'a [Option<(&'a [u8], u64)>],
    /// Índices: bytes, 4 = u32 / 2 = u16, deslocamento.
    pub index: Option<(&'a [u8], u32, u64)>,
    /// Globais somente leitura já decodificadas dos bind groups.
    pub ro: &'a [Option<Val>],
}

/// Parâmetros do draw.
#[derive(Debug, Clone, Copy)]
pub struct Draw {
    pub count: u32,
    pub instances: u32,
    pub first: u32,
    pub first_instance: u32,
    /// Somado a cada índice (draw indexado).
    pub base_vertex: i32,
    pub indexed: bool,
}

/// Uma varying que o fragmento lê: local, componentes, tipo, interpolação.
#[derive(Debug, Clone, Copy)]
pub struct Varying {
    pub location: u32,
    pub n: usize,
    pub kind: ScalarKind,
    pub flat: bool,
    pub linear: bool,
}

/// Saída do estágio de vértice.
#[derive(Clone)]
struct VOut {
    /// Posição de recorte.
    pos: [f32; 4],
    /// Varyings na ordem de `Pipeline::varyings`.
    vars: Vec<[f32; 4]>,
}

/// Contadores (para diagnóstico e testes).
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub vertices: u64,
    pub triangles: u64,
    pub fragments: u64,
}

type R<T> = Result<T, String>;

fn read_attr(fmt: VertexFormat, b: &[u8], at: usize) -> R<(usize, [Sc; 4])> {
    let word = |o: usize| -> R<u32> {
        b.get(at + o..at + o + 4)
            .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
            .ok_or_else(|| "vértice além do fim do buffer".to_string())
    };
    let mut c = [Sc::F(0.0), Sc::F(0.0), Sc::F(0.0), Sc::F(1.0)];
    let n = match fmt {
        VertexFormat::Float32 | VertexFormat::Uint32 | VertexFormat::Sint32 => 1,
        VertexFormat::Float32x2 => 2,
        VertexFormat::Float32x3 => 3,
        VertexFormat::Float32x4 | VertexFormat::Unorm8x4 => 4,
    };
    match fmt {
        VertexFormat::Unorm8x4 => {
            let w = word(0)?.to_le_bytes();
            for i in 0..4 {
                c[i] = Sc::F(w[i] as f32 / 255.0);
            }
        }
        VertexFormat::Uint32 => c[0] = Sc::U(word(0)?),
        VertexFormat::Sint32 => c[0] = Sc::I(word(0)? as i32),
        _ => {
            for (i, slot) in c.iter_mut().enumerate().take(n) {
                *slot = Sc::F(f32::from_bits(word(4 * i)?));
            }
        }
    }
    Ok((n, c))
}

/// Ajusta os componentes lidos ao tipo do shader (faltando: 0, 0, 0, 1).
fn to_type(m: &naga::Module, ty: naga::Handle<naga::Type>, c: [Sc; 4]) -> R<Val> {
    Ok(match m.types[ty].inner {
        TypeInner::Scalar(s) => Val::S(cast(c[0], s.kind)),
        TypeInner::Vector { size, scalar } => {
            let mut out = c;
            for o in out.iter_mut() {
                *o = cast(*o, scalar.kind);
            }
            Val::V(size as u8, out)
        }
        _ => return Err("entrada de vértice de tipo não suportado".into()),
    })
}

fn cast(s: Sc, kind: ScalarKind) -> Sc {
    match (kind, s) {
        (ScalarKind::Float, Sc::F(_))
        | (ScalarKind::Uint, Sc::U(_))
        | (ScalarKind::Sint, Sc::I(_)) => s,
        (ScalarKind::Float, Sc::U(v)) => Sc::F(v as f32),
        (ScalarKind::Float, Sc::I(v)) => Sc::F(v as f32),
        (ScalarKind::Uint, Sc::F(v)) => Sc::U(v as u32),
        (ScalarKind::Sint, Sc::F(v)) => Sc::I(v as i32),
        (ScalarKind::Uint, Sc::I(v)) => Sc::U(v as u32),
        (ScalarKind::Sint, Sc::U(v)) => Sc::I(v as i32),
        _ => s,
    }
}

/// Valor de saída → 4 floats (inteiros vão como bits, só em varyings `flat`).
fn flatten(v: &Val) -> R<[f32; 4]> {
    let (n, c) = v.comps()?;
    let mut out = [0.0; 4];
    for i in 0..n {
        out[i] = match c[i] {
            Sc::F(x) => x,
            Sc::I(x) => f32::from_bits(x as u32),
            Sc::U(x) => f32::from_bits(x),
            Sc::B(_) => return Err("bool não pode ser varying".into()),
        };
    }
    Ok(out)
}

fn unflatten(v: &Varying, f: [f32; 4]) -> Val {
    let s = |x: f32| match v.kind {
        ScalarKind::Sint => Sc::I(x.to_bits() as i32),
        ScalarKind::Uint => Sc::U(x.to_bits()),
        _ => Sc::F(x),
    };
    if v.n == 1 {
        Val::S(s(f[0]))
    } else {
        Val::V(v.n as u8, [s(f[0]), s(f[1]), s(f[2]), s(f[3])])
    }
}

pub fn draw(
    p: &Pipeline,
    input: &DrawInput<'_>,
    d: Draw,
    color: &mut ColorTarget<'_>,
    mut depth: Option<&mut DepthTarget<'_>>,
    stats: &mut Stats,
) -> R<()> {
    let sh = &*p.shader;
    let m = &sh.module;
    let vs_f = &m.entry_points[p.vs.index].function;
    let mut vi = Interp::new(m, &sh.consts, input.ro);
    let mut cache: BTreeMap<u32, VOut> = BTreeMap::new();
    for inst in d.first_instance..d.first_instance.saturating_add(d.instances) {
        cache.clear();
        let mut verts: Vec<VOut> = Vec::with_capacity(d.count as usize);
        for k in 0..d.count {
            let idx = if d.indexed {
                let (bytes, width, off) = input.index.ok_or("draw indexado sem index buffer")?;
                let at = off as usize + (d.first as usize + k as usize) * width as usize;
                let raw = match width {
                    2 => bytes
                        .get(at..at + 2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]]) as u32),
                    _ => bytes
                        .get(at..at + 4)
                        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                }
                .ok_or("índice além do fim do index buffer")?;
                (raw as i64 + d.base_vertex as i64).clamp(0, u32::MAX as i64) as u32
            } else {
                d.first.wrapping_add(k)
            };
            if let Some(v) = cache.get(&idx) {
                verts.push(v.clone());
                continue;
            }
            let out = run_vertex(p, &mut vi, vs_f, input, idx, inst)?;
            stats.vertices += 1;
            if d.indexed {
                cache.insert(idx, out.clone());
            }
            verts.push(out);
        }
        let tris: Vec<[usize; 3]> = match p.state.topology {
            Topology::TriangleList => (0..verts.len() / 3)
                .map(|t| [3 * t, 3 * t + 1, 3 * t + 2])
                .collect(),
            Topology::TriangleStrip => (0..verts.len().saturating_sub(2))
                .map(|i| {
                    if i % 2 == 0 {
                        [i, i + 1, i + 2]
                    } else {
                        [i + 1, i, i + 2]
                    }
                })
                .collect(),
        };
        for t in tris {
            let tri = [
                verts[t[0]].clone(),
                verts[t[1]].clone(),
                verts[t[2]].clone(),
            ];
            stats.triangles += 1;
            triangle(p, input, tri, color, depth.as_deref_mut(), stats)?;
        }
    }
    Ok(())
}

fn run_vertex(
    p: &Pipeline,
    vi: &mut Interp<'_>,
    f: &naga::Function,
    input: &DrawInput<'_>,
    index: u32,
    instance: u32,
) -> R<VOut> {
    let m = &p.shader.module;
    let value_of = |io: &Io| -> R<Val> {
        Ok(match io.slot {
            Slot::VertexIndex => Val::S(Sc::U(index)),
            Slot::InstanceIndex => Val::S(Sc::U(instance)),
            Slot::Location(loc) => {
                let a = p
                    .attributes
                    .iter()
                    .find(|a| a.location == loc)
                    .ok_or("atributo de vértice faltando")?;
                let layout = p
                    .buffers
                    .get(a.buffer as usize)
                    .ok_or("slot de vértice inválido")?;
                let (bytes, off) = input
                    .vertex
                    .get(a.buffer as usize)
                    .copied()
                    .flatten()
                    .ok_or("vertex buffer não definido (set-vertex-buffer)")?;
                let which = if layout.instance { instance } else { index } as u64;
                let at = off
                    .checked_add(
                        which
                            .checked_mul(layout.stride as u64)
                            .ok_or("endereço de vértice")?,
                    )
                    .and_then(|x| x.checked_add(a.offset as u64))
                    .ok_or("endereço de vértice")?;
                let at = usize::try_from(at).map_err(|_| "endereço de vértice")?;
                let (_, c) = read_attr(a.format, bytes, at)?;
                to_type(m, io.ty, c)?
            }
            _ => return Err("entrada de vértice não suportada".into()),
        })
    };
    let mut args = Vec::with_capacity(p.vs.inputs.len());
    for s in &p.vs.inputs {
        args.push(match s {
            Shape::One(io) => value_of(io)?,
            Shape::Struct(ty, ios) => {
                let mut vals = Vec::with_capacity(ios.len());
                for io in ios {
                    vals.push(value_of(io)?);
                }
                compose(m, *ty, vals)?
            }
        });
    }
    vi.reset()?;
    let ret = match vi.call(f, args)? {
        Outcome::Ret(Some(v)) => v,
        _ => return Err("o estágio de vértice não retornou".into()),
    };
    let mut pos = None;
    let mut by_loc: Vec<(u32, Val)> = Vec::new();
    let mut take = |io: &Io, v: Val| match io.slot {
        Slot::Position => pos = Some(v),
        Slot::Location(l) => by_loc.push((l, v)),
        _ => {}
    };
    match p.vs.output.as_ref().ok_or("vértice sem saída")? {
        Shape::One(io) => take(io, ret),
        Shape::Struct(_, ios) => {
            for (i, io) in ios.iter().enumerate() {
                take(io, ret.element(i as u32)?);
            }
        }
    }
    let (n, pf) = pos
        .ok_or("o vértice não escreveu @builtin(position)")?
        .floats()?;
    if n != 4 {
        return Err("posição não é vec4".into());
    }
    let mut vars = Vec::with_capacity(p.varyings.len());
    for v in &p.varyings {
        let val = by_loc
            .iter()
            .find(|(l, _)| *l == v.location)
            .map(|(_, val)| val)
            .ok_or("varying faltando na saída do vértice")?;
        vars.push(flatten(val)?);
    }
    Ok(VOut { pos: pf, vars })
}

/// Recorte contra o volume de visão do WebGPU: -w ≤ x,y ≤ w, 0 ≤ z ≤ w.
fn clip(poly: Vec<VOut>) -> Vec<VOut> {
    let planes: [fn(&[f32; 4]) -> f32; 7] = [
        |p| p[3] + p[0],
        |p| p[3] - p[0],
        |p| p[3] + p[1],
        |p| p[3] - p[1],
        |p| p[2],
        |p| p[3] - p[2],
        |p| p[3] - 1e-6,
    ];
    let mut poly = poly;
    for plane in planes {
        if poly.is_empty() {
            break;
        }
        let mut out = Vec::with_capacity(poly.len() + 2);
        for i in 0..poly.len() {
            let a = &poly[i];
            let b = &poly[(i + 1) % poly.len()];
            let da = plane(&a.pos);
            let db = plane(&b.pos);
            if da >= 0.0 {
                out.push(a.clone());
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                let lerp = |x: f32, y: f32| x + (y - x) * t;
                let mut v = a.clone();
                for k in 0..4 {
                    v.pos[k] = lerp(a.pos[k], b.pos[k]);
                }
                for (j, var) in v.vars.iter_mut().enumerate() {
                    for (k, x) in var.iter_mut().enumerate() {
                        *x = lerp(a.vars[j][k], b.vars[j][k]);
                    }
                }
                out.push(v);
            }
        }
        poly = out;
    }
    poly
}

/// Vértice já em coordenadas de tela.
struct SV {
    /// Posição em subpixels (8 bits de fração).
    x: i64,
    y: i64,
    z: f32,
    inv_w: f32,
    vars: Vec<[f32; 4]>,
}

fn triangle(
    p: &Pipeline,
    input: &DrawInput<'_>,
    tri: [VOut; 3],
    color: &mut ColorTarget<'_>,
    mut depth: Option<&mut DepthTarget<'_>>,
    stats: &mut Stats,
) -> R<()> {
    // Varyings `flat` vêm do primeiro vértice (o "provocante").
    let flat: Vec<[f32; 4]> = tri[0].vars.clone();
    let all_inside = tri.iter().all(|v| {
        let [x, y, z, w] = v.pos;
        w > 1e-6 && x.abs() <= w && y.abs() <= w && z >= 0.0 && z <= w
    });
    let poly = if all_inside {
        tri.to_vec()
    } else {
        clip(tri.to_vec())
    };
    if poly.len() < 3 {
        return Ok(());
    }
    let (w, h) = (color.width as f32, color.height as f32);
    let screen: Vec<SV> = poly
        .iter()
        .map(|v| {
            let inv_w = 1.0 / v.pos[3];
            let nx = v.pos[0] * inv_w;
            let ny = v.pos[1] * inv_w;
            let sx = (nx + 1.0) * 0.5 * w;
            let sy = (1.0 - ny) * 0.5 * h;
            SV {
                x: libm::roundf(sx * 256.0) as i64,
                y: libm::roundf(sy * 256.0) as i64,
                z: v.pos[2] * inv_w,
                inv_w,
                vars: v.vars.clone(),
            }
        })
        .collect();
    for i in 1..screen.len() - 1 {
        raster(
            p,
            input,
            [&screen[0], &screen[i], &screen[i + 1]],
            &flat,
            color,
            depth.as_deref_mut(),
            stats,
        )?;
    }
    Ok(())
}

fn edge(a: &SV, b: &SV, px: i64, py: i64) -> i64 {
    (b.x - a.x) * (py - a.y) - (b.y - a.y) * (px - a.x)
}

/// A aresta a→b é "de cima" ou "da esquerda" (regra top-left, área positiva
/// com y para baixo).
fn top_left(a: &SV, b: &SV) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    (dy == 0 && dx > 0) || dy < 0
}

fn compare(f: Compare, new: f32, old: f32) -> bool {
    match f {
        Compare::Never => false,
        Compare::Less => new < old,
        Compare::Equal => new == old,
        Compare::LessEqual => new <= old,
        Compare::Greater => new > old,
        Compare::NotEqual => new != old,
        Compare::GreaterEqual => new >= old,
        Compare::Always => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn raster(
    p: &Pipeline,
    input: &DrawInput<'_>,
    v: [&SV; 3],
    flat: &[[f32; 4]],
    color: &mut ColorTarget<'_>,
    mut depth: Option<&mut DepthTarget<'_>>,
    stats: &mut Stats,
) -> R<()> {
    let area = edge(v[0], v[1], v[2].x, v[2].y);
    if area == 0 {
        return Ok(());
    }
    // Com y para baixo, um triângulo anti-horário no NDC (y para cima) tem
    // área negativa nesta conta (conferido no teste `culling_and_winding`).
    let ccw = area < 0;
    let front = ccw == p.state.front_ccw;
    match p.state.cull {
        Cull::Front if front => return Ok(()),
        Cull::Back if !front => return Ok(()),
        _ => {}
    }
    let (a, b, c) = if area > 0 {
        (v[0], v[1], v[2])
    } else {
        (v[0], v[2], v[1])
    };
    let area = area.abs();
    let (w, h) = (color.width as i64, color.height as i64);
    let min_x = (a.x.min(b.x).min(c.x) >> 8).clamp(0, w);
    let max_x = ((a.x.max(b.x).max(c.x) + 255) >> 8).clamp(0, w);
    let min_y = (a.y.min(b.y).min(c.y) >> 8).clamp(0, h);
    let max_y = ((a.y.max(b.y).max(c.y) + 255) >> 8).clamp(0, h);
    let bias = [
        if top_left(b, c) { 0 } else { -1 },
        if top_left(c, a) { 0 } else { -1 },
        if top_left(a, b) { 0 } else { -1 },
    ];
    let sh = &*p.shader;
    let m = &sh.module;
    let fs_f = &m.entry_points[p.fs.index].function;
    let mut fi = Interp::new(m, &sh.consts, input.ro);
    let inv_area = 1.0 / area as f32;
    for py in min_y..max_y {
        let sy = py * 256 + 128;
        for px in min_x..max_x {
            let sx = px * 256 + 128;
            let w0 = edge(b, c, sx, sy);
            let w1 = edge(c, a, sx, sy);
            let w2 = edge(a, b, sx, sy);
            if w0 + bias[0] < 0 || w1 + bias[1] < 0 || w2 + bias[2] < 0 {
                continue;
            }
            let l = [
                w0 as f32 * inv_area,
                w1 as f32 * inv_area,
                w2 as f32 * inv_area,
            ];
            let z = l[0] * a.z + l[1] * b.z + l[2] * c.z;
            let pix = (py * w + px) as usize;
            let mut z_out = z;
            let early = p.state.depth.is_some() && !p.fs.writes_depth;
            if early
                && let (Some((cmp, _)), Some(dt)) = (p.state.depth, depth.as_deref())
                && !compare(cmp, z, dt.data[pix])
            {
                continue;
            }
            let inv_w = l[0] * a.inv_w + l[1] * b.inv_w + l[2] * c.inv_w;
            // Varyings: com correção de perspectiva, lineares na tela ou flat.
            let mut vars: Vec<[f32; 4]> = Vec::with_capacity(p.varyings.len());
            for (j, var) in p.varyings.iter().enumerate() {
                if var.flat {
                    vars.push(flat[j]);
                    continue;
                }
                let mut o = [0.0f32; 4];
                for (k, ok) in o.iter_mut().enumerate().take(var.n) {
                    *ok = if var.linear {
                        l[0] * a.vars[j][k] + l[1] * b.vars[j][k] + l[2] * c.vars[j][k]
                    } else {
                        (l[0] * a.vars[j][k] * a.inv_w
                            + l[1] * b.vars[j][k] * b.inv_w
                            + l[2] * c.vars[j][k] * c.inv_w)
                            / inv_w
                    };
                }
                vars.push(o);
            }
            let frag_pos = Val::vec_f(&[px as f32 + 0.5, py as f32 + 0.5, z, inv_w]);
            let value_of = |io: &Io| -> R<Val> {
                Ok(match io.slot {
                    Slot::Position => frag_pos.clone(),
                    Slot::FrontFacing => Val::S(Sc::B(front)),
                    Slot::Location(loc) => {
                        let j = p
                            .varyings
                            .iter()
                            .position(|v| v.location == loc)
                            .ok_or("varying inexistente")?;
                        unflatten(&p.varyings[j], vars[j])
                    }
                    _ => return Err("entrada de fragmento não suportada".into()),
                })
            };
            let mut args = Vec::with_capacity(p.fs.inputs.len());
            for s in &p.fs.inputs {
                args.push(match s {
                    Shape::One(io) => value_of(io)?,
                    Shape::Struct(ty, ios) => {
                        let mut vals = Vec::with_capacity(ios.len());
                        for io in ios {
                            vals.push(value_of(io)?);
                        }
                        compose(m, *ty, vals)?
                    }
                });
            }
            fi.reset()?;
            stats.fragments += 1;
            let ret = match fi.call(fs_f, args)? {
                Outcome::Kill => continue,
                Outcome::Ret(Some(v)) => v,
                Outcome::Ret(None) => return Err("o fragmento não retornou cor".into()),
            };
            let mut rgba = None;
            match p.fs.output.as_ref().ok_or("fragmento sem saída")? {
                Shape::One(io) => {
                    if io.slot == Slot::Location(0) {
                        rgba = Some(ret);
                    }
                }
                Shape::Struct(_, ios) => {
                    for (i, io) in ios.iter().enumerate() {
                        match io.slot {
                            Slot::Location(0) => rgba = Some(ret.element(i as u32)?),
                            Slot::FragDepth => z_out = ret.element(i as u32)?.scalar()?.f()?,
                            _ => {}
                        }
                    }
                }
            }
            if let (Some((cmp, write)), Some(dt)) = (p.state.depth, depth.as_deref_mut()) {
                if !early && !compare(cmp, z_out, dt.data[pix]) {
                    continue;
                }
                if write {
                    dt.data[pix] = z_out.clamp(0.0, 1.0);
                }
            }
            let Some(rgba) = rgba else { continue };
            let (n, mut c) = rgba.floats()?;
            if n < 4 {
                c[3] = 1.0;
            }
            write_pixel(color, pix, c, p.state.blend);
        }
    }
    Ok(())
}

fn to_u8(x: f32) -> u8 {
    libm::roundf(x.clamp(0.0, 1.0) * 255.0) as u8
}

fn write_pixel(t: &mut ColorTarget<'_>, pix: usize, mut c: [f32; 4], blend: bool) {
    let o = pix * 4;
    let px = &mut t.data[o..o + 4];
    let (ri, bi) = match t.format {
        Format::Bgra8Unorm => (2, 0),
        _ => (0, 2),
    };
    if blend {
        let dst = [
            px[ri] as f32 / 255.0,
            px[1] as f32 / 255.0,
            px[bi] as f32 / 255.0,
            px[3] as f32 / 255.0,
        ];
        let a = c[3].clamp(0.0, 1.0);
        for k in 0..3 {
            c[k] = c[k] * a + dst[k] * (1.0 - a);
        }
        c[3] = a + dst[3] * (1.0 - a);
    }
    px[ri] = to_u8(c[0]);
    px[1] = to_u8(c[1]);
    px[bi] = to_u8(c[2]);
    px[3] = to_u8(c[3]);
}
