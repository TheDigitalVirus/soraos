//! NVMe (C10b leitura; I5d escrita, só para discos que `storage::writable` autoriza).
//!
//! - Controladora: classe PCI 01:08:02, registradores na BAR0.
//! - Desliga a controladora (o firmware pode tê-la deixado ligada), cria a fila
//!   de administração, liga, e cria **um** par de filas de E/S (id 1). Sem
//!   interrupções: cada comando é esperado por polling cedendo a CPU.
//! - Comandos de administração: `Identify` (controladora e namespaces),
//!   `Create I/O CQ/SQ`. De E/S: `Read`, `Write` e `Flush` (I5d; a trava de quais discos
//!   aceitam escrita fica em `storage.rs`: o resgate não escreve no disco do usuário).
//! - Dados por um buffer de DMA de 64 KiB (PRP1 + lista de PRPs fixa); leituras
//!   maiores viram vários comandos. Só namespaces com setor de 512 B.

use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use spin::{Mutex, MutexGuard};
use virtio_drivers::transport::pci::bus::{BarInfo, Command};

use super::dma::{Dma, wait_for};
use super::pci::{self, Device};
use crate::{kprintln, mm, sched};

pub const SECTOR: usize = 512;
/// Buffer de dados: 16 páginas = 128 setores.
const BUF_PAGES: usize = 16;
/// Entradas por fila (admin e E/S).
const QUEUE_LEN: u16 = 16;
/// Prazo de um comando (5 s).
const CMD_TIMEOUT_TICKS: u64 = 500;
/// Namespaces examinados por controladora.
const MAX_NS: u32 = 16;

// Registradores.
const CAP: usize = 0x00;
const VS: usize = 0x08;
const INTMS: usize = 0x0C;
const CC: usize = 0x14;
const CSTS: usize = 0x1C;
const AQA: usize = 0x24;
const ASQ: usize = 0x28;
const ACQ: usize = 0x30;
const CC_EN: u32 = 1;
/// 64 B por entrada de submissão, 16 B por conclusão; páginas de 4 KiB.
const CC_QUEUES: u32 = 6 << 16 | 4 << 20;
const CSTS_RDY: u32 = 1;
const CSTS_CFS: u32 = 2;

// Opcodes.
const ADM_CREATE_SQ: u8 = 0x01;
const ADM_CREATE_CQ: u8 = 0x05;
const ADM_IDENTIFY: u8 = 0x06;
const IO_FLUSH: u8 = 0x00;
const IO_WRITE: u8 = 0x01;
const IO_READ: u8 = 0x02;

#[derive(Clone, Copy)]
struct Regs(*mut u8);

// SAFETY: MMIO da controladora; o acesso é serializado pelo lock `NVME`.
unsafe impl Send for Regs {}

impl Regs {
    fn read(self, off: usize) -> u32 {
        // SAFETY: registrador de 32 bits dentro da BAR0 mapeada.
        unsafe { read_volatile(self.0.add(off) as *const u32) }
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

/// Um par de filas (submissão + conclusão).
struct Queue {
    id: u16,
    sq: Dma,
    cq: Dma,
    tail: u16,
    head: u16,
    phase: bool,
    cid: u16,
}

impl Queue {
    fn new(id: u16) -> Option<Queue> {
        Some(Queue {
            id,
            sq: Dma::new(1)?,
            cq: Dma::new(1)?,
            tail: 0,
            head: 0,
            phase: true,
            cid: 0,
        })
    }
}

struct Ctrl {
    regs: Regs,
    stride: usize,
    admin: Queue,
    io: Option<Queue>,
    ident: Dma,
    buf: Dma,
    prp_list: Dma,
    max_sectors: usize,
    model: String,
    serial: String,
}

/// Um namespace (o "disco" do NVMe).
struct Ns {
    ctrl: usize,
    nsid: u32,
    sectors: u64,
}

struct Nvme {
    ctrls: Vec<Ctrl>,
    disks: Vec<Ns>,
}

static NVME: Mutex<Nvme> = Mutex::new(Nvme {
    ctrls: Vec::new(),
    disks: Vec::new(),
});

fn lock() -> MutexGuard<'static, Nvme> {
    loop {
        if let Some(g) = NVME.try_lock() {
            return g;
        }
        sched::yield_now();
    }
}

fn text(b: &[u8]) -> String {
    String::from(String::from_utf8_lossy(b).trim())
}

impl Ctrl {
    /// Endereço do doorbell da fila `qid` (`cq` = conclusão).
    fn doorbell(&self, qid: u16, cq: bool) -> usize {
        0x1000 + (2 * qid as usize + cq as usize) * self.stride
    }

