//! GPU por software do SORAOS (fase C7): um subconjunto do WebGPU, com
//! shaders em WGSL.
//!
//! - O WGSL é compilado e validado pelo naga (o mesmo front-end do wgpu) e a
//!   IR é **interpretada** ([`interp`]) — sem JIT, sem SSE (no Core o runtime
//!   de apps é `x86_64-unknown-none`, ponto flutuante por software).
//! - Pipeline de render: vértices de buffers (atributos f32/u32/i32/unorm8),
//!   índices u16/u32, triângulos (lista ou faixa), recorte no volume de visão,
//!   culling, rasterização com regra top-left, profundidade (`depth32float`),
//!   varyings com correção de perspectiva (ou `linear`/`flat`), mistura alfa.
//! - Recursos: buffers `uniform` e `storage` só de leitura (bind groups com
//!   layout automático). Texturas como entrada de shader ainda não.
//! - Limites para código não confiável: tamanhos de buffer/textura, total de
//!   memória, vértices por draw e passos por invocação de shader.
//!
//! [`Device`] guarda os objetos de um app, identificados por números `u32`
//! (como as superfícies, ADR-009). O mesmo código serve o Core (runtime em
//! ring 3) e a Linux Edition (`sorad`) — ver ADR-017.

#![no_std]

extern crate alloc;

pub mod interp;
pub mod raster;
pub mod shader;
pub mod value;

#[cfg(test)]
mod tests;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use naga::ShaderStage;

use crate::raster::{ColorTarget, DepthTarget, Draw, DrawInput, Stats, Varying};
use crate::shader::{Resource, Shader, Shape, Slot, Stage};
use crate::value::Val;

/// Nome do adaptador.
pub const ADAPTER_NAME: &str = "SORAOS software (WGSL interpretado)";

/// Maior lado de textura.
pub const MAX_TEXTURE: u32 = 4096;
/// Maior buffer.
pub const MAX_BUFFER: u64 = 16 * 1024 * 1024;
/// Memória total de buffers e texturas de um app.
pub const MAX_MEMORY: usize = 96 * 1024 * 1024;
/// Objetos vivos por app.
pub const MAX_OBJECTS: usize = 4096;
/// Vértices (× instâncias) por draw.
pub const MAX_DRAW_VERTICES: u64 = 1 << 20;

/// Uso de buffer (bits, como no WebGPU).
pub mod usage {
    pub const COPY_DST: u32 = 0x0008;
    pub const INDEX: u32 = 0x0010;
    pub const VERTEX: u32 = 0x0020;
    pub const UNIFORM: u32 = 0x0040;
    pub const STORAGE: u32 = 0x0080;
    pub const ALL: u32 = COPY_DST | INDEX | VERTEX | UNIFORM | STORAGE;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Rgba8Unorm,
    Bgra8Unorm,
    Depth32Float,
}

