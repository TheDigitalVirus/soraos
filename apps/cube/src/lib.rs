//! Demo 3D (A5): um cubo iluminado girando, desenhado pela GPU do SORAOS
//! (subconjunto do WebGPU, shaders WGSL). O mesmo `.wasm` roda nas duas
//! edições — no Core e hoje também na Linux Edition, com a GPU de software.
//!
//! `cube` = gira até a janela fechar (espaço pausa; setas mudam a rotação);
//! `cube N` = desenha N quadros e sai (usado pelo gate `GPU demo`). Na Linux
//! Edition, ainda headless (L1), sem `N` desenha 30 quadros e sai.

use sora_sdk::gfx::Surface;
use sora_sdk::gpu::{
    self, Color, CompareFunction, CullMode, IndexFormat, PipelineFlags, PipelineState,
};
use sora_sdk::gpu::{
    PrimitiveTopology, TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat,
};
use sora_sdk::host::{self, Edition};
use sora_sdk::input::{self, EventKind};
use sora_sdk::{App, env, log, time};

const W: u32 = 256;
const H: u32 = 192;

const SHADER: &str = r#"
struct U {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
}
@group(0) @binding(0) var<uniform> u: U;

struct V {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) normal: vec3<f32>,
}

@vertex
fn vs(@location(0) p: vec3<f32>, @location(1) n: vec3<f32>, @location(2) c: vec3<f32>) -> V {
    var o: V;
    o.pos = u.mvp * vec4<f32>(p, 1.0);
    o.normal = (u.model * vec4<f32>(n, 0.0)).xyz;
    o.color = c;
    return o;
}

@fragment
fn fs(i: V) -> @location(0) vec4<f32> {
    let light = normalize(vec3<f32>(0.35, 0.55, 0.75));
    let diffuse = max(dot(normalize(i.normal), light), 0.0);
    return vec4<f32>(i.color * (0.25 + 0.75 * diffuse), 1.0);
}
"#;

/// Face do cubo: normal, eixo u, eixo v, cor.
type Face = ([f32; 3], [f32; 3], [f32; 3], [f32; 3]);

/// 6 faces × 4 vértices: posição, normal, cor (9 floats).
fn cube() -> (Vec<f32>, Vec<u16>) {
    let faces: [Face; 6] = [
        // normal, eixo u, eixo v, cor
        (
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.95, 0.35, 0.25],
        ),
        (
            [0.0, 0.0, -1.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.25, 0.65, 0.95],
        ),
        (
            [1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0],
            [0.0, 1.0, 0.0],
            [0.35, 0.85, 0.4],
        ),
        (
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
            [0.95, 0.8, 0.25],
        ),
        (
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0],
            [0.8, 0.4, 0.9],
        ),
        (
            [0.0, -1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.9, 0.9, 0.9],
        ),
    ];
    let mut v = Vec::with_capacity(6 * 4 * 9);
    let mut idx = Vec::with_capacity(36);
    for (f, (n, a, b, c)) in faces.iter().enumerate() {
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            for k in 0..3 {
                v.push(0.5 * (n[k] + su * a[k] + sv * b[k]));
            }
            v.extend_from_slice(n);
            v.extend_from_slice(c);
        }
        let base = (f * 4) as u16;
        // Anti-horário visto de fora (a frente do WebGPU).
        idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (v, idx)
}

type Mat = [[f32; 4]; 4]; // por colunas, como o WGSL

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut o = [[0.0; 4]; 4];
    for (c, col) in o.iter_mut().enumerate() {
        for (r, x) in col.iter_mut().enumerate() {
            *x = (0..4).map(|k| a[k][r] * b[c][k]).sum();
        }
    }
    o
}

fn rotation(ax: f32, ay: f32) -> Mat {
    let (sx, cx) = ax.sin_cos();
    let (sy, cy) = ay.sin_cos();
    let rx = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, cx, sx, 0.0],
        [0.0, -sx, cx, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let ry = [
        [cy, 0.0, -sy, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [sy, 0.0, cy, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    mul(&ry, &rx)
}

/// Perspectiva do WebGPU (profundidade de 0 a 1), câmera em z = +2,6.
fn view_projection() -> Mat {
    let (fov, aspect, near, far) = (1.0f32, W as f32 / H as f32, 0.1f32, 10.0f32);
    let f = 1.0 / (fov / 2.0).tan();
    let proj = [
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, far / (near - far), -1.0],
        [0.0, 0.0, near * far / (near - far), 0.0],
    ];
    let view = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, -2.6, 1.0],
    ];
    mul(&proj, &view)
}

