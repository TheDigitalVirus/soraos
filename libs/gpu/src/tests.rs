use alloc::string::String;
use alloc::vec::Vec;

use crate::*;

const TRI: &str = r#"
struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec3<f32>,
}

@vertex
fn vs(@location(0) p: vec2<f32>, @location(1) c: vec3<f32>) -> Out {
    var o: Out;
    o.pos = vec4<f32>(p, 0.5, 1.0);
    o.color = c;
    return o;
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    return vec4<f32>(i.color, 1.0);
}
"#;

fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn state(format: Format) -> PipelineState {
    PipelineState {
        format,
        topology: Topology::TriangleList,
        cull: Cull::None,
        front_ccw: true,
        depth: None,
        blend: false,
    }
}

fn layout_pc() -> ([VertexBuffer; 1], [VertexAttribute; 2]) {
    (
        [VertexBuffer {
            stride: 20,
            instance: false,
        }],
        [
            VertexAttribute {
                buffer: 0,
                format: VertexFormat::Float32x2,
                offset: 0,
                location: 0,
            },
            VertexAttribute {
                buffer: 0,
                format: VertexFormat::Float32x3,
                offset: 8,
                location: 1,
            },
        ],
    )
}

fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * w + x) * 4) as usize;
    [data[o], data[o + 1], data[o + 2], data[o + 3]]
}

/// Triângulo vermelho/verde/azul cobrindo o centro de uma textura 64x64.
fn triangle(format: Format) -> (Device, u32) {
    let mut d = Device::new();
    let sh = d.create_shader(TRI).expect("shader");
    let (bufs, attrs) = layout_pc();
    let p = d
        .create_pipeline(sh, "vs", "fs", &bufs, &attrs, state(format))
        .expect("pipeline");
    let verts = f32s(&[
        0.0, 0.8, 1.0, 0.0, 0.0, //
        -0.8, -0.8, 0.0, 1.0, 0.0, //
        0.8, -0.8, 0.0, 0.0, 1.0,
    ]);
    let vb = d
        .create_buffer(verts.len() as u64, usage::VERTEX | usage::COPY_DST)
        .unwrap();
    d.write_buffer(vb, 0, &verts).unwrap();
    let tex = d.create_texture(64, 64, format).unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, tex, Some([0.0, 0.0, 0.0, 1.0]), None, None)
        .unwrap();
    d.set_pipeline(e, p).unwrap();
    d.set_vertex_buffer(e, 0, vb, 0).unwrap();
    d.draw(e, 3, 1, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    d.submit(e).expect("submit");
    (d, tex)
}

#[test]
fn sw_triangle() {
    let (d, tex) = triangle(Format::Rgba8Unorm);
    let img = d.read_texture(tex).unwrap();
    // Fora do triângulo: a cor de limpeza.
    assert_eq!(px(&img, 64, 1, 1), [0, 0, 0, 255]);
    assert_eq!(px(&img, 64, 62, 62), [0, 0, 0, 255]);
    // Centro: mistura das três cores, opaca.
    let c = px(&img, 64, 32, 36);
    assert!(c[0] > 30 && c[1] > 30 && c[2] > 30, "centro {c:?}");
    assert_eq!(c[3], 255);
    // Perto do vértice de cima: quase vermelho puro.
    let top = px(&img, 64, 32, 9);
    assert!(top[0] > 200 && top[1] < 60 && top[2] < 60, "topo {top:?}");
    // Canto de baixo à esquerda: verde; à direita: azul.
    let l = px(&img, 64, 9, 56);
    assert!(l[1] > 180, "esquerda {l:?}");
    let r = px(&img, 64, 54, 56);
    assert!(r[2] > 180, "direita {r:?}");
    let covered = img.chunks(4).filter(|p| p[..3] != [0, 0, 0]).count();
    // Área ≈ 0,5 · 51,2 · 51,2 ≈ 1311 pixels.
    assert!((1200..1420).contains(&covered), "cobertos {covered}");
}

#[test]
fn bgra_target_swaps_channels() {
    let (d, tex) = triangle(Format::Bgra8Unorm);
    let img = d.read_texture(tex).unwrap();
    let top = px(&img, 64, 32, 9);
    // BGRA: vermelho fica no byte 2.
    assert!(top[2] > 200 && top[0] < 60, "topo {top:?}");
    let (w, h, bgra) = d.texture_bgra(tex).unwrap();
    assert_eq!((w, h), (64, 64));
    assert_eq!(bgra, img);
}

