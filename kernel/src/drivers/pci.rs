//! Barramento PCI via portas 0xCF8/0xCFC (mecanismo de configuração #1).
//!
//! Funciona em qualquer PC (inclusive na máquina `pc`/i440fx do QEMU, que não
//! tem ECAM). Usa os tipos de `virtio_drivers::transport::pci::bus`, que já
//! trazem enumeração, capabilities e BARs.

use alloc::vec::Vec;

use spin::Mutex;
use virtio_drivers::transport::pci::bus::{
    ConfigurationAccess, DeviceFunction, DeviceFunctionInfo, PciRoot,
};

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

/// Acesso à configuração PCI por portas de E/S.
pub struct PortCam;

/// O par endereço/dado é global: com várias CPUs (C10e-2), cada acesso
/// precisa ser atômico (lock próprio, com interrupções desligadas).
static CFG: crate::sync::IrqMutex<()> = crate::sync::IrqMutex::new(());

fn address(df: DeviceFunction, offset: u8) -> u32 {
    0x8000_0000
        | (df.bus as u32) << 16
        | (df.device as u32) << 11
        | (df.function as u32) << 8
        | (offset as u32 & 0xFC)
}

fn out32(port: u16, value: u32) {
    // SAFETY: CONFIG_ADDRESS/CONFIG_DATA são as portas padrão do PCI; cada
    // par endereço/dado roda sob o lock `CFG`.
    unsafe { x86_64::instructions::port::Port::new(port).write(value) }
}

fn in32(port: u16) -> u32 {
    // SAFETY: idem.
    unsafe { x86_64::instructions::port::Port::new(port).read() }
}

impl ConfigurationAccess for PortCam {
    fn read_word(&self, df: DeviceFunction, offset: u8) -> u32 {
        let _cfg = CFG.lock();
        out32(CONFIG_ADDRESS, address(df, offset));
        in32(CONFIG_DATA)
    }

    fn write_word(&mut self, df: DeviceFunction, offset: u8, data: u32) {
        let _cfg = CFG.lock();
        out32(CONFIG_ADDRESS, address(df, offset));
        out32(CONFIG_DATA, data);
    }

    unsafe fn unsafe_clone(&self) -> Self {
        PortCam
    }
}

#[derive(Debug, Clone)]
pub struct Device {
    pub df: DeviceFunction,
    pub info: DeviceFunctionInfo,
}

pub static PCI: Mutex<Option<PciRoot<PortCam>>> = Mutex::new(None);

/// Enumera todos os barramentos e retorna os dispositivos encontrados.
pub fn init() -> Vec<Device> {
    let root = PciRoot::new(PortCam);
    let mut devices = Vec::new();
    for bus in 0..=255u8 {
        for (df, info) in root.enumerate_bus(bus) {
            devices.push(Device { df, info });
        }
    }
    *PCI.lock() = Some(root);
    devices
}

/// Nome legível da classe PCI (só as mais comuns).
pub fn class_name(class: u8, subclass: u8) -> &'static str {
    match (class, subclass) {
        (0x01, 0x01) => "IDE",
        (0x01, 0x06) => "SATA",
        (0x01, 0x08) => "NVMe",
        (0x01, _) => "armazenamento",
        (0x02, _) => "rede",
        (0x03, _) => "vídeo",
        (0x04, _) => "multimídia",
        (0x06, 0x00) => "ponte host",
        (0x06, 0x01) => "ponte ISA",
        (0x06, 0x04) => "ponte PCI",
        (0x06, _) => "ponte",
        (0x09, _) => "entrada",
        (0x0C, 0x03) => "USB",
        (0x0C, _) => "barramento serial",
        _ => "outro",
    }
}
