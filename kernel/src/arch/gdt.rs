//! GDT e TSS.
//!
//! - Segmentos de código/dados do kernel (ring 0) e de usuário (ring 3, C5d).
//! - TSS com:
//!   - IST 0: pilha dedicada ao double fault (estouro de pilha vira #DF tratável);
//!   - RSP0: pilha de kernel usada quando uma interrupção chega em ring 3.
//!     O escalonador atualiza RSP0 a cada troca de tarefa (`set_kernel_stack`).
//! - Cada CPU de aplicação tem GDT e TSS próprias (`init_ap`); [`TSS_OF`]
//!   guarda a TSS de cada CPU para o `set_kernel_stack` (C10e-2).

use core::sync::atomic::{AtomicPtr, Ordering};

use spin::Lazy;
use x86_64::instructions::segmentation::{CS, DS, ES, SS, Segment};
use x86_64::instructions::tables::load_tss;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;
use x86_64::{PrivilegeLevel, VirtAddr};

pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;
const IST_STACK_SIZE: usize = 5 * 4096;

#[repr(align(16))]
#[allow(dead_code)] // só o endereço é usado (pela CPU)
struct Stack([u8; IST_STACK_SIZE]);

static mut DOUBLE_FAULT_STACK: Stack = Stack([0; IST_STACK_SIZE]);

/// TSS do BSP. Mutável: RSP0 muda a cada troca de tarefa.
static mut TSS: TaskStateSegment = TaskStateSegment::new();

/// TSS de cada CPU (índice de `smp::cpu_index`); nulo = CPU sem TSS ainda.
static TSS_OF: [AtomicPtr<TaskStateSegment>; crate::smp::MAX_CPUS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; crate::smp::MAX_CPUS];

pub struct Selectors {
    pub kernel_code: SegmentSelector,
    pub kernel_data: SegmentSelector,
    pub user_code: SegmentSelector,
    pub user_data: SegmentSelector,
    tss: SegmentSelector,
}

static GDT: Lazy<(GlobalDescriptorTable, Selectors)> = Lazy::new(|| {
    let mut gdt = GlobalDescriptorTable::new();
    let kernel_code = gdt.append(Descriptor::kernel_code_segment());
    let kernel_data = gdt.append(Descriptor::kernel_data_segment());
    let user_data = gdt.append(Descriptor::user_data_segment());
    let user_code = gdt.append(Descriptor::user_code_segment());
    // SAFETY: `TSS` é estática (vive para sempre) e só é alterada pelo
    // `set_kernel_stack` com interrupções desligadas.
    let tss = gdt.append(unsafe { Descriptor::tss_segment_unchecked(&raw const TSS) });
    let ring3 = |s: SegmentSelector| SegmentSelector::new(s.index(), PrivilegeLevel::Ring3);
    (
        gdt,
        Selectors {
            kernel_code,
            kernel_data,
            user_code: ring3(user_code),
            user_data: ring3(user_data),
            tss,
        },
    )
});

pub fn init() {
    // SAFETY: antes de carregar a TSS; só pegamos o endereço da pilha IST.
    unsafe {
        let ist_top = VirtAddr::from_ptr(&raw const DOUBLE_FAULT_STACK) + IST_STACK_SIZE as u64;
        // `&mut TSS` direto seria uma referência a `static mut` (proibida na
        // edição 2024); o ponteiro bruto deixa o acesso explícito.
        #[allow(clippy::deref_addrof)]
        let tss = &mut *(&raw mut TSS);
        tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] = ist_top;
    }
    let (gdt, sel) = &*GDT;
    gdt.load();
    // SAFETY: os seletores apontam para descritores válidos da GDT recém-carregada.
    unsafe {
        CS::set_reg(sel.kernel_code);
        SS::set_reg(sel.kernel_data);
        DS::set_reg(sel.kernel_data);
        ES::set_reg(sel.kernel_data);
        load_tss(sel.tss);
    }
    TSS_OF[0].store(&raw mut TSS, Ordering::SeqCst);
}

/// GDT e TSS próprias de uma CPU de aplicação (C10e): mesmo leiaute de
/// seletores da GDT do BSP (então `selectors()` vale em todas), com uma pilha
/// de double fault só dela. Vazam de propósito: vivem enquanto a CPU existir.
pub fn init_ap(cpu: usize) {
    let ist: &'static mut [u8] = alloc::vec![0u8; IST_STACK_SIZE].leak();
    let ist_top = VirtAddr::from_ptr(ist.as_ptr()) + IST_STACK_SIZE as u64;
    let tss: *mut TaskStateSegment =
        alloc::boxed::Box::into_raw(alloc::boxed::Box::new(TaskStateSegment::new()));
    // SAFETY: recém-alocada, exclusiva até ser publicada em `TSS_OF`.
    unsafe { (*tss).interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] = ist_top };
    let gdt: &'static mut GlobalDescriptorTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(GlobalDescriptorTable::new()));
    let kernel_code = gdt.append(Descriptor::kernel_code_segment());
    let kernel_data = gdt.append(Descriptor::kernel_data_segment());
    gdt.append(Descriptor::user_data_segment());
    gdt.append(Descriptor::user_code_segment());
    // SAFETY: a TSS vaza (vive para sempre); RSP0 só muda pela própria CPU,
    // com interrupções desligadas (`set_kernel_stack`).
    let tss_sel = gdt.append(unsafe { Descriptor::tss_segment_unchecked(tss) });
    let gdt: &'static GlobalDescriptorTable = gdt;
    gdt.load();
    // SAFETY: seletores de descritores válidos da GDT recém-carregada (mesmos
    // índices da GDT do BSP).
    unsafe {
        CS::set_reg(kernel_code);
        SS::set_reg(kernel_data);
        DS::set_reg(kernel_data);
        ES::set_reg(kernel_data);
        load_tss(tss_sel);
    }
    if let Some(slot) = TSS_OF.get(cpu) {
        slot.store(tss, Ordering::SeqCst);
    }
}

pub fn selectors() -> &'static Selectors {
    &GDT.1
}

/// Define a pilha de kernel usada quando uma interrupção chega em ring 3 na
/// CPU `cpu` (a que está chamando). Chamar com interrupções desligadas (o
/// escalonador faz isso na troca).
pub fn set_kernel_stack(cpu: usize, top: u64) {
    let tss = TSS_OF
        .get(cpu)
        .map_or(core::ptr::null_mut(), |t| t.load(Ordering::Relaxed));
    if tss.is_null() {
        return;
    }
    // SAFETY: a TSS desta CPU só é escrita por ela mesma, com interrupções
    // desligadas: ninguém lê RSP0 enquanto escrevemos (a CPU só lê ao entrar
    // numa interrupção vinda de ring 3).
    unsafe { (*tss).privilege_stack_table[0] = VirtAddr::new(top) };
}
