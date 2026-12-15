//! AHCI (SATA), **somente leitura** (C10a).
//!
//! - Controladora: classe PCI 01:06:01, registradores na BAR5 (ABAR).
//! - Reset da controladora (o firmware pode tê-la deixado rodando), `AE`
//!   ligado, interrupções desligadas: o driver espera por *polling* (cedendo a
//!   CPU), o que basta para o resgate.
//! - Por porta com disco ATA: uma página de DMA com a lista de comandos (só o
//!   slot 0), a área de FIS recebidos e a tabela de comando (um PRD), mais um
//!   buffer de DMA de 64 KiB (128 setores) por onde passam as leituras.
//! - Comandos: `IDENTIFY DEVICE` (modelo, número de série, setores LBA48) e
//!   `READ DMA EXT`. Não há caminho de escrita: o resgate nunca escreve no
//!   disco do usuário (ver `docs/storage.md`).

use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use spin::{Mutex, MutexGuard};
use virtio_drivers::transport::pci::bus::{BarInfo, Command};

use super::dma::{Dma, wait_for};
use super::pci::{self, Device};
use crate::mm;
use crate::{kprintln, sched};

pub const SECTOR: usize = 512;
/// Setores por comando (tamanho do buffer de DMA).
pub const MAX_SECTORS: usize = 128;
/// Prazo de um comando (5 s).
const CMD_TIMEOUT_TICKS: u64 = 500;

// Registradores da controladora (HBA).
const CAP: usize = 0x00;
const GHC: usize = 0x04;
const IS: usize = 0x08;
const PI: usize = 0x0C;
const VS: usize = 0x10;
const GHC_HR: u32 = 1 << 0;
const GHC_AE: u32 = 1 << 31;
const CAP_SSS: u32 = 1 << 27;

// Registradores de porta (0x100 + 0x80 * n).
const PX_CLB: usize = 0x00;
const PX_CLBU: usize = 0x04;
const PX_FB: usize = 0x08;
const PX_FBU: usize = 0x0C;
const PX_IS: usize = 0x10;
const PX_IE: usize = 0x14;
const PX_CMD: usize = 0x18;
const PX_TFD: usize = 0x20;
const PX_SIG: usize = 0x24;
const PX_SSTS: usize = 0x28;
const PX_SERR: usize = 0x30;
const PX_CI: usize = 0x38;
const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const TFD_ERR: u32 = 1 << 0;
const TFD_DRQ: u32 = 1 << 3;
const TFD_BSY: u32 = 1 << 7;
const IS_TFES: u32 = 1 << 30;
const SIG_ATA: u32 = 0x0000_0101;
/// Assinatura ainda não recebida (alguns controladores reais): tenta o IDENTIFY.
const SIG_NONE: u32 = 0xFFFF_FFFF;

const ATA_IDENTIFY: u8 = 0xEC;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xEA;

// Layout da página de controle da porta.
const OFF_FIS: usize = 0x400;
const OFF_TABLE: usize = 0x500;

/// Registradores mapeados (MMIO sem cache).
#[derive(Clone, Copy)]
struct Regs(*mut u8);

// SAFETY: MMIO da controladora; o acesso é serializado pelo lock `DISKS`.
unsafe impl Send for Regs {}

impl Regs {
    fn read(self, off: usize) -> u32 {
        // SAFETY: `off` é um registrador de 32 bits dentro da ABAR mapeada.
        unsafe { read_volatile(self.0.add(off) as *const u32) }
    }

    fn write(self, off: usize, v: u32) {
        // SAFETY: idem.
        unsafe { write_volatile(self.0.add(off) as *mut u32, v) }
    }

    fn port(self, n: usize) -> Regs {
        // SAFETY: `probe` só usa portas que cabem na ABAR mapeada.
        Regs(unsafe { self.0.add(0x100 + 0x80 * n) })
    }
}

/// Um disco SATA encontrado.
pub struct Disk {
    regs: Regs,
    ctl: Dma,
    buf: Dma,
    pub port: usize,
    pub sectors: u64,
    pub model: String,
    pub serial: String,
}

