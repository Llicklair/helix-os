/* A Hélix user program: one executable at 4 MiB, each section on pages of its own so that
   the kernel can map code read-only and data non-executable. */
ENTRY(_start)

SECTIONS
{
    . = 0x400000;
    .text : ALIGN(4K) { *(.text .text.*) }
    .rodata : ALIGN(4K) { *(.rodata .rodata.*) }
    .data : ALIGN(4K) { *(.data .data.*) *(.got .got.*) }
    .bss : ALIGN(4K) { *(.bss .bss.*) *(COMMON) }
    /DISCARD/ : { *(.eh_frame*) *(.note*) *(.comment) }
}
