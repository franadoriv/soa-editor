/* The graphics processor, in software. Host code (docs/port.md, "Graphics").
 *
 * The SDK's own GX library runs in the big-endian world and writes the console's command stream; the
 * files gfx_*.c interpret that stream: gfx_fifo.c parses it and keeps the registers, gfx_draw.c turns
 * vertices into clip-space triangles (transform, lighting, texture coordinate generation), gfx_raster.c
 * fills them (texture environment, fog, depth, blending) into the embedded frame buffer, gfx_tex.c
 * decodes textures and encodes frame buffer copies.
 *
 * The register layouts are the hardware's; the repository's reference for each is the SDK function that
 * assembles it (extern/sdk/dolphin/gx, extern/ffcc/src/gx), named where a layout is used. */
#ifndef PORT_GFX_H
#define PORT_GFX_H

#include <stddef.h>
#include <stdint.h>

#include "port_host.h"

#define EFB_WIDTH 640
#define EFB_HEIGHT 528
#define GFX_TLUT_BYTES 0x80000 /* the palette area of texture memory: 10-bit offsets of 512 bytes */

/* A pixel is R, G, B, A in the low to high bytes of a uint32_t. */
#define GFX_RGBA(r, g, b, a) ((uint32_t)(r) | (uint32_t)(g) << 8 | (uint32_t)(b) << 16 | (uint32_t)(a) << 24)

typedef struct GfxVertex {
    float x, y, z, w;   /* clip space */
    float color[2][4];  /* the two lit colour channels, 0..255 */
    float tex[8][3];    /* generated texture coordinates s, t, q */
} GfxVertex;

typedef struct GfxTexture {
    uint32_t address, width, height, format; /* the key */
    uint32_t tlut_offset, tlut_format;       /* for the colour-indexed formats */
    uint32_t sum;                            /* of the source bytes (and the palette) when decoded */
    uint32_t *pixels;                        /* width * height */
    uint32_t used;                           /* draw counter of the last use */
    uint32_t epoch;                          /* texture epoch of the last comparison with the source */
    uint32_t drawn;                          /* texture epoch in which a triangle last used it */
    uint32_t version;                        /* counts decodings, for a copy kept elsewhere (gfx_gl.c) */
    uint32_t gl_name, gl_version;            /* that copy: the GL texture and the decoding it holds */
} GfxTexture;

typedef struct Gfx {
    /* Command processor: vertex descriptor, vertex formats, arrays, default matrix indices. */
    uint32_t vcd_lo, vcd_hi, vat_a[8], vat_b[8], vat_c[8];
    uint32_t array_base[16], array_stride[16];
    uint32_t matrix_index_a, matrix_index_b;
    /* Transform unit: its memory (matrices and lights, as raw words) and its registers 0x1000.. */
    uint32_t xf_memory[0x800];
    uint32_t xf_register[0x80];
    /* Raster and pixel units: one 24-bit register per number. */
    uint32_t bp[256], bp_mask;
    int tev_register[4][4];   /* PREV, C0, C1, C2 as r, g, b, a; signed 11 bits */
    int tev_konst[4][4];      /* K0..K3, 8 bits */
    uint8_t tlut[GFX_TLUT_BYTES];
    /* The embedded frame buffer. */
    uint32_t color[EFB_WIDTH * EFB_HEIGHT];
    uint32_t depth[EFB_WIDTH * EFB_HEIGHT];
    int state_changed;        /* a register the rasterizer's prepared state depends on was written */
    int skip_drawing;         /* this frame will not be looked at: keep the registers, draw nothing */
    int gl;                   /* triangles go to the graphics card (gfx_gl.c), not to gfx_raster.c */
    uint32_t draws, triangles, copies; /* counters */
    /* Advances when texture memory may have changed: a frame buffer copy, or the game invalidating
     * the hardware's texture cache. Decoded textures are compared with their source once per epoch. */
    uint32_t texture_epoch;
} Gfx;

extern Gfx gfx;

/* Console memory by the physical address the graphics registers hold; NULL when outside RAM. */
#define gfx_ram port_ram

static inline float gfx_float(uint32_t bits)
{
    union { uint32_t u; float f; } value;
    value.u = bits;
    return value.f;
}

/* What a draw needs from the raster and pixel units' registers, worked out once per change
 * (gfx_prepare_state in gfx_raster.c) and used by both rasterizers. */