fn mat_bytes(m: &Mat) -> Vec<u8> {
    gpu::f32_bytes(&m.concat())
}

struct Cube;

impl App for Cube {
    fn run() -> Result<(), String> {
        let limit: Option<u32> = env::args()
            .get(1)
            .and_then(|a| a.parse().ok())
            .or((host::info().edition == Edition::Linux).then_some(30));
        let adapter = gpu::request_device()?;
        log::info(&format!("GPU: {adapter}"));
        let surface = Surface::new("Cubo 3D (WebGPU)", W, H)?;

        let shader = gpu::create_shader_module(SHADER)?;
        let (verts, idx) = cube();
        let vb = gpu::buffer_with(&gpu::f32_bytes(&verts), gpu::usage::VERTEX)?;
        let ib_bytes: Vec<u8> = idx.iter().flat_map(|i| i.to_le_bytes()).collect();
        let ib = gpu::buffer_with(&ib_bytes, gpu::usage::INDEX)?;
        let ub = gpu::create_buffer(128, gpu::usage::UNIFORM | gpu::usage::COPY_DST)?;
        let color = gpu::create_texture(W, H, TextureFormat::Bgra8unorm)?;
        let depth = gpu::create_texture(W, H, TextureFormat::Depth32float)?;
        let attr = |format, offset, shader_location| VertexAttribute {
            format,
            offset,
            shader_location,
        };
        let layout = VertexBufferLayout {
            array_stride: 36,
            step_instance: false,
            attributes: vec![
                attr(VertexFormat::Float32x3, 0, 0),
                attr(VertexFormat::Float32x3, 12, 1),
                attr(VertexFormat::Float32x3, 24, 2),
            ],
        };
        let state = PipelineState {
            target_format: TextureFormat::Bgra8unorm,
            topology: PrimitiveTopology::TriangleList,
            cull_mode: CullMode::Back,
            depth_compare: CompareFunction::Less,
            flags: PipelineFlags::FRONT_FACE_CCW
                | PipelineFlags::DEPTH_TEST
                | PipelineFlags::DEPTH_WRITE,
        };
        let pipeline = gpu::create_render_pipeline(shader, "vs", "fs", &[layout], state)?;
        let group = gpu::create_bind_group(
            pipeline,
            0,
            &[gpu::BindEntry {
                binding: 0,
                buffer: ub,
            }],
        )?;
        let vp = view_projection();

        let (mut ax, mut ay) = (0.5f32, 0.0f32);
        let (mut dx, mut dy) = (0.013f32, 0.021f32);
        let mut paused = false;
        let mut frames = 0u32;
        let start = time::monotonic_ns();
        loop {
            while let Some(ev) = input::poll() {
                match ev.kind {
                    EventKind::Close => {
                        log::info("fechado pelo usuário");
                        return Ok(());
                    }
                    // HID: espaço = 44; setas: 79 →, 80 ←, 81 ↓, 82 ↑.
                    EventKind::KeyDown => match ev.code {
                        44 => paused = !paused,
                        79 => dy += 0.01,
                        80 => dy -= 0.01,
                        81 => dx += 0.01,
                        82 => dx -= 0.01,
                        _ => {}
                    },
                    _ => {}
                }
            }
            if !paused {
                ax += dx * 4.0;
                ay += dy * 4.0;
            }
            let model = rotation(ax, ay);
            let mut u = mat_bytes(&mul(&vp, &model));
            u.extend(mat_bytes(&model));
            gpu::write_buffer(ub, 0, &u)?;

            let clear = Color {
                r: 0.08,
                g: 0.09,
                b: 0.16,
                a: 1.0,
            };
            let mut pass = gpu::RenderPass::begin(color, Some(clear), Some((depth, Some(1.0))))?;
            pass.set_pipeline(pipeline)?;
            pass.set_bind_group(0, group)?;
            pass.set_vertex_buffer(0, vb)?;
            pass.set_index_buffer(ib, IndexFormat::Uint16)?;
            pass.draw_indexed(idx.len() as u32, 1, 0, 0)?;
            pass.finish()?;
            gpu::present(color, &surface)?;
            frames += 1;
            if limit.is_some_and(|n| frames >= n) {
                break;
            }
            if paused {
                let _ = input::wait(100);
            }
        }
        let ms = (time::monotonic_ns() - start) / 1_000_000;
        log::info(&format!("{frames} quadros de {W}x{H} em {ms} ms"));
        Ok(())
    }
}

sora_sdk::export_app!(Cube);