    /// Submete um comando (dwords 0..16, o CID é preenchido aqui) e espera a
    /// conclusão. Devolve o dword 0 da conclusão.
    fn submit(&mut self, io: bool, mut cmd: [u32; 16]) -> Result<u32, &'static str> {
        let regs = self.regs;
        let (sq_db, cq_db) = {
            let qid = if io { 1 } else { 0 };
            (self.doorbell(qid, false), self.doorbell(qid, true))
        };
        let q = if io {
            self.io.as_mut().ok_or("sem fila de E/S")?
        } else {
            &mut self.admin
        };
        q.cid = q.cid.wrapping_add(1);
        let cid = q.cid;
        cmd[0] = (cmd[0] & 0xFFFF) | (cid as u32) << 16;
        let slot = q.tail as usize * 64;
        for (i, dw) in cmd.iter().enumerate() {
            q.sq.bytes()[slot + 4 * i..slot + 4 * i + 4].copy_from_slice(&dw.to_le_bytes());
        }
        q.tail = (q.tail + 1) % QUEUE_LEN;
        fence(Ordering::SeqCst);
        regs.write(sq_db, q.tail as u32);
        // Espera a entrada de conclusão com a fase atual.
        let at = q.head as usize * 16;
        let phase = q.phase;
        let cq = &q.cq;
        let ready = wait_for(CMD_TIMEOUT_TICKS, || {
            (cq.read_u32(at + 12) >> 16 & 1 == 1) == phase
        });
        if !ready {
            return Err("comando não terminou em 5 s");
        }
        fence(Ordering::SeqCst);
        let dw0 = q.cq.read_u32(at);
        let dw3 = q.cq.read_u32(at + 12);
        q.head = (q.head + 1) % QUEUE_LEN;
        if q.head == 0 {
            q.phase = !q.phase;
        }
        regs.write(cq_db, q.head as u32);
        if dw3 & 0xFFFF != cid as u32 {
            return Err("conclusão de outro comando");
        }
        let status = dw3 >> 17 & 0x7FFF;
        if status != 0 {
            kprintln!("[nvme] comando {:#x}: status {status:#x}", cmd[0] & 0xFF);
            return Err("erro do disco");
        }
        Ok(dw0)
    }

    /// `Identify` com o resultado em `ident`.
    fn identify(&mut self, cns: u32, nsid: u32) -> Result<(), &'static str> {
        let mut cmd = [0u32; 16];
        cmd[0] = ADM_IDENTIFY as u32;
        cmd[1] = nsid;
        cmd[6] = self.ident.phys as u32;
        cmd[7] = (self.ident.phys >> 32) as u32;
        cmd[10] = cns;
        self.submit(false, cmd).map(|_| ())
    }

    fn create_io_queues(&mut self) -> Result<(), &'static str> {
        let q = Queue::new(1).ok_or("sem memória para a fila")?;
        let size = (QUEUE_LEN as u32 - 1) << 16;
        let (cq, sq, id) = (q.cq.phys, q.sq.phys, q.id as u32);
        let mut cmd = [0u32; 16];
        cmd[0] = ADM_CREATE_CQ as u32;
        cmd[6] = cq as u32;
        cmd[7] = (cq >> 32) as u32;
        cmd[10] = size | id;
        cmd[11] = 1; // contígua, sem interrupção
        self.submit(false, cmd)?;
        let mut cmd = [0u32; 16];
        cmd[0] = ADM_CREATE_SQ as u32;
        cmd[6] = sq as u32;
        cmd[7] = (sq >> 32) as u32;
        cmd[10] = size | id;
        cmd[11] = id << 16 | 1; // usa a CQ 1, contígua
        self.submit(false, cmd)?;
        self.io = Some(q);
        Ok(())
    }

    fn read(&mut self, nsid: u32, lba: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let mut done = 0;
        while done < out.len() {
            let n = ((out.len() - done) / SECTOR).min(self.max_sectors);
            let pages = (n * SECTOR).div_ceil(4096);
            let prp2 = match pages {
                1 => 0,
                2 => self.buf.phys + 4096,
                _ => self.prp_list.phys,
            };
            let start = lba + (done / SECTOR) as u64;
            let mut cmd = [0u32; 16];
            cmd[0] = IO_READ as u32;
            cmd[1] = nsid;
            cmd[6] = self.buf.phys as u32;
            cmd[7] = (self.buf.phys >> 32) as u32;
            cmd[8] = prp2 as u32;
            cmd[9] = (prp2 >> 32) as u32;
            cmd[10] = start as u32;
            cmd[11] = (start >> 32) as u32;
            cmd[12] = n as u32 - 1;
            self.submit(true, cmd)?;
            out[done..done + n * SECTOR].copy_from_slice(&self.buf.bytes()[..n * SECTOR]);
            done += n * SECTOR;
        }
        Ok(())
    }
}

