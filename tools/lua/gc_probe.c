/* Standalone GameCube Lua bytecode smoke test; no game data or game hooks.
 *
 * The final screen is filled with one color so that a test can read the outcome from a window
 * capture without reading the text: green for OK, red for FAIL, blue for DISABLED.
 */
#include <gccore.h>
#include <ogcsys.h>
#include <ogc/color.h>
#include <ogc/dvd.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lua.h"
#include "lauxlib.h"
#include "lundump.h"

#ifndef GC_PROBE_DISC
static const unsigned char chunk[] = {
#include "gc_chunk.inc"
};
#else
static unsigned char sector[2048] ATTRIBUTE_ALIGN(32);
static dvdcmdblk dvd_command;

static unsigned read_be32(const unsigned char *word)
{
    return (unsigned)word[0] << 24 | (unsigned)word[1] << 16 |
           (unsigned)word[2] << 8 | word[3];
}

static unsigned char *load_disc_chunk(unsigned *size, int *enabled)
{
    unsigned fst_offset, fst_size, entry_count, entry_offset, name_offset;
    unsigned offset = 0, padded, index;
    unsigned char *bytes;
    int found_chunk = 0, found_enable = 0;
    int result;

    *enabled = -1;
    DVD_Init();
    DVD_Mount();
    result = DVD_ReadPrio(&dvd_command, sector, sizeof sector, 0, 2);
    if (result != sizeof sector)
        return NULL;
    fst_offset = read_be32(sector + 0x424);
    fst_size = read_be32(sector + 0x428);
    if (fst_offset < 0x2440 || fst_offset % 32 || fst_size < 25 || fst_size > sizeof sector)
        return NULL;
    result = DVD_ReadPrio(&dvd_command, sector, sizeof sector, fst_offset, 2);
    if (result != sizeof sector)
        return NULL;
    entry_count = read_be32(sector + 8);
    if (sector[0] != 1 || entry_count < 2 || entry_count > 16 || entry_count * 12 >= fst_size)
        return NULL;
    for (index = 1; index < entry_count; index++) {
        const char *name;
        entry_offset = index * 12;
        if (sector[entry_offset] != 0) continue;
        name_offset = entry_count * 12 + (read_be32(sector + entry_offset) & 0xffffffu);
        if (name_offset >= fst_size ||
            memchr(sector + name_offset, 0, fst_size - name_offset) == NULL)
            return NULL;
        name = (const char *)sector + name_offset;
        if (strcmp(name, "lua.enable") == 0) found_enable = 1;
        if (strcmp(name, "probe.luac") == 0) {
            found_chunk = 1;
            offset = read_be32(sector + entry_offset + 4);
            *size = read_be32(sector + entry_offset + 8);
        }
    }
    *enabled = found_enable;
    if (!found_enable) return NULL;
    if (!found_chunk) return NULL;
    if (offset < fst_offset + fst_size || offset % 32 ||
        *size < LUAC_HEADERSIZE || *size > 2 * 1024 * 1024)
        return NULL;
    padded = (*size + 31) & ~31u;
    bytes = memalign(32, padded);
    if (!bytes) return NULL;
    result = DVD_ReadPrio(&dvd_command, bytes, padded, offset, 2);
    if (result != padded) {
        free(bytes);
        return NULL;
    }
    return bytes;
}
#endif

static size_t live_bytes, peak_bytes;
static unsigned wait_ticks;
static char error_text[160];
static GXRModeObj *mode;
static void *framebuffer;

/* Fill the screen with the outcome's color, then print the line on top of it. */
static void report(u32 color, const char *line)
{
    VIDEO_ClearFrameBuffer(mode, framebuffer, color);
    if (error_text[0]) printf("Lua error: %s\n", error_text);
    printf("GameCube Lua probe: %s\n", line);
    fflush(stdout);
    for (;;) VIDEO_WaitVSync();
}

static void *bounded_alloc(void *context, void *ptr, size_t old_size, size_t new_size)
{
    void *next;
    (void)context;
    if (!ptr) old_size = 0;
    if (!new_size) {
        free(ptr);
        live_bytes -= old_size;
        return NULL;
    }
    if (new_size > old_size && new_size - old_size > 256 * 1024 - live_bytes) return NULL;
    next = realloc(ptr, new_size);
    if (!next) return NULL;
    live_bytes = live_bytes - old_size + new_size;
    if (live_bytes > peak_bytes) peak_bytes = live_bytes;
    return next;
}

