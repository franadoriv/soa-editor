/* Byte-order test for tools/port/becc.py.
 *
 * Built three ways by run.sh: for PowerPC and run under qemu (the reference: real big-endian memory),
 * for x86 through becc (must print the same), and for x86 natively (must differ, which shows the test
 * is sensitive to byte order). Everything here depends on how multi-byte values lie in memory. */
#include <stdarg.h>

typedef unsigned char u8; typedef signed char s8;
typedef unsigned short u16; typedef signed short s16;
typedef unsigned int u32; typedef signed int s32;
typedef unsigned long long u64; typedef signed long long s64;
typedef float f32; typedef double f64;

int printf(const char *, ...);
void *memcpy(void *, const void *, unsigned int);
void *memset(void *, int, unsigned int);

typedef struct Rec {
    u8 kind; s8 flag; s16 a; u32 b; f32 c; f64 d; struct Rec *next; u16 arr[3]; u64 big; s64 sbig;
} Rec;
typedef struct Pair { s16 x, y; } Pair;
typedef struct Mixed { Pair p; f32 f[2]; const char *name; s32 (*fn)(s32); u8 raw[3]; } Mixed;
typedef union Word { u32 u; f32 f; u8 b[4]; u16 h[2]; } Word;
typedef enum Color { RED, GREEN = 70000 } Color;
typedef struct Layout { u8 a; f64 d; u8 b; s64 q; u8 c; Color e; void *p; long l; u8 t; } Layout;

/* A record as the console would hold it: bytes in big-endian order. */
static u8 image[64] = {
    0x07, 0xFE, 0xFF, 0x85, 0x12, 0x34, 0x56, 0x78,         /* kind flag a b */
    0x40, 0x49, 0x0F, 0xDB, 0, 0, 0, 0,                     /* c = pi, padding */
    0xC0, 0x09, 0x21, 0xFB, 0x54, 0x44, 0x2D, 0x18,         /* d = -pi */
    0, 0, 0, 0, 0x00, 0x01, 0x80, 0x00, 0xAB, 0xCD, 0, 0, 0, 0, 0, 0,   /* next arr padding */
    0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF,         /* big */
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x85,         /* sbig = -123 */
};

static s32 twice(s32 x) { return x * 2; }
static s32 negate(s32 x) { return -x; }

u32 table[4] = {1, 0x11223344, 0xCAFEBABE, 4};
static const f32 ftab[3] = {1.5f, -2.0f, 0.1f};
static const f64 dtab[2] = {3.141592653589793, -1e-300};
static const s16 htab[3] = {-2, 0x1234, 300};
static const u64 qtab[2] = {0x0102030405060708ULL, 1};
static const char *names[3] = {"alpha", "beta", 0};
static s32 (*fns[3])(s32) = {twice, 0, negate};
static Mixed mixed[2] = {
    {{-5, 6}, {0.25f, -8.0f}, "first", twice, {1, 2, 3}},
    {{7, -8}, {1e10f, 0.0f}, "second", negate, {4, 5, 6}},
};
static s32 counter = 7;
static u32 words[3];
static Word union_init = {0x3F800000};

static void dump(const char *label, const void *p, int n)
{
    const u8 *b = p;
    int i;
    printf("%s:", label);
    for (i = 0; i < n; i++) printf(" %02X", b[i]);
    printf("\n");
}

static s32 sum_ints(s32 n, ...)
{
    va_list ap; s32 t = 0;
    va_start(ap, n);
    while (n--) t += va_arg(ap, s32);
    va_end(ap);
    return t;
}

static f64 vsum(const char *kinds, va_list ap)
{
    f64 t = 0;
    for (; *kinds; kinds++) {
        switch (*kinds) {
        case 'i': t += va_arg(ap, s32); break;
        case 'd': t += va_arg(ap, f64); break;
        case 'q': t += (f64)va_arg(ap, s64); break;
        case 'p': t += *va_arg(ap, s16 *); break;
        }
    }
    return t;
}

static f64 sum_mixed(const char *kinds, ...)
{
    va_list ap, copy; f64 t;
    va_start(ap, kinds);
    va_copy(copy, ap);
    t = vsum(kinds, ap) + vsum(kinds, copy);
    va_end(copy);
    va_end(ap);
    return t;
}

static Pair make_pair(s16 x, s16 y) { Pair p; p.x = x; p.y = y; return p; }
static s32 pair_sum(Pair p) { return p.x + p.y; }
static void bump(s32 *p, f32 *f, s16 *h) { *p += 1; *f *= 2.0f; *h -= 3; }

static s32 pick(s32 x)
{
    switch (x) { case 0: return 11; case 1: return 22; case 2: return 37; case 3: return 41; case 4: return 5; }
    return -1;
}