#[test]
fn no_gaps_or_overlaps_between_triangles() {
    // Dois triângulos formando um quadrado: a regra top-left pinta cada pixel
    // exatamente uma vez (com mistura aditiva por alfa dá para contar).
    let src = r#"
@vertex fn vs(@location(0) p: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(p, 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 1.0, 1.0, 0.5);
}
"#;
    let mut d = Device::new();
    let sh = d.create_shader(src).unwrap();
    let bufs = [VertexBuffer {
        stride: 8,
        instance: false,
    }];
    let attrs = [VertexAttribute {
        buffer: 0,
        format: VertexFormat::Float32x2,
        offset: 0,
        location: 0,
    }];
    let mut st = state(Format::Rgba8Unorm);
    st.blend = true;
    let p = d
        .create_pipeline(sh, "vs", "fs", &bufs, &attrs, st)
        .unwrap();
    let v = f32s(&[
        -0.5, -0.5, 0.5, -0.5, 0.5, 0.5, -0.5, -0.5, 0.5, 0.5, -0.5, 0.5,
    ]);
    let vb = d
        .create_buffer(v.len() as u64, usage::VERTEX | usage::COPY_DST)
        .unwrap();
    d.write_buffer(vb, 0, &v).unwrap();
    let tex = d.create_texture(32, 32, Format::Rgba8Unorm).unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, tex, Some([0.0, 0.0, 0.0, 0.0]), None, None)
        .unwrap();
    d.set_pipeline(e, p).unwrap();
    d.set_vertex_buffer(e, 0, vb, 0).unwrap();
    d.draw(e, 6, 1, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    d.submit(e).unwrap();
    let img = d.read_texture(tex).unwrap();
    let mut once = 0;
    for p in img.chunks(4) {
        match p[0] {
            0 => {}
            128 => once += 1,
            other => panic!("pixel pintado duas vezes ({other})"),
        }
    }
    assert_eq!(once, 16 * 16);
}

const CUBE: &str = r#"
struct U { mvp: mat4x4<f32>, tint: vec4<f32> }
@group(0) @binding(0) var<uniform> u: U;

struct Out { @builtin(position) pos: vec4<f32>, @location(0) c: vec3<f32> }

@vertex fn vs(@location(0) p: vec3<f32>, @location(1) c: vec3<f32>) -> Out {
    var o: Out;
    o.pos = u.mvp * vec4<f32>(p, 1.0);
    o.c = c * u.tint.rgb;
    return o;
}
@fragment fn fs(i: Out) -> @location(0) vec4<f32> {
    return vec4<f32>(i.c, 1.0);
}
"#;

fn mat_bytes(m: [[f32; 4]; 4], tint: [f32; 4]) -> Vec<u8> {
    let mut v = Vec::new();
    for col in m {
        v.extend(f32s(&col));
    }
    v.extend(f32s(&tint));
    v
}

