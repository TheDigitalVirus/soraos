//! virtio-gpu 3D, só o necessário para a sonda da C8 (Venus).
//!
//! O crate `virtio-drivers` não fala 3D (capsets, contextos), então aqui a
//! fila de controle é usada direto. Nada é desenhado: a sonda negocia as
//! features 3D, lista os capsets que o host anuncia, lê o capset Venus e cria
//! (e destrói) um contexto Venus. Criar o contexto é o que obriga o
//! virglrenderer do host a subir o Venus de verdade: anunciar o capset sozinho
//! não prova que funciona.
//!
//! Formatos: especificação virtio 1.2, seção 5.7 (GPU Device).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::BitAnd;

use bitflags::bitflags;
use virtio_drivers::queue::VirtQueue;
use virtio_drivers::transport::Transport;
use virtio_drivers::transport::pci::PciTransport;
use virtio_drivers::transport::pci::bus::{Command, DeviceFunction};

use super::KernelHal;
use crate::drivers::pci;
use crate::sched;

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Features: u64 {
        const VIRGL = 1 << 0;
        const EDID = 1 << 1;
        const RESOURCE_UUID = 1 << 2;
        const RESOURCE_BLOB = 1 << 3;
        const CONTEXT_INIT = 1 << 4;
        const VERSION_1 = 1 << 32;
    }
}

// `begin_init` exige `BitAnd<Output = Self>`; o bitflags já implementa.
const _: fn(Features, Features) -> Features = <Features as BitAnd>::bitand;

const QUEUE_CONTROL: u16 = 0;
const QUEUE_SIZE: usize = 16;

const CMD_CTX_CREATE: u32 = 0x0200;
const CMD_CTX_DESTROY: u32 = 0x0201;
const CMD_GET_CAPSET_INFO: u32 = 0x0108;
const CMD_GET_CAPSET: u32 = 0x0109;
const RESP_OK_NODATA: u32 = 0x1100;
const RESP_OK_CAPSET_INFO: u32 = 0x1102;
const RESP_OK_CAPSET: u32 = 0x1103;

pub const CAPSET_VENUS: u32 = 4;
/// Prazo de cada comando (o host pode demorar para subir o Venus).
const TIMEOUT_TICKS: u64 = 500;

/// Nome de um capset (ids do `virtio_gpu.h`).
pub fn capset_name(id: u32) -> &'static str {
    match id {
        1 => "virgl",
        2 => "virgl2",
        3 => "gfxstream-vulkan",
        4 => "venus",
        5 => "cross-domain",
        6 => "drm",
        _ => "?",
    }
}

/// Nome de uma resposta de erro do dispositivo.
pub fn resp_name(t: u32) -> &'static str {
    match t {
        0x1200 => "ERR_UNSPEC",
        0x1201 => "ERR_OUT_OF_MEMORY",
        0x1202 => "ERR_INVALID_SCANOUT_ID",
        0x1203 => "ERR_INVALID_RESOURCE_ID",
        0x1204 => "ERR_INVALID_CONTEXT_ID",
        0x1205 => "ERR_INVALID_PARAMETER",
        _ => "?",
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CapsetInfo {
    pub id: u32,
    pub max_version: u32,
    pub max_size: u32,
}

/// Início de `struct virgl_renderer_capset_venus` (virglrenderer).
#[derive(Debug, Clone, Copy)]
pub struct VenusCaps {
    pub wire_format_version: u32,
    pub vk_xml_version: u32,
    pub vk_ext_command_serialization_spec_version: u32,
    pub vk_mesa_venus_protocol_spec_version: u32,
}

impl VenusCaps {
    /// Versão do Vulkan (`vk.xml`) que o host conhece, como "1.4.309".
    pub fn vk_version(&self) -> String {
        let v = self.vk_xml_version;
        alloc::format!("{}.{}.{}", (v >> 22) & 0x7F, (v >> 12) & 0x3FF, v & 0xFFF)
    }
}

/// Falha de um comando.
#[derive(Debug, Clone, Copy)]
pub enum CmdError {
    /// A fila recusou o pedido.
    Queue,
    /// O dispositivo não respondeu no prazo.
    Timeout,
    /// O dispositivo respondeu com outro tipo (erro ou inesperado).
    Resp(u32),
}

impl core::fmt::Display for CmdError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CmdError::Queue => write!(f, "a fila recusou o comando"),
            CmdError::Timeout => write!(f, "sem resposta em 5 s"),
            CmdError::Resp(t) => write!(f, "resposta 0x{t:04x} ({})", resp_name(*t)),
        }
    }
}

pub struct Gpu3d {
    transport: PciTransport,
    control: VirtQueue<KernelHal, QUEUE_SIZE>,
    pub features: Features,
    pub num_capsets: u32,
}