impl Ctrl {
    /// Grava setores (I5d) e esvazia o cache do namespace.
    fn write(&mut self, nsid: u32, lba: u64, data: &[u8]) -> Result<(), &'static str> {
        let mut done = 0;
        while done < data.len() {
            let n = ((data.len() - done) / SECTOR).min(self.max_sectors);
            self.buf.bytes()[..n * SECTOR].copy_from_slice(&data[done..done + n * SECTOR]);
            let pages = (n * SECTOR).div_ceil(4096);
            let prp2 = match pages {
                1 => 0,
                2 => self.buf.phys + 4096,
                _ => self.prp_list.phys,
            };
            let start = lba + (done / SECTOR) as u64;
            let mut cmd = [0u32; 16];
            cmd[0] = IO_WRITE as u32;
            cmd[1] = nsid;
            cmd[6] = self.buf.phys as u32;
            cmd[7] = (self.buf.phys >> 32) as u32;
            cmd[8] = prp2 as u32;
            cmd[9] = (prp2 >> 32) as u32;
            cmd[10] = start as u32;
            cmd[11] = (start >> 32) as u32;
            cmd[12] = n as u32 - 1;
            self.submit(true, cmd)?;
            done += n * SECTOR;
        }
        let mut cmd = [0u32; 16];
        cmd[0] = IO_FLUSH as u32;
        cmd[1] = nsid;
        self.submit(true, cmd).map(|_| ())
    }
}

/// Desliga, configura a fila de administração e liga a controladora.
fn start_controller(dev: &Device) -> Option<Ctrl> {
    let mut guard = pci::PCI.lock();
    let root = guard.as_mut()?;
    let (address, size) = match root.bar_info(dev.df, 0) {
        Ok(Some(BarInfo::Memory { address, size, .. })) if address != 0 => (address, size),
        other => {
            kprintln!("[nvme] {}: BAR0 inválida ({other:?})", dev.df);
            return None;
        }
    };
    let (_, cmd) = root.get_status_command(dev.df);
    // INTx desligado no PCI: o driver usa polling, e uma linha compartilhada
    // com um virtio não pode ficar presa por este dispositivo.
    root.set_command(
        dev.df,
        cmd | Command::MEMORY_SPACE | Command::BUS_MASTER | Command::INTERRUPT_DISABLE,
    );
    drop(guard);
    let regs = Regs(
        mm::paging::map_mmio(address, size.max(0x2000))
            .ok()?
            .as_mut_ptr(),
    );
    let cap = regs.read(CAP) as u64 | (regs.read(CAP + 4) as u64) << 32;
    let stride = 4usize << (cap >> 32 & 0xF);
    // CAP.TO em unidades de 500 ms → tiques de 10 ms.
    let timeout = ((cap >> 24 & 0xFF).max(1)) * 50;
    if 0x1000 + 4 * stride > size as usize {
        kprintln!("[nvme] {}: doorbells fora da BAR", dev.df);
        return None;
    }

    regs.write(CC, regs.read(CC) & !CC_EN);
    if !wait_for(timeout, || regs.read(CSTS) & CSTS_RDY == 0) {
        kprintln!("[nvme] {}: não desligou", dev.df);
        return None;
    }
    let admin = Queue::new(0)?;
    let depth = QUEUE_LEN as u32 - 1;
    regs.write(AQA, depth << 16 | depth);
    regs.write64(ASQ, admin.sq.phys);
    regs.write64(ACQ, admin.cq.phys);
    regs.write(INTMS, u32::MAX); // e mascarado na controladora
    regs.write(CC, CC_QUEUES | CC_EN);
    if !wait_for(timeout, || regs.read(CSTS) & (CSTS_RDY | CSTS_CFS) != 0)
        || regs.read(CSTS) & CSTS_CFS != 0
    {
        kprintln!("[nvme] {}: não ligou (csts {:#x})", dev.df, regs.read(CSTS));
        return None;
    }

    let buf = Dma::new(BUF_PAGES)?;
    let mut prp_list = Dma::new(1)?;
    let base = buf.phys;
    for (i, e) in prp_list.bytes()[..8 * (BUF_PAGES - 1)]
        .chunks_exact_mut(8)
        .enumerate()
    {
        e.copy_from_slice(&(base + 4096 * (i as u64 + 1)).to_le_bytes());
    }
    Some(Ctrl {
        regs,
        stride,
        admin,
        io: None,
        ident: Dma::new(1)?,
        buf,
        prp_list,
        max_sectors: BUF_PAGES * 4096 / SECTOR,
        model: String::new(),
        serial: String::new(),
    })
}