#[test]
fn uniform_matrix_depth_and_indices() {
    let mut d = Device::new();
    let sh = d.create_shader(CUBE).unwrap();
    let bufs = [VertexBuffer {
        stride: 24,
        instance: false,
    }];
    let attrs = [
        VertexAttribute {
            buffer: 0,
            format: VertexFormat::Float32x3,
            offset: 0,
            location: 0,
        },
        VertexAttribute {
            buffer: 0,
            format: VertexFormat::Float32x3,
            offset: 12,
            location: 1,
        },
    ];
    let mut st = state(Format::Rgba8Unorm);
    st.depth = Some((Compare::Less, true));
    let p = d
        .create_pipeline(sh, "vs", "fs", &bufs, &attrs, st)
        .unwrap();
    // Dois quadrados: vermelho perto (z = 0,2), verde longe (z = 0,8) e maior.
    // O verde é desenhado depois e só aparece onde o vermelho não cobre.
    let v = f32s(&[
        -0.5, -0.5, 0.2, 1.0, 0.0, 0.0, //
        0.5, -0.5, 0.2, 1.0, 0.0, 0.0, //
        0.5, 0.5, 0.2, 1.0, 0.0, 0.0, //
        -0.5, 0.5, 0.2, 1.0, 0.0, 0.0, //
        -0.9, -0.9, 0.8, 0.0, 1.0, 0.0, //
        0.9, -0.9, 0.8, 0.0, 1.0, 0.0, //
        0.9, 0.9, 0.8, 0.0, 1.0, 0.0, //
        -0.9, 0.9, 0.8, 0.0, 1.0, 0.0,
    ]);
    let idx: Vec<u8> = [0u16, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]
        .iter()
        .flat_map(|i| i.to_le_bytes())
        .collect();
    let vb = d
        .create_buffer(v.len() as u64, usage::VERTEX | usage::COPY_DST)
        .unwrap();
    d.write_buffer(vb, 0, &v).unwrap();
    let ib = d
        .create_buffer(idx.len() as u64, usage::INDEX | usage::COPY_DST)
        .unwrap();
    d.write_buffer(ib, 0, &idx).unwrap();
    let ub = d
        .create_buffer(80, usage::UNIFORM | usage::COPY_DST)
        .unwrap();
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    d.write_buffer(ub, 0, &mat_bytes(identity, [1.0, 1.0, 1.0, 1.0]))
        .unwrap();
    let bg = d.create_bind_group(p, 0, &[(0, ub)]).unwrap();
    let color = d.create_texture(40, 40, Format::Rgba8Unorm).unwrap();
    let depth = d.create_texture(40, 40, Format::Depth32Float).unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, color, Some([0.0, 0.0, 0.0, 1.0]), Some(depth), Some(1.0))
        .unwrap();
    d.set_pipeline(e, p).unwrap();
    d.set_bind_group(e, 0, bg).unwrap();
    d.set_vertex_buffer(e, 0, vb, 0).unwrap();
    d.set_index_buffer(e, ib, 0, 0).unwrap();
    d.draw_indexed(e, 12, 1, 0, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    d.submit(e).unwrap();
    let img = d.read_texture(color).unwrap();
    assert_eq!(
        px(&img, 40, 20, 20),
        [255, 0, 0, 255],
        "centro: o perto vence"
    );
    assert_eq!(px(&img, 40, 4, 20), [0, 255, 0, 255], "borda: só o longe");
    assert_eq!(px(&img, 40, 0, 0), [0, 0, 0, 255]);
    let z = d.read_texture(depth).unwrap();
    let at = |x: u32, y: u32| {
        let o = ((y * 40 + x) * 4) as usize;
        f32::from_le_bytes([z[o], z[o + 1], z[o + 2], z[o + 3]])
    };
    assert!((at(20, 20) - 0.2).abs() < 1e-5);
    assert!((at(4, 20) - 0.8).abs() < 1e-5);
    assert_eq!(at(0, 0), 1.0);
    // 8 vértices distintos (cache de índices), 4 triângulos.
    assert_eq!(d.stats.vertices, 8);
    assert_eq!(d.stats.triangles, 4);

    // Matriz que espelha em x e tinge de azul: o vermelho vira preto/azul.
    let mirror = [
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    d.write_buffer(ub, 0, &mat_bytes(mirror, [0.0, 0.0, 1.0, 1.0]))
        .unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, color, Some([0.0, 0.0, 0.0, 1.0]), Some(depth), Some(1.0))
        .unwrap();
    d.set_pipeline(e, p).unwrap();
    d.set_bind_group(e, 0, bg).unwrap();
    d.set_vertex_buffer(e, 0, vb, 0).unwrap();
    d.set_index_buffer(e, ib, 0, 0).unwrap();
    d.draw_indexed(e, 12, 1, 0, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    d.submit(e).unwrap();
    let img = d.read_texture(color).unwrap();
    // tint azul zera vermelho e verde: tudo preto (cor × (0,0,1)).
    assert_eq!(px(&img, 40, 20, 20), [0, 0, 0, 255]);
}

#[test]
fn culling_and_winding() {
    let mut st = state(Format::Rgba8Unorm);
    st.cull = Cull::Back;
    let mut d = Device::new();
    let sh = d.create_shader(TRI).unwrap();
    let (bufs, attrs) = layout_pc();
    let p = d
        .create_pipeline(sh, "vs", "fs", &bufs, &attrs, st)
        .unwrap();
    // Anti-horário no NDC (frente) e o mesmo em horário (costas).
    let ccw = f32s(&[
        0.0, 0.8, 1.0, 1.0, 1.0, -0.8, -0.8, 1.0, 1.0, 1.0, 0.8, -0.8, 1.0, 1.0, 1.0,
    ]);
    let cw = f32s(&[
        0.0, 0.8, 1.0, 1.0, 1.0, 0.8, -0.8, 1.0, 1.0, 1.0, -0.8, -0.8, 1.0, 1.0, 1.0,
    ]);
    let count = |d: &mut Device, verts: &[u8]| {
        let vb = d
            .create_buffer(verts.len() as u64, usage::VERTEX | usage::COPY_DST)
            .unwrap();
        d.write_buffer(vb, 0, verts).unwrap();
        let tex = d.create_texture(16, 16, Format::Rgba8Unorm).unwrap();
        let e = d.create_encoder().unwrap();
        d.begin_render_pass(e, tex, Some([0.0; 4]), None, None)
            .unwrap();
        d.set_pipeline(e, p).unwrap();
        d.set_vertex_buffer(e, 0, vb, 0).unwrap();
        d.draw(e, 3, 1, 0, 0).unwrap();
        d.end_render_pass(e).unwrap();
        d.submit(e).unwrap();
        d.read_texture(tex)
            .unwrap()
            .chunks(4)
            .filter(|p| p[0] != 0)
            .count()
    };
    assert!(count(&mut d, &ccw) > 50);
    assert_eq!(count(&mut d, &cw), 0);
}

#[test]
fn clipping_near_plane() {
    // Um vértice atrás da câmera (w < 0): sem recorte daria lixo na tela.
    let src = r#"
@vertex fn vs(@location(0) p: vec4<f32>) -> @builtin(position) vec4<f32> { return p; }
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 1.0, 1.0, 1.0); }
"#;
    let mut d = Device::new();
    let sh = d.create_shader(src).unwrap();
    let bufs = [VertexBuffer {
        stride: 16,
        instance: false,
    }];
    let attrs = [VertexAttribute {
        buffer: 0,
        format: VertexFormat::Float32x4,
        offset: 0,
        location: 0,
    }];
    let p = d
        .create_pipeline(sh, "vs", "fs", &bufs, &attrs, state(Format::Rgba8Unorm))
        .unwrap();
    let v = f32s(&[
        -0.5, -0.5, 0.5, 1.0, 0.5, -0.5, 0.5, 1.0, 0.0, 2.0, -1.0, -1.0,
    ]);
    let vb = d
        .create_buffer(v.len() as u64, usage::VERTEX | usage::COPY_DST)
        .unwrap();
    d.write_buffer(vb, 0, &v).unwrap();
    let tex = d.create_texture(32, 32, Format::Rgba8Unorm).unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, tex, Some([0.0; 4]), None, None)
        .unwrap();
    d.set_pipeline(e, p).unwrap();
    d.set_vertex_buffer(e, 0, vb, 0).unwrap();
    d.draw(e, 3, 1, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    d.submit(e).unwrap();
    let img = d.read_texture(tex).unwrap();
    let lit = img.chunks(4).filter(|p| p[0] != 0).count();
    // Só a parte da frente aparece: algo pintado, mas não a tela toda.
    assert!(lit > 0 && lit < 32 * 32, "{lit}");
}

