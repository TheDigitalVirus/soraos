//! Leitura mínima de ACPI: RSDP → RSDT/XSDT → MADT.
//!
//! Só o necessário para achar LAPIC, IOAPICs e overrides de IRQ. Escrito à mão
//! (sem o crate `acpi`) para ficar pequeno e sem churn de API.
//! Tabelas ficam em RAM, acessível pelo mapeamento de memória física.

use alloc::vec::Vec;

use spin::Once;
use x86_64::VirtAddr;

static MADT: Once<Madt> = Once::new();

/// Guarda a MADT para uso posterior (roteamento de IRQs de dispositivos).
pub fn store(madt: Madt) {
    MADT.call_once(|| madt);
}

pub fn madt() -> Option<&'static Madt> {
    MADT.get()
}

#[derive(Debug, Clone, Copy)]
pub struct Cpu {
    pub apic_id: u8,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct IoApic {
    pub id: u8,
    pub addr: u64,
    pub gsi_base: u32,
}

/// Override de IRQ ISA → GSI (ex.: o timer ISA 0 costuma ir para o GSI 2).
#[derive(Debug, Clone, Copy)]
pub struct IrqOverride {
    pub isa_irq: u8,
    pub gsi: u32,
    /// Bits MPS INTI: polaridade (bits 0–1) e disparo (bits 2–3).
    pub flags: u16,
}

#[derive(Debug, Clone)]
pub struct Madt {
    pub local_apic_addr: u64,
    pub cpus: Vec<Cpu>,
    pub io_apics: Vec<IoApic>,
    pub overrides: Vec<IrqOverride>,
}

impl Madt {
    /// GSI e flags para uma IRQ ISA, considerando os overrides.
    pub fn isa_irq(&self, irq: u8) -> (u32, u16) {
        self.overrides
            .iter()
            .find(|o| o.isa_irq == irq)
            .map(|o| (o.gsi, o.flags))
            .unwrap_or((irq as u32, 0))
    }

    /// Existe override explícito para a IRQ ISA?
    pub fn has_override(&self, irq: u8) -> bool {
        self.overrides.iter().any(|o| o.isa_irq == irq)
    }
}

struct Phys(VirtAddr);

impl Phys {
    fn read<T: Copy>(&self, phys: u64) -> T {
        let ptr = (self.0 + phys).as_ptr::<T>();
        // SAFETY: `phys` aponta para uma tabela ACPI em RAM, coberta pelo
        // mapeamento completo de memória física feito pelo bootloader.
        unsafe { core::ptr::read_unaligned(ptr) }
    }

    fn bytes<const N: usize>(&self, phys: u64) -> [u8; N] {
        self.read(phys)
    }
}

fn checksum_ok(mem: &Phys, phys: u64, len: u32) -> bool {
    (0..len as u64).fold(0u8, |acc, i| acc.wrapping_add(mem.read::<u8>(phys + i))) == 0
}

pub fn parse_madt(phys_offset: VirtAddr, rsdp: u64) -> Result<Madt, &'static str> {
    let mem = Phys(phys_offset);

    if &mem.bytes::<8>(rsdp) != b"RSD PTR " {
        return Err("assinatura do RSDP inválida");
    }
    if !checksum_ok(&mem, rsdp, 20) {
        return Err("checksum do RSDP inválido");
    }
    let revision: u8 = mem.read(rsdp + 15);
    let (root, entry_size) = if revision >= 2 {
        (mem.read::<u64>(rsdp + 24), 8u64) // XSDT
    } else {
        (mem.read::<u32>(rsdp + 16) as u64, 4u64) // RSDT
    };

    let root_len: u32 = mem.read(root + 4);
    if !checksum_ok(&mem, root, root_len) {
        return Err("checksum da RSDT/XSDT inválido");
    }
    let entries = (root_len as u64).saturating_sub(36) / entry_size;

    let madt = (0..entries)
        .map(|i| {
            let at = root + 36 + i * entry_size;
            if entry_size == 8 {
                mem.read::<u64>(at)
            } else {
                mem.read::<u32>(at) as u64
            }
        })
        .find(|&t| &mem.bytes::<4>(t) == b"APIC")
        .ok_or("MADT não encontrada")?;

    let len: u32 = mem.read(madt + 4);
    if !checksum_ok(&mem, madt, len) {
        return Err("checksum da MADT inválido");
    }

    let mut out = Madt {
        local_apic_addr: mem.read::<u32>(madt + 36) as u64,
        cpus: Vec::new(),
        io_apics: Vec::new(),
        overrides: Vec::new(),
    };

    let end = madt + len as u64;
    let mut at = madt + 44;
    while at + 2 <= end {
        let kind: u8 = mem.read(at);
        let elen: u8 = mem.read(at + 1);
        if elen < 2 || at + elen as u64 > end {
            return Err("entrada da MADT malformada");
        }
        match kind {
            0 if elen >= 8 => {
                let flags: u32 = mem.read(at + 4);
                out.cpus.push(Cpu {
                    apic_id: mem.read(at + 3),
                    enabled: flags & 1 != 0,
                });
            }
            1 if elen >= 12 => out.io_apics.push(IoApic {
                id: mem.read(at + 2),
                addr: mem.read::<u32>(at + 4) as u64,
                gsi_base: mem.read(at + 8),
            }),
            2 if elen >= 10 => out.overrides.push(IrqOverride {
                isa_irq: mem.read(at + 3),
                gsi: mem.read(at + 4),
                flags: mem.read(at + 8),
            }),
            5 if elen >= 12 => out.local_apic_addr = mem.read(at + 4),
            _ => {}
        }
        at += elen as u64;
    }

    if out.io_apics.is_empty() {
        return Err("nenhum IOAPIC na MADT");
    }
    Ok(out)
}