impl Format {
    pub fn from_index(i: u32) -> Option<Self> {
        [Self::Rgba8Unorm, Self::Bgra8Unorm, Self::Depth32Float]
            .get(i as usize)
            .copied()
    }
    pub fn is_color(self) -> bool {
        self != Self::Depth32Float
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VertexFormat {
    Float32,
    Float32x2,
    Float32x3,
    Float32x4,
    Uint32,
    Sint32,
    Unorm8x4,
}

impl VertexFormat {
    pub fn from_index(i: u32) -> Option<Self> {
        [
            Self::Float32,
            Self::Float32x2,
            Self::Float32x3,
            Self::Float32x4,
            Self::Uint32,
            Self::Sint32,
            Self::Unorm8x4,
        ]
        .get(i as usize)
        .copied()
    }
    pub fn size(self) -> u32 {
        match self {
            Self::Float32 | Self::Uint32 | Self::Sint32 | Self::Unorm8x4 => 4,
            Self::Float32x2 => 8,
            Self::Float32x3 => 12,
            Self::Float32x4 => 16,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topology {
    TriangleList,
    TriangleStrip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cull {
    None,
    Front,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

impl Compare {
    pub fn from_index(i: u32) -> Option<Self> {
        [
            Self::Never,
            Self::Less,
            Self::Equal,
            Self::LessEqual,
            Self::Greater,
            Self::NotEqual,
            Self::GreaterEqual,
            Self::Always,
        ]
        .get(i as usize)
        .copied()
    }
}

/// Layout de um vertex buffer.
#[derive(Debug, Clone, Copy)]
pub struct VertexBuffer {
    pub stride: u32,
    /// Avança por instância (e não por vértice).
    pub instance: bool,
}

/// Um atributo de vértice.
#[derive(Debug, Clone, Copy)]
pub struct VertexAttribute {
    pub buffer: u32,
    pub format: VertexFormat,
    pub offset: u32,
    pub location: u32,
}

/// Estado fixo do pipeline.
#[derive(Debug, Clone, Copy)]
pub struct PipelineState {
    pub format: Format,
    pub topology: Topology,
    pub cull: Cull,
    pub front_ccw: bool,
    /// Teste de profundidade (comparação, grava?) — `None` = sem.
    pub depth: Option<(Compare, bool)>,
    pub blend: bool,
}

/// Pipeline de render pronto.
pub struct Pipeline {
    pub shader: Arc<Shader>,
    pub vs: Stage,
    pub fs: Stage,
    pub buffers: Vec<VertexBuffer>,
    pub attributes: Vec<VertexAttribute>,
    pub state: PipelineState,
    pub varyings: Vec<Varying>,
    pub resources: Vec<Resource>,
}

struct Buffer {
    data: Vec<u8>,
    usage: u32,
}

struct Texture {
    width: u32,
    height: u32,
    format: Format,
    data: Vec<u8>,
}

struct BindGroup {
    pipeline: u32,
    group: u32,
    /// (binding, buffer)
    entries: Vec<(u32, u32)>,
}

#[derive(Clone)]
enum Cmd {
    Begin {
        color: u32,
        clear: Option<[f32; 4]>,
        depth: Option<u32>,
        clear_depth: Option<f32>,
    },
    Pipeline(u32),
    BindGroup(u32, u32),
    Vertex(u32, u32, u64),
    Index(u32, u32, u64),
    Draw(Draw),
    End,
}

struct Encoder {
    cmds: Vec<Cmd>,
    in_pass: bool,
    error: Option<String>,
}

enum Object {
    Shader(Arc<Shader>),
    Buffer(Buffer),
    Texture(Texture),
    Pipeline(Arc<Pipeline>),
    BindGroup(BindGroup),
    Encoder(Encoder),
}

impl Object {
    fn bytes(&self) -> usize {
        match self {
            Object::Buffer(b) => b.data.len(),
            Object::Texture(t) => t.data.len(),
            _ => 0,
        }
    }
}

pub type Res<T> = Result<T, String>;

/// A GPU de software de um app.
#[derive(Default)]
pub struct Device {
    objects: BTreeMap<u32, Object>,
    next: u32,
    memory: usize,
    pub stats: Stats,
}

impl Device {
    pub fn new() -> Self {
        Self::default()
    }

    fn insert(&mut self, o: Object) -> Res<u32> {
        if self.objects.len() >= MAX_OBJECTS {
            return Err("objetos de GPU demais".into());
        }
        let bytes = o.bytes();
        if self.memory + bytes > MAX_MEMORY {
            return Err("memória de GPU esgotada".into());
        }
        self.memory += bytes;
        self.next = self.next.wrapping_add(1).max(1);
        while self.objects.contains_key(&self.next) {
            self.next = self.next.wrapping_add(1).max(1);
        }
        self.objects.insert(self.next, o);
        Ok(self.next)
    }

    /// Destrói um objeto (identificadores inválidos são ignorados).
    pub fn destroy(&mut self, id: u32) {
        if let Some(o) = self.objects.remove(&id) {
            self.memory -= o.bytes();
        }
    }

    pub fn create_shader(&mut self, code: &str) -> Res<u32> {
        let sh = shader::compile(code)?;
        self.insert(Object::Shader(Arc::new(sh)))
    }

    pub fn create_buffer(&mut self, size: u64, usage: u32) -> Res<u32> {
        if size == 0 || size > MAX_BUFFER {
            return Err(format!("tamanho de buffer inválido: {size}"));
        }
        if usage == 0 || usage & !usage::ALL != 0 {
            return Err(format!("uso de buffer inválido: {usage:#x}"));
        }
        self.insert(Object::Buffer(Buffer {
            data: vec![0; size as usize],
            usage,
        }))
    }

    pub fn write_buffer(&mut self, id: u32, offset: u64, data: &[u8]) -> Res<()> {
        let Some(Object::Buffer(b)) = self.objects.get_mut(&id) else {
            return Err(format!("buffer inexistente: {id}"));
        };
        if b.usage & usage::COPY_DST == 0 {
            return Err("buffer sem uso copy-dst".into());
        }
        let start = usize::try_from(offset).map_err(|_| "deslocamento inválido")?;
        let end = start
            .checked_add(data.len())
            .filter(|&e| e <= b.data.len())
            .ok_or("escrita além do fim do buffer")?;
        b.data[start..end].copy_from_slice(data);
        Ok(())
    }

    pub fn create_texture(&mut self, width: u32, height: u32, format: Format) -> Res<u32> {
        if width == 0 || height == 0 || width > MAX_TEXTURE || height > MAX_TEXTURE {
            return Err(format!("tamanho de textura inválido: {width}x{height}"));
        }
        let n = width as usize * height as usize * 4;
        let data = if format == Format::Depth32Float {
            // Profundidade guardada como f32 (1.0 = mais longe).
            1.0f32.to_le_bytes().repeat(n / 4)
        } else {
            vec![0; n]
        };
        self.insert(Object::Texture(Texture {
            width,
            height,
            format,
            data,
        }))
    }

    /// (largura, altura, formato) de uma textura.
    pub fn texture_info(&self, id: u32) -> Res<(u32, u32, Format)> {
        match self.objects.get(&id) {
            Some(Object::Texture(t)) => Ok((t.width, t.height, t.format)),
            _ => Err(format!("textura inexistente: {id}")),
        }
    }

    /// Pixels de uma textura de cor no formato dela (4 bytes por pixel), ou a
    /// profundidade em f32 little-endian.
    pub fn read_texture(&self, id: u32) -> Res<Vec<u8>> {
        match self.objects.get(&id) {
            Some(Object::Texture(t)) => Ok(t.data.clone()),
            _ => Err(format!("textura inexistente: {id}")),
        }
    }

    /// Pixels de uma textura de cor em BGRA8 (o formato das superfícies).
    pub fn texture_bgra(&self, id: u32) -> Res<(u32, u32, Vec<u8>)> {
        let Some(Object::Texture(t)) = self.objects.get(&id) else {
            return Err(format!("textura inexistente: {id}"));
        };
        let mut px = t.data.clone();
        match t.format {
            Format::Bgra8Unorm => {}
            Format::Rgba8Unorm => {
                for p in px.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
            }
            Format::Depth32Float => return Err("textura de profundidade não é imagem".into()),
        }
        Ok((t.width, t.height, px))
    }

    /// Entrega os pixels de uma textura de cor em BGRA8 por pedaços (`deslocamento`, bytes),
    /// sem montar uma cópia inteira: o destino (por exemplo, um buffer compartilhado com o
    /// compositor) recebe direto. Devolve (largura, altura).
    pub fn write_texture_bgra(&self, id: u32, mut sink: impl FnMut(usize, &[u8])) -> Res<(u32, u32)> {
        let Some(Object::Texture(t)) = self.objects.get(&id) else {
            return Err(format!("textura inexistente: {id}"));
        };
        if t.format == Format::Depth32Float {
            return Err("textura de profundidade não é imagem".into());
        }
        let swap = t.format == Format::Rgba8Unorm;
        let mut tmp = [0u8; 4096];
        let mut off = 0;
        for chunk in t.data.chunks(tmp.len()) {
            let out = &mut tmp[..chunk.len()];
            out.copy_from_slice(chunk);
            if swap {
                for p in out.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
            }
            sink(off, out);
            off += chunk.len();
        }
        Ok((t.width, t.height))
    }

    pub fn create_pipeline(
        &mut self,
        shader: u32,
        vs_entry: &str,
        fs_entry: &str,
        buffers: &[VertexBuffer],
        attributes: &[VertexAttribute],
        state: PipelineState,
    ) -> Res<u32> {
        let Some(Object::Shader(sh)) = self.objects.get(&shader) else {
            return Err(format!("shader inexistente: {shader}"));
        };
        let sh = sh.clone();
        if !state.format.is_color() {
            return Err("o alvo de cor precisa ser rgba8unorm ou bgra8unorm".into());
        }
        if buffers.len() > 8 || attributes.len() > 16 {
            return Err("vertex buffers ou atributos demais".into());
        }
        for b in buffers {
            if b.stride > 2048 {
                return Err("array-stride grande demais".into());
            }
        }
        let vs = shader::stage(&sh, vs_entry, ShaderStage::Vertex)?;
        let fs = shader::stage(&sh, fs_entry, ShaderStage::Fragment)?;
        // Atributos: cada entrada do vértice precisa de um.
        for a in attributes {
            let b = buffers
                .get(a.buffer as usize)
                .ok_or_else(|| format!("atributo no slot {} sem buffer", a.buffer))?;
            if b.stride != 0 && a.offset + a.format.size() > b.stride {
                return Err(format!("atributo {} passa do array-stride", a.location));
            }
        }
        let each_io = |s: &Shape| -> Vec<shader::Io> {
            match s {
                Shape::One(io) => vec![*io],
                Shape::Struct(_, ios) => ios.clone(),
            }
        };
        for io in vs.inputs.iter().flat_map(each_io) {
            if let Slot::Location(loc) = io.slot
                && !attributes.iter().any(|a| a.location == loc)
            {
                return Err(format!("o vértice lê @location({loc}) e não há atributo"));
            }
        }
        // Varyings: o que o fragmento lê precisa sair do vértice.
        let vs_out: Vec<shader::Io> = vs.output.iter().flat_map(each_io).collect();
        if !vs_out.iter().any(|io| io.slot == Slot::Position) {
            return Err("o vértice não escreve @builtin(position)".into());
        }
        let m = &sh.module;
        let mut varyings = Vec::new();
        for io in fs.inputs.iter().flat_map(each_io) {
            if let Slot::Location(loc) = io.slot {
                if !vs_out.iter().any(|o| o.slot == Slot::Location(loc)) {
                    return Err(format!(
                        "o fragmento lê @location({loc}) que o vértice não escreve"
                    ));
                }
                let (n, kind) = match m.types[io.ty].inner {
                    naga::TypeInner::Scalar(s) => (1, s.kind),
                    naga::TypeInner::Vector { size, scalar } => (size as usize, scalar.kind),
                    _ => return Err("varying de tipo não suportado".into()),
                };
                varyings.push(Varying {
                    location: loc,
                    n,
                    kind,
                    flat: io.flat || kind != naga::ScalarKind::Float,
                    linear: io.linear,
                });
            }
        }
        let fs_out: Vec<shader::Io> = fs.output.iter().flat_map(each_io).collect();
        if !fs_out.iter().any(|io| io.slot == Slot::Location(0)) {
            return Err("o fragmento não escreve @location(0)".into());
        }
        let resources = shader::resources(&sh)?;
        self.insert(Object::Pipeline(Arc::new(Pipeline {
            shader: sh,
            vs,
            fs,
            buffers: buffers.to_vec(),
            attributes: attributes.to_vec(),
            state,
            varyings,
            resources,
        })))
    }

    /// Bind group (layout automático do pipeline): `entries` = (binding, buffer).
    pub fn create_bind_group(
        &mut self,
        pipeline: u32,
        group: u32,
        entries: &[(u32, u32)],
    ) -> Res<u32> {
        let Some(Object::Pipeline(p)) = self.objects.get(&pipeline) else {
            return Err(format!("pipeline inexistente: {pipeline}"));
        };
        for r in p.resources.iter().filter(|r| r.group == group) {
            let &(_, buf) = entries
                .iter()
                .find(|(b, _)| *b == r.binding)
                .ok_or_else(|| format!("falta @binding({}) do @group({group})", r.binding))?;
            let Some(Object::Buffer(b)) = self.objects.get(&buf) else {
                return Err(format!("buffer inexistente: {buf}"));
            };
            let need = if r.uniform {
                usage::UNIFORM
            } else {
                usage::STORAGE
            };
            if b.usage & need == 0 {
                return Err(format!(
                    "buffer {buf} sem o uso necessário para @binding({})",
                    r.binding
                ));
            }
            if (b.data.len() as u64) < r.size as u64 {
                return Err(format!(
                    "buffer {buf} menor que o tipo de @binding({})",
                    r.binding
                ));
            }
        }
        if entries.len() > 16 {
            return Err("entradas demais no bind group".into());
        }
        self.insert(Object::BindGroup(BindGroup {
            pipeline,
            group,
            entries: entries.to_vec(),
        }))
    }

    pub fn create_encoder(&mut self) -> Res<u32> {
        self.insert(Object::Encoder(Encoder {
            cmds: Vec::new(),
            in_pass: false,
            error: None,
        }))
    }

    fn encoder(&mut self, id: u32) -> Res<&mut Encoder> {
        match self.objects.get_mut(&id) {
            Some(Object::Encoder(e)) => Ok(e),
            _ => Err(format!("encoder inexistente: {id}")),
        }
    }

    /// Grava um comando; um erro invalida o encoder (como no WebGPU, o
    /// `submit` falha com a primeira mensagem).
    fn record(&mut self, id: u32, cmd: Cmd, in_pass: bool) -> Res<()> {
        let e = self.encoder(id)?;
        if e.cmds.len() >= 65536 {
            e.error
                .get_or_insert_with(|| "comandos demais no encoder".into());
        }
        let r = if e.in_pass != in_pass {
            Err(String::from(if in_pass {
                "comando fora de uma render pass"
            } else {
                "render pass já aberta"
            }))
        } else {
            Ok(())
        };
        if let Err(msg) = &r {
            e.error.get_or_insert_with(|| msg.clone());
            return r;
        }
        match cmd {
            Cmd::Begin { .. } => e.in_pass = true,
            Cmd::End => e.in_pass = false,
            _ => {}
        }
        e.cmds.push(cmd);
        Ok(())
    }

    pub fn begin_render_pass(
        &mut self,
        encoder: u32,
        color: u32,
        clear: Option<[f32; 4]>,
        depth: Option<u32>,
        clear_depth: Option<f32>,
    ) -> Res<()> {
        self.record(
            encoder,
            Cmd::Begin {
                color,
                clear,
                depth,
                clear_depth,
            },
            false,
        )
    }
    pub fn set_pipeline(&mut self, encoder: u32, pipeline: u32) -> Res<()> {
        self.record(encoder, Cmd::Pipeline(pipeline), true)
    }
    pub fn set_bind_group(&mut self, encoder: u32, index: u32, group: u32) -> Res<()> {
        self.record(encoder, Cmd::BindGroup(index, group), true)
    }
    pub fn set_vertex_buffer(
        &mut self,
        encoder: u32,
        slot: u32,
        buffer: u32,
        offset: u64,
    ) -> Res<()> {
        self.record(encoder, Cmd::Vertex(slot, buffer, offset), true)
    }
    /// `format`: 0 = uint16, 1 = uint32.
    pub fn set_index_buffer(
        &mut self,
        encoder: u32,
        buffer: u32,
        format: u32,
        offset: u64,
    ) -> Res<()> {
        let width = match format {
            0 => 2,
            1 => 4,
            _ => return Err("formato de índice inválido".into()),
        };
        self.record(encoder, Cmd::Index(buffer, width, offset), true)
    }
    pub fn draw(
        &mut self,
        encoder: u32,
        count: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) -> Res<()> {
        self.record(
            encoder,
            Cmd::Draw(Draw {
                count,
                instances,
                first,
                first_instance,
                base_vertex: 0,
                indexed: false,
            }),
            true,
        )
    }
    pub fn draw_indexed(
        &mut self,
        encoder: u32,
        count: u32,
        instances: u32,
        first: u32,
        base_vertex: i32,
        first_instance: u32,
    ) -> Res<()> {
        self.record(
            encoder,
            Cmd::Draw(Draw {
                count,
                instances,
                first,
                first_instance,
                base_vertex,
                indexed: true,
            }),
            true,
        )
    }
    pub fn end_render_pass(&mut self, encoder: u32) -> Res<()> {
        self.record(encoder, Cmd::End, true)
    }

    /// Executa os comandos do encoder (e o destrói).
    pub fn submit(&mut self, encoder: u32) -> Res<()> {
        let e = match self.objects.remove(&encoder) {
            Some(Object::Encoder(e)) => e,
            Some(other) => {
                self.objects.insert(encoder, other);
                return Err(format!("encoder inexistente: {encoder}"));
            }
            None => return Err(format!("encoder inexistente: {encoder}")),
        };
        if let Some(msg) = e.error {
            return Err(msg);
        }
        if e.in_pass {
            return Err("render pass não terminada".into());
        }
        let mut i = 0;
        while i < e.cmds.len() {
            let Cmd::Begin {
                color,
                clear,
                depth,
                clear_depth,
            } = e.cmds[i]
            else {
                return Err("comando fora de uma render pass".into());
            };
            let end = e.cmds[i..]
                .iter()
                .position(|c| matches!(c, Cmd::End))
                .map(|k| i + k)
                .ok_or("render pass não terminada")?;
            self.run_pass(color, clear, depth, clear_depth, &e.cmds[i + 1..end])?;
            i = end + 1;
        }
        Ok(())
    }

    fn run_pass(
        &mut self,
        color_id: u32,
        clear: Option<[f32; 4]>,
        depth_id: Option<u32>,
        clear_depth: Option<f32>,
        cmds: &[Cmd],
    ) -> Res<()> {
        // Os alvos saem da tabela durante a passada (o resto é só leitura).
        let mut color = match self.objects.remove(&color_id) {
            Some(Object::Texture(t)) if t.format.is_color() => t,
            Some(other) => {
                self.objects.insert(color_id, other);
                return Err(format!("alvo de cor inválido: {color_id}"));
            }
            None => return Err(format!("textura inexistente: {color_id}")),
        };
        let mut depth = match depth_id {
            None => None,
            Some(id) => match self.objects.remove(&id) {
                Some(Object::Texture(t))
                    if t.format == Format::Depth32Float
                        && t.width == color.width
                        && t.height == color.height =>
                {
                    Some(t)
                }
                Some(other) => {
                    self.objects.insert(id, other);
                    self.objects.insert(color_id, Object::Texture(color));
                    return Err(format!("alvo de profundidade inválido: {id}"));
                }
                None => {
                    self.objects.insert(color_id, Object::Texture(color));
                    return Err(format!("textura inexistente: {id}"));
                }
            },
        };
        let r = self.pass_body(&mut color, depth.as_mut(), clear, clear_depth, cmds);
        self.objects.insert(color_id, Object::Texture(color));
        if let (Some(id), Some(d)) = (depth_id, depth) {
            self.objects.insert(id, Object::Texture(d));
        }
        r
    }

    fn pass_body(
        &mut self,
        color: &mut Texture,
        mut depth: Option<&mut Texture>,
        clear: Option<[f32; 4]>,
        clear_depth: Option<f32>,
        cmds: &[Cmd],
    ) -> Res<()> {
        if let Some(c) = clear {
            let to = |x: f32| libm::roundf(x.clamp(0.0, 1.0) * 255.0) as u8;
            let px = match color.format {
                Format::Bgra8Unorm => [to(c[2]), to(c[1]), to(c[0]), to(c[3])],
                _ => [to(c[0]), to(c[1]), to(c[2]), to(c[3])],
            };
            for p in color.data.chunks_exact_mut(4) {
                p.copy_from_slice(&px);
            }
        }
        if let (Some(d), Some(v)) = (depth.as_deref_mut(), clear_depth) {
            let b = v.clamp(0.0, 1.0).to_le_bytes();
            for p in d.data.chunks_exact_mut(4) {
                p.copy_from_slice(&b);
            }
        }
        let mut pipeline: Option<Arc<Pipeline>> = None;
        let mut groups: BTreeMap<u32, u32> = BTreeMap::new();
        let mut vertex: [Option<(u32, u64)>; 8] = [None; 8];
        let mut index: Option<(u32, u32, u64)> = None;
        for cmd in cmds {
            match *cmd {
                Cmd::Pipeline(id) => match self.objects.get(&id) {
                    Some(Object::Pipeline(p)) => pipeline = Some(p.clone()),
                    _ => return Err(format!("pipeline inexistente: {id}")),
                },
                Cmd::BindGroup(i, g) => {
                    groups.insert(i, g);
                }
                Cmd::Vertex(slot, b, off) => {
                    *vertex
                        .get_mut(slot as usize)
                        .ok_or("slot de vértice inválido")? = Some((b, off));
                }
                Cmd::Index(b, w, off) => index = Some((b, w, off)),
                Cmd::Draw(d) => {
                    let p = pipeline.clone().ok_or("draw sem set-pipeline")?;
                    let total = d.count as u64 * d.instances as u64;
                    if total > MAX_DRAW_VERTICES {
                        return Err("vértices demais num draw".into());
                    }
                    self.exec_draw(&p, &groups, &vertex, index, d, color, depth.as_deref_mut())?;
                }
                Cmd::Begin { .. } | Cmd::End => {}
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_draw(
        &mut self,
        p: &Pipeline,
        groups: &BTreeMap<u32, u32>,
        vertex: &[Option<(u32, u64)>; 8],
        index: Option<(u32, u32, u64)>,
        d: Draw,
        color: &mut Texture,
        depth: Option<&mut Texture>,
    ) -> Res<()> {
        if color.format != p.state.format {
            return Err("formato do alvo diferente do pipeline".into());
        }
        if p.state.depth.is_some() && depth.is_none() {
            return Err("pipeline com profundidade e passada sem alvo de profundidade".into());
        }
        // Globais dos bind groups.
        let m = &p.shader.module;
        let mut ro: Vec<Option<Val>> = vec![None; m.global_variables.len()];
        for r in &p.resources {
            let gid = groups
                .get(&r.group)
                .ok_or_else(|| format!("@group({}) sem bind group", r.group))?;
            let Some(Object::BindGroup(g)) = self.objects.get(gid) else {
                return Err(format!("bind group inexistente: {gid}"));
            };
            if g.group != r.group
                || !matches!(self.objects.get(&g.pipeline), Some(Object::Pipeline(_)))
            {
                return Err(format!("bind group {gid} não é do @group({})", r.group));
            }
            let &(_, buf) = g
                .entries
                .iter()
                .find(|(b, _)| *b == r.binding)
                .ok_or("binding faltando no bind group")?;
            let Some(Object::Buffer(b)) = self.objects.get(&buf) else {
                return Err(format!("buffer inexistente: {buf}"));
            };
            ro[r.global] = Some(shader::decode(m, r.ty, &b.data, 0)?);
        }
        let mut vbufs: Vec<Option<(&[u8], u64)>> = Vec::with_capacity(8);
        for v in vertex.iter() {
            vbufs.push(match v {
                Some((id, off)) => match self.objects.get(id) {
                    Some(Object::Buffer(b)) if b.usage & usage::VERTEX != 0 => {
                        Some((&b.data[..], *off))
                    }
                    _ => return Err(format!("vertex buffer inválido: {id}")),
                },
                None => None,
            });
        }
        let ibuf = match (d.indexed, index) {
            (false, _) => None,
            (true, None) => return Err("draw-indexed sem set-index-buffer".into()),
            (true, Some((id, w, off))) => match self.objects.get(&id) {
                Some(Object::Buffer(b)) if b.usage & usage::INDEX != 0 => {
                    Some((&b.data[..], w, off))
                }
                _ => return Err(format!("index buffer inválido: {id}")),
            },
        };
        let input = DrawInput {
            vertex: &vbufs,
            index: ibuf,
            ro: &ro,
        };
        let mut ct = ColorTarget {
            width: color.width,
            height: color.height,
            format: color.format,
            data: &mut color.data,
        };
        // Profundidade guardada em bytes; o rasterizador trabalha em f32.
        let mut dvals: Option<Vec<f32>> = depth.as_ref().map(|t| {
            t.data
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect()
        });
        let mut dt = dvals.as_mut().map(|v| DepthTarget { data: v });
        let mut stats = self.stats;
        let r = raster::draw(p, &input, d, &mut ct, dt.as_mut(), &mut stats);
        self.stats = stats;
        if let (Some(t), Some(v)) = (depth, dvals) {
            for (b, z) in t.data.chunks_exact_mut(4).zip(v) {
                b.copy_from_slice(&z.to_le_bytes());
            }
        }
        r
    }
}
