/* Optional bytecode-only Lua scene VM. The flag API invokes the game's SCT dispatcher;
 * the retail interpreter keeps running. */
#include <ctype.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "port_host.h"
#include "lua.h"
#include "lauxlib.h"
#include "lundump.h"

int32_t scptDispatchCommand(uint32_t **cursor, int32_t single_command);

#define SCRIPT_FLAGS 0x80310B3Cu
#define SCRIPT_FLAG_COUNT (0xD58u * 8u)

static lua_State *state, *coroutine;
static size_t live_bytes, peak_bytes, byte_limit;
static uint32_t wake_frame, wake_script_tick, script_tick;
static int started, done, clock_initialized, lua_clock_script, per_scene, wait_clock;

#define WAIT_RETRACE 1
#define WAIT_SCRIPT 2

static void *bounded_alloc(void *user, void *ptr, size_t old_size, size_t new_size)
{
    void *next;
    (void)user;
    if (!ptr) old_size = 0; /* Lua passes an object type, not a size, for new allocations. */
    if (!new_size) {
        free(ptr);
        live_bytes -= old_size;
        return NULL;
    }
    if (new_size > old_size && new_size - old_size > byte_limit - live_bytes) return NULL;
    next = realloc(ptr, new_size);
    if (!next) return NULL;
    live_bytes = live_bytes - old_size + new_size;
    if (live_bytes > peak_bytes) peak_bytes = live_bytes;
    return next;
}

static uint32_t frame_count(lua_State *vm)
{
    lua_Number frames = luaL_checknumber(vm, 1);
    if (!(frames >= 0 && frames <= 65535) || frames != (uint32_t)frames)
        luaL_error(vm, "scene.wait requires an integer count from 0 to 65535");
    return (uint32_t)frames;
}

static int scene_wait(lua_State *vm)
{
    wake_script_tick = script_tick + frame_count(vm);
    wait_clock = WAIT_SCRIPT;
    return lua_yield(vm, 0);
}

static int scene_wait_retraces(lua_State *vm)
{
    wake_frame = port_frame + frame_count(vm);
    wait_clock = WAIT_RETRACE;
    return lua_yield(vm, 0);
}

static int scene_frame(lua_State *vm)
{
    lua_pushnumber(vm, (lua_Number)port_frame);
    return 1;
}

static int scene_script_tick(lua_State *vm)
{
    lua_pushnumber(vm, (lua_Number)script_tick);
    return 1;
}

static int scene_trace(lua_State *vm)
{
    port_log("Lua: %s", luaL_checkstring(vm, 1));
    return 0;
}

static uint32_t flag_index(lua_State *vm)
{
    lua_Number number = luaL_checknumber(vm, 1);
    if (!(number >= 0 && number < SCRIPT_FLAG_COUNT) || number != (uint32_t)number)
        luaL_error(vm, "scene flag index must be an integer from 0 to %u", SCRIPT_FLAG_COUNT - 1);
    return (uint32_t)number;
}

static int scene_flag_is_set(lua_State *vm)
{
    uint32_t index = flag_index(vm);
    const uint8_t *word = port_ram(SCRIPT_FLAGS + (index >> 5) * 4, 4);
    lua_pushboolean(vm, (be32(word) & (1u << (index & 31))) != 0);
    return 1;
}

static int scene_flag(lua_State *vm)
{
    uint32_t index = flag_index(vm);
    uint32_t words[4], cursor, bits;
    float literal = (float)index;
    luaL_checktype(vm, 2, LUA_TBOOLEAN);
    memcpy(&bits, &literal, sizeof bits);
    put_be32(&words[0], lua_toboolean(vm, 2) ? 17u : 18u);
    put_be32(&words[1], 0x04000000u);
    put_be32(&words[2], bits);
    put_be32(&words[3], 0x1Du);
    put_be32(&cursor, (uint32_t)(uintptr_t)words);
    scptDispatchCommand((uint32_t **)(void *)&cursor, 1);
    if (be32(&cursor) != (uint32_t)(uintptr_t)(words + 4))
        port_fatal("Lua: native flag command did not consume its four words");
    return 0;
}

static void instruction_limit(lua_State *vm, lua_Debug *event)
{
    (void)event;
    luaL_error(vm, "Lua instruction limit exceeded in one frame");
}

