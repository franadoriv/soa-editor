/* Runtime support for code compiled with tools/port/becc.py. Host code: compiled normally.
 *
 * becc turns every volatile store into a call here. The original program writes hardware through
 * volatile pointers; the one device the game writes directly is the graphics FIFO (the write-gather
 * pipe at 0xCC008000), whose bytes are handed to port_wg_write in the order the console would see
 * them. Any other volatile store is an ordinary big-endian store. */
#include <stdint.h>

#define WG_PIPE 0xCC008000u

/* gfx_fifo.c; the compiler tests link tools/port/tests/wg_stub.c in its place. */
void port_wg_write(const uint8_t *bytes, int count);

static void store(void *address, const uint8_t *bytes, int count)
{
    volatile uint8_t *out = address;
    int i;

    /* An eight-byte store to the pipe (the SDK's paired-single matrix writes) reaches here as two
     * four-byte stores, at the pipe's address and four bytes after it (tools/port/mwfilter.py). */
    if ((uintptr_t)address - WG_PIPE < 8) {
        port_wg_write(bytes, count);
        return;
    }
    for (i = 0; i < count; i++) out[i] = bytes[i];
}

void __becc_vstore8(void *address, uint8_t value)
{
    store(address, &value, 1);
}

void __becc_vstore16(void *address, uint16_t value)
{
    uint8_t bytes[2] = {(uint8_t)(value >> 8), (uint8_t)value};
    store(address, bytes, 2);
}

void __becc_vstore32(void *address, uint32_t value)
{
    uint8_t bytes[4] = {(uint8_t)(value >> 24), (uint8_t)(value >> 16), (uint8_t)(value >> 8), (uint8_t)value};
    store(address, bytes, 4);
}

void __becc_vstore64(void *address, uint64_t value)
{
    uint8_t bytes[8];
    int i;

    for (i = 0; i < 8; i++) bytes[i] = (uint8_t)(value >> (56 - 8 * i));
    store(address, bytes, 8);
}
