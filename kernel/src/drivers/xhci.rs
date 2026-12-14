//! USB: controladora xHCI e enumeração (C10c-1).
//!
//! - Controladora: classe PCI 0C:03:30, registradores na BAR0. Pede a posse ao
//!   firmware (capability "USB Legacy Support"), para e reinicia (`HCRST`).
//! - Estruturas (DMA sem bounce): DCBAA, scratchpad (se pedido), anel de
//!   comandos, anel de eventos com uma tabela de segmento (ERST). Sem
//!   interrupções: os eventos são lidos por polling, cedendo a CPU.
//! - Enumeração das portas raiz: reset (USB 2), `Enable Slot`, contexto de
//!   entrada (slot + EP0), `Address Device`, e transferências de controle
//!   (`GET_DESCRIPTOR` do dispositivo e da configuração). Hubs não são
//!   suportados ainda.
//! - Mass storage (C10c-2): interface bulk-only (classe 8/6/0x50): `Configure
//!   Endpoint` (bulk IN/OUT), `SET_CONFIGURATION`, e comandos SCSI em CBW/CSW
//!   (`INQUIRY`, `TEST UNIT READY`, `READ CAPACITY(10)`, `READ(10)`). Só
//!   leitura: nenhum comando de escrita é enviado ao pendrive.
//! - Teclado (C11b): interface HID boot keyboard (3/1/1), endpoint de
//!   interrupção IN, `SET_PROTOCOL(boot)` e `SET_IDLE(0)`; 8 TRBs ficam na fila
//!   e cada relatório que chega é guardado e o TRB devolvido à fila. Os eventos
//!   do teclado são separados dos outros mesmo no meio de uma leitura de disco
//!   (`handle_async`), então nenhuma tecla se perde. O `inputd` busca os
//!   relatórios com `poll_keyboard`.
//! - Hubs (C11c): hubs USB 2/1.1 (descritor 0x29), em qualquer profundidade
//!   (até 5): o slot vira "hub" (`Configure Endpoint`), as portas são ligadas,
//!   resetadas e os dispositivos atrás delas endereçados com *route string*
//!   (e TT do hub high-speed para dispositivos low/full-speed). Hubs USB 3
//!   (SuperSpeed) ainda não — a metade USB 2 deles, que aparece numa porta USB 2,
//!   funciona. Só no boot (sem hotplug).

use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use spin::{Mutex, MutexGuard};
use virtio_drivers::transport::pci::bus::{BarInfo, Command};

use super::dma::{Dma, wait_for};
use super::pci::{self, Device};
use crate::{kprintln, mm, sched};

/// Prazo de um comando ou transferência (5 s).
const TIMEOUT_TICKS: u64 = 500;
/// Slots de dispositivo habilitados.
const MAX_SLOTS: u32 = 8;
/// TRBs por anel (uma página de 4 KiB); o último é o Link.
const RING_TRBS: usize = 256;

// Capacidades.
const CAPLENGTH: usize = 0x00;
const HCSPARAMS1: usize = 0x04;
const HCSPARAMS2: usize = 0x08;
const HCCPARAMS1: usize = 0x10;
const DBOFF: usize = 0x14;
const RTSOFF: usize = 0x18;

// Operacionais (a partir de CAPLENGTH).
const USBCMD: usize = 0x00;
const USBSTS: usize = 0x04;
const CRCR: usize = 0x18;
const DCBAAP: usize = 0x30;
const CONFIG: usize = 0x38;
const PORTSC: usize = 0x400;
const CMD_RS: u32 = 1 << 0;
const CMD_HCRST: u32 = 1 << 1;
const STS_HCH: u32 = 1 << 0;
const STS_CNR: u32 = 1 << 11;

// PORTSC.
const PORT_CCS: u32 = 1 << 0;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_PP: u32 = 1 << 9;
const PORT_PRC: u32 = 1 << 21;
/// Bits "escreva 1 para limpar" (mudanças de estado) — e o PED, que desliga a
/// porta se escrito com 1. Nunca são reescritos sem querer.
const PORT_RW1C: u32 = 0x00FE_0000 | PORT_PED;

// Interruptor 0 (runtime).
const IR0: usize = 0x20;
const IMAN: usize = 0x00;
const ERSTSZ: usize = 0x08;
const ERSTBA: usize = 0x10;
const ERDP: usize = 0x18;
const ERDP_EHB: u64 = 1 << 3;

// Tipos de TRB.
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_EP: u32 = 12;
const TRB_NOOP_CMD: u32 = 23;
const EV_TRANSFER: u32 = 32;
const EV_CMD_COMPLETE: u32 = 33;
const CC_SUCCESS: u32 = 1;
const CC_SHORT_PACKET: u32 = 13;

const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;

/// Endereço de MMIO.
#[derive(Clone, Copy)]
struct Mmio(*mut u8);

// SAFETY: MMIO da controladora; acesso serializado pelo lock `XHCI`.
unsafe impl Send for Mmio {}

impl Mmio {
    fn at(self, off: usize) -> Mmio {
        // SAFETY: deslocamentos dentro da BAR0 mapeada (conferidos no início).
        Mmio(unsafe { self.0.add(off) })
    }

    fn read(self, off: usize) -> u32 {
        // SAFETY: registrador de 32 bits dentro da BAR0.
        unsafe { read_volatile(self.0.add(off) as *const u32) }
    }

    fn read8(self, off: usize) -> u8 {
        // SAFETY: idem, 8 bits.
        unsafe { read_volatile(self.0.add(off)) }
    }

    fn write(self, off: usize, v: u32) {
        // SAFETY: idem.
        unsafe { write_volatile(self.0.add(off) as *mut u32, v) }
    }

    fn write64(self, off: usize, v: u64) {
        self.write(off, v as u32);
        self.write(off + 4, (v >> 32) as u32);
    }
}

/// Um TRB (16 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct Trb {
    pub param: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    fn kind(&self) -> u32 {
        self.control >> 10 & 0x3F
    }

    fn code(&self) -> u32 {
        self.status >> 24
    }
}

/// Anel de produtor (comandos ou transferências), com Link no fim.
struct Ring {
    mem: Dma,
    enqueue: usize,
    cycle: bool,
}

impl Ring {
    fn new() -> Option<Ring> {
        let mut r = Ring {
            mem: Dma::new(1)?,
            enqueue: 0,
            cycle: true,
        };
        // Link para o começo, com "toggle cycle".
        let phys = r.mem.phys;
        r.write(
            RING_TRBS - 1,
            Trb {
                param: phys,
                status: 0,
                control: TRB_LINK << 10 | 1 << 1,
            },
        );
        Some(r)
    }

    fn write(&mut self, i: usize, t: Trb) {
        let b = &mut self.mem.bytes()[i * 16..i * 16 + 16];
        b[0..8].copy_from_slice(&t.param.to_le_bytes());
        b[8..12].copy_from_slice(&t.status.to_le_bytes());
        // O dword de controle (com o bit de ciclo) por último.
        fence(Ordering::SeqCst);
        b[12..16].copy_from_slice(&t.control.to_le_bytes());
    }

