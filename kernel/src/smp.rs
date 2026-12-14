//! CPUs de aplicação (C10e-1): acorda as outras CPUs listadas na MADT.
//!
//! Cada AP começa em modo real no **trampolim**: uma página abaixo de 1 MiB
//! (vetor do SIPI = página), mapeada também em identidade (somente leitura e
//! executável) enquanto as APs sobem. Ele carrega uma GDT temporária, passa a
//! modo protegido, liga PAE, carrega o CR3 do kernel, liga long mode + NXE e
//! paginação (com WP), salta para 64 bits, pega a pilha e chama [`ap_entry`].
//! Lá a AP carrega a GDT/TSS dela, a IDT do kernel, liga SMEP/SMAP e o LAPIC,
//! se anuncia e entra no escalonador ([`sched::ap_main`], C10e-2): vira a
//! tarefa ociosa daquela CPU e passa a rodar tarefas e processos.
//!
//! [`cpu_index`] dá o índice da CPU atual (0 = BSP) pelo APIC id.
//!
//! Dados do trampolim (preenchidos pelo BSP antes de cada AP), a partir de
//! `0xF00` na página: CR3 (u64), topo da pilha (u64), endereço de
//! `ap_entry` (u64), índice da CPU (u64), GDT (4 descritores) e o ponteiro
//! da GDT (limite u16 + base u32), byte de etapa (0xF60) e o endereço dele
//! no mapeamento da memória física (0xF68).
//!
//! A pilha do trampolim fica na própria página, abaixo de `0xF00` (depois do
//! SIPI, SS:SP é 0:0 — empilhar ali corromperia a memória física 0xFFFC).
//! Os dois valores do salto para 64 bits são empilhados **antes** de ligar a
//! paginação: depois dela a página só é lida (identidade sem WRITABLE).

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{Page, PageTableFlags, PhysFrame, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

use crate::arch::{acpi, apic, cpu, gdt, idt};
use crate::mm;
use crate::{kprintln, sched};

const DATA: usize = 0xF00;
const D_CR3: usize = DATA;
const D_STACK: usize = DATA + 0x08;
const D_ENTRY: usize = DATA + 0x10;
const D_CPU: usize = DATA + 0x18;
const D_GDT: usize = DATA + 0x20;
const D_GDTR: usize = DATA + 0x40;
/// Etapa em que a AP está (diagnóstico): 1 modo real, 2 protegido, 3 64 bits,
/// 4 em `ap_entry`, 5 GDT/TSS, 6 IDT, 7 SMEP/SMAP, 8 LAPIC.
const D_STAGE: usize = DATA + 0x60;
/// Endereço virtual (mapeamento da memória física, gravável) do byte de
/// etapa: em 64 bits a identidade da página é só leitura (CR0.WP).
const D_STAGEPTR: usize = DATA + 0x68;
/// Pilha de cada AP (no heap do kernel: NX).
const AP_STACK: usize = 64 * 1024;
/// Máximo de CPUs acompanhadas.
pub const MAX_CPUS: usize = 64;

core::arch::global_asm!(
    r#"
    .section .rodata.ap_tramp, "a"
    .global ap_tramp_start
    .global ap_tramp_end
    .code16
ap_tramp_start:
    cli
    cld
    movw %cs, %ax
    movw %ax, %ds
    movw %ax, %ss
    movw $0xF00, %sp
    movzwl %ax, %ebx
    shll $4, %ebx
    movb $1, 0xF60
    lgdtl 0xF40
    movl %cr0, %eax
    orl $1, %eax
    movl %eax, %cr0
    movl %ebx, %eax
    addl $(ap_tramp_pm32 - ap_tramp_start), %eax
    pushl $0x18
    pushl %eax
    lretl
    .code32
ap_tramp_pm32:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    leal 0xF00(%ebx), %esp
    movb $2, 0xF60(%ebx)
    movl %cr4, %eax
    orl $0x20, %eax
    movl %eax, %cr4
    movl 0xF00(%ebx), %eax
    movl %eax, %cr3
    movl $0xC0000080, %ecx
    rdmsr
    orl $0x900, %eax
    wrmsr
    movl %ebx, %eax
    addl $(ap_tramp_lm64 - ap_tramp_start), %eax
    pushl $0x08
    pushl %eax
    movl %cr0, %eax
    orl $0x80010000, %eax
    movl %eax, %cr0
    lretl
    .code64
ap_tramp_lm64:
    movl %ebx, %ebx
    movq 0xF68(%rbx), %rax
    movb $3, (%rax)
    movq 0xF08(%rbx), %rsp
    movq 0xF18(%rbx), %rdi
    movq 0xF10(%rbx), %rax
    callq *%rax
1:
    cli
    hlt
    jmp 1b
ap_tramp_end:
    .text
"#,
    options(att_syntax)
);

unsafe extern "C" {
    static ap_tramp_start: u8;
    static ap_tramp_end: u8;
}

/// Endereço (memória física mapeada) do byte de etapa do trampolim.
static STAGE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// CPUs de aplicação que chegaram ao `ap_entry`.
static ONLINE: AtomicUsize = AtomicUsize::new(0);
/// APIC id de cada CPU (índice 0 = BSP); `0xFF` = vaga.
static APIC_IDS: [AtomicU8; MAX_CPUS] = [const { AtomicU8::new(0xFF) }; MAX_CPUS];
/// Índice de CPU de cada APIC id (0 = BSP, e também o de ids desconhecidos).
static CPU_OF_APIC: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];