/// Cabeçalho `virtio_gpu_ctrl_hdr` (24 bytes).
fn hdr(cmd: u32, ctx_id: u32) -> Vec<u8> {
    let mut b = vec![0u8; 24];
    b[0..4].copy_from_slice(&cmd.to_le_bytes());
    b[16..20].copy_from_slice(&ctx_id.to_le_bytes());
    b
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl Gpu3d {
    /// Abre o dispositivo `df` e negocia as features 3D que ele tiver.
    pub fn open(df: DeviceFunction) -> Result<Self, &'static str> {
        let mut transport = {
            let mut guard = pci::PCI.lock();
            let root = guard.as_mut().ok_or("PCI não inicializado")?;
            let (_, cmd) = root.get_status_command(df);
            root.set_command(df, cmd | Command::MEMORY_SPACE | Command::BUS_MASTER);
            PciTransport::new::<KernelHal, _>(root, df).map_err(|_| "transporte PCI falhou")?
        };
        let features = transport.begin_init(
            Features::VERSION_1
                | Features::VIRGL
                | Features::RESOURCE_BLOB
                | Features::CONTEXT_INIT,
        );
        let num_capsets: u32 = transport
            .read_config_space(12)
            .map_err(|_| "config do dispositivo ilegível")?;
        let control = VirtQueue::new(&mut transport, QUEUE_CONTROL, false, false)
            .map_err(|_| "fila de controle")?;
        transport.finish_init();
        Ok(Self {
            transport,
            control,
            features,
            num_capsets,
        })
    }

    /// Envia `req` e espera a resposta (de até `resp_len` bytes).
    fn cmd(&mut self, req: &[u8], resp_len: usize) -> Result<Vec<u8>, CmdError> {
        let mut resp = vec![0u8; resp_len];
        let inputs = [req];
        let mut outputs = [resp.as_mut_slice()];
        // SAFETY: `req` e `resp` vivem até o `pop_used` abaixo; se o
        // dispositivo não responder, os bounce buffers ficam vazados (ver
        // `virtio::read_sectors`) e a sonda termina.
        let token =
            unsafe { self.control.add(&inputs, &mut outputs) }.map_err(|_| CmdError::Queue)?;
        if self.control.should_notify() {
            self.transport.notify(QUEUE_CONTROL);
        }
        let mut waited = 0;
        while !self.control.can_pop() {
            if waited >= TIMEOUT_TICKS {
                return Err(CmdError::Timeout);
            }
            sched::sleep_ticks(1);
            waited += 1;
        }
        // SAFETY: mesmos buffers do `add`; o token está na fila de usados.
        unsafe { self.control.pop_used(token, &inputs, &mut outputs) }
            .map_err(|_| CmdError::Queue)?;
        Ok(resp)
    }

    fn expect(resp: &[u8], t: u32) -> Result<(), CmdError> {
        match u32_at(resp, 0) {
            x if x == t => Ok(()),
            x => Err(CmdError::Resp(x)),
        }
    }

    pub fn capset_info(&mut self, index: u32) -> Result<CapsetInfo, CmdError> {
        let mut req = hdr(CMD_GET_CAPSET_INFO, 0);
        req.extend_from_slice(&index.to_le_bytes());
        req.extend_from_slice(&[0; 4]);
        let r = self.cmd(&req, 24 + 16)?;
        Self::expect(&r, RESP_OK_CAPSET_INFO)?;
        Ok(CapsetInfo {
            id: u32_at(&r, 24),
            max_version: u32_at(&r, 28),
            max_size: u32_at(&r, 32),
        })
    }

    /// Conteúdo do capset `id` na versão `version`.
    pub fn capset(&mut self, id: u32, version: u32, size: u32) -> Result<Vec<u8>, CmdError> {
        let mut req = hdr(CMD_GET_CAPSET, 0);
        req.extend_from_slice(&id.to_le_bytes());
        req.extend_from_slice(&version.to_le_bytes());
        let r = self.cmd(&req, 24 + size.min(64 * 1024) as usize)?;
        Self::expect(&r, RESP_OK_CAPSET)?;
        Ok(r[24..].to_vec())
    }

    /// Cria o contexto `ctx_id` do tipo `capset` (precisa de `CONTEXT_INIT`).
    pub fn ctx_create(&mut self, ctx_id: u32, capset: u32, name: &str) -> Result<(), CmdError> {
        let mut req = hdr(CMD_CTX_CREATE, ctx_id);
        let n = name.len().min(64);
        req.extend_from_slice(&(n as u32).to_le_bytes());
        req.extend_from_slice(&(capset & 0xFF).to_le_bytes());
        let mut dbg = [0u8; 64];
        dbg[..n].copy_from_slice(&name.as_bytes()[..n]);
        req.extend_from_slice(&dbg);
        let r = self.cmd(&req, 24)?;
        Self::expect(&r, RESP_OK_NODATA)
    }

    pub fn ctx_destroy(&mut self, ctx_id: u32) -> Result<(), CmdError> {
        let r = self.cmd(&hdr(CMD_CTX_DESTROY, ctx_id), 24)?;
        Self::expect(&r, RESP_OK_NODATA)
    }
}

/// Lê o começo do capset Venus.
pub fn parse_venus(b: &[u8]) -> Option<VenusCaps> {
    if b.len() < 16 {
        return None;
    }
    Some(VenusCaps {
        wire_format_version: u32_at(b, 0),
        vk_xml_version: u32_at(b, 4),
        vk_ext_command_serialization_spec_version: u32_at(b, 8),
        vk_mesa_venus_protocol_spec_version: u32_at(b, 12),
    })
}
