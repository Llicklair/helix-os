/* The Hélix kernel: one executable at fixed addresses in the top 2 GiB (KERNEL_BASE in
   helix-bootinfo). Every section starts on its own page, so that each loaded segment has
   pages of its own and can get its own permissions. */
ENTRY(_start)

SECTIONS
{
    . = 0xffffffff80000000;
    /* The way every interrupt and system call takes (.text.hot) comes first, all together:
       under emulation, a jump to another page of code costs a lookup, and without this the
       cost of a system call moved with wherever unrelated code landed. Linux's calls
       (.text.warm) right after. */
    .text : ALIGN(4K) { *(.text.hot) *(.text.warm) *(.text .text.*) }
    /* .extable: (where a fault may happen, where to go on) pairs for the kernel's own
       tests that fault on purpose (trap.rs). */
    .rodata : ALIGN(4K) {
        *(.rodata .rodata.*)
        . = ALIGN(8);
        __extable_start = .;
        KEEP(*(.extable))
        __extable_end = .;
    }
    /* The precompiled core and alloc are position-independent: their few global offsets
       (.got) go with the data, not in a page of their own next to .rodata. */
    .data : ALIGN(4K) { *(.data .data.*) *(.got .got.*) }
    .bss : ALIGN(4K) { *(.bss .bss.*) *(COMMON) }
    /DISCARD/ : { *(.eh_frame*) *(.note*) *(.comment) }
}