    /// Enfileira um TRB (o bit de ciclo é colocado aqui). Retorna o endereço
    /// físico dele.
    fn push(&mut self, mut t: Trb) -> u64 {
        t.control = (t.control & !1) | self.cycle as u32;
        let at = self.enqueue;
        self.write(at, t);
        let phys = self.mem.phys + at as u64 * 16;
        self.enqueue += 1;
        if self.enqueue == RING_TRBS - 1 {
            // Passa o Link ao controlador com o ciclo atual e vira o ciclo.
            let link = RING_TRBS - 1;
            let ctl = u32::from_le_bytes(
                self.mem.bytes()[link * 16 + 12..link * 16 + 16]
                    .try_into()
                    .unwrap_or([0; 4]),
            );
            let param = self.mem.phys;
            self.write(
                link,
                Trb {
                    param,
                    status: 0,
                    control: (ctl & !1) | self.cycle as u32,
                },
            );
            self.enqueue = 0;
            self.cycle = !self.cycle;
        }
        fence(Ordering::SeqCst);
        phys
    }
}

/// Onde um dispositivo está: porta raiz, caminho pelos hubs e velocidade.
#[derive(Debug, Clone, Copy, Default)]
struct Target {
    root_port: u8,
    /// Route string: uma porta de hub por nibble (o primeiro hub no nibble 0).
    route: u32,
    /// Hubs no caminho.
    depth: u8,
    speed: u8,
    /// Transaction translator (hub high-speed) para low/full-speed: slot e porta.
    tt_slot: u8,
    tt_port: u8,
}

/// Profundidade máxima de hubs (o route string tem 5 nibbles).
const MAX_HUB_DEPTH: u8 = 5;

/// Um dispositivo USB endereçado.
#[derive(Debug, Clone)]
pub struct UsbDevice {
    pub slot: u8,
    pub port: u8,
    /// Route string (0 = ligado direto na porta raiz).
    pub route: u32,
    /// Portas, se for um hub configurado (0 = não é hub).
    pub hub_ports: u8,
    /// 1 full, 2 low, 3 high, 4 super speed.
    pub speed: u8,
    pub vendor: u16,
    pub product: u16,
    pub class: u8,
    pub config_value: u8,
    pub manufacturer: String,
    pub product_name: String,
    /// Interface mass storage bulk-only (SCSI), se houver.
    pub storage: Option<StorageIf>,
    /// Interface de teclado (HID boot protocol), se houver.
    pub keyboard: Option<KeyboardIf>,
}

/// Interface HID de teclado com boot protocol (3/1/1).
#[derive(Debug, Clone, Copy)]
pub struct KeyboardIf {
    pub interface: u8,
    pub ep: u8,
    pub mps: u16,
    pub interval: u8,
}

/// Interface mass storage, bulk-only, SCSI transparente (classe 8/6/0x50).
#[derive(Debug, Clone, Copy)]
pub struct StorageIf {
    pub interface: u8,
    pub bulk_in: u8,
    pub bulk_out: u8,
    pub max_in: u16,
    pub max_out: u16,
}

struct Slot {
    dev_ctx: Dma,
    in_ctx: Dma,
    ep0: Ring,
}

struct Hc {
    op: Mmio,
    rt: Mmio,
    db: Mmio,
    ctx_size: usize,
    ports: u8,
    dcbaa: Dma,
    _scratch: Vec<Dma>,
    cmd: Ring,
    events: Dma,
    _erst: Dma,
    ev_index: usize,
    ev_cycle: bool,
    /// Buffer de dados das transferências (64 KiB).
    buf: Dma,
    slots: Vec<(u8, Slot)>,
    devices: Vec<UsbDevice>,
    /// Buffer das transferências bulk: 64 KiB alinhados a 64 KiB (um TRB
    /// nunca cruza a fronteira de 64 KiB), dentro de `bulk`.
    bulk: Dma,
    bulk_off: usize,
    disks: Vec<UsbDisk>,
    kbd: Option<Keyboard>,
}

/// Relatórios na fila do teclado.
const KBD_TRBS: usize = 8;

/// O teclado USB configurado.
struct Keyboard {
    slot: u8,
    dci: u8,
    ring: Ring,
    /// 8 relatórios de 8 bytes (um por TRB na fila), espaçados de 64 B.
    reports: Dma,
    /// TRB na fila (endereço físico) → espaço do relatório.
    pending: Vec<(u64, usize)>,
    /// Relatórios recebidos e ainda não lidos pelo `inputd`.
    queue: alloc::collections::VecDeque<[u8; 8]>,
    received: u64,
}

/// Setores por `READ(10)` (o buffer bulk inteiro).
const BULK_SECTORS: usize = 128;
const BULK_LEN: usize = BULK_SECTORS * 512;
/// Onde ficam o CBW e o CSW dentro de `buf`.
const CBW_AT: usize = 0;
const CSW_AT: usize = 512;

/// Um pendrive (mass storage, LUN 0) pronto para leitura.
pub struct UsbDisk {
    slot: u8,
    dci_in: u8,
    dci_out: u8,
    ring_in: Ring,
    ring_out: Ring,
    tag: u32,
    pub sectors: u64,
    pub vendor: String,
    pub product: String,
}

static XHCI: Mutex<Option<Hc>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Hc>> {
    loop {
        if let Some(g) = XHCI.try_lock() {
            return g;
        }
        sched::yield_now();
    }
}

/// Páginas do buffer de dados.
pub const BUF_PAGES: usize = 16;

impl Hc {
    /// Próximo evento, se houver (não espera).
    fn poll_event(&mut self) -> Option<Trb> {
        let at = self.ev_index * 16;
        let control = self.events.read_u32(at + 12);
        if (control & 1 == 1) != self.ev_cycle {
            return None;
        }
        fence(Ordering::SeqCst);
        let param = self.events.read_u32(at) as u64 | (self.events.read_u32(at + 4) as u64) << 32;
        let t = Trb {
            param,
            status: self.events.read_u32(at + 8),
            control,
        };
        self.ev_index += 1;
        if self.ev_index == RING_TRBS {
            self.ev_index = 0;
            self.ev_cycle = !self.ev_cycle;
        }
        let deq = self.events.phys + self.ev_index as u64 * 16;
        self.rt.at(IR0).write64(ERDP, deq | ERDP_EHB);
        Some(t)
    }

