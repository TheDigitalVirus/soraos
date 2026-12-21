/* Physical = virtual: the loader identity-maps RAM and jumps to _start.
   Every protection domain starts on its own page (paging.rs maps them W^X from these symbols). */
ENTRY(_start)

SECTIONS
{
    . = 0x200000;

    __text_start = .;
    .text : { *(.text.boot) *(.text .text.*) }
    . = ALIGN(4096);
    __text_end = .;

    __rodata_start = .;
    .rodata : { *(.rodata .rodata.*) *(.data.rel.ro .data.rel.ro.*) *(.got .got.plt) *(.trampoline) }
    . = ALIGN(4096);
    __rodata_end = .;

    __data_start = .;
    .data : { *(.data .data.*) }
    .bss : ALIGN(4096) {
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(16);
        __stack_bottom = .;
        . += 0x10000;
        __stack_top = .;
    }
    . = ALIGN(4096);
    __kernel_end = .;

    /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) }
}
