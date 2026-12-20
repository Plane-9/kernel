ENTRY(_start)

SECTIONS {
    . = 0x8000000000;

    .text   : ALIGN(4K) { 
        *(.text .text.* .ltext .ltext.*)
    }

    .rodata : ALIGN(4K) {
        *(.rodata .rodata.* .lrodata .lrodata.*)
        *(.data.rel.ro .data.rel.ro.*)
    }

    .got : ALIGN(4K) {
        *(.got .got.*)
    }

    .tdata : ALIGN(4K) {
        *(.tdata .tdata.*)
    }

    .tbss : {
        *(.tbss .tbss.*)
    }

    .data : ALIGN(4K) {
        *(.data .data.* .ldata .ldata.*)
    }

    .bss    : ALIGN(4K) {
        *(.bss .bss.* .lbss .lbss.* COMMON)
    }

    /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) }
}