    /// Espera um evento do tipo `kind` que aponte para `trb` (0 = qualquer).
    /// Eventos de outros tipos (mudança de porta etc.) são descartados.
    fn wait_event(&mut self, kind: u32, trb: u64) -> Result<Trb, &'static str> {
        let mut found = None;
        let ok = wait_for(TIMEOUT_TICKS, || {
            while let Some(e) = self.poll_event() {
                if self.handle_async(&e) {
                    continue;
                }
                if e.kind() == kind && (trb == 0 || e.param == trb) {
                    found = Some(e);
                    return true;
                }
            }
            false
        });
        match found {
            Some(e) if ok => Ok(e),
            _ => Err("evento não chegou em 5 s"),
        }
    }

    /// Executa um comando; devolve o evento de conclusão.
    fn command(&mut self, t: Trb) -> Result<Trb, &'static str> {
        let phys = self.cmd.push(t);
        self.db.write(0, 0);
        let e = self.wait_event(EV_CMD_COMPLETE, phys)?;
        if e.code() != CC_SUCCESS {
            kprintln!(
                "[xhci] comando {}: código {}",
                t.control >> 10 & 0x3F,
                e.code()
            );
            return Err("comando recusado");
        }
        Ok(e)
    }

    fn slot_mut(&mut self, id: u8) -> Option<&mut Slot> {
        self.slots
            .iter_mut()
            .find(|(s, _)| *s == id)
            .map(|(_, s)| s)
    }

    /// Transferência de controle no EP0. `data` em `buf` (até 4 KiB).
    /// Devolve quantos bytes vieram (entrada) ou foram (saída).
    fn control(
        &mut self,
        slot: u8,
        setup: [u8; 8],
        len: u16,
        input: bool,
    ) -> Result<usize, &'static str> {
        let buf = self.buf.phys;
        let s = self.slot_mut(slot).ok_or("slot inexistente")?;
        let trt = match (len, input) {
            (0, _) => 0,
            (_, true) => 3,
            (_, false) => 2,
        };
        s.ep0.push(Trb {
            param: u64::from_le_bytes(setup),
            status: 8,
            control: TRB_SETUP << 10 | TRB_IDT | trt << 16,
        });
        if len > 0 {
            s.ep0.push(Trb {
                param: buf,
                status: len as u32,
                control: TRB_DATA << 10 | (input as u32) << 16,
            });
        }
        let status_in = len == 0 || !input;
        let last = s.ep0.push(Trb {
            param: 0,
            status: 0,
            control: TRB_STATUS << 10 | TRB_IOC | (status_in as u32) << 16,
        });
        self.db.write(4 * slot as usize, 1);
        let e = self.wait_event(EV_TRANSFER, last)?;
        if e.code() != CC_SUCCESS && e.code() != CC_SHORT_PACKET {
            kprintln!(
                "[xhci] slot {slot}: controle {:02x?}: código {}",
                setup,
                e.code()
            );
            return Err("transferência de controle falhou");
        }
        // Sem ISP no estágio de dados, o resíduo não é informado: quem chama
        // usa os comprimentos dentro dos próprios descritores.
        Ok(len as usize)
    }

    fn get_descriptor(
        &mut self,
        slot: u8,
        kind: u8,
        index: u8,
        len: u16,
    ) -> Result<Vec<u8>, &'static str> {
        let setup = [0x80, 6, index, kind, 0, 0, len as u8, (len >> 8) as u8];
        self.buf.bytes()[..len as usize].fill(0);
        let n = self.control(slot, setup, len, true)?;
        Ok(self.buf.bytes()[..n].to_vec())
    }

    /// Texto de um descritor de string (idioma 0x0409), ou vazio.
    fn string(&mut self, slot: u8, index: u8) -> String {
        if index == 0 {
            return String::new();
        }
        let setup = [0x80, 6, index, 3, 0x09, 0x04, 255, 0];
        self.buf.bytes()[..255].fill(0);
        if self.control(slot, setup, 255, true).is_err() {
            return String::new();
        }
        let b = &self.buf.bytes()[..255];
        let len = (b[0] as usize).min(255);
        let units: Vec<u16> = (2..len)
            .step_by(2)
            .map(|i| u16::from_le_bytes([b[i], b.get(i + 1).copied().unwrap_or(0)]))
            .collect();
        String::from(String::from_utf16_lossy(&units).trim())
    }

    /// Reset de uma porta USB 2 (USB 3 habilita sozinha no treino do link).
    fn reset_port(&mut self, port: u8) -> bool {
        let reg = PORTSC + 0x10 * (port as usize - 1);
        let op = self.op;
        let sc = op.read(reg);
        if sc & PORT_PED != 0 {
            return true;
        }
        op.write(reg, (sc & !PORT_RW1C) | PORT_PR);
        let done = wait_for(50, || op.read(reg) & PORT_PRC != 0);
        let sc = op.read(reg);
        op.write(reg, (sc & !PORT_RW1C) | PORT_PRC);
        done && op.read(reg) & PORT_PED != 0
    }

    /// Enable Slot + Address Device para o dispositivo na porta raiz `port`.
    fn address(&mut self, t: &Target) -> Result<u8, &'static str> {
        let (port, speed) = (t.root_port, t.speed);
        let e = self.command(Trb {
            control: TRB_ENABLE_SLOT << 10,
            ..Trb::default()
        })?;
        let slot = (e.control >> 24) as u8;
        let mut s = Slot {
            dev_ctx: Dma::new(1).ok_or("sem memória")?,
            in_ctx: Dma::new(1).ok_or("sem memória")?,
            ep0: Ring::new().ok_or("sem memória")?,
        };
        let cs = self.ctx_size;
        let mps: u32 = match speed {
            2 => 8,
            4 => 512,
            _ => 64,
        };
        let ep0_ring = s.ep0.mem.phys;
        let ic = s.in_ctx.bytes();
        let put =
            |b: &mut [u8], off: usize, v: u32| b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        put(ic, 4, 0b11); // add: slot (A0) + EP0 (A1)
        put(ic, cs, t.route & 0xF_FFFF | (speed as u32) << 20 | 1 << 27); // rota, velocidade, 1 contexto
        put(ic, cs + 4, (port as u32) << 16); // porta raiz
        put(ic, cs + 8, t.tt_slot as u32 | (t.tt_port as u32) << 8); // TT (hub HS)
        let ep = 2 * cs;
        put(ic, ep + 4, 3 << 1 | 4 << 3 | mps << 16); // CErr 3, controle, MPS
        put(ic, ep + 8, ep0_ring as u32 | 1); // dequeue + DCS
        put(ic, ep + 12, (ep0_ring >> 32) as u32);
        put(ic, ep + 16, 8); // tamanho médio de TRB
        let dev = s.dev_ctx.phys;
        let input = s.in_ctx.phys;
        self.dcbaa.bytes()[slot as usize * 8..slot as usize * 8 + 8]
            .copy_from_slice(&dev.to_le_bytes());
        self.slots.push((slot, s));
        fence(Ordering::SeqCst);
        self.command(Trb {
            param: input,
            status: 0,
            control: TRB_ADDRESS_DEVICE << 10 | (slot as u32) << 24,
        })?;
        Ok(slot)
    }

    /// Enumera o dispositivo da porta: endereço, descritores, interface.
    fn enumerate(&mut self, t: &Target) -> Result<UsbDevice, &'static str> {
        let (port, speed) = (t.root_port, t.speed);
        let slot = self.address(t)?;
        let d = self.get_descriptor(slot, 1, 0, 18)?;
        if d.len() < 18 || d[1] != 1 {
            return Err("descritor de dispositivo inválido");
        }
        let (vendor, product) = (
            u16::from_le_bytes([d[8], d[9]]),
            u16::from_le_bytes([d[10], d[11]]),
        );
        let (i_man, i_prod, class) = (d[14], d[15], d[4]);
        let head = self.get_descriptor(slot, 2, 0, 9)?;
        let total = u16::from_le_bytes([head[2], head[3]]).clamp(9, 4096);
        let cfg = self.get_descriptor(slot, 2, 0, total)?;
        let manufacturer = self.string(slot, i_man);
        let product_name = self.string(slot, i_prod);
        // Hub: classe 9 no dispositivo ou numa interface.
        let is_hub = class == 9 || has_interface_class(&cfg, 9);
        Ok(UsbDevice {
            slot,
            port,
            route: t.route,
            hub_ports: if is_hub { u8::MAX } else { 0 },
            speed,
            vendor,
            product,
            class,
            config_value: cfg[5],
            manufacturer,
            product_name,
            storage: parse_storage(&cfg),
            keyboard: parse_keyboard(&cfg),
        })
    }
}

