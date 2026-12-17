//! `sora:app/webgpu` (A5) na Linux Edition: a mesma GPU de software do Core
//! (`sora-gpu`, WGSL interpretado). A GPU de verdade (wgpu sobre Vulkan) é a
//! fase L4; até lá as duas edições desenham igual, pixel a pixel.

use sora_gpu::{
    Compare, Cull, Device, Format, PipelineState, Topology, VertexAttribute, VertexBuffer,
};
use sora_host_common::Capability;

use crate::AppState;
use crate::sora::app::webgpu as w;

type R<T> = wasmtime::Result<Result<T, String>>;

const IFACE: &str = "sora:app/webgpu";

fn format(f: w::TextureFormat) -> Format {
    match f {
        w::TextureFormat::Rgba8unorm => Format::Rgba8Unorm,
        w::TextureFormat::Bgra8unorm => Format::Bgra8Unorm,
        w::TextureFormat::Depth32float => Format::Depth32Float,
    }
}

fn vertex_format(f: w::VertexFormat) -> sora_gpu::VertexFormat {
    use sora_gpu::VertexFormat as V;
    match f {
        w::VertexFormat::Float32 => V::Float32,
        w::VertexFormat::Float32x2 => V::Float32x2,
        w::VertexFormat::Float32x3 => V::Float32x3,
        w::VertexFormat::Float32x4 => V::Float32x4,
        w::VertexFormat::Uint32 => V::Uint32,
        w::VertexFormat::Sint32 => V::Sint32,
        w::VertexFormat::Unorm8x4 => V::Unorm8x4,
    }
}

fn compare(c: w::CompareFunction) -> Compare {
    use w::CompareFunction as C;
    match c {
        C::Never => Compare::Never,
        C::Less => Compare::Less,
        C::Equal => Compare::Equal,
        C::LessEqual => Compare::LessEqual,
        C::Greater => Compare::Greater,
        C::NotEqual => Compare::NotEqual,
        C::GreaterEqual => Compare::GreaterEqual,
        C::Always => Compare::Always,
    }
}

fn state(s: &w::PipelineState) -> PipelineState {
    let f = s.flags;
    PipelineState {
        format: format(s.target_format),
        topology: match s.topology {
            w::PrimitiveTopology::TriangleList => Topology::TriangleList,
            w::PrimitiveTopology::TriangleStrip => Topology::TriangleStrip,
        },
        cull: match s.cull_mode {
            w::CullMode::None => Cull::None,
            w::CullMode::Front => Cull::Front,
            w::CullMode::Back => Cull::Back,
        },
        front_ccw: f.contains(w::PipelineFlags::FRONT_FACE_CCW),
        depth: f.contains(w::PipelineFlags::DEPTH_TEST).then(|| {
            (
                compare(s.depth_compare),
                f.contains(w::PipelineFlags::DEPTH_WRITE),
            )
        }),
        blend: f.contains(w::PipelineFlags::BLEND),
    }
}

/// Achata os layouts (atributos com o slot do buffer).
pub(crate) fn layouts(
    buffers: &[w::VertexBufferLayout],
) -> (Vec<VertexBuffer>, Vec<VertexAttribute>) {
    let mut bufs = Vec::with_capacity(buffers.len());
    let mut attrs = Vec::new();
    for (slot, b) in buffers.iter().enumerate() {
        bufs.push(VertexBuffer {
            stride: b.array_stride,
            instance: b.step_instance,
        });
        for a in &b.attributes {
            attrs.push(VertexAttribute {
                buffer: slot as u32,
                format: vertex_format(a.format),
                offset: a.offset,
                location: a.shader_location,
            });
        }
    }
    (bufs, attrs)
}

impl AppState {
    fn gpu(&mut self) -> wasmtime::Result<Result<&mut Device, String>> {
        self.require(Capability::Gpu, IFACE)?;
        Ok(self
            .gpu
            .as_mut()
            .ok_or_else(|| "sem device: chame request-device".to_string()))
    }
}

macro_rules! with_gpu {
    ($s:expr, $d:ident => $body:expr) => {
        match $s.gpu()? {
            Ok($d) => Ok($body),
            Err(e) => Ok(Err(e)),
        }
    };
}

impl w::Host for AppState {
    fn request_device(&mut self) -> R<String> {
        self.require(Capability::Gpu, IFACE)?;
        self.gpu.get_or_insert_with(Device::new);
        Ok(Ok(sora_gpu::ADAPTER_NAME.to_string()))
    }

