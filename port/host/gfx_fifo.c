/* The graphics command stream: parsing, the registers, frame buffer copies and frame dumps. Host code.
 *
 * Bytes arrive from the game through the write-gather pipe (becc_rt.c) and are executed as soon as a
 * command is complete, so data a command points to (vertex arrays, textures, display lists) is read
 * while the game still has it in place. */
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "gfx.h"

Gfx gfx;

static uint8_t pipe_bytes[1 << 22];
static uint32_t pipe_count, pipe_need = 1;
static uint16_t draw_sync_token;
static uint32_t unknown_commands;
static uint8_t history[32]; /* the last bytes received, for the report of a command that makes no sense */
static unsigned history_at;

/* -- frame dumps ------------------------------------------------------------------------------------ */

/* SOAL_DUMP names a folder for PNG files, one for every SOAL_DUMP_EVERY-th finished frame from
 * retrace SOAL_DUMP_FROM on. SOAL_VIDEO names a file that gets the picture on the screen at every
 * second retrace from SOAL_VIDEO_FROM on, as raw 640x480 RGB: a 29.97 Hz video stream that runs
 * with the sound file (sound.c). */
#define SCREEN_WIDTH 640
#define SCREEN_HEIGHT 480

static const char *dump_directory, *video_path;
static long dump_every, dump_from, video_from;
static uint32_t display_copies, texture_copies;
static uint8_t screen[SCREEN_WIDTH * SCREEN_HEIGHT * 3]; /* the last finished frame */
static FILE *video;

static void read_dump_settings(void)
{
    static int done;

    if (done) return;
    done = 1;
    dump_directory = port_setting("SOAL_DUMP", NULL);
    dump_every = port_setting_number("SOAL_DUMP_EVERY", 30);
    dump_from = port_setting_number("SOAL_DUMP_FROM", 0);
    video_path = port_setting("SOAL_VIDEO", NULL);
    video_from = port_setting_number("SOAL_VIDEO_FROM", 0);
    if (dump_every < 1) dump_every = 1;
}

/* Will the frame that the next display copy shows be looked at? Frames nobody looks at are not
 * drawn (SOAL_RENDER=1 draws them all, for effects that read every earlier frame back; a single
 * capture of the screen is seen to below, "frames that are not drawn"). */
static int next_frame_wanted(void)
{
    read_dump_settings();
    if (port_setting_number("SOAL_RENDER", 0) || (port_live_open() && !port_fast)) return 1;
    if (video_path && (long)port_frame + 4 >= video_from) return 1;
    return dump_directory && (long)port_frame + 4 >= dump_from && display_copies % (uint32_t)dump_every == 0;
}

static int dump_this_frame(void)
{
    return dump_directory && (long)port_frame >= dump_from && display_copies % (uint32_t)dump_every == 0;
}

static void show_frame(int left, int top, int width, int height)
{
    char path[600];
    int x, y;

    read_dump_settings();
    if (gfx.skip_drawing) return;
    if (gfx.gl && !dump_this_frame() && !(video_path && (long)port_frame + 1 >= video_from)) return;
    memset(screen, 0, sizeof screen);
    for (y = 0; y < height && y < SCREEN_HEIGHT && top + y < EFB_HEIGHT; y++) {
        for (x = 0; x < width && x < SCREEN_WIDTH && left + x < EFB_WIDTH; x++) {
            uint32_t pixel = gfx.color[(top + y) * EFB_WIDTH + left + x];
            uint8_t *out = screen + (y * SCREEN_WIDTH + x) * 3;
            out[0] = (uint8_t)pixel;
            out[1] = (uint8_t)(pixel >> 8);
            out[2] = (uint8_t)(pixel >> 16);
        }
    }
    if (!dump_this_frame()) return;
    snprintf(path, sizeof path, "%s/frame-%06u.png", dump_directory, port_frame);
    if (!port_write_png(path, screen, SCREEN_WIDTH, height < SCREEN_HEIGHT ? height : SCREEN_HEIGHT)) {
        port_log("cannot write %s", path);
    }
    if (port_trace("textures")) gfx_dump_textures(dump_directory);
}

