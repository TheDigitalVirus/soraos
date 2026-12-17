/* Physical = virtual: the loader identity-maps RAM and jumps to _start. */
ENTRY(_start)

SECTIONS
{
    . = 0x1000000;

    .text : { *(.text.boot) *(.text .text.*) }
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) }
    .data : ALIGN(4096) { *(.data .data.*) }
    .bss : ALIGN(4096) {
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(16);
        __stack_bottom = .;
        . += 0x10000;
        __stack_top = .;
    }

    /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) }
}