static int scene_wait_retraces(lua_State *vm)
{
    lua_Number count = luaL_checknumber(vm, 1);
    if (!(count >= 1 && count <= 1000) || count != (unsigned)count)
        return luaL_error(vm, "scene.wait_retraces requires an integer from 1 to 1000");
    wait_ticks = (unsigned)count;
    return lua_yield(vm, 0);
}

static void instruction_limit(lua_State *vm, lua_Debug *event)
{
    (void)event;
    luaL_error(vm, "Lua instruction limit exceeded before yielding");
}

static const char *run_probe(const unsigned char *bytes, size_t size,
                             double *result, unsigned *retraces)
{
    lua_State *vm, *coroutine;
    lu_byte header[LUAC_HEADERSIZE];
    int status;
    unsigned tick, resumes;

    luaU_header(header);
    if (size < sizeof header || memcmp(bytes, header, sizeof header) != 0)
        return "bytecode ABI mismatch";
    vm = lua_newstate(bounded_alloc, NULL);
    if (!vm) return "Lua state allocation failed";
    lua_newtable(vm);
    lua_pushcfunction(vm, scene_wait_retraces);
    lua_setfield(vm, -2, "wait_retraces");
    lua_setglobal(vm, "scene");
    coroutine = lua_newthread(vm);
    *retraces = 0;
    wait_ticks = 0;
    status = luaL_loadbuffer(coroutine, (const char *)bytes, size, "gc_probe.lua");
    if (status == LUA_OK) {
        lua_sethook(coroutine, instruction_limit, LUA_MASKCOUNT, 100000);
        status = lua_resume(coroutine, NULL, 0);
    }
    for (resumes = 0; status == LUA_YIELD && resumes < 100; resumes++) {
        if (wait_ticks == 0 || wait_ticks > 10000 - *retraces) {
            lua_close(vm);
            return "invalid or excessive coroutine wait";
        }
        for (tick = 0; tick < wait_ticks; tick++) VIDEO_WaitVSync();
        *retraces += wait_ticks;
        wait_ticks = 0;
        status = lua_resume(coroutine, NULL, 0);
    }
    if (status == LUA_YIELD) {
        lua_close(vm);
        return "too many coroutine resumes";
    }
    if (status != LUA_OK) {
        const char *error = lua_tostring(coroutine, -1);
        snprintf(error_text, sizeof error_text, "%s", error ? error : "unknown");
        lua_close(vm);
        return "bytecode execution failed";
    }
    if (!lua_isnumber(coroutine, -1)) {
        lua_close(vm);
        return "script did not return a number";
    }
    *result = lua_tonumber(coroutine, -1);
    lua_close(vm);
    return NULL;
}

int main(void)
{
    const char *failure;
    char line[128];
    double result = 0;
    unsigned retraces = 0;
#ifdef GC_PROBE_DISC
    unsigned chunk_size = 0;
    unsigned char *disc_chunk;
    int enabled;
#endif

    VIDEO_Init();
    mode = VIDEO_GetPreferredMode(NULL);
    framebuffer = MEM_K0_TO_K1(SYS_AllocateFramebuffer(mode));
    console_init(framebuffer, 20, 20, mode->fbWidth, mode->xfbHeight,
                 mode->fbWidth * VI_DISPLAY_PIX_SZ);
    VIDEO_Configure(mode);
    VIDEO_SetNextFramebuffer(framebuffer);
    VIDEO_SetBlack(FALSE);
    VIDEO_Flush();
    VIDEO_WaitVSync();

#ifdef GC_PROBE_DISC
    disc_chunk = load_disc_chunk(&chunk_size, &enabled);
    if (enabled == 0) {
        snprintf(line, sizeof line, "DISABLED: lua.enable absent; peak %u bytes", (unsigned)peak_bytes);
        report(COLOR_BLUE, line);
    }
    failure = disc_chunk ? run_probe(disc_chunk, chunk_size, &result, &retraces) :
                           "cannot read probe.luac from disc";
    free(disc_chunk);
#else
    failure = run_probe(chunk, sizeof chunk, &result, &retraces);
#endif
    if (failure) {
        snprintf(line, sizeof line, "FAIL: %s", failure);
        report(COLOR_RED, line);
    }
    snprintf(line, sizeof line, "OK: waited %u retraces; result %.6g; peak %u bytes",
             retraces, result, (unsigned)peak_bytes);
    report(COLOR_GREEN, line);
    return 0;
}