impl Hc {
    /// Configura os endpoints bulk do pendrive e a configuração do
    /// dispositivo; depois identifica o disco por SCSI.
    fn attach_storage(&mut self, dev: &UsbDevice) -> Result<UsbDisk, &'static str> {
        let m = dev.storage.ok_or("sem interface mass storage")?;
        let dci_in = (m.bulk_in & 0xF) * 2 + 1;
        let dci_out = (m.bulk_out & 0xF) * 2;
        let (ring_in, ring_out) = (
            Ring::new().ok_or("sem memória")?,
            Ring::new().ok_or("sem memória")?,
        );
        let (rin, rout) = (ring_in.mem.phys, ring_out.mem.phys);
        self.configure_endpoints(
            dev.slot,
            &[
                // (DCI, anel, MPS, tipo: 6 bulk IN / 2 bulk OUT, intervalo, TRB médio)
                (dci_in, rin, m.max_in, 6, 0, 3072),
                (dci_out, rout, m.max_out, 2, 0, 3072),
            ],
        )?;
        // SET_CONFIGURATION
        self.control(
            dev.slot,
            [0x00, 9, dev.config_value, 0, 0, 0, 0, 0],
            0,
            false,
        )?;
        self.disks.push(UsbDisk {
            slot: dev.slot,
            dci_in,
            dci_out,
            ring_in,
            ring_out,
            tag: 0,
            sectors: 0,
            vendor: String::new(),
            product: String::new(),
        });
        let d = self.disks.len() - 1;
        match self.identify_disk(d) {
            Ok(()) => Ok(self.disks.pop().ok_or("disco sumiu")?),
            Err(e) => {
                self.disks.pop();
                Err(e)
            }
        }
    }

    /// Uma transferência bulk de um TRB (`len` ≤ 64 KiB, sem cruzar 64 KiB).
    /// Devolve os bytes transferidos.
    fn bulk_xfer(
        &mut self,
        d: usize,
        input: bool,
        phys: u64,
        len: u32,
    ) -> Result<usize, &'static str> {
        let db = self.db;
        let disk = &mut self.disks[d];
        let (ring, dci) = if input {
            (&mut disk.ring_in, disk.dci_in)
        } else {
            (&mut disk.ring_out, disk.dci_out)
        };
        let trb = ring.push(Trb {
            param: phys,
            status: len,
            control: TRB_NORMAL << 10 | TRB_ISP | TRB_IOC,
        });
        let slot = disk.slot;
        db.write(4 * slot as usize, dci as u32);
        let e = self.wait_event(EV_TRANSFER, trb)?;
        match e.code() {
            CC_SUCCESS | CC_SHORT_PACKET => Ok(len as usize - (e.status & 0xFF_FFFF) as usize),
            code => {
                kprintln!("[xhci] slot {slot} dci {dci}: bulk código {code}");
                Err("transferência bulk falhou")
            }
        }
    }

    /// Um comando SCSI pelo protocolo bulk-only: CBW → dados (entrada, no
    /// buffer bulk) → CSW. Devolve os bytes de dados recebidos.
    fn scsi(&mut self, d: usize, cb: &[u8], data_len: usize) -> Result<usize, &'static str> {
        let disk = &mut self.disks[d];
        disk.tag = disk.tag.wrapping_add(1);
        let tag = disk.tag;
        let cbw = &mut self.buf.bytes()[CBW_AT..CBW_AT + 31];
        cbw.fill(0);
        cbw[0..4].copy_from_slice(&0x4342_5355u32.to_le_bytes()); // "USBC"
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(data_len as u32).to_le_bytes());
        cbw[12] = if data_len > 0 { 0x80 } else { 0 }; // dados de entrada
        cbw[14] = cb.len() as u8;
        cbw[15..15 + cb.len()].copy_from_slice(cb);
        let buf = self.buf.phys;
        fence(Ordering::SeqCst);
        self.bulk_xfer(d, false, buf + CBW_AT as u64, 31)?;
        let mut got = 0;
        if data_len > 0 {
            let phys = self.bulk.phys + self.bulk_off as u64;
            got = self.bulk_xfer(d, true, phys, data_len as u32)?;
        }
        self.buf.bytes()[CSW_AT..CSW_AT + 13].fill(0);
        self.bulk_xfer(d, true, buf + CSW_AT as u64, 13)?;
        fence(Ordering::SeqCst);
        let csw = &self.buf.bytes()[CSW_AT..CSW_AT + 13];
        let sig = u32::from_le_bytes(csw[0..4].try_into().unwrap_or([0; 4]));
        let ctag = u32::from_le_bytes(csw[4..8].try_into().unwrap_or([0; 4]));
        if sig != 0x5342_5355 || ctag != tag {
            return Err("CSW inválido");
        }
        if csw[12] != 0 {
            return Err("comando SCSI falhou");
        }
        Ok(got)
    }

    fn bulk_data(&mut self, len: usize) -> &[u8] {
        let off = self.bulk_off;
        &self.bulk.bytes()[off..off + len]
    }

    /// INQUIRY + READ CAPACITY(10) (com TEST UNIT READY enquanto o disco não
    /// estiver pronto).
    fn identify_disk(&mut self, d: usize) -> Result<(), &'static str> {
        let n = self.scsi(d, &[0x12, 0, 0, 0, 36, 0], 36)?;
        let inq = self.bulk_data(n.max(36)).to_vec();
        let text = |b: &[u8]| String::from(String::from_utf8_lossy(b).trim());
        let (vendor, product) = (text(&inq[8..16]), text(&inq[16..32]));
        let mut cap = None;
        for _ in 0..5 {
            if let Ok(8) = self.scsi(d, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8) {
                cap = Some(self.bulk_data(8).to_vec());
                break;
            }
            let _ = self.scsi(d, &[0, 0, 0, 0, 0, 0], 0); // TEST UNIT READY
            sched::sleep_ticks(10);
        }
        let cap = cap.ok_or("READ CAPACITY falhou")?;
        let last = u32::from_be_bytes([cap[0], cap[1], cap[2], cap[3]]) as u64;
        let block = u32::from_be_bytes([cap[4], cap[5], cap[6], cap[7]]);
        if block != 512 {
            kprintln!("[xhci] pendrive com setor de {block} B (só 512 B por enquanto)");
            return Err("tamanho de setor não suportado");
        }
        let disk = &mut self.disks[d];
        disk.sectors = last + 1;
        disk.vendor = vendor;
        disk.product = product;
        Ok(())
    }

    fn read(&mut self, d: usize, lba: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let mut done = 0;
        while done < out.len() {
            let n = ((out.len() - done) / 512).min(BULK_SECTORS);
            let at = lba + (done / 512) as u64;
            let l = (at as u32).to_be_bytes();
            let c = (n as u16).to_be_bytes();
            let cb = [0x28, 0, l[0], l[1], l[2], l[3], 0, c[0], c[1], 0];
            if self.scsi(d, &cb, n * 512)? != n * 512 {
                return Err("leitura curta");
            }
            let data = self.bulk_data(n * 512);
            out[done..done + n * 512].copy_from_slice(data);
            done += n * 512;
        }
        Ok(())
    }
}

