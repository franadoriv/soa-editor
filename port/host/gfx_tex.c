/* Textures: decoding the console's texture formats from game memory, and encoding frame buffer
 * copies back into it. Host code; see gfx.h.
 *
 * A texture is identified by its address, size and format (and palette); the decoded copy is kept
 * and reused while a sum of the source bytes stays the same, since the game may rewrite a texture in
 * place. The formats are those of GXTexture.c (GXGetTexBufferSize gives the tile sizes). */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "gfx.h"

#define CACHE_SIZE 1024

static GfxTexture cache[CACHE_SIZE];
static int cache_count;

/* Tile width and height, and bytes per tile, by format. */
static void tile_of(unsigned format, unsigned *tw, unsigned *th, unsigned *bytes)
{
    switch (format) {
    case 0x0: /* I4 */
    case 0x8: /* CI4 */
        *tw = 8, *th = 8, *bytes = 32;
        break;
    case 0x1: /* I8 */
    case 0x2: /* IA4 */
    case 0x9: /* CI8 */
        *tw = 8, *th = 4, *bytes = 32;
        break;
    case 0x6: /* RGBA8 */
        *tw = 4, *th = 4, *bytes = 64;
        break;
    case 0xE: /* CMPR */
        *tw = 8, *th = 8, *bytes = 32;
        break;
    default: /* IA8, RGB565, RGB5A3, CI14X2 */
        *tw = 4, *th = 4, *bytes = 32;
        break;
    }
}

static uint32_t source_size(unsigned width, unsigned height, unsigned format)
{
    unsigned tw, th, bytes;

    tile_of(format, &tw, &th, &bytes);
    return ((width + tw - 1) / tw) * ((height + th - 1) / th) * bytes;
}

static uint32_t sum_of(const uint8_t *bytes, uint32_t count, uint32_t sum)
{
    uint32_t i;

    for (i = 0; i + 4 <= count; i += 4) {
        uint32_t word;
        memcpy(&word, bytes + i, 4);
        sum = (sum << 5 | sum >> 27) ^ word;
        sum *= 0x9E3779B1u;
    }
    for (; i < count; i++) sum = (sum << 5 | sum >> 27) ^ bytes[i];
    return sum;
}

static uint32_t rgb565(unsigned v)
{
    unsigned r = v >> 11 & 31, g = v >> 5 & 63, b = v & 31;
    return GFX_RGBA(r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255);
}

static uint32_t rgb5a3(unsigned v)
{
    if (v & 0x8000) {
        unsigned r = v >> 10 & 31, g = v >> 5 & 31, b = v & 31;
        return GFX_RGBA(r << 3 | r >> 2, g << 3 | g >> 2, b << 3 | b >> 2, 255);
    } else {
        unsigned a = v >> 12 & 7, r = v >> 8 & 15, g = v >> 4 & 15, b = v & 15;
        return GFX_RGBA(r * 17, g * 17, b * 17, a << 5 | a << 2 | a >> 1);
    }
}

static uint32_t palette(unsigned index, unsigned offset, unsigned format)
{
    const uint8_t *entry = gfx.tlut + ((offset << 9) + index * 2) % GFX_TLUT_BYTES;
    unsigned v = be16(entry);

    switch (format) {
    case 0: return GFX_RGBA(v & 0xFF, v & 0xFF, v & 0xFF, v >> 8); /* IA8: alpha, then intensity */
    case 1: return rgb565(v);
    default: return rgb5a3(v);
    }
}