#[test]
fn shader_language_features() {
    // Funções, laços, switch, swizzle, matrizes, discard e builtins.
    let src = r#"
const K: f32 = 0.25;
var<private> counter: i32 = 0;

fn ramp(x: f32) -> f32 {
    var acc = 0.0;
    for (var i = 0; i < 4; i++) {
        acc += x * K;
        counter += 1;
    }
    return acc;
}

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // Triângulo que cobre a tela inteira, sem vertex buffer.
    var pos = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    let p = pos[i];
    return vec4<f32>(p.x, p.y, 0.0, 1.0);
}

@fragment fn fs(@builtin(position) fc: vec4<f32>) -> @location(0) vec4<f32> {
    let x = u32(fc.x);
    if (x % 2u == 1u) { discard; }
    var r = 0.0;
    switch (x) {
        case 0u: { r = 1.0; }
        case 2u, 4u: { r = 0.5; }
        default: { r = ramp(1.0); }
    }
    let m = mat2x2<f32>(vec2(2.0, 0.0), vec2(0.0, 2.0));
    let v = (m * vec2<f32>(0.25, 0.1)).yx;
    let g = select(0.0, 1.0, counter == 4 || x != 6u);
    return vec4<f32>(r, v.y, clamp(g, 0.0, 1.0), 1.0);
}
"#;
    let mut d = Device::new();
    let sh = d.create_shader(src).unwrap();
    let p = d
        .create_pipeline(sh, "vs", "fs", &[], &[], state(Format::Rgba8Unorm))
        .unwrap();
    let tex = d.create_texture(8, 2, Format::Rgba8Unorm).unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, tex, Some([0.0, 0.0, 0.0, 0.0]), None, None)
        .unwrap();
    d.set_pipeline(e, p).unwrap();
    d.draw(e, 3, 1, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    d.submit(e).unwrap();
    let img = d.read_texture(tex).unwrap();
    assert_eq!(px(&img, 8, 0, 0), [255, 128, 255, 255]);
    assert_eq!(px(&img, 8, 1, 0), [0, 0, 0, 0], "ímpar: discard");
    assert_eq!(px(&img, 8, 2, 0), [128, 128, 255, 255]);
    assert_eq!(px(&img, 8, 4, 1), [128, 128, 255, 255]);
    // default: ramp(1.0) = 4 · 0,25 = 1,0; counter chegou a 4.
    assert_eq!(px(&img, 8, 6, 0), [255, 128, 255, 255]);
}