#[derive(Debug, Default)]
pub struct Summary {
    pub controllers: usize,
    pub namespaces: usize,
    pub version: u32,
}

/// Sonda as controladoras NVMe e seus namespaces.
pub fn probe(devices: &[Device]) -> Summary {
    let mut s = Summary::default();
    for dev in devices
        .iter()
        .filter(|d| d.info.class == 0x01 && d.info.subclass == 0x08 && d.info.prog_if == 0x02)
    {
        let Some(mut c) = start_controller(dev) else {
            continue;
        };
        s.version = c.regs.read(VS);
        if c.identify(1, 0).is_err() {
            kprintln!("[nvme] {}: identify da controladora falhou", dev.df);
            continue;
        }
        let id = c.ident.bytes();
        c.serial = text(&id[4..24]);
        c.model = text(&id[24..64]);
        let mdts = id[77];
        let nn = u32::from_le_bytes([id[516], id[517], id[518], id[519]]);
        if mdts != 0 {
            let limit = (4096usize << mdts) / SECTOR;
            c.max_sectors = c.max_sectors.min(limit);
        }
        if let Err(e) = c.create_io_queues() {
            kprintln!("[nvme] {}: filas de E/S: {e}", dev.df);
            continue;
        }
        let mut found = Vec::new();
        for nsid in 1..=nn.min(MAX_NS) {
            if c.identify(0, nsid).is_err() {
                continue;
            }
            let id = c.ident.bytes();
            let nsze = u64::from_le_bytes(id[0..8].try_into().unwrap_or([0; 8]));
            let fmt = (id[26] & 0xF) as usize;
            let lbads = id[128 + 4 * fmt + 2];
            if nsze == 0 {
                continue;
            }
            if lbads != 9 {
                kprintln!(
                    "[nvme] ns {nsid}: setor de {} B (só 512 B por enquanto)",
                    1u64 << lbads
                );
                continue;
            }
            kprintln!(
                "[nvme] {} ns {nsid}: \"{}\" série \"{}\", {nsze} setores ({} MiB)",
                dev.df,
                c.model,
                c.serial,
                nsze / 2048
            );
            found.push((nsid, nsze));
        }
        let mut g = lock();
        let ctrl = g.ctrls.len();
        g.ctrls.push(c);
        for (nsid, sectors) in found {
            g.disks.push(Ns {
                ctrl,
                nsid,
                sectors,
            });
            s.namespaces += 1;
        }
        s.controllers += 1;
    }
    s
}

pub fn disk_count() -> usize {
    lock().disks.len()
}

pub fn disk_sectors(i: usize) -> Option<u64> {
    lock().disks.get(i).map(|d| d.sectors)
}

/// Modelo e número de série da controladora do disco `i`.
pub fn disk_id(i: usize) -> Option<(String, String)> {
    let g = lock();
    let c = &g.ctrls[g.disks.get(i)?.ctrl];
    Some((c.model.clone(), c.serial.clone()))
}

/// Lê setores do namespace `i`.
pub fn read_sectors(i: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    let mut g = lock();
    let Nvme { ctrls, disks } = &mut *g;
    let d = disks.get(i).ok_or(())?;
    if !buf.len().is_multiple_of(SECTOR) || lba + (buf.len() / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    ctrls[d.ctrl].read(d.nsid, lba, buf).map_err(|e| {
        kprintln!("[nvme] ns {}: leitura em {lba}: {e}", d.nsid);
    })
}

/// Grava setores no namespace `i` (I5d). Só use em discos autorizados (`storage::writable`).
pub fn write_sectors(i: usize, lba: u64, buf: &[u8]) -> Result<(), ()> {
    let mut g = lock();
    let Nvme { ctrls, disks } = &mut *g;
    let d = disks.get(i).ok_or(())?;
    if buf.is_empty() || !buf.len().is_multiple_of(SECTOR) || lba + (buf.len() / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    ctrls[d.ctrl].write(d.nsid, lba, buf).map_err(|e| {
        kprintln!("[nvme] ns {}: escrita em {lba}: {e}", d.nsid);
    })
}