static void decode(GfxTexture *t, const uint8_t *source)
{
    unsigned tw, th, bytes, tx, ty, x, y, w = t->width, h = t->height;
    uint32_t tile[64];

    tile_of(t->format, &tw, &th, &bytes);
    for (ty = 0; ty < h; ty += th) {
        for (tx = 0; tx < w; tx += tw, source += bytes) {
            const uint8_t *p = source;
            unsigned i, n = tw * th;

            switch (t->format) {
            case 0x0: /* I4 */
                for (i = 0; i < n; i++) {
                    unsigned v = (p[i / 2] >> (i & 1 ? 0 : 4) & 15) * 17;
                    tile[i] = GFX_RGBA(v, v, v, v);
                }
                break;
            case 0x1: /* I8 */
                for (i = 0; i < n; i++) tile[i] = GFX_RGBA(p[i], p[i], p[i], p[i]);
                break;
            case 0x2: /* IA4: alpha in the high half */
                for (i = 0; i < n; i++) {
                    unsigned v = (p[i] & 15) * 17;
                    tile[i] = GFX_RGBA(v, v, v, (p[i] >> 4) * 17);
                }
                break;
            case 0x3: /* IA8: alpha first */
                for (i = 0; i < n; i++) tile[i] = GFX_RGBA(p[2 * i + 1], p[2 * i + 1], p[2 * i + 1], p[2 * i]);
                break;
            case 0x4:
                for (i = 0; i < n; i++) tile[i] = rgb565(be16(p + 2 * i));
                break;
            case 0x5:
                for (i = 0; i < n; i++) tile[i] = rgb5a3(be16(p + 2 * i));
                break;
            case 0x6: /* RGBA8: 16 alpha-red pairs, then 16 green-blue pairs */
                for (i = 0; i < n; i++) tile[i] = GFX_RGBA(p[2 * i + 1], p[32 + 2 * i], p[33 + 2 * i], p[2 * i]);
                break;
            case 0x8: /* CI4 */
                for (i = 0; i < n; i++) {
                    tile[i] = palette(p[i / 2] >> (i & 1 ? 0 : 4) & 15, t->tlut_offset, t->tlut_format);
                }
                break;
            case 0x9: /* CI8 */
                for (i = 0; i < n; i++) tile[i] = palette(p[i], t->tlut_offset, t->tlut_format);
                break;
            case 0xA: /* CI14X2 */
                for (i = 0; i < n; i++) tile[i] = palette(be16(p + 2 * i) & 0x3FFF, t->tlut_offset, t->tlut_format);
                break;
            case 0xE: { /* CMPR: four 4x4 blocks of two colours and sixteen 2-bit choices */
                unsigned block;
                for (block = 0; block < 4; block++, p += 8) {
                    unsigned c0 = be16(p), c1 = be16(p + 2), bx = (block & 1) * 4, by = (block >> 1) * 4, k;
                    uint32_t colors[4];
                    colors[0] = rgb565(c0);
                    colors[1] = rgb565(c1);
                    for (k = 0; k < 4; k++) {
                        unsigned a = colors[0] >> (8 * k) & 0xFF, b = colors[1] >> (8 * k) & 0xFF;
                        unsigned two = c0 > c1 ? (a * 5 + b * 3) >> 3 : (a + b) >> 1;
                        unsigned three = c0 > c1 ? (b * 5 + a * 3) >> 3 : two;
                        if (k == 0) colors[2] = colors[3] = 0;
                        colors[2] |= two << (8 * k);
                        colors[3] |= three << (8 * k);
                    }
                    if (c0 <= c1) colors[3] &= 0x00FFFFFF; /* the fourth choice is transparent */
                    for (k = 0; k < 16; k++) {
                        tile[(by + k / 4) * 8 + bx + (k & 3)] = colors[p[4 + k / 4] >> (6 - 2 * (k & 3)) & 3];
                    }
                }
                break;
            }
            default:
                for (i = 0; i < n; i++) tile[i] = GFX_RGBA(255, 0, 255, 255);
                break;
            }
            for (y = 0; y < th && ty + y < h; y++) {
                for (x = 0; x < tw && tx + x < w; x++) t->pixels[(ty + y) * w + tx + x] = tile[y * tw + x];
            }
        }
    }
}