/* Called at every retrace (vi.c). */
void port_video_frame(void)
{
    port_live_frame(screen);
    read_dump_settings();
    if (!video_path || (long)port_frame < video_from || (port_frame & 1)) return;
    if (!video) {
        video = fopen(video_path, "wb");
        if (!video) {
            port_log("cannot write %s", video_path);
            video_path = NULL;
            return;
        }
    }
    fwrite(screen, 1, sizeof screen, video);
}

/* -- registers -------------------------------------------------------------------------------------- */

/* GXAttr.c: GXSetVtxDesc, GXSetVtxAttrFmt, GXSetArray; GXTransform.c: __GXSetMatrixIndex. */
static void cp_write(unsigned reg, uint32_t value)
{
    switch (reg & 0xF0) {
    case 0x30: gfx.matrix_index_a = value; break;
    case 0x40: gfx.matrix_index_b = value; break;
    case 0x50: gfx.vcd_lo = value; break;
    case 0x60: gfx.vcd_hi = value; break;
    case 0x70: gfx.vat_a[reg & 7] = value; break;
    case 0x80: gfx.vat_b[reg & 7] = value; break;
    case 0x90: gfx.vat_c[reg & 7] = value; break;
    case 0xA0: gfx.array_base[reg & 15] = value; break;
    case 0xB0: gfx.array_stride[reg & 15] = value & 0xFF; break;
    default: break;
    }
}

static void xf_write(unsigned address, uint32_t value)
{
    if (address < 0x800) {
        gfx.xf_memory[address] = value;
    } else if (address >= 0x1000 && address < 0x1080) {
        /* The game sets most registers again before every draw; only a new value changes anything. */
        if (gfx.xf_register[address - 0x1000] != value) gfx.state_changed = 1;
        gfx.xf_register[address - 0x1000] = value;
    }
}

static void clear_frame_buffer(int left, int top, int width, int height)
{
    /* GXFrameBuf.c, GXSetCopyClear: 0x4F holds alpha and red, 0x50 green and blue, 0x51 depth. */
    uint32_t color = GFX_RGBA(gfx.bp[0x4F] & 0xFF, gfx.bp[0x50] >> 8 & 0xFF, gfx.bp[0x50] & 0xFF,
                              gfx.bp[0x4F] >> 8 & 0xFF);
    uint32_t depth = gfx.bp[0x51] & 0xFFFFFF, keep = 0;
    int x, y;

    if (gfx.gl) {
        gfx_gl_clear(left, top, width, height);
        return;
    }
    if (!(gfx.bp[0x41] & 1 << 3)) keep |= 0x00FFFFFF; /* colour update off */
    if (!(gfx.bp[0x41] & 1 << 4)) keep |= 0xFF000000; /* alpha update off */
    for (y = top; y < top + height && y < EFB_HEIGHT; y++) {
        for (x = left; x < left + width && x < EFB_WIDTH; x++) {
            uint32_t *pixel = &gfx.color[y * EFB_WIDTH + x];
            *pixel = (*pixel & keep) | (color & ~keep);
            if (gfx.bp[0x40] & 1 << 4) gfx.depth[y * EFB_WIDTH + x] = depth;
        }
    }
}

/* -- frames that are not drawn ---------------------------------------------------------------------- */

/* A frame nobody looks at only keeps the registers up to date (gfx.skip_drawing). One thing such a
 * frame can leave behind is then missing: a copy of the frame buffer in a texture that later frames
 * draw with, like the screen that the change to a battle breaks into pieces (graphics/texture_cache.c,
 * fn_80226D14). So the commands of a frame that is not drawn are kept, with the registers as they were
 * when it began; when the frame copies to a texture that none of the frames just before it copied to,
 * it is drawn after all: the registers go back, the kept commands run again with drawing on, and the
 * rest of the frame is drawn as it comes. Copies made in every frame (an effect within the frame; the
 * game alternates between two pairs of buffers for one) do not start this; they are skipped with
 * their frame.
 *
 * The commands are kept as they were executed: a display list as its contents, a matrix load from an
 * array as its values, and a draw with the data it reads by index before it (KEPT_REFERENCES, a
 * command of this file's own), since the game reuses that memory within a frame. Textures and
 * palettes are read when the frame is drawn, late. */