int main(void)
{
    Rec *r = (Rec *)image;
    Rec copy, second;
    Word w;
    Layout layout;
    s32 local[3] = {10, 20, 30};
    f32 lf[2] = {0.5f, 2.5f};
    Pair pairs[2] = {{1, 2}, {3, 4}};
    volatile u32 vol = 0xA1B2C3D4;
    s16 h = 0x0102;
    f64 d;
    u32 hi, lo;
    u8 unaligned[7] = {0, 0xDE, 0xAD, 0xBE, 0xEF, 0x12, 0x34};
    s32 i;

    /* 1. Struct view over big-endian bytes. */
    printf("rec: %d %d %d %08X %.6f %.9f %04X %04X %04X\n", r->kind, r->flag, r->a, r->b, r->c, r->d,
           r->arr[0], r->arr[1], r->arr[2]);
    printf("big: %08X%08X %d\n", (u32)(r->big >> 32), (u32)r->big, (s32)r->sbig);

    /* 2. Writes through the struct, then the raw bytes. */
    copy = *r;
    copy.a = -2; copy.b = 0xDEADBEEF; copy.c = 1.0f; copy.d = 2.0; copy.arr[2] = 0xF00D;
    copy.big += 1; copy.sbig *= 1000; copy.next = 0;
    dump("copy", &copy, sizeof copy);
    memset(&second, 0, sizeof second);
    second.next = &copy; second.kind = 3;
    printf("link: %08X %d\n", second.next->b, second.next->next == 0);

    /* 3. Initialized data of every scalar kind, pointer tables, nested structs. */
    printf("table: %08X %08X %d\n", table[1], table[2], table[0] + table[3]);
    dump("table", table, sizeof table);
    printf("ftab: %.3f %.3f %.9f dtab: %.15f %g\n", ftab[0], ftab[1], ftab[2], dtab[0], dtab[1]);
    printf("htab: %d %04X %d qtab: %08X%08X\n", htab[0], htab[1], htab[2], (u32)(qtab[0] >> 32), (u32)qtab[0]);
    dump("qtab", qtab, 8);
    printf("names: %s %s %d fns: %d %d %d\n", names[0], names[1], names[2] == 0, fns[0](21), fns[1] == 0,
           fns[2](5));
    for (i = 0; i < 2; i++) {
        printf("mixed%d: %d %d %.2f %g %s %d %d\n", i, mixed[i].p.x, mixed[i].p.y, mixed[i].f[0],
               mixed[i].f[1], mixed[i].name, mixed[i].fn(100), mixed[i].raw[2]);
    }
    dump("mixed.p", &mixed[1].p, sizeof(Pair));
    dump("mixed.f", mixed[0].f, 8);
    counter += 5; words[1] = counter * 0x01010101; words[2] = ~words[1];
    dump("words", words, sizeof words);
    printf("local: %d %.1f %d\n", local[0] + local[2], lf[0] + lf[1], pairs[0].y + pairs[1].x);
    dump("local", local, 4);
    dump("pairs", pairs, sizeof pairs);

    /* 4. Variadic functions. */
    printf("va: %d %.3f\n", sum_ints(4, 1, -2, 300, 70000),
           sum_mixed("idqpi", 3, 1.25, 0x100000000LL, &h, -1));

    /* 5. Type punning and unions. */
    w.u = 0x11223344;
    printf("pun: %02X %02X %04X %04X\n", w.b[0], w.b[3], w.h[0], *(u16 *)((u8 *)&w + 2));
    w.f = 1.0f;
    printf("fbits: %08X %02X init: %.1f\n", w.u, w.b[0], union_init.f);
    d = 2.0;
    hi = *(u32 *)&d; lo = *((u32 *)&d + 1);
    printf("dwords: %08X %08X\n", hi, lo);
    *(u32 *)&d = 0x40080000;
    printf("dset: %.1f\n", d);
    printf("unaligned: %08X %04X\n", *(u32 *)(unaligned + 1), *(u16 *)(unaligned + 5));
    *(u32 *)(unaligned + 3) = 0x01020304;
    dump("unaligned", unaligned, 7);

    /* 6. Values passed and returned by value and by pointer. */
    {
        Pair p = make_pair(-300, 45);
        s32 n = 41; f32 f = 1.5f;
        bump(&n, &f, &p.y);
        printf("call: %d %d %.1f %d\n", pair_sum(p), n, f, p.y);
        dump("pair", &p, sizeof p);
    }

    /* 7. Volatile, switch table, pointer arithmetic and comparison. */
    vol += 1;
    printf("vol: %08X pick: %d %d %d ptr: %d %d\n", vol, pick(2), pick(4), pick(9),
           (s32)(&table[3] - &table[0]), (u8 *)&r->b - (u8 *)r);

    /* 8. Layout must be the original's: 8-byte alignment for double and long long, int enums. */
    memset(&layout, 0, sizeof layout);
    printf("layout: %d %d %d %d %d %d %d %d %d | %d %d %d %d\n", (s32)sizeof(Layout),
           (s32)((u8 *)&layout.d - (u8 *)&layout), (s32)((u8 *)&layout.b - (u8 *)&layout),
           (s32)((u8 *)&layout.q - (u8 *)&layout), (s32)((u8 *)&layout.c - (u8 *)&layout),
           (s32)((u8 *)&layout.e - (u8 *)&layout), (s32)((u8 *)&layout.p - (u8 *)&layout),
           (s32)((u8 *)&layout.l - (u8 *)&layout), (s32)((u8 *)&layout.t - (u8 *)&layout),
           (s32)sizeof(Rec), (s32)sizeof(Mixed), (s32)sizeof(long), (s32)sizeof(void *));
    printf("char: %d %d\n", (char)0x85 < 0, (s32)sizeof(Color));
    return 0;
}