#[test]
fn errors_are_messages() {
    let mut d = Device::new();
    let e = d.create_shader("fn x( {").unwrap_err();
    assert!(e.starts_with("WGSL:"), "{e}");
    let e = d
        .create_shader("@vertex fn vs() -> @builtin(position) vec4<f32> { return 1; }")
        .unwrap_err();
    assert!(e.contains("WGSL"), "{e}");
    // Texturas ainda não: erro claro ao criar o pipeline.
    let src = r#"
@group(0) @binding(0) var t: texture_2d<f32>;
@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
@fragment fn fs() -> @location(0) vec4<f32> { return textureLoad(t, vec2<i32>(0, 0), 0); }
"#;
    let sh = d.create_shader(src).unwrap();
    let e = d
        .create_pipeline(sh, "vs", "fs", &[], &[], state(Format::Rgba8Unorm))
        .err()
        .unwrap();
    assert!(e.contains("textura"), "{e}");
    let sh = d.create_shader(TRI).unwrap();
    let e = d
        .create_pipeline(sh, "vs", "fs", &[], &[], state(Format::Rgba8Unorm))
        .err()
        .unwrap();
    assert!(e.contains("@location(0)"), "{e}");
    assert!(d.create_buffer(0, usage::VERTEX).is_err());
    assert!(d.create_buffer(MAX_BUFFER + 1, usage::VERTEX).is_err());
    assert!(
        d.create_texture(MAX_TEXTURE + 1, 1, Format::Rgba8Unorm)
            .is_err()
    );
    let b = d.create_buffer(16, usage::VERTEX).unwrap();
    assert!(
        d.write_buffer(b, 0, &[0; 4])
            .unwrap_err()
            .contains("copy-dst")
    );
    // Comando fora de pass e submit de encoder inválido.
    let e = d.create_encoder().unwrap();
    assert!(d.draw(e, 3, 1, 0, 0).is_err());
    assert!(d.submit(e).is_err());
    assert!(d.submit(9999).is_err());
}

#[test]
fn infinite_loop_is_an_error() {
    let src = r#"
@vertex fn vs() -> @builtin(position) vec4<f32> {
    var x = 0.0;
    loop { x += 1.0; if (x < 0.0) { break; } }
    return vec4<f32>(x);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }
"#;
    let mut d = Device::new();
    let sh = d.create_shader(src).unwrap();
    let p = d
        .create_pipeline(sh, "vs", "fs", &[], &[], state(Format::Rgba8Unorm))
        .unwrap();
    let tex = d.create_texture(4, 4, Format::Rgba8Unorm).unwrap();
    let e = d.create_encoder().unwrap();
    d.begin_render_pass(e, tex, None, None, None).unwrap();
    d.set_pipeline(e, p).unwrap();
    d.draw(e, 3, 1, 0, 0).unwrap();
    d.end_render_pass(e).unwrap();
    let err: String = d.submit(e).unwrap_err();
    assert!(err.contains("limite de passos"), "{err}");
}

#[test]
fn memory_limit() {
    let mut d = Device::new();
    let mut n = 0;
    while d.create_buffer(MAX_BUFFER, usage::VERTEX).is_ok() {
        n += 1;
        assert!(n < 100);
    }
    assert_eq!(n as usize, MAX_MEMORY / MAX_BUFFER as usize);
}

