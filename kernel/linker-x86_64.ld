/*
 * x86_64 kernel layout: linked in the top 2 GiB, loaded at KERNEL_LOAD (physical). The loader
 * works with the physical addresses (`AT`), the entry point included. Section boundaries are
 * page aligned so the final page tables can apply W^X per section.
 */
KERNEL_VBASE = 0xFFFFFFFF80000000;
KERNEL_LOAD = 0x200000;

ENTRY(_start_phys)

SECTIONS
{
    . = KERNEL_VBASE;
    __kernel_start = .;

    .text : AT(ADDR(.text) - KERNEL_VBASE + KERNEL_LOAD) {
        KEEP(*(.text.head))
        *(.text.boot)
        *(.text .text.*)
    }
    . = ALIGN(4096);
    __text_end = .;

    .rodata : AT(ADDR(.rodata) - KERNEL_VBASE + KERNEL_LOAD) {
        *(.rodata .rodata.*)
        . = ALIGN(8);
        __ktests_start = .;
        KEEP(*(.ktests))
        __ktests_end = .;
    }
    . = ALIGN(4096);
    __rodata_end = .;

    .data : AT(ADDR(.data) - KERNEL_VBASE + KERNEL_LOAD) {
        *(.data .data.*)
        *(.got .got.*)
    }
    . = ALIGN(16);
    __bss_start = .;
    .bss : AT(ADDR(.bss) - KERNEL_VBASE + KERNEL_LOAD) {
        *(.bss .bss.*)
        *(COMMON)
    }
    . = ALIGN(4096);
    __bss_end = .;

    . = ALIGN(4096);
    __kernel_end = .;
    __kernel_size = __kernel_end - __kernel_start;

    _start_phys = _start - KERNEL_VBASE + KERNEL_LOAD;

    /DISCARD/ : {
        *(.comment*)
        *(.note*)
        *(.eh_frame*)
    }
}