/// Índice da CPU que está executando (0 = BSP). Para usar o resultado sem
/// trocar de CPU no meio, chame com interrupções desligadas.
pub fn cpu_index() -> usize {
    if !apic::ready() {
        return 0;
    }
    CPU_OF_APIC[apic::local_apic_id() as usize].load(Ordering::Relaxed) as usize
}

/// Onde a AP chega em 64 bits, já com o CR3 do kernel e a própria pilha.
extern "C" fn ap_entry(cpu_index: u64) -> ! {
    let stage = |n: u8| {
        let p = STAGE.load(Ordering::SeqCst);
        if p != 0 {
            // SAFETY: página do trampolim, viva enquanto as APs sobem.
            unsafe { core::ptr::write_volatile(p as *mut u8, n) };
        }
    };
    stage(4);
    gdt::init_ap(cpu_index as usize);
    stage(5);
    idt::init();
    stage(6);
    cpu::enable_protections();
    stage(7);
    apic::init_ap();
    stage(8);
    if let Some(slot) = APIC_IDS.get(cpu_index as usize) {
        slot.store(apic::local_apic_id(), Ordering::SeqCst);
    }
    ONLINE.fetch_add(1, Ordering::SeqCst);
    sched::ap_main(cpu_index as usize)
}

/// Resultado do boot das APs.
#[derive(Debug, Default)]
pub struct Report {
    /// CPUs na MADT (habilitadas), contando o BSP.
    pub cpus: usize,
    /// APs que subiram.
    pub online: usize,
    /// APIC ids (BSP primeiro).
    pub apic_ids: Vec<u8>,
    pub error: Option<&'static str>,
}

/// Total de CPUs funcionando (BSP + APs).
pub fn cpu_count() -> usize {
    1 + ONLINE.load(Ordering::SeqCst)
}

/// Acorda as APs, uma de cada vez. Chamado uma vez pelo BSP, com o
/// escalonador rodando (usa `sleep_ticks`).
pub fn start_aps() -> Report {
    let mut r = Report::default();
    let Some(madt) = acpi::madt() else {
        r.error = Some("sem MADT");
        return r;
    };
    let bsp = apic::local_apic_id();
    APIC_IDS[0].store(bsp, Ordering::SeqCst);
    let aps: Vec<u8> = madt
        .cpus
        .iter()
        .filter(|c| c.enabled && c.apic_id != bsp)
        .map(|c| c.apic_id)
        .take(MAX_CPUS - 1)
        .collect();
    r.cpus = aps.len() + 1;
    if !aps.is_empty()
        && let Err(e) = boot(&aps)
    {
        r.error = Some(e);
    }
    r.online = ONLINE.load(Ordering::SeqCst);
    r.apic_ids = APIC_IDS
        .iter()
        .map(|a| a.load(Ordering::SeqCst))
        .take_while(|&a| a != 0xFF)
        .collect();
    r
}

