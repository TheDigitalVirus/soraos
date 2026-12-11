//! `sora:app/webgpu` (A5) pela ABI canônica, à mão, sobre a GPU de software
//! `sora-gpu` (a mesma da Linux Edition).
//!
//! Achatamento (parâmetros core; `ret` = ponteiro do resultado):
//! - `request-device() -> result<string, string>`: (ret).
//! - `create-shader-module(code)`: (ptr, len, ret).
//! - `create-buffer(size: u64, usage)`: (i64, i32, ret).
//! - `write-buffer(buffer, offset: u64, data)`: (i32, i64, ptr, len, ret).
//! - `create-texture(w, h, format)`: (i32, i32, i32, ret).
//! - `create-render-pipeline(shader, vs, fs, buffers, state)`: shader, vs
//!   (ptr, len), fs (ptr, len), buffers (ptr, len), state = target-format,
//!   topology, cull-mode, depth-compare, flags (bits: front-face-ccw,
//!   depth-test, depth-write, blend); ret. `vertex-buffer-layout` tem 16 bytes
//!   (stride @0, step-instance @4, attributes ptr @8, len @12) e
//!   `vertex-attribute` 12 (format @0, offset @4, shader-location @8).
//! - `create-bind-group(pipeline, group, entries)`: entries de 8 bytes
//!   (binding @0, buffer @4).
//! - `begin-render-pass(encoder, color, clear: option<color>, depth:
//!   option<u32>, clear-depth: option<f32>)`: (i32, i32, disc, f32×4, disc,
//!   i32, disc, f32, ret).
//! - `set-vertex-buffer`/`set-index-buffer`: o deslocamento é i64.
//! - `read-texture -> result<list<u8>, string>`: ptr/len em @4/@8.

use alloc::string::String;
use alloc::vec::Vec;

use sora_gpu::{
    Compare, Cull, Device, Format, PipelineState, Topology, VertexAttribute, VertexBuffer,
    VertexFormat,
};
use sora_host_common::Capability;
use crate::rt::Linker;

use crate::{
    Cx, Platform, State, read_bytes, read_string, require, write_list, write_result, write_string,
};

const M: &str = "sora:app/webgpu@0.2.0";
/// Maior lista de dados num `write-buffer` (o maior buffer).
const MAX_DATA: usize = sora_gpu::MAX_BUFFER as usize;
/// Maior código WGSL.
const MAX_CODE: usize = sora_gpu::shader::MAX_SOURCE;

fn gpu<'a, P>(c: &'a mut Cx<'_, P>) -> Result<Result<&'a mut Device, String>, crate::rt::Error> {
    require(c, Capability::Gpu)?;
    Ok(c.data_mut()
        .gpu
        .as_mut()
        .ok_or_else(|| "sem device: chame request-device".into()))
}

/// Grava `result<u32, string>` ou `result<_, string>`.
fn reply_u32<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<u32, String>) -> Result<(), crate::rt::Error> {
    match r {
        Ok(id) => write_result(c, ret, Ok(&id.to_le_bytes())),
        Err(e) => write_result(c, ret, Err(&e)),
    }
}

fn reply_unit<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<(), String>) -> Result<(), crate::rt::Error> {
    match r {
        Ok(()) => write_result(c, ret, Ok(&[])),
        Err(e) => write_result(c, ret, Err(&e)),
    }
}