#define KEPT_REFERENCES 0xF1 /* then the size in 4 bytes, then the data for the draw that follows */
#define REGISTER_BYTES offsetof(Gfx, color)
#define COPY_TARGETS 32
#define COPY_FRAMES 4 /* a destination used this many frames ago or less is an effect of every frame */

static uint8_t *kept, *frame_start;
static uint32_t kept_count, kept_room;
static int drawing_late;
static struct { uint32_t address, frame; } copy_target[COPY_TARGETS]; /* destinations, and when last */

static uint32_t command(const uint8_t *p, uint32_t available, uint32_t *need);

static int keeping = -1; /* SOAL_LATE=0: keep nothing, never draw a frame late (a measurement) */

static void keep(const uint8_t *bytes, uint32_t count)
{
    if (!gfx.skip_drawing || drawing_late || !keeping) return;
    if (kept_count + count > kept_room) {
        kept_room = (kept_count + count) * 2 + 0x10000;
        kept = realloc(kept, kept_room);
        if (!kept) port_fatal("GX: no memory for the commands of a frame");
    }
    memcpy(kept + kept_count, bytes, count);
    kept_count += count;
}

static void frame_begins(void)
{
    kept_count = 0;
    if (keeping < 0) keeping = port_setting_number("SOAL_LATE", 1) != 0;
    if (!gfx.skip_drawing || !keeping) return;
    if (!frame_start) frame_start = malloc(REGISTER_BYTES);
    if (!frame_start) port_fatal("GX: no memory for the registers of a frame");
    memcpy(frame_start, &gfx, REGISTER_BYTES);
}

/* Returns whether one of the last frames copied to the same place, and notes this copy. Frames are
 * counted by their display copies; the count starts at 1 so that an empty entry is an old one. */
static int copied_lately(uint32_t address)
{
    uint32_t now = display_copies + 1;
    unsigned i, oldest = 0;

    for (i = 0; i < COPY_TARGETS; i++) {
        if (copy_target[i].address == address && copy_target[i].frame) {
            int lately = now - copy_target[i].frame <= COPY_FRAMES;
            copy_target[i].frame = now;
            return lately;
        }
        if (copy_target[i].frame < copy_target[oldest].frame) oldest = i;
    }
    copy_target[oldest].address = address;
    copy_target[oldest].frame = now;
    return 0;
}

static void draw_late(void)
{
    uint32_t at = 0, need = 0;

    memcpy(&gfx, frame_start, REGISTER_BYTES);
    gfx.skip_drawing = 0;
    gfx.state_changed = 1;
    gfx.draws = gfx.triangles = texture_copies = 0;
    drawing_late = 1;
    while (at < kept_count) {
        uint32_t used = command(kept + at, kept_count - at, &need);
        if (!used) break;
        at += used;
    }
    drawing_late = 0;
    gfx.state_changed = 1;
    if (port_trace("gx")) {
        port_log("GX: frame %u is drawn after all, for a copy to a texture: %u bytes of commands, %u draws",
                 port_frame, kept_count, gfx.draws);
    }
    kept_count = 0;
}

