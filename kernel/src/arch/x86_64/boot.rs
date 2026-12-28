use core::arch::global_asm;
use core::mem::offset_of;

use super::{cpu, fpu, gdt, idt, mmu, user};

/// What a secondary CPU needs to start (the trampoline of `power::cpu_on` hands it over).
#[repr(C)]
pub struct SecondaryBoot {
    pub kernel_root: u64,
    pub stack_top: u64,
    pub percpu: u64,
    pub cpu_index: u64,
}

/// Address of the code a secondary CPU starts in: `psci::cpu_on`'s trampoline jumps here in
/// long mode, on temporary tables, with `rdi` = the `SecondaryBoot` in the direct map.
pub fn secondary_entry_address() -> usize {
    unsafe extern "C" {
        fn __secondary_entry();
    }
    __secondary_entry as *const () as usize
}

global_asm!(
    r#"
.section .text.secondary, "ax"
.global __secondary_entry
__secondary_entry:
    mov rsp, [rdi + {stack_top}]
    xor ebp, ebp
    call {start}
    ud2
"#,
    stack_top = const offset_of!(SecondaryBoot, stack_top),
    start = sym secondary_start,
);

/// What a secondary CPU sets up for itself before the generic `secondary_main`.
extern "C" fn secondary_start(boot: &SecondaryBoot) -> ! {
    let (root, block, index) = (boot.kernel_root, boot.percpu, boot.cpu_index as usize);
    // The GDT first: loading it clears the GS base.
    gdt::init_cpu(index);
    // SAFETY: this CPU's block, filled in by the CPU that started it.
    unsafe { cpu::set_percpu_ptr(block as usize) };
    idt::load();
    // SAFETY: the kernel's live table, which maps the running code and stack.
    unsafe { mmu::set_kernel_root(root) };
    fpu::init_cpu();
    user::init_cpu();
    crate::smp::secondary_main(index)
}
