/* linuxkpi (hito N16): one executable at 4 MiB, in the lower 2 GiB with the module it loads (its
   calls reach the module, and the module's reach it, with 32-bit displacements). Each section on
   pages of its own, so that the kernel maps code read-only and data non-executable. */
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