impl Hc {
    /// `Configure Endpoint` com os endpoints dados: (DCI, anel, MPS, tipo,
    /// intervalo, tamanho médio de TRB). O contexto de slot é copiado do
    /// contexto do dispositivo, com "Context Entries" atualizado.
    fn configure_endpoints(
        &mut self,
        slot_id: u8,
        eps: &[(u8, u64, u16, u32, u8, u32)],
    ) -> Result<(), &'static str> {
        let cs = self.ctx_size;
        let slot = self.slot_mut(slot_id).ok_or("slot inexistente")?;
        let mut current = [0u8; 64];
        current[..cs].copy_from_slice(&slot.dev_ctx.bytes()[..cs]);
        let ic = slot.in_ctx.bytes();
        ic.fill(0);
        let put =
            |b: &mut [u8], off: usize, v: u32| b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        let add = eps.iter().fold(1u32, |a, e| a | 1 << e.0);
        put(ic, 4, add);
        ic[cs..2 * cs].copy_from_slice(&current[..cs]);
        let dw0 = u32::from_le_bytes(current[0..4].try_into().unwrap_or([0; 4]));
        let had = dw0 >> 27;
        let entries = eps.iter().map(|e| e.0 as u32).max().unwrap_or(1).max(had);
        put(ic, cs, (dw0 & !(0x1F << 27)) | entries << 27);
        for &(dci, ring, mps, kind, interval, avg) in eps {
            let at = (dci as usize + 1) * cs;
            put(ic, at, (interval as u32) << 16);
            put(ic, at + 4, 3 << 1 | kind << 3 | (mps as u32) << 16); // CErr 3
            put(ic, at + 8, ring as u32 | 1);
            put(ic, at + 12, (ring >> 32) as u32);
            // Interrupção: carga máxima por intervalo (ESIT) = MPS.
            let esit = if kind == 3 || kind == 7 {
                (mps as u32) << 16
            } else {
                0
            };
            put(ic, at + 16, avg | esit);
        }
        let input = slot.in_ctx.phys;
        fence(Ordering::SeqCst);
        self.command(Trb {
            param: input,
            status: 0,
            control: TRB_CONFIGURE_EP << 10 | (slot_id as u32) << 24,
        })?;
        Ok(())
    }

    /// Configura o teclado: endpoint de interrupção, configuração, boot
    /// protocol, sem repetição automática do dispositivo, e enfileira os TRBs.
    fn attach_keyboard(&mut self, dev: &UsbDevice) -> Result<(), &'static str> {
        let k = dev.keyboard.ok_or("sem interface de teclado")?;
        let dci = (k.ep & 0xF) * 2 + 1;
        // Intervalo do xHCI: expoente de 125 µs. HS/SS: bInterval-1;
        // FS/LS: bInterval em ms → log2(ms * 8).
        let interval = match dev.speed {
            3 | 4 => k.interval.clamp(1, 16) - 1,
            _ => {
                let frames = (k.interval.max(1) as u32) * 8;
                (31 - frames.leading_zeros()).clamp(3, 10) as u8
            }
        };
        let ring = Ring::new().ok_or("sem memória")?;
        let phys = ring.mem.phys;
        self.configure_endpoints(dev.slot, &[(dci, phys, k.mps.max(8), 7, interval, 8)])?;
        self.control(
            dev.slot,
            [0x00, 9, dev.config_value, 0, 0, 0, 0, 0],
            0,
            false,
        )?;
        // SET_PROTOCOL(boot) e SET_IDLE(0) na interface (alguns teclados
        // recusam SET_IDLE: não é fatal).
        self.control(dev.slot, [0x21, 0x0B, 0, 0, k.interface, 0, 0, 0], 0, false)?;
        let _ = self.control(dev.slot, [0x21, 0x0A, 0, 0, k.interface, 0, 0, 0], 0, false);
        let mut kbd = Keyboard {
            slot: dev.slot,
            dci,
            ring,
            reports: Dma::new(1).ok_or("sem memória")?,
            pending: Vec::new(),
            queue: alloc::collections::VecDeque::new(),
            received: 0,
        };
        for i in 0..KBD_TRBS {
            let at = kbd.reports.phys + 64 * i as u64;
            let trb = kbd.ring.push(Trb {
                param: at,
                status: 8,
                control: TRB_NORMAL << 10 | TRB_ISP | TRB_IOC,
            });
            kbd.pending.push((trb, i));
        }
        self.db.write(4 * dev.slot as usize, dci as u32);
        self.kbd = Some(kbd);
        Ok(())
    }

    /// Evento do teclado? Guarda o relatório e devolve o TRB à fila.
    fn handle_async(&mut self, e: &Trb) -> bool {
        let db = self.db;
        let Some(k) = self.kbd.as_mut() else {
            return false;
        };
        let (slot, dci) = ((e.control >> 24) as u8, (e.control >> 16 & 0x1F) as u8);
        if e.kind() != EV_TRANSFER || slot != k.slot || dci != k.dci {
            return false;
        }
        let Some(pos) = k.pending.iter().position(|&(p, _)| p == e.param) else {
            return true;
        };
        let (_, i) = k.pending.remove(pos);
        if e.code() == CC_SUCCESS || e.code() == CC_SHORT_PACKET {
            let mut r = [0u8; 8];
            r.copy_from_slice(&k.reports.bytes()[64 * i..64 * i + 8]);
            if k.queue.len() < 64 {
                k.queue.push_back(r);
            }
            k.received += 1;
        }
        let at = k.reports.phys + 64 * i as u64;
        let trb = k.ring.push(Trb {
            param: at,
            status: 8,
            control: TRB_NORMAL << 10 | TRB_ISP | TRB_IOC,
        });
        k.pending.push((trb, i));
        db.write(4 * k.slot as usize, k.dci as u32);
        true
    }
}

/// Alguma interface da configuração tem esta classe?
fn has_interface_class(cfg: &[u8], class: u8) -> bool {
    let mut i = 0;
    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len < 2 || i + len > cfg.len() {
            break;
        }
        if cfg[i + 1] == 4 && len >= 9 && cfg[i + 5] == class {
            return true;
        }
        i += len;
    }
    false
}

