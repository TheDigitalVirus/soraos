//! Adaptador virtio-net → `smoltcp::phy::Device`.
//!
//! Os tokens de RX e TX precisam acessar o dispositivo ao mesmo tempo, então
//! ele fica num `RefCell` (tudo roda sob o lock da pilha de rede).

use core::cell::RefCell;

use smoltcp::phy::{self, DeviceCapabilities, Medium};
use smoltcp::time::Instant;
use virtio_drivers::device::net::RxBuffer;

use crate::drivers::virtio::Net;

/// MTU Ethernet padrão (sem jumbo frames).
const MTU: usize = 1514;

pub struct VirtioNetDevice {
    dev: RefCell<Net>,
}

impl VirtioNetDevice {
    pub fn new(dev: Net) -> Self {
        Self {
            dev: RefCell::new(dev),
        }
    }

    pub fn mac(&self) -> [u8; 6] {
        self.dev.borrow().mac_address()
    }
}

pub struct Rx<'a> {
    buf: RxBuffer,
    dev: &'a RefCell<Net>,
}

pub struct Tx<'a> {
    dev: &'a RefCell<Net>,
}

impl phy::Device for VirtioNetDevice {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _now: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        let mut dev = self.dev.borrow_mut();
        if !dev.can_recv() || !dev.can_send() {
            return None;
        }
        let buf = dev.receive().ok()?;
        drop(dev);
        Some((
            Rx {
                buf,
                dev: &self.dev,
            },
            Tx { dev: &self.dev },
        ))
    }

    fn transmit(&mut self, _now: Instant) -> Option<Tx<'_>> {
        self.dev
            .borrow()
            .can_send()
            .then_some(Tx { dev: &self.dev })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = MTU;
        caps.max_burst_size = Some(1);
        caps
    }
}

/// Bytes recebidos/enviados desde o boot (para as estatísticas do sistema).
pub static RX_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub static TX_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

impl phy::RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        RX_BYTES.fetch_add(self.buf.packet().len() as u64, core::sync::atomic::Ordering::Relaxed);
        let result = f(self.buf.packet());
        // Devolve o buffer à fila de recepção do dispositivo.
        let _ = self.dev.borrow_mut().recycle_rx_buffer(self.buf);
        result
    }
}

impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        TX_BYTES.fetch_add(len as u64, core::sync::atomic::Ordering::Relaxed);
        let mut dev = self.dev.borrow_mut();
        let mut buf = dev.new_tx_buffer(len);
        let result = f(buf.packet_mut());
        if dev.send(buf).is_err() {
            crate::kprintln!("[net] falha ao transmitir {len} bytes");
        }
        result
    }
}