typedef struct GfxStage {
    uint8_t color_in[4], alpha_in[4]; /* a, b, c, d */
    uint8_t color_bias, color_op, color_clamp, color_scale, color_dest;
    uint8_t alpha_bias, alpha_op, alpha_clamp, alpha_scale, alpha_dest;
    uint8_t ras_swap[4], tex_swap[4];
    uint8_t tex_enable, tex_map, tex_coord, ras_channel;
    uint8_t konst_color, konst_alpha;
} GfxStage;

typedef struct GfxBinding {
    GfxTexture *texture;
    uint8_t wrap_s, wrap_t, linear;
} GfxBinding;

typedef struct GfxState {
    unsigned stage_count, cull;
    GfxStage stage[16];
    float coord_scale[8][2];
    unsigned coords_used;                 /* bit per texture coordinate a stage reads */
    int left, top, right, bottom;         /* the scissor box, right and bottom exclusive */
    int offset_x, offset_y;               /* of screen coordinates in the transform unit's numbers */
    int depth_test, depth_function, depth_write, depth_early;
    int blend, subtract, color_write, alpha_write, source_factor, dest_factor;
    int logic;                            /* the logic operation that takes blending's place, or -1 */
    int dest_alpha_on, dest_alpha, frame_has_alpha;
    int compare0, compare1, reference0, reference1, compare_logic;
    int fog_type, fog_shift, fog_color[3], fog_orthographic;
    float fog_a, fog_c;
    uint32_t fog_magnitude;
    uint32_t epoch;                       /* the texture epoch the bindings were made in */
    GfxBinding map[8];
} GfxState;

extern GfxState gfx_state;
void gfx_prepare_state(void);

/* gfx_gl.c: the same drawing on the graphics card, when the port runs live. */
int gfx_gl_start(void);
void gfx_gl_triangle(const GfxVertex *a, const GfxVertex *b, const GfxVertex *c);
void gfx_gl_line(const GfxVertex *a, const GfxVertex *b);
void gfx_gl_point(const GfxVertex *a);
void gfx_gl_flush(void);
void gfx_gl_clear(int left, int top, int width, int height);
void gfx_gl_read(int left, int top, int width, int height, int depth); /* into gfx.color (and gfx.depth) */
void gfx_gl_present(int left, int top, int width, int height);

#if defined(__wasi__) || defined(SOAL_NATIVE_GL)
/* Native renderer inputs. The state prefix contains no pointers. */
#define GFX_GL_STATE_BYTES (offsetof(GfxState, epoch) + sizeof(uint32_t))
typedef struct GfxGlTexture {
    uint32_t pixels, width, height, version, name, gpu_version;
    uint8_t wrap_s, wrap_t, linear;
} GfxGlTexture;

typedef struct GfxGlState {
    uint8_t state[GFX_GL_STATE_BYTES];
    int32_t tev_register[4][4], tev_konst[4][4];
    uint32_t viewport[6];
    GfxGlTexture texture[8];
} GfxGlState;

typedef struct GfxGlRect { int32_t left, top, width, height; } GfxGlRect;

void gfx_gl_apply(void);
void gfx_gl_submit(const GfxVertex *vertices, unsigned count);
#endif

/* gfx_draw.c */
unsigned gfx_vertex_size(unsigned format);
void gfx_draw(unsigned primitive, unsigned format, unsigned count, const uint8_t *data);
const uint8_t *gfx_draw_references(unsigned format, unsigned count, const uint8_t *data, uint32_t *size);
void gfx_draw_with(const uint8_t *data);

/* gfx_raster.c */
void gfx_triangle(const GfxVertex *a, const GfxVertex *b, const GfxVertex *c);
void gfx_line(const GfxVertex *a, const GfxVertex *b);
void gfx_point(const GfxVertex *a);
void gfx_trace_state(void);
void gfx_trace_pixels(void);

/* gfx_tex.c */
GfxTexture *gfx_texture(uint32_t address, unsigned width, unsigned height, unsigned format,
                        unsigned tlut_offset, unsigned tlut_format);
void gfx_dump_textures(const char *directory);
void gfx_copy_to_texture(uint32_t address, int left, int top, int width, int height, unsigned format,
                         int intensity, int half, int from_depth, unsigned row_bytes);

/* png.c */
int port_write_png(const char *path, const uint8_t *rgb, int width, int height);

#endif