    fn create_shader_module(&mut self, code: String) -> R<u32> {
        with_gpu!(self, d => d.create_shader(&code))
    }

    fn create_buffer(&mut self, size: u64, usage: u32) -> R<u32> {
        with_gpu!(self, d => d.create_buffer(size, usage))
    }

    fn write_buffer(&mut self, buffer: u32, offset: u64, data: Vec<u8>) -> R<()> {
        with_gpu!(self, d => d.write_buffer(buffer, offset, &data))
    }

    fn create_texture(&mut self, width: u32, height: u32, f: w::TextureFormat) -> R<u32> {
        with_gpu!(self, d => d.create_texture(width, height, format(f)))
    }

    fn create_render_pipeline(
        &mut self,
        shader: u32,
        vertex_entry: String,
        fragment_entry: String,
        buffers: Vec<w::VertexBufferLayout>,
        st: w::PipelineState,
    ) -> R<u32> {
        let (bufs, attrs) = layouts(&buffers);
        with_gpu!(self, d => d.create_pipeline(shader, &vertex_entry, &fragment_entry, &bufs, &attrs, state(&st)))
    }

    fn create_bind_group(
        &mut self,
        pipeline: u32,
        group: u32,
        entries: Vec<w::BindEntry>,
    ) -> R<u32> {
        let e: Vec<(u32, u32)> = entries.iter().map(|e| (e.binding, e.buffer)).collect();
        with_gpu!(self, d => d.create_bind_group(pipeline, group, &e))
    }

    fn create_command_encoder(&mut self) -> R<u32> {
        with_gpu!(self, d => d.create_encoder())
    }

    fn begin_render_pass(
        &mut self,
        encoder: u32,
        color_target: u32,
        clear: Option<w::Color>,
        depth: Option<u32>,
        clear_depth: Option<f32>,
    ) -> R<()> {
        let clear = clear.map(|c| [c.r, c.g, c.b, c.a]);
        with_gpu!(self, d => d.begin_render_pass(encoder, color_target, clear, depth, clear_depth))
    }

    fn set_pipeline(&mut self, encoder: u32, pipeline: u32) -> R<()> {
        with_gpu!(self, d => d.set_pipeline(encoder, pipeline))
    }

    fn set_bind_group(&mut self, encoder: u32, index: u32, group: u32) -> R<()> {
        with_gpu!(self, d => d.set_bind_group(encoder, index, group))
    }

    fn set_vertex_buffer(&mut self, encoder: u32, slot: u32, buffer: u32, offset: u64) -> R<()> {
        with_gpu!(self, d => d.set_vertex_buffer(encoder, slot, buffer, offset))
    }

    fn set_index_buffer(
        &mut self,
        encoder: u32,
        buffer: u32,
        f: w::IndexFormat,
        offset: u64,
    ) -> R<()> {
        let f = match f {
            w::IndexFormat::Uint16 => 0,
            w::IndexFormat::Uint32 => 1,
        };
        with_gpu!(self, d => d.set_index_buffer(encoder, buffer, f, offset))
    }

    fn draw(
        &mut self,
        encoder: u32,
        count: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) -> R<()> {
        with_gpu!(self, d => d.draw(encoder, count, instances, first, first_instance))
    }

    fn draw_indexed(
        &mut self,
        encoder: u32,
        count: u32,
        instances: u32,
        first: u32,
        base_vertex: i32,
        first_instance: u32,
    ) -> R<()> {
        with_gpu!(self, d => d.draw_indexed(encoder, count, instances, first, base_vertex, first_instance))
    }

    fn end_render_pass(&mut self, encoder: u32) -> R<()> {
        with_gpu!(self, d => d.end_render_pass(encoder))
    }

    fn submit(&mut self, encoder: u32) -> R<()> {
        with_gpu!(self, d => d.submit(encoder))
    }

    fn read_texture(&mut self, texture: u32) -> R<Vec<u8>> {
        with_gpu!(self, d => d.read_texture(texture))
    }

    fn present(&mut self, texture: u32, surface: u32) -> R<()> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        let pixels = match self.gpu()? {
            Ok(d) => d.texture_bgra(texture),
            Err(e) => return Ok(Err(e)),
        };
        Ok(pixels.and_then(|(_, _, px)| self.surfaces.present(surface, px, &[])))
    }

    fn destroy(&mut self, id: u32) -> wasmtime::Result<()> {
        if let Ok(d) = self.gpu()? {
            d.destroy(id);
        }
        Ok(())
    }
}