/// Cubo iluminado 256x192 (o mesmo do app `cube`), para medir: `cargo test
/// -p sora-gpu --release -- --ignored --nocapture bench_cube`.
#[test]
#[ignore]
fn bench_cube() {
    extern crate std;
    let src = r#"
struct U { mvp: mat4x4<f32>, model: mat4x4<f32> }
@group(0) @binding(0) var<uniform> u: U;
struct O { @builtin(position) pos: vec4<f32>, @location(0) color: vec3<f32>, @location(1) n: vec3<f32> }
@vertex fn vs(@location(0) p: vec3<f32>, @location(1) n: vec3<f32>, @location(2) c: vec3<f32>) -> O {
    var o: O;
    o.pos = u.mvp * vec4<f32>(p, 1.0);
    o.n = (u.model * vec4<f32>(n, 0.0)).xyz;
    o.color = c;
    return o;
}
@fragment fn fs(i: O) -> @location(0) vec4<f32> {
    let l = normalize(vec3<f32>(0.4, 0.7, 0.6));
    let d = max(dot(normalize(i.n), l), 0.0);
    return vec4<f32>(i.color * (0.25 + 0.75 * d), 1.0);
}
"#;
    let mut d = Device::new();
    let sh = d.create_shader(src).unwrap();
    let bufs = [VertexBuffer {
        stride: 36,
        instance: false,
    }];
    let attrs = [
        VertexAttribute {
            buffer: 0,
            format: VertexFormat::Float32x3,
            offset: 0,
            location: 0,
        },
        VertexAttribute {
            buffer: 0,
            format: VertexFormat::Float32x3,
            offset: 12,
            location: 1,
        },
        VertexAttribute {
            buffer: 0,
            format: VertexFormat::Float32x3,
            offset: 24,
            location: 2,
        },
    ];
    let mut st = state(Format::Bgra8Unorm);
    st.depth = Some((Compare::Less, true));
    st.cull = Cull::Back;
    let p = d
        .create_pipeline(sh, "vs", "fs", &bufs, &attrs, st)
        .unwrap();
    // Quadrado grande de frente (2 triângulos) cobrindo ~40% da tela.
    let mut v = Vec::new();
    for (x, y) in [(-0.6f32, -0.6f32), (0.6, -0.6), (0.6, 0.6), (-0.6, 0.6)] {
        v.extend_from_slice(&[x, y, 0.5, 0.0, 0.0, 1.0, 0.9, 0.4, 0.2]);
    }
    let vb_bytes = f32s(&v);
    let vb = d
        .create_buffer(vb_bytes.len() as u64, usage::VERTEX | usage::COPY_DST)
        .unwrap();
    d.write_buffer(vb, 0, &vb_bytes).unwrap();
    let idx: Vec<u8> = [0u16, 1, 2, 0, 2, 3]
        .iter()
        .flat_map(|i| i.to_le_bytes())
        .collect();
    let ib = d.create_buffer(12, usage::INDEX | usage::COPY_DST).unwrap();
    d.write_buffer(ib, 0, &idx).unwrap();
    let ub = d
        .create_buffer(128, usage::UNIFORM | usage::COPY_DST)
        .unwrap();
    let id = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut u = mat_bytes(id, [0.0; 4]);
    u.truncate(64);
    u.extend(mat_bytes(id, [0.0; 4]).into_iter().take(64));
    d.write_buffer(ub, 0, &u).unwrap();
    let bg = d.create_bind_group(p, 0, &[(0, ub)]).unwrap();
    let color = d.create_texture(256, 192, Format::Bgra8Unorm).unwrap();
    let depth = d.create_texture(256, 192, Format::Depth32Float).unwrap();
    let t = std::time::Instant::now();
    for _ in 0..10 {
        let e = d.create_encoder().unwrap();
        d.begin_render_pass(e, color, Some([0.1, 0.1, 0.2, 1.0]), Some(depth), Some(1.0))
            .unwrap();
        d.set_pipeline(e, p).unwrap();
        d.set_bind_group(e, 0, bg).unwrap();
        d.set_vertex_buffer(e, 0, vb, 0).unwrap();
        d.set_index_buffer(e, ib, 0, 0).unwrap();
        d.draw_indexed(e, 6, 1, 0, 0, 0).unwrap();
        d.end_render_pass(e).unwrap();
        d.submit(e).unwrap();
    }
    std::println!(
        "{:?} por quadro, {} fragmentos por quadro",
        t.elapsed() / 10,
        d.stats.fragments / 10
    );
}
