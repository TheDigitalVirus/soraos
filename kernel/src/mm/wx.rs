//! W^X (C10d): nenhuma página é gravável **e** executável.
//!
//! - Liga `EFER.NXE` (bit NX das tabelas passa a valer) e `CR0.WP` (o kernel
//!   também respeita páginas somente leitura).
//! - [`enforce`]: no boot, percorre as tabelas que o bootloader montou e marca
//!   NX em toda folha gravável (dados, pilha de boot, memória física, quadro).
//!   O código do kernel não é gravável e continua executável.
//! - Mapeamentos novos já nascem certos: heap, pilhas e MMIO com NX; nos
//!   processos, só páginas de segmentos `PF_X` do ELF são executáveis, e pilha
//!   e heap têm NX (ver `process`).
//! - [`audit`]: conta folhas graváveis e executáveis (o gate `MM wx` exige 0).

use x86_64::registers::control::{Cr0, Cr0Flags, Cr3};
use x86_64::registers::model_specific::{Efer, EferFlags};
use x86_64::structures::paging::{PageTable, PageTableFlags};

use super::phys_to_virt;

const P: PageTableFlags = PageTableFlags::PRESENT;
const W: PageTableFlags = PageTableFlags::WRITABLE;
const NX: PageTableFlags = PageTableFlags::NO_EXECUTE;
const HUGE: PageTableFlags = PageTableFlags::HUGE_PAGE;
const USER: PageTableFlags = PageTableFlags::USER_ACCESSIBLE;

/// Liga NXE e WP. Antes de qualquer mapeamento com NX.
pub fn enable_cpu() {
    // SAFETY: só acrescenta NXE ao EFER (as tabelas ainda não usam NX além
    // do que o bootloader pôs, que já pressupõe NXE).
    unsafe { Efer::update(|f| f.insert(EferFlags::NO_EXECUTE_ENABLE)) };
    // SAFETY: WP faz o kernel respeitar páginas somente leitura; nenhum
    // código do kernel escreve em página somente leitura.
    unsafe { Cr0::update(|f| f.insert(Cr0Flags::WRITE_PROTECT)) };
}

pub fn cpu_ok() -> bool {
    Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE)
        && Cr0::read().contains(Cr0Flags::WRITE_PROTECT)
}

/// Resultado de uma passada pelas tabelas.
#[derive(Debug, Default, Clone, Copy)]
pub struct Audit {
    /// Folhas presentes (páginas de 4 KiB, 2 MiB ou 1 GiB).
    pub leaves: u64,
    /// Folhas graváveis e executáveis (tem de ser 0).
    pub wx: u64,
    /// Folhas executáveis (código).
    pub exec: u64,
    /// Folhas corrigidas por [`enforce`].
    pub fixed: u64,
}

/// Percorre a P4 `p4_phys`. `fix`: marca NX nas folhas graváveis.
/// `user`: só a metade de usuário (entradas com `USER_ACCESSIBLE`); senão,
/// só o kernel.
///
/// # Safety
/// `p4_phys` é uma P4 válida; com `fix`, ninguém mais altera essas tabelas ao
/// mesmo tempo, e quem chama recarrega o CR3 (ou usa a P4 depois).
unsafe fn walk(p4_phys: u64, fix: bool, user: bool) -> Audit {
    let mut a = Audit::default();
    // Nível 4 → 1; `level` 1 só tem folhas.
    unsafe fn visit(table: u64, level: u8, fix: bool, user: bool, top: bool, a: &mut Audit) {
        // SAFETY: tabela de página válida, acessível pela memória física.
        let t = unsafe { &mut *phys_to_virt(table).as_mut_ptr::<PageTable>() };
        for e in t.iter_mut() {
            let f = e.flags();
            if !f.contains(P) {
                continue;
            }
            if top && f.contains(USER) != user {
                continue;
            }
            let leaf = level == 1 || (level <= 3 && f.contains(HUGE));
            if !leaf {
                // SAFETY: entrada intermediária presente aponta para a próxima tabela.
                unsafe { visit(e.addr().as_u64(), level - 1, fix, user, false, a) };
                continue;
            }
            a.leaves += 1;
            let mut f = f;
            if f.contains(W) && !f.contains(NX) {
                if fix {
                    f.insert(NX);
                    e.set_flags(f);
                    a.fixed += 1;
                } else {
                    a.wx += 1;
                }
            }
            if !f.contains(NX) {
                a.exec += 1;
            }
        }
    }
    // SAFETY: contrato da função.
    unsafe { visit(p4_phys, 4, fix, user, true, &mut a) };
    a
}

/// No boot (uma CPU, antes de qualquer processo): NX em toda folha gravável
/// das tabelas do kernel.
pub fn enforce() -> Audit {
    let (frame, flags) = Cr3::read();
    let p4 = frame.start_address().as_u64();
    // SAFETY: P4 ativa; nada mais mexe nas tabelas no boot. O CR3 é
    // recarregado logo depois, descartando a TLB.
    let a = unsafe { walk(p4, true, false) };
    // SAFETY: recarrega a mesma P4 (só esvazia a TLB).
    unsafe { Cr3::write(frame, flags) };
    a
}

/// Conta as folhas graváveis e executáveis do kernel (P4 ativa) ou da metade
/// de usuário da P4 `p4_phys`.
pub fn audit(p4_phys: Option<u64>) -> Audit {
    match p4_phys {
        // SAFETY: só leitura de uma P4 válida (a de um processo).
        Some(p4) => unsafe { walk(p4, false, true) },
        None => {
            let p4 = Cr3::read().0.start_address().as_u64();
            // SAFETY: só leitura da P4 ativa.
            unsafe { walk(p4, false, false) }
        }
    }
}

/// Flags de uma página do kernel (para conferir código, dados, heap).
pub fn flags_of(addr: u64) -> Option<PageTableFlags> {
    use x86_64::VirtAddr;
    use x86_64::structures::paging::mapper::TranslateResult;
    use x86_64::structures::paging::{OffsetPageTable, Translate};
    let p4 = Cr3::read().0.start_address().as_u64();
    // SAFETY: só leitura (tradução) da P4 ativa.
    let mapper =
        unsafe { OffsetPageTable::new(&mut *phys_to_virt(p4).as_mut_ptr(), phys_to_virt(0)) };
    match mapper.translate(VirtAddr::new(addr)) {
        TranslateResult::Mapped { flags, .. } => Some(flags),
        _ => None,
    }
}