static void load_chunk(const char *path)
{
    FILE *file;
    long length;
    char *bytes;
    lu_byte header[LUAC_HEADERSIZE];
    int status;

    file = fopen(path, "rb");
    if (!file) port_fatal("Lua: cannot open %s", path);
    if (fseek(file, 0, SEEK_END) || (length = ftell(file)) < LUAC_HEADERSIZE || length > 0x200000 ||
        fseek(file, 0, SEEK_SET))
        port_fatal("Lua: invalid chunk size: %s", path);
    bytes = malloc((size_t)length);
    if (!bytes || fread(bytes, 1, (size_t)length, file) != (size_t)length)
        port_fatal("Lua: cannot read %s", path);
    fclose(file);
    luaU_header(header);
    if (memcmp(bytes, header, sizeof header) != 0)
        port_fatal("Lua: bytecode ABI does not match this PC build: %s", path);

    byte_limit = (size_t)port_setting_number("SOAL_LUA_BYTES", 256 * 1024);
    if (byte_limit < 32 * 1024 || byte_limit > 16 * 1024 * 1024)
        port_fatal("Lua: SOAL_LUA_BYTES must be from 32768 to 16777216");
    state = lua_newstate(bounded_alloc, NULL);
    if (!state) port_fatal("Lua: cannot create a VM within %u bytes", (unsigned)byte_limit);
    lua_newtable(state);
    lua_pushcfunction(state, scene_wait);
    lua_setfield(state, -2, "wait");
    lua_pushcfunction(state, scene_wait_retraces);
    lua_setfield(state, -2, "wait_retraces");
    lua_pushcfunction(state, scene_frame);
    lua_setfield(state, -2, "frame");
    lua_pushcfunction(state, scene_script_tick);
    lua_setfield(state, -2, "script_tick");
    lua_pushcfunction(state, scene_trace);
    lua_setfield(state, -2, "trace");
    lua_pushcfunction(state, scene_flag);
    lua_setfield(state, -2, "flag");
    lua_pushcfunction(state, scene_flag_is_set);
    lua_setfield(state, -2, "flag_is_set");
    lua_setglobal(state, "scene");

    status = luaL_loadbuffer(state, bytes, (size_t)length, path);
    free(bytes);
    if (status != LUA_OK) port_fatal("Lua: %s", lua_tostring(state, -1));
    coroutine = lua_newthread(state);
    luaL_ref(state, LUA_REGISTRYINDEX); /* hold the coroutine while the VM runs */
    lua_xmove(state, coroutine, 1); /* move the loaded function onto its stack */
    lua_sethook(coroutine, instruction_limit, LUA_MASKCOUNT, 100000);
    port_log("Lua: loaded bytecode %s", path);
}

static void select_clock(void)
{
    const char *mode, *directory;
    if (clock_initialized) return;
    clock_initialized = 1;
    directory = port_setting("SOAL_LUA_DIR", NULL);
    per_scene = directory && *directory;
    if (per_scene && port_setting("SOAL_LUA_CHUNK", NULL))
        port_fatal("Lua: SOAL_LUA_DIR and SOAL_LUA_CHUNK cannot be combined");
    mode = port_setting("SOAL_LUA_CLOCK", per_scene ? "script" : "retrace");
    if (strcmp(mode, "retrace") != 0 && strcmp(mode, "script") != 0)
        port_fatal("Lua: SOAL_LUA_CLOCK must be retrace or script");
    lua_clock_script = strcmp(mode, "script") == 0;
}

static void start_if_needed(void)
{
    const char *path;
    if (started || per_scene) return;
    path = port_setting("SOAL_LUA_CHUNK", NULL);
    started = 1;
    if (path) load_chunk(path);
}

static void reset_scene(void)
{
    if (state) lua_close(state);
    state = coroutine = NULL;
    live_bytes = peak_bytes = 0;
    script_tick = wake_script_tick = wake_frame = 0;
    wait_clock = 0;
    done = 0;
}

void port_lua_scene_unload(void)
{
    select_clock();
    if (per_scene) reset_scene();
}

void port_lua_scene_load(const char *script)
{
    const char *directory, *extension;
    char relative[256], host[512];
    uint32_t bytes;
    int is_directory, length;

    select_clock();
    if (!per_scene) return;
    reset_scene();
    if (!script) return;
    extension = strrchr(script, '.');
    if (!extension || tolower((unsigned char)extension[1]) != 's' ||
        tolower((unsigned char)extension[2]) != 'c' ||
        tolower((unsigned char)extension[3]) != 't' || extension[4] != '\0')
        return;
    length = snprintf(relative, sizeof relative, "%s%s", strchr(script, '/') || strchr(script, '\\') ?
                      "" : "field/", script);
    if (length < 0 || (size_t)length >= sizeof relative - 1)
        port_fatal("Lua: scene path is too long");
    memcpy(relative + length - 4, ".luac", 6);
    directory = port_setting("SOAL_LUA_DIR", NULL);
    if (!port_sys_find_file(directory, relative, host, sizeof host, &bytes, &is_directory) || is_directory)
        return;
    load_chunk(host);
}

static void resume_coroutine(void)
{
    int status;
    wait_clock = 0;
    status = lua_resume(coroutine, NULL, 0);
    if (status == LUA_YIELD) {
        if (wait_clock == 0) port_fatal("Lua: coroutine yielded without a scene wait");
        return;
    }
    if (status != LUA_OK) port_fatal("Lua: %s", lua_tostring(coroutine, -1));
    port_log("Lua: finished; peak allocation %u bytes", (unsigned)peak_bytes);
    done = 1;
    lua_close(state);
    state = coroutine = NULL;
}

void port_lua_frame(void)
{
    select_clock();
    if (!lua_clock_script) start_if_needed();
    if (!coroutine || done) return;
    if ((wait_clock == 0 && !lua_clock_script) ||
        (wait_clock == WAIT_RETRACE && port_frame >= wake_frame))
        resume_coroutine();
}

void port_lua_script_tick(void)
{
    script_tick++;
    select_clock();
    if (lua_clock_script) start_if_needed();
    if (!coroutine || done) return;
    if ((wait_clock == 0 && lua_clock_script) ||
        (wait_clock == WAIT_SCRIPT && script_tick >= wake_script_tick))
        resume_coroutine();
}