/* GXFrameBuf.c: GXCopyDisp and GXCopyTex end in register 0x52. */
static void frame_buffer_copy(uint32_t control)
{
    int left = (int)(gfx.bp[0x49] & 0x3FF), top = (int)(gfx.bp[0x49] >> 10 & 0x3FF);
    int width = (int)(gfx.bp[0x4A] & 0x3FF) + 1, height = (int)(gfx.bp[0x4A] >> 10 & 0x3FF) + 1;

    read_dump_settings();
    if (control & 1 << 14) { /* to the display buffer: a frame is finished */
        if (gfx.gl && !gfx.skip_drawing) {
            if (dump_this_frame() || (video_path && (long)port_frame + 1 >= video_from)) {
                gfx_gl_read(left, top, width, height, 0);
            }
            gfx_gl_present(left, top, width, height);
        }
        show_frame(left, top, width, height);
        if (port_trace("gx")) {
            port_log("GX: frame %u: display copy %u, %u draws, %u triangles, %u copies to textures%s", port_frame,
                     display_copies, gfx.draws, gfx.triangles, texture_copies, gfx.skip_drawing ? " (not drawn)" : "");
        }
        display_copies++;
        gfx.draws = gfx.triangles = texture_copies = 0;
    } else if (!copied_lately(gfx.bp[0x4B] << 5) && gfx.skip_drawing && keeping) {
        /* A capture in a frame that is not being drawn: draw the frame, then make the copy. The
         * registers the copy reads were written by commands that have just run again. */
        draw_late();
        gfx.bp[0x52] = control;
        gfx.bp_mask = 0xFFFFFF;
    }
    if (!(control & 1 << 14) && !gfx.skip_drawing) {
        unsigned format = (control >> 4 & 7) | (control >> 3 & 1) << 3;
        if (gfx.gl) gfx_gl_read(left, top, width, height, (gfx.bp[0x43] & 7) == 3);
        texture_copies++;
        if (port_trace("gx")) {
            port_log("GX: frame %u: copy to texture at %08X: from %d,%d %dx%d, format %X, row of %u bytes, control %06X",
                     port_frame, gfx.bp[0x4B] << 5, left, top, width, height, format, (gfx.bp[0x4D] & 0x3FF) * 32,
                     control & 0xFFFFFF);
        }
        /* GXSetTexCopyDst: register 0x4D holds the 32-byte units of a row of the destination's tiles. */
        gfx_copy_to_texture(gfx.bp[0x4B] << 5, left, top, width, height, format, control >> 15 & 1,
                            control >> 9 & 1, (gfx.bp[0x43] & 7) == 3, (gfx.bp[0x4D] & 0x3FF) * 32);
    }
    if (control & 1 << 11) clear_frame_buffer(left, top, width, height);
    if (control & 1 << 14) {
        gfx.skip_drawing = !next_frame_wanted();
        frame_begins();
    }
    gfx.copies++;
    gfx.texture_epoch++;
}

static void bp_write(uint32_t command)
{
    unsigned reg = command >> 24;
    uint32_t value = command & 0xFFFFFF;

    if (reg == 0xFE) { /* the mask for the next write only */
        gfx.bp_mask = value;
        return;
    }
    value = (gfx.bp[reg] & ~gfx.bp_mask) | (value & gfx.bp_mask);
    gfx.bp_mask = 0xFFFFFF;
    if (gfx.bp[reg] != value) gfx.state_changed = 1;
    gfx.bp[reg] = value;
    if ((reg == 0x40 || reg == 0x41 || reg == 0xF3) && !gfx.skip_drawing && port_trace("state")) {
        /* Who sets the depth mode, the blend mode or the alpha compare (tools/port/callers.py names them). */
        port_log("GX: register %02X = %06X", reg, value);
        port_sys_backtrace();
    }
    switch (reg) {
    case 0x47: /* GXMisc.c, GXSetDrawSync: the token, then the token with its interrupt */
    case 0x48:
        draw_sync_token = (uint16_t)value;
        break;
    case 0x52:
        frame_buffer_copy(value);
        break;
    case 0x66: /* GXTexture.c, GXInvalidateTexAll: the game has changed texture data */
        gfx.texture_epoch++;
        break;
    case 0x65: { /* GXTexture.c, GXLoadTlut: copy a palette into texture memory */
        uint32_t offset = (value & 0x3FF) << 9, bytes = (value >> 10 & 0x7FF) << 5;
        const uint8_t *source;
        if (offset + bytes > GFX_TLUT_BYTES) bytes = GFX_TLUT_BYTES - offset;
        source = gfx_ram(gfx.bp[0x64] << 5, bytes);
        if (source) memcpy(gfx.tlut + offset, source, bytes);
        break;
    }
    default:
        if (reg >= 0xE0 && reg <= 0xE7) { /* GXTev.c, GXSetTevColor and GXSetTevKColor */
            int index = (int)(reg - 0xE0) >> 1, konst = (int)(value >> 23 & 1);
            int low = (int)(value & 0x7FF), high = (int)(value >> 12 & 0x7FF);
            int (*target)[4] = konst ? gfx.tev_konst : gfx.tev_register;
            if (konst) {
                low &= 0xFF;
                high &= 0xFF;
            } else { /* signed 11 bits */
                low = (low ^ 0x400) - 0x400;
                high = (high ^ 0x400) - 0x400;
            }
            /* The same register number holds a colour register and a konstant in turn, so its last
             * value does not tell whether either changed: compare with what is kept. */
            if (target[index][reg & 1 ? 2 : 0] != low || target[index][reg & 1 ? 1 : 3] != high) gfx.state_changed = 1;
            if (reg & 1) { /* blue and green */
                target[index][2] = low;
                target[index][1] = high;
            } else { /* red and alpha */
                target[index][0] = low;
                target[index][3] = high;
            }
        }
        break;
    }
}

