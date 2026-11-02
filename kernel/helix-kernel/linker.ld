/* The Hélix kernel: one executable at fixed addresses in the top 2 GiB (KERNEL_BASE in
   helix-bootinfo). Every section starts on its own page, so that each loaded segment has
   pages of its own and can get its own permissions. */
ENTRY(_start)

SECTIONS
{
    . = 0xffffffff80000000;
    /* The way every interrupt and system call takes (.text.hot) comes first, all together:
       under emulation, a jump to another page of code costs a lookup, and without this the
       cost of a system call moved with wherever unrelated code landed. In this order, by
       name (hito N8): the entry (.text.hot.0: trap_common, the stubs, syscall_entry,
       trap_entry), Linux's calls (.text.hot.1) and Hélix's (.text.hot.2), so that a Linux
       call stays on the first page; then the rest of .text.hot, and .text.warm. */
    .text : ALIGN(4K) { *(SORT(.text.hot.*)) *(.text.hot) *(.text.warm) *(.text .text.*) }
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
    /* The data every interrupt and system call touches (.data.hot) first, in one page, as
       its code is in .text.hot: under emulation each page of data is one more entry in the
       emulator's TLB (hito N5: spread over three pages, getppid cost ~30 % more). */
    .data : ALIGN(4K) { *(.data.hot) *(.data .data.*) *(.got .got.*) }
    .bss : ALIGN(4K) { *(.bss .bss.*) *(COMMON) }
    /DISCARD/ : { *(.eh_frame*) *(.note*) *(.comment) }
}