// Requisições de hub (USB 2.0, cap. 11).
const HUB_PORT_POWER: u8 = 8;
const HUB_PORT_RESET: u8 = 4;
const HUB_C_PORT_CONNECTION: u8 = 16;
const HUB_C_PORT_RESET: u8 = 20;

impl Hc {
    /// Requisição de classe sem dados para a porta `port` do hub.
    fn hub_feature(
        &mut self,
        slot: u8,
        set: bool,
        feature: u8,
        port: u8,
    ) -> Result<(), &'static str> {
        let req = if set { 3 } else { 1 }; // SET_FEATURE / CLEAR_FEATURE
        self.control(slot, [0x23, req, feature, 0, port, 0, 0, 0], 0, false)
            .map(|_| ())
    }

    /// `GET_STATUS` da porta: (wPortStatus, wPortChange).
    fn hub_port_status(&mut self, slot: u8, port: u8) -> Result<(u16, u16), &'static str> {
        self.buf.bytes()[..4].fill(0);
        self.control(slot, [0xA3, 0, 0, 0, port, 0, 4, 0], 4, true)?;
        let b = &self.buf.bytes()[..4];
        Ok((
            u16::from_le_bytes([b[0], b[1]]),
            u16::from_le_bytes([b[2], b[3]]),
        ))
    }

    /// Configura um hub USB 2/1.1 e devolve os dispositivos ligados nele
    /// (já resetados, prontos para `enumerate`).
    fn setup_hub(
        &mut self,
        dev: &UsbDevice,
        at: &Target,
    ) -> Result<(u8, Vec<Target>), &'static str> {
        if at.speed == 4 {
            return Err("hub USB 3 (SuperSpeed) ainda não suportado");
        }
        if at.depth >= MAX_HUB_DEPTH {
            return Err("hubs demais em cascata");
        }
        self.control(
            dev.slot,
            [0x00, 9, dev.config_value, 0, 0, 0, 0, 0],
            0,
            false,
        )?;
        // Descritor do hub (classe, tipo 0x29).
        self.buf.bytes()[..16].fill(0);
        self.control(dev.slot, [0xA0, 6, 0, 0x29, 0, 0, 16, 0], 16, true)?;
        let (ports, power_ms, ttt) = {
            let d = &self.buf.bytes()[..16];
            if d[1] != 0x29 || d[2] == 0 {
                return Err("descritor de hub inválido");
            }
            let chars = u16::from_le_bytes([d[3], d[4]]);
            (d[2].min(15), d[5] as u64 * 2, (chars >> 5 & 3) as u32)
        };
        // Avisa o xHCI que o slot é um hub (Hub, número de portas, TTT).
        self.mark_hub(dev.slot, ports, ttt)?;
        for p in 1..=ports {
            self.hub_feature(dev.slot, true, HUB_PORT_POWER, p)?;
        }
        crate::sched::sleep_ticks((power_ms / 10).max(10));
        let mut found = Vec::new();
        for p in 1..=ports {
            let (status, _) = self.hub_port_status(dev.slot, p)?;
            if status & 1 == 0 {
                continue;
            }
            self.hub_feature(dev.slot, true, HUB_PORT_RESET, p)?;
            let mut done = false;
            for _ in 0..50 {
                crate::sched::sleep_ticks(1);
                let (st, change) = self.hub_port_status(dev.slot, p)?;
                if change & (1 << 4) != 0 && st & (1 << 4) == 0 {
                    done = true;
                    break;
                }
            }
            let _ = self.hub_feature(dev.slot, false, HUB_C_PORT_RESET, p);
            let _ = self.hub_feature(dev.slot, false, HUB_C_PORT_CONNECTION, p);
            crate::sched::sleep_ticks(2); // recuperação do reset (10 ms)
            let (st, _) = self.hub_port_status(dev.slot, p)?;
            if !done || st & 0b11 != 0b11 {
                kprintln!(
                    "[xhci] hub slot {} porta {p}: reset falhou ({st:#x})",
                    dev.slot
                );
                continue;
            }
            let speed = if st & (1 << 9) != 0 {
                2 // low
            } else if st & (1 << 10) != 0 {
                3 // high
            } else {
                1 // full
            };
            // Low/full-speed atrás de um hub high-speed usam o TT dele.
            let (tt_slot, tt_port) = if at.speed == 3 && speed != 3 {
                (dev.slot, p)
            } else {
                (at.tt_slot, at.tt_port)
            };
            found.push(Target {
                root_port: at.root_port,
                route: at.route | (p as u32) << (4 * at.depth),
                depth: at.depth + 1,
                speed,
                tt_slot,
                tt_port,
            });
        }
        Ok((ports, found))
    }

    /// `Configure Endpoint` só com o contexto de slot: Hub = 1, portas, TTT.
    fn mark_hub(&mut self, slot_id: u8, ports: u8, ttt: u32) -> Result<(), &'static str> {
        let cs = self.ctx_size;
        let slot = self.slot_mut(slot_id).ok_or("slot inexistente")?;
        let mut current = [0u8; 64];
        current[..cs].copy_from_slice(&slot.dev_ctx.bytes()[..cs]);
        let ic = slot.in_ctx.bytes();
        ic.fill(0);
        let get =
            |b: &[u8], off: usize| u32::from_le_bytes(b[off..off + 4].try_into().unwrap_or([0; 4]));
        let put =
            |b: &mut [u8], off: usize, v: u32| b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        put(ic, 4, 1); // add: só o slot
        ic[cs..2 * cs].copy_from_slice(&current[..cs]);
        put(ic, cs, get(&current, 0) | 1 << 26); // Hub
        put(
            ic,
            cs + 4,
            (get(&current, 4) & 0x00FF_FFFF) | (ports as u32) << 24,
        );
        put(ic, cs + 8, (get(&current, 8) & !(3 << 16)) | ttt << 16);
        let input = slot.in_ctx.phys;
        fence(Ordering::SeqCst);
        self.command(Trb {
            param: input,
            status: 0,
            control: TRB_CONFIGURE_EP << 10 | (slot_id as u32) << 24,
        })?;
        Ok(())
    }
}

/// Procura a interface de teclado HID com boot protocol (3/1/1) e o seu
/// endpoint de interrupção IN.
pub fn parse_keyboard(cfg: &[u8]) -> Option<KeyboardIf> {
    let mut i = 0;
    let mut current: Option<u8> = None;
    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len < 2 || i + len > cfg.len() {
            break;
        }
        let d = &cfg[i..i + len];
        match d[1] {
            4 if len >= 9 => {
                current = (d[5] == 3 && d[6] == 1 && d[7] == 1).then_some(d[2]);
            }
            5 if len >= 7 => {
                if let Some(interface) = current
                    && d[2] & 0x80 != 0
                    && d[3] & 3 == 3
                {
                    return Some(KeyboardIf {
                        interface,
                        ep: d[2],
                        mps: u16::from_le_bytes([d[4], d[5]]) & 0x7FF,
                        interval: d[6],
                    });
                }
            }
            _ => {}
        }
        i += len;
    }
    None
}

