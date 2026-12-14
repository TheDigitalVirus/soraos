//! Sonda do Venus (C8, `opt/soraos/mode` = `venus`): um boot curto que acha a
//! virtio-gpu, negocia 3D, lista os capsets, lê o capset Venus e cria um
//! contexto Venus — e desliga. Responde se o QEMU **desta máquina** consegue
//! dar Vulkan paravirtualizado ao convidado. Usado pelo `cargo xtask
//! venus-probe`.
//!
//! Linhas na serial (lidas pelo xtask):
//! - `VENUS gpu <pci> features virgl=<0|1> blob=<0|1> context_init=<0|1> capsets=<n>`
//! - `VENUS capset id=<n> (<nome>) versão=<v> tamanho=<bytes>`
//! - `VENUS protocolo wire=<v> vk=<x.y.z> serialização=<v> venus=<v>`
//! - `VENUS contexto ok` / `VENUS contexto falhou: <motivo>`
//! - `VENUS resultado <ok|sem-contexto|sem-venus|sem-3d|sem-gpu|erro>`

use virtio_drivers::transport::DeviceType;
use virtio_drivers::transport::pci::virtio_device_type;

use crate::drivers::pci;
use crate::drivers::virtio::gpu3d::{self, CAPSET_VENUS, Features, Gpu3d};
use crate::kprintln;
use crate::qemu::{self, ExitCode};

fn done(result: &str) -> ! {
    kprintln!("VENUS resultado {result}");
    qemu::exit(ExitCode::Success);
}

pub fn run() -> ! {
    let devices = pci::init();
    let Some(dev) = devices
        .iter()
        .find(|d| virtio_device_type(&d.info) == Some(DeviceType::GPU))
    else {
        kprintln!("VENUS nenhuma virtio-gpu no PCI");
        done("sem-gpu");
    };
    let mut gpu = match Gpu3d::open(dev.df) {
        Ok(g) => g,
        Err(e) => {
            kprintln!("VENUS gpu {}: {e}", dev.df);
            done("erro");
        }
    };
    let f = gpu.features;
    kprintln!(
        "VENUS gpu {} features virgl={} blob={} context_init={} capsets={}",
        dev.df,
        f.contains(Features::VIRGL) as u8,
        f.contains(Features::RESOURCE_BLOB) as u8,
        f.contains(Features::CONTEXT_INIT) as u8,
        gpu.num_capsets
    );
    if !f.contains(Features::VIRGL) {
        done("sem-3d");
    }
    let mut venus = None;
    for i in 0..gpu.num_capsets.min(16) {
        match gpu.capset_info(i) {
            Ok(c) => {
                kprintln!(
                    "VENUS capset id={} ({}) versão={} tamanho={}",
                    c.id,
                    gpu3d::capset_name(c.id),
                    c.max_version,
                    c.max_size
                );
                if c.id == CAPSET_VENUS {
                    venus = Some(c);
                }
            }
            Err(e) => kprintln!("VENUS capset {i}: {e}"),
        }
    }
    let Some(info) = venus else {
        done("sem-venus");
    };
    match gpu.capset(info.id, info.max_version, info.max_size) {
        Ok(b) => match gpu3d::parse_venus(&b) {
            Some(v) => kprintln!(
                "VENUS protocolo wire={} vk={} serialização={} venus={}",
                v.wire_format_version,
                v.vk_version(),
                v.vk_ext_command_serialization_spec_version,
                v.vk_mesa_venus_protocol_spec_version
            ),
            None => kprintln!("VENUS protocolo: capset curto ({} bytes)", b.len()),
        },
        Err(e) => kprintln!("VENUS protocolo: {e}"),
    }
    if !f.contains(Features::CONTEXT_INIT) {
        kprintln!("VENUS contexto falhou: o dispositivo não tem CONTEXT_INIT");
        done("sem-contexto");
    }
    match gpu.ctx_create(1, CAPSET_VENUS, "soraos-venus-probe") {
        Ok(()) => {
            kprintln!("VENUS contexto ok");
            if let Err(e) = gpu.ctx_destroy(1) {
                kprintln!("VENUS destruir contexto: {e}");
            }
            done("ok");
        }
        Err(e) => {
            kprintln!("VENUS contexto falhou: {e}");
            done("sem-contexto");
        }
    }
}
