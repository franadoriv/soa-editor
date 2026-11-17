/* For the compiler tests: becc_rt.c without a graphics layer behind the write-gather pipe. */
#include <stdint.h>

void port_wg_write(const uint8_t *bytes, int count)
{
    (void)bytes;
    (void)count;
}