/// Procura uma interface mass storage bulk-only (8/6/0x50) e seus endpoints
/// bulk num descritor de configuração completo.
pub fn parse_storage(cfg: &[u8]) -> Option<StorageIf> {
    let mut i = 0;
    let mut current: Option<StorageIf> = None;
    let mut found = None;
    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len < 2 || i + len > cfg.len() {
            break;
        }
        let d = &cfg[i..i + len];
        match d[1] {
            4 if len >= 9 => {
                if let Some(s) = current.take().filter(|s| s.bulk_in != 0 && s.bulk_out != 0) {
                    found.get_or_insert(s);
                }
                if d[5] == 8 && d[6] == 6 && d[7] == 0x50 {
                    current = Some(StorageIf {
                        interface: d[2],
                        bulk_in: 0,
                        bulk_out: 0,
                        max_in: 0,
                        max_out: 0,
                    });
                }
            }
            5 if len >= 7 => {
                if let Some(s) = current.as_mut().filter(|_| d[3] & 3 == 2) {
                    let mps = u16::from_le_bytes([d[4], d[5]]) & 0x7FF;
                    if d[2] & 0x80 != 0 {
                        s.bulk_in = d[2];
                        s.max_in = mps;
                    } else {
                        s.bulk_out = d[2];
                        s.max_out = mps;
                    }
                }
            }
            _ => {}
        }
        i += len;
    }
    if let Some(s) = current.filter(|s| s.bulk_in != 0 && s.bulk_out != 0) {
        found.get_or_insert(s);
    }
    found
}

/// Pede a controladora ao firmware (USB Legacy Support, id 1).
fn bios_handoff(cap: Mmio, hcc1: u32) {
    let mut off = ((hcc1 >> 16) as usize) * 4;
    for _ in 0..64 {
        if off == 0 {
            return;
        }
        let v = cap.read(off);
        if v & 0xFF == 1 {
            cap.write(off, v | 1 << 24); // "sistema operacional é o dono"
            let owned = wait_for(100, || cap.read(off) & 1 << 16 == 0);
            if !owned {
                kprintln!("[xhci] o firmware não soltou a controladora; seguindo assim mesmo");
            }
            // Desliga as SMIs do legado.
            cap.write(off + 4, cap.read(off + 4) & 0xFFFF_0000);
            return;
        }
        let next = (v >> 8 & 0xFF) as usize * 4;
        if next == 0 {
            return;
        }
        off += next;
    }
}

fn start(dev: &Device) -> Option<Hc> {
    let mut guard = pci::PCI.lock();
    let root = guard.as_mut()?;
    let (address, size) = match root.bar_info(dev.df, 0) {
        Ok(Some(BarInfo::Memory { address, size, .. })) if address != 0 => (address, size),
        other => {
            kprintln!("[xhci] {}: BAR0 inválida ({other:?})", dev.df);
            return None;
        }
    };
    let (_, cmd) = root.get_status_command(dev.df);
    root.set_command(
        dev.df,
        cmd | Command::MEMORY_SPACE | Command::BUS_MASTER | Command::INTERRUPT_DISABLE,
    );
    drop(guard);
    let cap = Mmio(mm::paging::map_mmio(address, size).ok()?.as_mut_ptr());
    let caplen = cap.read8(CAPLENGTH) as usize;
    let hcs1 = cap.read(HCSPARAMS1);
    let hcs2 = cap.read(HCSPARAMS2);
    let hcc1 = cap.read(HCCPARAMS1);
    let (dboff, rtsoff) = (
        (cap.read(DBOFF) & !3) as usize,
        (cap.read(RTSOFF) & !0x1F) as usize,
    );
    let ports = (hcs1 >> 24) as u8;
    let slots = (hcs1 & 0xFF).min(MAX_SLOTS);
    let fits = |end: usize| end as u64 <= size;
    if !fits(caplen + PORTSC + 0x10 * ports as usize)
        || !fits(rtsoff + 0x40)
        || !fits(dboff + 4 * (slots as usize + 1))
    {
        kprintln!("[xhci] {}: registradores fora da BAR", dev.df);
        return None;
    }
    let (op, rt, db) = (cap.at(caplen), cap.at(rtsoff), cap.at(dboff));
    kprintln!(
        "[xhci] {}: versão {:#x}, {ports} portas, {} slots",
        dev.df,
        cap.read(CAPLENGTH) >> 16,
        hcs1 & 0xFF
    );

    bios_handoff(cap, hcc1);
    op.write(USBCMD, op.read(USBCMD) & !CMD_RS);
    if !wait_for(50, || op.read(USBSTS) & STS_HCH != 0) {
        kprintln!("[xhci] não parou");
        return None;
    }
    op.write(USBCMD, CMD_HCRST);
    if !wait_for(100, || {
        op.read(USBCMD) & CMD_HCRST == 0 && op.read(USBSTS) & STS_CNR == 0
    }) {
        kprintln!("[xhci] reset não terminou");
        return None;
    }
    op.write(CONFIG, slots);

    // DCBAA + scratchpad.
    let mut dcbaa = Dma::new(1)?;
    let n_scratch = ((hcs2 >> 27 & 0x1F) | (hcs2 >> 21 & 0x1F) << 5) as usize;
    let mut scratch = Vec::new();
    if n_scratch > 0 {
        let mut array = Dma::new(1)?;
        for i in 0..n_scratch.min(512) {
            let page = Dma::new(1)?;
            array.bytes()[i * 8..i * 8 + 8].copy_from_slice(&page.phys.to_le_bytes());
            scratch.push(page);
        }
        dcbaa.bytes()[0..8].copy_from_slice(&array.phys.to_le_bytes());
        scratch.push(array);
    }
    op.write64(DCBAAP, dcbaa.phys);

    // Anel de comandos.
    let cmd_ring = Ring::new()?;
    op.write64(CRCR, cmd_ring.mem.phys | 1);

    // Anel de eventos (1 segmento) e ERST.
    let events = Dma::new(1)?;
    let mut erst = Dma::new(1)?;
    erst.bytes()[0..8].copy_from_slice(&events.phys.to_le_bytes());
    erst.bytes()[8..12].copy_from_slice(&(RING_TRBS as u32).to_le_bytes());
    let ir = rt.at(IR0);
    ir.write(IMAN, 1); // limpa pendência, interrupção desligada (IE = 0)
    ir.write(ERSTSZ, 1);
    ir.write64(ERDP, events.phys);
    ir.write64(ERSTBA, erst.phys);

    // Buffer bulk: 128 KiB para achar 64 KiB alinhados a 64 KiB.
    let bulk = Dma::new(2 * BULK_LEN / 4096)?;
    let bulk_off = ((bulk.phys as usize).next_multiple_of(BULK_LEN)) - bulk.phys as usize;

    op.write(USBCMD, CMD_RS);
    if !wait_for(50, || op.read(USBSTS) & STS_HCH == 0) {
        kprintln!("[xhci] não ligou");
        return None;
    }
    Some(Hc {
        op,
        rt,
        db,
        ctx_size: if hcc1 & 1 << 2 != 0 { 64 } else { 32 },
        ports,
        dcbaa,
        _scratch: scratch,
        cmd: cmd_ring,
        events,
        _erst: erst,
        ev_index: 0,
        ev_cycle: true,
        buf: Dma::new(BUF_PAGES)?,
        slots: Vec::new(),
        devices: Vec::new(),
        bulk,
        bulk_off,
        disks: Vec::new(),
        kbd: None,
    })
}

