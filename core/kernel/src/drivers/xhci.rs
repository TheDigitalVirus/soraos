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
//! - O passo seguinte (C10c-2) usa a interface mass storage (classe 8, SCSI,
//!   bulk-only) encontrada aqui para ler o disco.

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
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_NOOP_CMD: u32 = 23;
const EV_TRANSFER: u32 = 32;
const EV_CMD_COMPLETE: u32 = 33;
const CC_SUCCESS: u32 = 1;
const CC_SHORT_PACKET: u32 = 13;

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

/// Um dispositivo USB endereçado.
#[derive(Debug, Clone)]
pub struct UsbDevice {
    pub slot: u8,
    pub port: u8,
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
    fn address(&mut self, port: u8, speed: u8) -> Result<u8, &'static str> {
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
        put(ic, cs, (speed as u32) << 20 | 1 << 27); // slot: velocidade, 1 contexto
        put(ic, cs + 4, (port as u32) << 16); // porta raiz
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
    fn enumerate(&mut self, port: u8) -> Result<UsbDevice, &'static str> {
        let sc = self.op.read(PORTSC + 0x10 * (port as usize - 1));
        let speed = (sc >> 10 & 0xF) as u8;
        let slot = self.address(port, speed)?;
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
        Ok(UsbDevice {
            slot,
            port,
            speed,
            vendor,
            product,
            class,
            config_value: cfg[5],
            manufacturer,
            product_name,
            storage: parse_storage(&cfg),
        })
    }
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
    })
}

#[derive(Debug, Default)]
pub struct Summary {
    pub controllers: usize,
    pub ports: usize,
    pub connected: usize,
    pub devices: usize,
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
        match hc.enumerate(port) {
            Ok(d) => {
                kprintln!(
                    "[xhci] porta {port} slot {}: {:04x}:{:04x} \"{}\" \"{}\", velocidade {}, mass storage {:?}",
                    d.slot,
                    d.vendor,
                    d.product,
                    d.manufacturer,
                    d.product_name,
                    d.speed,
                    d.storage
                );
                hc.devices.push(d);
                s.devices += 1;
            }
            Err(e) => kprintln!("[xhci] porta {port}: {e}"),
        }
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