fn boot(aps: &[u8]) -> Result<(), &'static str> {
    let (p4, _) = Cr3::read();
    let cr3 = p4.start_address().as_u64();
    if cr3 >= 1 << 32 {
        return Err("P4 do kernel acima de 4 GiB (o trampolim de 32 bits não alcança)");
    }
    let frame = mm::frame::take_low_frame()
        .ok_or("o mapa de memória não tinha página livre abaixo de 1 MiB para o trampolim")?;
    let t = frame.start_address().as_u64();
    // SAFETY: símbolos do próprio kernel delimitando os bytes do trampolim.
    let code = unsafe {
        let start = &raw const ap_tramp_start;
        let end = &raw const ap_tramp_end;
        core::slice::from_raw_parts(start, end as usize - start as usize)
    };
    if code.len() >= DATA {
        return Err("trampolim grande demais");
    }
    // SAFETY: frame recém-alocado, exclusivo, acessível pelo mapeamento da
    // memória física (gravável, NX).
    let page =
        unsafe { core::slice::from_raw_parts_mut(mm::phys_to_virt(t).as_mut_ptr::<u8>(), 4096) };
    page.fill(0);
    page[..code.len()].copy_from_slice(code);
    let put =
        |page: &mut [u8], at: usize, v: u64| page[at..at + 8].copy_from_slice(&v.to_le_bytes());
    put(page, D_CR3, cr3);
    put(page, D_ENTRY, ap_entry as *const () as u64);
    put(
        page,
        D_STAGEPTR,
        mm::phys_to_virt(t + D_STAGE as u64).as_u64(),
    );
    // GDT temporária: nulo, código 64 (0x08), dados (0x10), código 32 (0x18).
    for (i, d) in [
        0u64,
        0x00AF_9A00_0000_FFFF,
        0x00CF_9200_0000_FFFF,
        0x00CF_9A00_0000_FFFF,
    ]
    .iter()
    .enumerate()
    {
        put(page, D_GDT + i * 8, *d);
    }
    page[D_GDTR..D_GDTR + 2].copy_from_slice(&31u16.to_le_bytes());
    page[D_GDTR + 2..D_GDTR + 6].copy_from_slice(&((t + D_GDT as u64) as u32).to_le_bytes());

    // Identidade da página (somente leitura, executável) enquanto as APs sobem.
    let ident = Page::<Size4KiB>::containing_address(VirtAddr::new(t));
    let pframe = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(t));
    mm::paging::map_identity(ident, pframe, PageTableFlags::PRESENT)
        .map_err(|_| "não foi possível mapear o trampolim em identidade")?;

    let vector = (t >> 12) as u8;
    STAGE.store(
        mm::phys_to_virt(t + D_STAGE as u64).as_u64(),
        Ordering::SeqCst,
    );
    kprintln!(
        "smp: trampolim em {t:#x} (vetor {vector:#x}), {} bytes, CR3 {cr3:#x}, CPUs {aps:?}",
        code.len()
    );
    for (i, &apic_id) in aps.iter().enumerate() {
        let stack: &'static mut [u8] = alloc::vec![0u8; AP_STACK].leak();
        let top = (stack.as_ptr() as u64 + AP_STACK as u64) & !0xF;
        put(page, D_STACK, top);
        put(page, D_CPU, (i + 1) as u64);
        CPU_OF_APIC[apic_id as usize].store((i + 1) as u8, Ordering::SeqCst);
        page[D_STAGE] = 0;
        let before = ONLINE.load(Ordering::SeqCst);
        if !apic::send_init(apic_id) {
            kprintln!("smp: INIT para a CPU {apic_id} não foi entregue");
            continue;
        }
        sched::sleep_ticks(1); // ≥ 10 ms
        for _ in 0..2 {
            if !apic::send_sipi(apic_id, vector) {
                kprintln!("smp: SIPI para a CPU {apic_id} não foi entregue");
            }
            for _ in 0..20_000 {
                core::hint::spin_loop();
            }
        }
        let mut up = false;
        for _ in 0..100 {
            if ONLINE.load(Ordering::SeqCst) > before {
                up = true;
                break;
            }
            sched::sleep_ticks(1);
        }
        // SAFETY: a página do trampolim continua alocada e mapeada.
        let reached = unsafe { core::ptr::read_volatile(&raw const page[D_STAGE]) };
        if !up {
            kprintln!(
                "smp: a CPU {apic_id} não respondeu ao SIPI (parou na etapa {reached}: 0 nem começou, 1 modo real, 2 protegido, 3 64 bits, 4+ no kernel)"
            );
        }
    }
    STAGE.store(0, Ordering::SeqCst);
    mm::paging::unmap_identity(ident);
    Ok(())
}