/* -- commands --------------------------------------------------------------------------------------- */

static void run_list(uint32_t address, uint32_t size);

/* Execute the command at `p` if all of it is there. Returns the bytes used, or 0 with *need set to
 * the bytes the command takes. */
static uint32_t command(const uint8_t *p, uint32_t available, uint32_t *need)
{
    unsigned opcode = p[0];
    uint32_t size, i;

    if (opcode >= 0x80 && opcode < 0xC0) { /* draw: vertex count, then the vertices */
        if (available < 3) return *need = 3, 0;
        size = 3 + (uint32_t)be16(p + 1) * gfx_vertex_size(opcode & 7);
        if (available < size) return *need = size, 0;
        if (gfx.skip_drawing && !drawing_late && keeping) {
            uint32_t bytes;
            const uint8_t *data = gfx_draw_references(opcode & 7, be16(p + 1), p + 3, &bytes);
            if (data) {
                uint8_t head[5] = {KEPT_REFERENCES, (uint8_t)(bytes >> 24), (uint8_t)(bytes >> 16), (uint8_t)(bytes >> 8),
                                   (uint8_t)bytes};
                keep(head, 5);
                keep(data, bytes);
            }
        }
        gfx_draw(opcode >> 3 & 7, opcode & 7, be16(p + 1), p + 3);
        keep(p, size);
        return size;
    }
    if (opcode == KEPT_REFERENCES && drawing_late) {
        gfx_draw_with(p + 5);
        return 5 + be32(p + 1);
    }
    switch (opcode) {
    case 0x00: /* no operation */
    case 0x44:
    case 0x48: /* invalidate the vertex cache */
        return 1;
    case 0x08:
        if (available < 6) return *need = 6, 0;
        cp_write(p[1], be32(p + 2));
        keep(p, 6);
        return 6;
    case 0x10: /* transform unit load: count - 1, first address, values */
        if (available < 5) return *need = 5, 0;
        size = 5 + 4 * ((uint32_t)be16(p + 1) + 1);
        if (available < size) return *need = size, 0;
        for (i = 0; i <= be16(p + 1); i++) xf_write(be16(p + 3) + i, be32(p + 5 + 4 * i));
        keep(p, size);
        return size;
    case 0x20:
    case 0x28:
    case 0x30:
    case 0x38: { /* transform unit load from an array (GXTransform.c, GXLoadPosMtxIndx and friends) */
        unsigned array = 12 + (opcode - 0x20) / 8, index, count, address;
        const uint8_t *source;
        if (available < 5) return *need = 5, 0;
        index = be16(p + 1);
        count = (be16(p + 3) >> 12) + 1;
        address = be16(p + 3) & 0xFFF;
        source = gfx_ram(gfx.array_base[array] + index * gfx.array_stride[array], count * 4);
        for (i = 0; source && i < count; i++) xf_write(address + i, be32(source + 4 * i));
        if (source) { /* kept as the load of these values */
            uint8_t load[5] = {0x10, 0, (uint8_t)(count - 1), (uint8_t)(address >> 8), (uint8_t)address};
            keep(load, 5);
            keep(source, count * 4);
        }
        return 5;
    }
    case 0x40: /* call a display list */
        if (available < 9) return *need = 9, 0;
        run_list(be32(p + 1), be32(p + 5));
        return 9;
    case 0x61:
        if (available < 5) return *need = 5, 0;
        bp_write(be32(p + 1));
        /* Not the display copy, which ends the frame; and nothing of a frame that is drawn after all. */
        if (p[1] != 0x52 || !(p[3] & 0x40)) keep(p, 5);
        return 5;
    default:
        if (unknown_commands++ < 8) {
            port_log("GX: unknown command %02X at frame %u; before it: %02X %02X %02X %02X %02X %02X %02X %02X %02X %02X %02X %02X",
                     opcode, port_frame, history[(history_at - 12) & 31], history[(history_at - 11) & 31],
                     history[(history_at - 10) & 31], history[(history_at - 9) & 31], history[(history_at - 8) & 31],
                     history[(history_at - 7) & 31], history[(history_at - 6) & 31], history[(history_at - 5) & 31],
                     history[(history_at - 4) & 31], history[(history_at - 3) & 31], history[(history_at - 2) & 31],
                     history[(history_at - 1) & 31]);
        }
        return 1;
    }
}