#[derive(Debug, Default)]
pub struct Summary {
    pub controllers: usize,
    pub ports: usize,
    pub connected: usize,
    pub devices: usize,
    /// Pendrives prontos para leitura.
    pub disks: usize,
    /// Teclados USB prontos (no máximo 1).
    pub keyboards: usize,
    /// Hubs configurados.
    pub hubs: usize,
    /// O comando Noop voltou (anel de comandos e de eventos funcionando).
    pub noop: bool,
}

/// Sonda a (primeira) controladora xHCI e enumera os dispositivos nas portas.
pub fn probe(devices: &[Device]) -> Summary {
    let mut s = Summary::default();
    let Some(dev) = devices
        .iter()
        .find(|d| d.info.class == 0x0C && d.info.subclass == 0x03 && d.info.prog_if == 0x30)
    else {
        return s;
    };
    let Some(mut hc) = start(dev) else {
        return s;
    };
    s.controllers = 1;
    s.ports = hc.ports as usize;
    s.noop = hc
        .command(Trb {
            control: TRB_NOOP_CMD << 10,
            ..Trb::default()
        })
        .is_ok();
    // Dá tempo aos dispositivos de aparecerem depois do reset.
    let op = hc.op;
    let port_reg = |p: u8| PORTSC + 0x10 * (p as usize - 1);
    wait_for(20, || {
        (1..=hc.ports).any(|p| op.read(port_reg(p)) & PORT_CCS != 0)
    });
    // Portas raiz conectadas e resetadas; depois, o que estiver atrás de hubs.
    let mut todo = alloc::collections::VecDeque::new();
    for port in 1..=hc.ports {
        let sc = op.read(port_reg(port));
        if sc & PORT_CCS == 0 {
            continue;
        }
        if sc & PORT_PP == 0 {
            op.write(port_reg(port), (sc & !PORT_RW1C) | PORT_PP);
        }
        s.connected += 1;
        if !hc.reset_port(port) {
            kprintln!("[xhci] porta {port}: reset falhou");
            continue;
        }
        let speed = (op.read(port_reg(port)) >> 10 & 0xF) as u8;
        todo.push_back(Target {
            root_port: port,
            speed,
            ..Target::default()
        });
    }
    while let Some(t) = todo.pop_front() {
        let mut d = match hc.enumerate(&t) {
            Ok(d) => d,
            Err(e) => {
                kprintln!("[xhci] porta {} rota {:#x}: {e}", t.root_port, t.route);
                continue;
            }
        };
        kprintln!(
            "[xhci] porta {} rota {:#x} slot {}: {:04x}:{:04x} \"{}\" \"{}\", velocidade {}",
            t.root_port,
            t.route,
            d.slot,
            d.vendor,
            d.product,
            d.manufacturer,
            d.product_name,
            d.speed
        );
        if d.hub_ports != 0 {
            match hc.setup_hub(&d, &t) {
                Ok((ports, children)) => {
                    kprintln!(
                        "[xhci] slot {}: hub de {ports} portas, {} dispositivo(s)",
                        d.slot,
                        children.len()
                    );
                    d.hub_ports = ports;
                    s.hubs += 1;
                    s.connected += children.len();
                    todo.extend(children);
                }
                Err(e) => {
                    kprintln!("[xhci] slot {}: hub: {e}", d.slot);
                    d.hub_ports = 0;
                }
            }
        }
        if d.storage.is_some() {
            match hc.attach_storage(&d) {
                Ok(disk) => {
                    kprintln!(
                        "[xhci] slot {}: pendrive \"{}\" \"{}\", {} setores ({} MiB)",
                        d.slot,
                        disk.vendor,
                        disk.product,
                        disk.sectors,
                        disk.sectors / 2048
                    );
                    hc.disks.push(disk);
                    s.disks += 1;
                }
                Err(e) => kprintln!("[xhci] slot {}: mass storage: {e}", d.slot),
            }
        }
        if d.keyboard.is_some() && hc.kbd.is_none() {
            match hc.attach_keyboard(&d) {
                Ok(()) => {
                    kprintln!("[xhci] slot {}: teclado USB pronto", d.slot);
                    s.keyboards += 1;
                }
                Err(e) => kprintln!("[xhci] slot {}: teclado: {e}", d.slot),
            }
        }
        hc.devices.push(d);
        s.devices += 1;
    }
    *lock() = Some(hc);
    s
}

/// Dispositivos USB enumerados.
pub fn devices() -> Vec<UsbDevice> {
    lock()
        .as_ref()
        .map(|h| h.devices.clone())
        .unwrap_or_default()
}

pub fn disk_count() -> usize {
    lock().as_ref().map_or(0, |h| h.disks.len())
}

pub fn disk_sectors(i: usize) -> Option<u64> {
    lock().as_ref()?.disks.get(i).map(|d| d.sectors)
}

/// Fabricante e produto (INQUIRY) do pendrive `i`.
pub fn disk_id(i: usize) -> Option<(String, String)> {
    let g = lock();
    let d = g.as_ref()?.disks.get(i)?;
    Some((d.vendor.clone(), d.product.clone()))
}

/// Lê setores do pendrive `i` (só leitura: não existe caminho de escrita).
pub fn read_sectors(i: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    let mut g = lock();
    let hc = g.as_mut().ok_or(())?;
    let d = hc.disks.get(i).ok_or(())?;
    if !buf.len().is_multiple_of(512)
        || lba + (buf.len() / 512) as u64 > d.sectors
        || lba > u32::MAX as u64
    {
        return Err(());
    }
    hc.read(i, lba, buf).map_err(|e| {
        kprintln!("[xhci] pendrive {i}: leitura em {lba}: {e}");
    })
}

/// Relatórios novos do teclado USB (boot protocol, 8 bytes cada). Não espera:
/// se outra tarefa estiver usando a controladora (lendo um disco), devolve
/// vazio — os eventos do teclado são guardados por ela e saem na próxima vez.
pub fn poll_keyboard() -> Vec<[u8; 8]> {
    let Some(mut g) = XHCI.try_lock() else {
        return Vec::new();
    };
    let Some(hc) = g.as_mut() else {
        return Vec::new();
    };
    if hc.kbd.is_none() {
        return Vec::new();
    }
    while let Some(e) = hc.poll_event() {
        // Fora de um comando, só os eventos do teclado interessam.
        hc.handle_async(&e);
    }
    hc.kbd
        .as_mut()
        .map(|k| k.queue.drain(..).collect())
        .unwrap_or_default()
}

/// Relatórios que o teclado USB já mandou (`None` = não há teclado USB).
pub fn keyboard_status() -> Option<u64> {
    lock().as_ref()?.kbd.as_ref().map(|k| k.received)
}