static DISKS: Mutex<Vec<Disk>> = Mutex::new(Vec::new());

/// Lock que cede a CPU em vez de girar (o dono pode estar esperando o disco).
fn lock() -> MutexGuard<'static, Vec<Disk>> {
    loop {
        if let Some(g) = DISKS.try_lock() {
            return g;
        }
        sched::yield_now();
    }
}

/// Resumo da sondagem (para os gates e o log).
#[derive(Debug, Default)]
pub struct Summary {
    pub controllers: usize,
    pub ports: usize,
    pub disks: usize,
    pub version: u32,
}

/// Para o processamento de comandos da porta (ST e FRE desligados).
fn stop(p: Regs) -> bool {
    p.write(PX_CMD, p.read(PX_CMD) & !CMD_ST);
    let a = wait_for(50, || p.read(PX_CMD) & CMD_CR == 0);
    p.write(PX_CMD, p.read(PX_CMD) & !CMD_FRE);
    a && wait_for(50, || p.read(PX_CMD) & CMD_FR == 0)
}

impl Disk {
    /// Prepara a porta: memória de comandos, FIS, e liga o processamento.
    fn open(regs: Regs, port: usize) -> Option<Disk> {
        let p = regs.port(port);
        if !stop(p) {
            kprintln!("[ahci] porta {port}: não parou");
            return None;
        }
        let ctl = Dma::new(1)?;
        let buf = Dma::new(MAX_SECTORS * SECTOR / 4096)?;
        let clb = ctl.phys;
        let fb = ctl.phys + OFF_FIS as u64;
        p.write(PX_CLB, clb as u32);
        p.write(PX_CLBU, (clb >> 32) as u32);
        p.write(PX_FB, fb as u32);
        p.write(PX_FBU, (fb >> 32) as u32);
        p.write(PX_SERR, u32::MAX);
        p.write(PX_IS, u32::MAX);
        p.write(PX_IE, 0);
        p.write(PX_CMD, p.read(PX_CMD) | CMD_FRE);
        if !wait_for(100, || p.read(PX_TFD) & (TFD_BSY | TFD_DRQ) == 0) {
            kprintln!("[ahci] porta {port}: disco ocupado");
            return None;
        }
        p.write(PX_CMD, p.read(PX_CMD) | CMD_ST);
        let mut d = Disk {
            regs,
            ctl,
            buf,
            port,
            sectors: 0,
            model: String::new(),
            serial: String::new(),
        };
        d.identify().ok()?;
        Some(d)
    }