static void run_list(uint32_t address, uint32_t size)
{
    const uint8_t *list = gfx_ram(address, size);
    uint32_t at = 0, need = 0;

    if (!list) {
        port_log("GX: display list outside RAM (%08X, %u bytes)", address, size);
        return;
    }
    while (at < size) {
        uint32_t used = command(list + at, size - at, &need);
        if (!used) break; /* a list that ends inside a command */
        at += used;
    }
}

/* A display list being recorded. GXBeginDisplayList points the processor's write pipe at a buffer in
 * RAM instead of the graphics processor (GXFifo.c, GXSetCPUFifo: the bus interface's FIFO base, top
 * and write pointer registers, and the command processor's control register, whose "link" bit is
 * clear meanwhile). The pipe's bytes then go to memory at the write pointer, which the hardware moves
 * in whole bursts of 32 bytes; GXEndDisplayList reads it back to learn the list's size, after a
 * GXFlush of 32 zero bytes. The game records its translucent models this way and draws the lists
 * later, sorted by distance (graphics/draw_submission.c, fn_801CF248 and fn_801D0BC0). */
#define CP_CONTROL ((uint8_t *)0xCC000002u)     /* 16 bits; bit 4: the pipe feeds the graphics processor */
#define PI_FIFO_TOP ((uint8_t *)0xCC003010u)    /* the last word of the buffer, a physical address */
#define PI_FIFO_WRITE ((uint8_t *)0xCC003014u)  /* physical address, 32-byte steps; bit 26: wrapped around */

static int record(const uint8_t *bytes, int count)
{
    static int linked_once;
    static uint32_t start, written, shown = 0xFFFFFFFFu;
    uint32_t top, i;

    if (be16(CP_CONTROL) & 0x10) {
        if (!linked_once || shown != 0xFFFFFFFFu) {
            if (shown != 0xFFFFFFFFu && !gfx.skip_drawing && port_trace("draw")) {
                port_log("GX: display list recorded: %u bytes at %08X", written, start);
            }
            shown = 0xFFFFFFFFu;
        }
        linked_once = 1;
        return 0;
    }
    if (!linked_once) return 0; /* before GXInit has set the FIFO up */
    if (be32(PI_FIFO_WRITE) != shown) { /* a new list: GXSetCPUFifo has set the write pointer */
        start = be32(PI_FIFO_WRITE) & 0x03FFFFE0u;
        written = 0;
    }
    top = (be32(PI_FIFO_TOP) & 0x03FFFFFFu) + 4;
    for (i = 0; i < (uint32_t)count; i++) {
        uint8_t *target = start + written < top ? (uint8_t *)gfx_ram(0x80000000u + start + written, 1) : NULL;
        if (target) *target = bytes[i];
        written++;
    }
    shown = (start + (written & ~31u)) | (start + written > top ? 0x04000000u : 0);
    put_be32(PI_FIFO_WRITE, shown);
    return 1;
}