GfxTexture *gfx_texture(uint32_t address, unsigned width, unsigned height, unsigned format,
                        unsigned tlut_offset, unsigned tlut_format)
{
    uint32_t size = source_size(width, height, format), sum;
    const uint8_t *source = gfx_ram(address, size);
    int indexed = format >= 8 && format <= 10, i, oldest = 0;
    GfxTexture *t;

    if (!source) return NULL;
    if (!(format >= 8 && format <= 10)) tlut_offset = tlut_format = 0;
    for (i = 0; i < cache_count; i++) { /* already compared with its source in this epoch? */
        t = &cache[i];
        if (t->address == address && t->width == width && t->height == height && t->format == format &&
            t->tlut_offset == tlut_offset && t->tlut_format == tlut_format && t->epoch == gfx.texture_epoch) {
            t->used = gfx.draws;
            return t;
        }
    }
    sum = sum_of(source, size, 0);
    if (indexed) {
        /* The palette's entries: 16 for CI4, 256 for CI8, up to 16384 otherwise. */
        uint32_t entries = format == 8 ? 16 : format == 9 ? 256 : 16384, start = (tlut_offset << 9) % GFX_TLUT_BYTES;
        if (start + entries * 2 > GFX_TLUT_BYTES) entries = (GFX_TLUT_BYTES - start) / 2;
        sum = sum_of(gfx.tlut + start, entries * 2, sum);
    }
    for (i = 0; i < cache_count; i++) {
        t = &cache[i];
        if (t->address == address && t->width == width && t->height == height && t->format == format &&
            t->tlut_offset == tlut_offset && t->tlut_format == tlut_format) {
            break;
        }
        if (cache[i].used < cache[oldest].used) oldest = i;
    }
    if (i == cache_count) {
        if (cache_count < CACHE_SIZE) {
            i = cache_count++;
        } else {
            i = oldest;
            free(cache[i].pixels);
        }
        t = &cache[i];
        uint32_t gl_name = t->gl_name;
        memset(t, 0, sizeof *t);
        t->gl_name = gl_name;
        t->gl_version = UINT32_MAX;
        t->address = address, t->width = width, t->height = height, t->format = format;
        t->tlut_offset = tlut_offset, t->tlut_format = tlut_format;
        t->pixels = malloc((size_t)width * height * sizeof *t->pixels);
        if (!t->pixels) port_fatal("out of memory for a texture");
        t->sum = ~sum;
    }
    if (t->sum != sum) {
        decode(t, source);
        t->sum = sum;
        t->version++;
    }
    t->used = gfx.draws;
    t->epoch = gfx.texture_epoch;
    return t;
}

/* SOAL_TRACE=textures: the decoded textures a dumped frame used, as raw R, G, B, A bytes, for
 * comparison with an independent decoder (tools/port/tests/texture_check.py). The file name carries
 * the retrace, the address, the size and the format. */
void gfx_dump_textures(const char *directory)
{
    char path[600];
    int i;

    for (i = 0; i < cache_count; i++) {
        const GfxTexture *t = &cache[i];
        FILE *file;
        if (t->drawn != gfx.texture_epoch) continue; /* no triangle used it since the last frame buffer copy */
        snprintf(path, sizeof path, "%s/texture-%06u-%08X-%ux%u-f%X.rgba", directory, port_frame, t->address,
                 t->width, t->height, t->format);
        file = fopen(path, "wb");
        if (!file) continue;
        fwrite(t->pixels, 4, (size_t)t->width * t->height, file);
        fclose(file);
    }
}

/* -- frame buffer to texture (GXFrameBuf.c, GXSetTexCopyDst and GXCopyTex) ----------------------------- */

static unsigned luma(uint32_t pixel)
{
    /* The copy's intensity is the Y of the console's RGB to YUV conversion. */
    unsigned r = pixel & 0xFF, g = pixel >> 8 & 0xFF, b = pixel >> 16 & 0xFF;
    return (r * 66 + g * 129 + b * 25 + 128) / 256 + 16;
}

/* `row_bytes` is what GXSetTexCopyDst worked out for the destination's width: where each row of tiles
 * begins. It is more than the copied tiles take when the destination is wider than the copy: the game
 * captures the 640x480 screen into the corner of a 1024x512 texture (graphics/texture_cache.c, fn_80226D14). */