    /// Monta o comando no slot 0 e espera terminar. `count` setores vão para
    /// o buffer de DMA.
    fn command(&mut self, ata: u8, lba: u64, count: usize) -> Result<(), &'static str> {
        let p = self.regs.port(self.port);
        if !wait_for(CMD_TIMEOUT_TICKS, || {
            p.read(PX_TFD) & (TFD_BSY | TFD_DRQ) == 0
        }) {
            return Err("disco ocupado");
        }
        let bytes = count * SECTOR;
        let table = self.ctl.phys + OFF_TABLE as u64;
        let buf = self.buf.phys;
        let ctl = self.ctl.bytes();
        // Cabeçalho de comando 0: FIS de 5 dwords, 1 PRD (nenhum no flush), bit W nas escritas.
        let prdtl = u32::from(count > 0);
        let write = u32::from(ata == ATA_WRITE_DMA_EXT) << 6;
        ctl[..32].fill(0);
        ctl[0..4].copy_from_slice(&(5u32 | write | prdtl << 16).to_le_bytes());
        ctl[8..12].copy_from_slice(&(table as u32).to_le_bytes());
        ctl[12..16].copy_from_slice(&((table >> 32) as u32).to_le_bytes());
        // Tabela: FIS Register H2D + PRD.
        let t = &mut ctl[OFF_TABLE..OFF_TABLE + 0x90];
        t.fill(0);
        let l = lba.to_le_bytes();
        let c = (count as u16).to_le_bytes();
        t[0] = 0x27; // FIS H2D
        t[1] = 0x80; // é um comando
        t[2] = ata;
        t[4..7].copy_from_slice(&l[0..3]);
        t[7] = if ata == ATA_IDENTIFY { 0 } else { 0x40 }; // modo LBA
        t[8..11].copy_from_slice(&l[3..6]);
        t[12..14].copy_from_slice(&c);
        t[0x80..0x84].copy_from_slice(&(buf as u32).to_le_bytes());
        t[0x84..0x88].copy_from_slice(&((buf >> 32) as u32).to_le_bytes());
        if count > 0 {
            t[0x8C..0x90].copy_from_slice(&((bytes as u32 - 1) & 0x3F_FFFF).to_le_bytes());
        }
        p.write(PX_IS, u32::MAX);
        // A tabela (memória comum) tem de estar escrita antes do doorbell.
        fence(Ordering::SeqCst);
        p.write(PX_CI, 1);
        let done = wait_for(CMD_TIMEOUT_TICKS, || {
            p.read(PX_CI) & 1 == 0 || p.read(PX_IS) & IS_TFES != 0
        });
        if !done {
            return Err("comando não terminou em 5 s");
        }
        if p.read(PX_IS) & IS_TFES != 0 || p.read(PX_TFD) & TFD_ERR != 0 {
            kprintln!(
                "[ahci] porta {}: erro (tfd {:#x}, is {:#x})",
                self.port,
                p.read(PX_TFD),
                p.read(PX_IS)
            );
            // Recupera a porta para o próximo comando.
            stop(p);
            p.write(PX_SERR, u32::MAX);
            p.write(PX_IS, u32::MAX);
            p.write(PX_CMD, p.read(PX_CMD) | CMD_FRE);
            p.write(PX_CMD, p.read(PX_CMD) | CMD_ST);
            return Err("erro do disco");
        }
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn identify(&mut self) -> Result<(), &'static str> {
        self.command(ATA_IDENTIFY, 0, 1)?;
        let id = &self.buf.bytes()[..SECTOR];
        let word = |i: usize| u16::from_le_bytes([id[2 * i], id[2 * i + 1]]);
        let text = |a: usize, b: usize| {
            let mut s = String::new();
            for i in a..b {
                let w = word(i);
                s.push((w >> 8) as u8 as char);
                s.push((w & 0xFF) as u8 as char);
            }
            String::from(s.trim())
        };
        let lba48 = word(83) & (1 << 10) != 0;
        self.sectors = if lba48 {
            (0..4).map(|i| (word(100 + i) as u64) << (16 * i)).sum()
        } else {
            word(60) as u64 | (word(61) as u64) << 16
        };
        self.serial = text(10, 20);
        self.model = text(27, 47);
        if self.sectors == 0 {
            return Err("disco sem setores");
        }
        Ok(())
    }

    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let mut done = 0;
        while done < out.len() {
            let n = ((out.len() - done) / SECTOR).min(MAX_SECTORS);
            self.command(ATA_READ_DMA_EXT, lba + (done / SECTOR) as u64, n)?;
            out[done..done + n * SECTOR].copy_from_slice(&self.buf.bytes()[..n * SECTOR]);
            done += n * SECTOR;
        }
        Ok(())
    }

    /// Grava setores (I5d) e esvazia o cache do disco.
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), &'static str> {
        let mut done = 0;
        while done < data.len() {
            let n = ((data.len() - done) / SECTOR).min(MAX_SECTORS);
            self.buf.bytes()[..n * SECTOR].copy_from_slice(&data[done..done + n * SECTOR]);
            self.command(ATA_WRITE_DMA_EXT, lba + (done / SECTOR) as u64, n)?;
            done += n * SECTOR;
        }
        self.command(ATA_FLUSH_EXT, 0, 0)
    }
}

