MEMORY
{
    FLASH : ORIGIN = 0x00000000, LENGTH = 2M
    RAM   : ORIGIN = 0x20000000, LENGTH = 640K

    /*
     * FlexSPI external-flash XIP window.
     *
     * Sections placed in .xip_text / .xip_rodata have a run address in external
     * flash at 0x8000_0000, but their load image is stored in internal FLASH
     * using AT> FLASH. probe-rs programs the internal FLASH image, and the test
     * copies this .xip payload to external flash at startup before executing it.
     */
    XIP   : ORIGIN = 0x80000000, LENGTH = 8M
}

SECTIONS
{
    .xip ORIGIN(XIP) : ALIGN(4)
    {
        __sxip = .;
        KEEP(*(.xip_text .xip_text.*));
        KEEP(*(.xip_rodata .xip_rodata.*));
        . = ALIGN(4);
        __exip = .;
    } > XIP AT> FLASH

    __sxip_load = LOADADDR(.xip);
} INSERT AFTER .rodata;