/// Roda `f` com o device (ou devolve o erro "sem device").
fn with<P, T>(
    c: &mut Cx<'_, P>,
    f: impl FnOnce(&mut Device) -> Result<T, String>,
) -> Result<Result<T, String>, crate::rt::Error> {
    Ok(match gpu(c)? {
        Ok(d) => f(d),
        Err(e) => Err(e),
    })
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Layouts achatados: buffers e atributos (com o slot do buffer).
type Layouts = (Vec<VertexBuffer>, Vec<VertexAttribute>);

/// Lê a lista de `vertex-buffer-layout` (com as listas de atributos).
fn read_layouts<P>(
    c: &mut Cx<'_, P>,
    ptr: i32,
    len: i32,
) -> Result<Result<Layouts, String>, crate::rt::Error> {
    let n = len as u32 as usize;
    if n > 8 {
        return Ok(Err("vertex buffers demais (máximo 8)".into()));
    }
    let raw = read_bytes(c, ptr, (n * 16) as i32, 8 * 16)?;
    let mut bufs = Vec::with_capacity(n);
    let mut attrs = Vec::new();
    for (slot, rec) in raw.chunks_exact(16).enumerate() {
        bufs.push(VertexBuffer {
            stride: u32_at(rec, 0),
            instance: rec[4] != 0,
        });
        let an = u32_at(rec, 12) as usize;
        if an > 16 {
            return Ok(Err("atributos demais num vertex buffer (máximo 16)".into()));
        }
        let araw = read_bytes(c, u32_at(rec, 8) as i32, (an * 12) as i32, 16 * 12)?;
        for a in araw.chunks_exact(12) {
            let Some(format) = VertexFormat::from_index(a[0] as u32) else {
                return Err(crate::rt::err("vertex-format inválido"));
            };
            attrs.push(VertexAttribute {
                buffer: slot as u32,
                format,
                offset: u32_at(a, 4),
                location: u32_at(a, 8),
            });
        }
    }
    Ok(Ok((bufs, attrs)))
}

fn state(
    target: i32,
    topology: i32,
    cull: i32,
    compare: i32,
    flags: i32,
) -> Result<PipelineState, crate::rt::Error> {
    let bad = |what: &str| crate::rt::err(alloc::format!("{what} inválido"));
    let format = Format::from_index(target as u32).ok_or_else(|| bad("texture-format"))?;
    let topology = match topology {
        0 => Topology::TriangleList,
        1 => Topology::TriangleStrip,
        _ => return Err(bad("primitive-topology")),
    };
    let cull = match cull {
        0 => Cull::None,
        1 => Cull::Front,
        2 => Cull::Back,
        _ => return Err(bad("cull-mode")),
    };
    let compare = Compare::from_index(compare as u32).ok_or_else(|| bad("compare-function"))?;
    if flags as u32 & !0xF != 0 {
        return Err(bad("pipeline-flags"));
    }
    Ok(PipelineState {
        format,
        topology,
        cull,
        front_ccw: flags & 1 != 0,
        depth: (flags & 2 != 0).then_some((compare, flags & 4 != 0)),
        blend: flags & 8 != 0,
    })
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    linker.func_wrap(M, "request-device", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Gpu)?;
        c.data_mut().gpu.get_or_insert_with(Device::new);
        let (p, l) = write_string(&mut c, sora_gpu::ADAPTER_NAME)?;
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&p.to_le_bytes());
        b[4..].copy_from_slice(&l.to_le_bytes());
        write_result(&mut c, ret, Ok(&b))
    })?;
    linker.func_wrap(
        M,
        "create-shader-module",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Gpu)?;
            let code = String::from_utf8(read_bytes(&mut c, ptr, len, MAX_CODE)?)
                .map_err(|_| crate::rt::err("código não é UTF-8"))?;
            let r = with(&mut c, |d| d.create_shader(&code))?;
            reply_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "create-buffer",
        |mut c: Cx<'_, P>, size: i64, usage: i32, ret: i32| {
            let r = with(&mut c, |d| d.create_buffer(size as u64, usage as u32))?;
            reply_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "write-buffer",
        |mut c: Cx<'_, P>, buf: i32, off: i64, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Gpu)?;
            let data = read_bytes(&mut c, ptr, len, MAX_DATA)?;
            let r = with(&mut c, |d| d.write_buffer(buf as u32, off as u64, &data))?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "create-texture",
        |mut c: Cx<'_, P>, w: i32, h: i32, f: i32, ret: i32| {
            let format = Format::from_index(f as u32)
                .ok_or_else(|| crate::rt::err("texture-format inválido"))?;
            let r = with(&mut c, |d| d.create_texture(w as u32, h as u32, format))?;
            reply_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "create-render-pipeline",
        |mut c: Cx<'_, P>,
         shader: i32,
         vp: i32,
         vl: i32,
         fp: i32,
         fl: i32,
         bp: i32,
         bl: i32,
         target: i32,
         topology: i32,
         cull: i32,
         compare: i32,
         flags: i32,
         ret: i32| {
            require(&mut c, Capability::Gpu)?;
            let vs = read_string(&mut c, vp, vl)?;
            let fs = read_string(&mut c, fp, fl)?;
            let st = state(target, topology, cull, compare, flags)?;
            let r = match read_layouts(&mut c, bp, bl)? {
                Ok((bufs, attrs)) => with(&mut c, |d| {
                    d.create_pipeline(shader as u32, &vs, &fs, &bufs, &attrs, st)
                })?,
                Err(e) => Err(e),
            };
            reply_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "create-bind-group",
        |mut c: Cx<'_, P>, pipeline: i32, group: i32, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Gpu)?;
            let n = len as u32 as usize;
            let r = if n > 16 {
                Err(String::from("entradas demais no bind group"))
            } else {
                let raw = read_bytes(&mut c, ptr, (n * 8) as i32, 16 * 8)?;
                let entries: Vec<(u32, u32)> = raw
                    .chunks_exact(8)
                    .map(|e| (u32_at(e, 0), u32_at(e, 4)))
                    .collect();
                with(&mut c, |d| {
                    d.create_bind_group(pipeline as u32, group as u32, &entries)
                })?
            };
            reply_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(M, "create-command-encoder", |mut c: Cx<'_, P>, ret: i32| {
        let r = with(&mut c, |d| d.create_encoder())?;
        reply_u32(&mut c, ret, r)
    })?;
    linker.func_wrap(
        M,
        "begin-render-pass",
        |mut c: Cx<'_, P>,
         enc: i32,
         color: i32,
         has_clear: i32,
         r: f32,
         g: f32,
         b: f32,
         a: f32,
         has_depth: i32,
         depth: i32,
         has_cd: i32,
         cd: f32,
         ret: i32| {
            let clear = (has_clear != 0).then_some([r, g, b, a]);
            let depth = (has_depth != 0).then_some(depth as u32);
            let cd = (has_cd != 0).then_some(cd);
            let res = with(&mut c, |d| {
                d.begin_render_pass(enc as u32, color as u32, clear, depth, cd)
            })?;
            reply_unit(&mut c, ret, res)
        },
    )?;
    linker.func_wrap(
        M,
        "set-pipeline",
        |mut c: Cx<'_, P>, enc: i32, p: i32, ret: i32| {
            let r = with(&mut c, |d| d.set_pipeline(enc as u32, p as u32))?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "set-bind-group",
        |mut c: Cx<'_, P>, enc: i32, i: i32, g: i32, ret: i32| {
            let r = with(&mut c, |d| d.set_bind_group(enc as u32, i as u32, g as u32))?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "set-vertex-buffer",
        |mut c: Cx<'_, P>, enc: i32, slot: i32, buf: i32, off: i64, ret: i32| {
            let r = with(&mut c, |d| {
                d.set_vertex_buffer(enc as u32, slot as u32, buf as u32, off as u64)
            })?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "set-index-buffer",
        |mut c: Cx<'_, P>, enc: i32, buf: i32, f: i32, off: i64, ret: i32| {
            let r = with(&mut c, |d| {
                d.set_index_buffer(enc as u32, buf as u32, f as u32, off as u64)
            })?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "draw",
        |mut c: Cx<'_, P>, enc: i32, n: i32, inst: i32, first: i32, fi: i32, ret: i32| {
            let r = with(&mut c, |d| {
                d.draw(enc as u32, n as u32, inst as u32, first as u32, fi as u32)
            })?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "draw-indexed",
        |mut c: Cx<'_, P>,
         enc: i32,
         n: i32,
         inst: i32,
         first: i32,
         base: i32,
         fi: i32,
         ret: i32| {
            let r = with(&mut c, |d| {
                d.draw_indexed(
                    enc as u32,
                    n as u32,
                    inst as u32,
                    first as u32,
                    base,
                    fi as u32,
                )
            })?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        M,
        "end-render-pass",
        |mut c: Cx<'_, P>, enc: i32, ret: i32| {
            let r = with(&mut c, |d| d.end_render_pass(enc as u32))?;
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(M, "submit", |mut c: Cx<'_, P>, enc: i32, ret: i32| {
        let r = with(&mut c, |d| d.submit(enc as u32))?;
        reply_unit(&mut c, ret, r)
    })?;
    linker.func_wrap(
        M,
        "read-texture",
        |mut c: Cx<'_, P>, tex: i32, ret: i32| match with(&mut c, |d| d.read_texture(tex as u32))? {
            Ok(px) => {
                let (p, l) = write_list(&mut c, &px)?;
                let mut b = [0u8; 8];
                b[..4].copy_from_slice(&p.to_le_bytes());
                b[4..].copy_from_slice(&l.to_le_bytes());
                write_result(&mut c, ret, Ok(&b))
            }
            Err(e) => write_result(&mut c, ret, Err(&e)),
        },
    )?;
    linker.func_wrap(
        M,
        "present",
        |mut c: Cx<'_, P>, tex: i32, surface: i32, ret: i32| {
            require(&mut c, Capability::Gfx)?;
            // Com memória compartilhada, a textura vai direto para o buffer do compositor.
            let direct = match gpu(&mut c)? {
                Ok(_) => crate::present_texture(c.data_mut(), tex as u32, surface as u32),
                Err(e) => Err(e),
            };
            let r = match direct {
                Ok(true) => Ok(()),
                Ok(false) => match with(&mut c, |d| d.texture_bgra(tex as u32))? {
                    Ok((_, _, px)) => c.data_mut().platform.present(surface as u32, px, &[]),
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };
            reply_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(M, "destroy", |mut c: Cx<'_, P>, id: i32| {
        if let Ok(d) = gpu(&mut c)? {
            d.destroy(id as u32);
        }
        Ok(())
    })?;
    Ok(())
}