void gfx_copy_to_texture(uint32_t address, int left, int top, int width, int height, unsigned format,
                         int intensity, int half, int from_depth, unsigned row_bytes)
{
    static int reported[16];
    unsigned tw, th, bytes, tx, ty, x, y, texture_format, rows, columns;
    int step = half ? 2 : 1, w = width / step, h = height / step;
    uint8_t *base, *out;

    /* The copy formats that are also texture formats; the single-channel ones are stored as I8. */
    switch (format) {
    case 0x0: texture_format = 0x0; break; /* R4 or I4 */
    case 0x1: case 0x7: case 0x8: case 0x9: case 0xA: texture_format = 0x1; break; /* one 8-bit channel */
    case 0x2: texture_format = 0x2; break; /* IA4 */
    case 0x3: case 0xB: case 0xC: texture_format = 0x3; break; /* two 8-bit channels */
    case 0x4: texture_format = 0x4; break;
    case 0x5: texture_format = 0x5; break;
    case 0x6: texture_format = 0x6; break;
    default:
        if (!reported[format & 15]++) port_log("GX: frame buffer copy to texture format %X is not done", format);
        return;
    }
    tile_of(texture_format, &tw, &th, &bytes);
    if (w <= 0 || h <= 0) return;
    columns = ((unsigned)w + tw - 1) / tw;
    rows = ((unsigned)h + th - 1) / th;
    if (row_bytes < columns * bytes) row_bytes = columns * bytes;
    base = gfx_ram(address, (rows - 1) * row_bytes + columns * bytes);
    if (!base) return;
    for (ty = 0; ty < (unsigned)h; ty += th) {
        out = base + ty / th * row_bytes;
        for (tx = 0; tx < (unsigned)w; tx += tw, out += bytes) {
            memset(out, 0, bytes);
            for (y = 0; y < th; y++) {
                for (x = 0; x < tw; x++) {
                    int sx = left + (int)(tx + x) * step, sy = top + (int)(ty + y) * step;
                    unsigned i = y * tw + x, r, g, b, a, v;
                    uint32_t pixel;
                    if (sx >= EFB_WIDTH) sx = EFB_WIDTH - 1;
                    if (sy >= EFB_HEIGHT) sy = EFB_HEIGHT - 1;
                    if (from_depth) { /* depth as a 24-bit colour: high byte in red */
                        uint32_t z = gfx.depth[sy * EFB_WIDTH + sx];
                        pixel = GFX_RGBA(z >> 16 & 0xFF, z >> 8 & 0xFF, z & 0xFF, 255);
                    } else {
                        pixel = gfx.color[sy * EFB_WIDTH + sx];
                    }
                    r = pixel & 0xFF, g = pixel >> 8 & 0xFF, b = pixel >> 16 & 0xFF, a = pixel >> 24;
                    v = intensity ? luma(pixel) : r;
                    switch (format) {
                    case 0x0:
                        out[i / 2] |= (uint8_t)((v >> 4) << (i & 1 ? 0 : 4));
                        break;
                    case 0x1: out[i] = (uint8_t)v; break;
                    case 0x7: out[i] = (uint8_t)a; break;
                    case 0x8: out[i] = (uint8_t)r; break;
                    case 0x9: out[i] = (uint8_t)g; break;
                    case 0xA: out[i] = (uint8_t)b; break;
                    case 0x2: out[i] = (uint8_t)((a & 0xF0) | v >> 4); break;
                    case 0x3: out[2 * i] = (uint8_t)a, out[2 * i + 1] = (uint8_t)v; break;
                    case 0xB: out[2 * i] = (uint8_t)g, out[2 * i + 1] = (uint8_t)r; break;
                    case 0xC: out[2 * i] = (uint8_t)b, out[2 * i + 1] = (uint8_t)g; break;
                    case 0x4: put_be16(out + 2 * i, (uint16_t)((r >> 3) << 11 | (g >> 2) << 5 | b >> 3)); break;
                    case 0x5:
                        if (a >= 0xE0) put_be16(out + 2 * i, (uint16_t)(0x8000 | (r >> 3) << 10 | (g >> 3) << 5 | b >> 3));
                        else put_be16(out + 2 * i, (uint16_t)((a >> 5) << 12 | (r >> 4) << 8 | (g >> 4) << 4 | b >> 4));
                        break;
                    default: /* RGBA8 */
                        out[2 * i] = (uint8_t)a, out[2 * i + 1] = (uint8_t)r;
                        out[32 + 2 * i] = (uint8_t)g, out[33 + 2 * i] = (uint8_t)b;
                        break;
                    }
                }
            }
        }
    }
}