/// Liga a controladora: memória e bus master; reset; AHCI ligado.
fn start_controller(dev: &Device) -> Option<(Regs, u64)> {
    let mut guard = pci::PCI.lock();
    let root = guard.as_mut()?;
    let (address, size) = match root.bar_info(dev.df, 5) {
        Ok(Some(BarInfo::Memory { address, size, .. })) if address != 0 => (address, size),
        other => {
            kprintln!("[ahci] {}: BAR5 inválida ({other:?})", dev.df);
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
    let virt = mm::paging::map_mmio(address, size).ok()?;
    let hba = Regs(virt.as_mut_ptr());
    hba.write(GHC, hba.read(GHC) | GHC_AE);
    hba.write(GHC, hba.read(GHC) | GHC_HR);
    if !wait_for(100, || hba.read(GHC) & GHC_HR == 0) {
        kprintln!("[ahci] {}: reset não terminou", dev.df);
        return None;
    }
    hba.write(GHC, GHC_AE); // interrupções desligadas (polling)
    hba.write(IS, u32::MAX);
    Some((hba, size))
}

/// Sonda as controladoras AHCI e os discos ATA ligados a elas.
pub fn probe(devices: &[Device]) -> Summary {
    let mut s = Summary::default();
    for dev in devices
        .iter()
        .filter(|d| d.info.class == 0x01 && d.info.subclass == 0x06 && d.info.prog_if == 0x01)
    {
        let Some((hba, size)) = start_controller(dev) else {
            continue;
        };
        s.controllers += 1;
        s.version = hba.read(VS);
        let cap = hba.read(CAP);
        let pi = hba.read(PI);
        // Só as portas implementadas que cabem na BAR mapeada.
        let fits = |n: usize| 0x100 + 0x80 * (n as u64 + 1) <= size;
        for port in (0..32).filter(|&n| pi & (1 << n) != 0 && fits(n)) {
            s.ports += 1;
            let p = hba.port(port);
            if cap & CAP_SSS != 0 {
                p.write(PX_CMD, p.read(PX_CMD) | CMD_SUD);
            }
            // Depois do reset o link leva alguns ms para subir; porta sem nada
            // ligado (DET = 0) não espera o prazo inteiro.
            let det = || p.read(PX_SSTS) & 0xF;
            let linked = wait_for(2, || det() == 3) || (det() != 0 && wait_for(20, || det() == 3));
            let sig = p.read(PX_SIG);
            if !linked || (sig != SIG_ATA && sig != SIG_NONE) {
                continue;
            }
            match Disk::open(hba, port) {
                Some(d) => {
                    kprintln!(
                        "[ahci] {} porta {port}: \"{}\" ({} setores, {} MiB), série \"{}\"",
                        dev.df,
                        d.model,
                        d.sectors,
                        d.sectors / 2048,
                        d.serial
                    );
                    lock().push(d);
                    s.disks += 1;
                }
                None => kprintln!("[ahci] {} porta {port}: disco não respondeu", dev.df),
            }
        }
    }
    s
}

pub fn disk_count() -> usize {
    lock().len()
}

pub fn disk_sectors(i: usize) -> Option<u64> {
    lock().get(i).map(|d| d.sectors)
}

/// Modelo e número de série do disco `i`.
pub fn disk_id(i: usize) -> Option<(String, String)> {
    lock().get(i).map(|d| (d.model.clone(), d.serial.clone()))
}

/// Lê setores do disco SATA `i`.
pub fn read_sectors(i: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    let mut disks = lock();
    let d = disks.get_mut(i).ok_or(())?;
    if !buf.len().is_multiple_of(SECTOR) || lba + (buf.len() / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    d.read(lba, buf).map_err(|e| {
        kprintln!("[ahci] porta {}: leitura em {lba}: {e}", d.port);
    })
}

/// Grava setores no disco SATA `i` (I5d). Só use em discos autorizados (`storage::writable`).
pub fn write_sectors(i: usize, lba: u64, buf: &[u8]) -> Result<(), ()> {
    let mut disks = lock();
    let d = disks.get_mut(i).ok_or(())?;
    if buf.is_empty() || !buf.len().is_multiple_of(SECTOR) || lba + (buf.len() / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    d.write(lba, buf).map_err(|e| {
        kprintln!("[ahci] porta {}: escrita em {lba}: {e}", d.port);
    })
}