void port_wg_write(const uint8_t *bytes, int count)
{
    static int started;
    uint32_t at = 0;

    if (!started) {
        started = 1;
        gfx.bp_mask = 0xFFFFFF;
        gfx.texture_epoch = 1;
        gfx.skip_drawing = !next_frame_wanted();
        frame_begins();
        /* Live, the graphics card draws (SOAL_GFX=soft keeps the software rasterizer). */
        gfx.gl = port_live_open() && strcmp(port_setting("SOAL_GFX", "gl"), "soft") != 0 && gfx_gl_start();
    }
    if (record(bytes, count)) return;
    if (pipe_count + (uint32_t)count > sizeof pipe_bytes) port_fatal("GX: a command of more than 4 MB");
    memcpy(pipe_bytes + pipe_count, bytes, (size_t)count);
    pipe_count += (uint32_t)count;
    for (at = 0; at < (uint32_t)count; at++) history[history_at++ & 31] = bytes[at];
    at = 0;
    while (pipe_count - at >= pipe_need) {
        uint32_t used = command(pipe_bytes + at, pipe_count - at, &pipe_need);
        if (!used) break;
        at += used;
        pipe_need = 1;
    }
    if (at) {
        memmove(pipe_bytes, pipe_bytes + at, pipe_count - at);
        pipe_count -= at;
    }
}

/* -- the SDK functions that wait for the processor or read it back ---------------------------------- */

/* The SDK waits here for the "draw done" interrupt; the stream has been executed already. */
void GXWaitDrawDone(void) {}

/* Removed by the source filter (hand-written assembly in GXInit.c): the pipe is always drained. */
int IsWriteGatherBufferEmpty(void) { return 1; }

/* The game writes a token after a frame's commands and spins until it reads it back (gp_check.c,
 * fn_801D22CC). GXSetDrawSync is the SDK's; the token comes back from the stream. */
uint16_t GXReadDrawSync(void) { return draw_sync_token; }

/* Five GXBool outputs: FIFO over the high mark, under the low mark, read idle, command idle,
 * breakpoint reached. An idle processor with an empty FIFO. */
void GXGetGPStatus(uint8_t *over_high, uint8_t *under_low, uint8_t *read_idle, uint8_t *command_idle,
                   uint8_t *breakpoint)
{
    *over_high = 0;
    *under_low = 1;
    *read_idle = 1;
    *command_idle = 1;
    *breakpoint = 0;
}

void GXPeekZ(uint16_t x, uint16_t y, void *depth)
{
    if (gfx.gl) gfx_gl_read(x, y, 1, 1, 1);
    put_be32(depth, x < EFB_WIDTH && y < EFB_HEIGHT ? gfx.depth[y * EFB_WIDTH + x] : 0x00FFFFFF);
}

void GXPeekARGB(uint16_t x, uint16_t y, void *color)
{
    uint32_t pixel;
    uint8_t *out = color;

    if (gfx.gl) gfx_gl_read(x, y, 1, 1, 0);
    pixel = x < EFB_WIDTH && y < EFB_HEIGHT ? gfx.color[y * EFB_WIDTH + x] : 0;

    out[0] = (uint8_t)(pixel >> 24);
    out[1] = (uint8_t)pixel;
    out[2] = (uint8_t)(pixel >> 8);
    out[3] = (uint8_t)(pixel >> 16);
}
