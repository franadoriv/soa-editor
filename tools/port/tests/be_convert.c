/* Conversion test for tools/port/becc.py: floating point to integers, in and out of range.
 *
 * Built three ways by run.sh, as be_basic.c. PowerPC converts with fctiwz, which saturates: a value
 * too large gives the largest int, one too small the smallest, not-a-number the smallest; narrower
 * types cut that 32-bit result. x86 gives 0x80000000 for everything out of range, so the native
 * build prints other numbers. Conversions to unsigned int are not here: the game's compiler calls a
 * runtime routine for them (__cvt_fp2unsigned), the reference compiler does not, and they disagree
 * below zero. The values are volatile so that no compiler folds a conversion that C leaves undefined. */
typedef unsigned char u8; typedef signed char s8;
typedef unsigned short u16; typedef signed short s16;
typedef unsigned int u32; typedef signed int s32;
typedef float f32; typedef double f64;

int printf(const char *, ...);

static volatile f32 singles[] = {
    0.0f, 0.99f, -0.99f, 1.5f, -1.5f, 255.9f, 256.0f, 300.7f, -129.0f, 32767.5f, 32768.0f, -32769.0f,
    65535.9f, 70000.0f, 2147483520.0f, 2147483648.0f, 3.0e9f, 1.0e10f, -2147483648.0f, -3.0e9f, -1.0e20f,
    1.0e38f,
};
static volatile f64 doubles[] = {
    2147483647.0, 2147483647.5, 2147483648.0, -2147483648.0, -2147483648.9, -2147483649.0, 4294967295.0,
    4294967296.0, 1.0e300, -1.0e300, 123456.789, -123456.789,
};
static volatile u32 special_bits[] = {0x7FC00000, 0xFFC00000, 0x7F800000, 0xFF800000, 0x7FA00001};

int main(void)
{
    u32 i;

    for (i = 0; i < sizeof singles / sizeof singles[0]; i++) {
        f32 x = singles[i];
        printf("f32 %2u: %08X %04X %02X %02X %04X\n", i, (u32)(s32)x, (u16)(s16)x, (u8)(s8)x, (u32)(u8)x, (u32)(u16)x);
    }
    for (i = 0; i < sizeof doubles / sizeof doubles[0]; i++) {
        f64 x = doubles[i];
        printf("f64 %2u: %08X %04X %02X %02X %04X\n", i, (u32)(s32)x, (u16)(s16)x, (u8)(s8)x, (u32)(u8)x, (u32)(u16)x);
    }
    for (i = 0; i < sizeof special_bits / sizeof special_bits[0]; i++) {
        union { u32 u; f32 f; } word;
        f64 wide;
        word.u = special_bits[i];
        wide = word.f;
        printf("special %u: %08X %04X %08X\n", i, (u32)(s32)word.f, (u16)(s16)word.f, (u32)(s32)wide);
    }
    return 0;
}
