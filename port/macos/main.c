/* macOS window, audio, and controller for the ahead-of-time compiled game module. */
#define SDL_MAIN_HANDLED
#include <SDL3/SDL.h>
#include <SDL3/SDL_main.h>
#include <execinfo.h>
#include <fcntl.h>
#include <limits.h>
#include <mach-o/dyld.h>
#include <mach-o/getsect.h>
#include <mach-o/ldsyms.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <wasmtime.h>

#include "gfx.h"
#include "live_settings.h"

#define WIDTH 640
#define HEIGHT 480
#define TITLE "Skies of Arcadia Legends"
#define FRAME_NS (1000000000ull * 1001 / 60000)

static SDL_Window *window;
static SDL_Renderer *renderer;
static SDL_Texture *picture;
static SDL_AudioStream *audio;
static SDL_Gamepad *gamepad;
static SDL_GLContext gl_context;
static bool gpu_ready, early_tests;
static Uint64 next_frame, sample_start, busy, last_frame;
static unsigned display_frames;

Gfx gfx;
GfxState gfx_state;
uint32_t port_frame;

double port_sys_seconds(void) { return (double)SDL_GetTicksNS() / 1.0e9; }

void port_sys_backtrace(void)
{
    void *frames[32];
    backtrace_symbols_fd(frames, backtrace(frames, 32), STDERR_FILENO);
}

int port_live_gl_start(void) { return gl_context != NULL; }
int port_live_gl_early_tests(void) { return early_tests; }

void port_live_size(int *width, int *height)
{
    SDL_GetWindowSizeInPixels(window, width, height);
}

void port_live_gl_swap(void)
{
    if (!SDL_GL_SwapWindow(window)) port_fatal("cannot swap the OpenGL window: %s", SDL_GetError());
    display_frames++;
}

static bool open_graphics(int width, int height)
{
    const char *backend = port_setting("SOAL_GFX", "gl");
    if (strcmp(backend, "soft") != 0) {
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_CORE);
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 4);
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, 1);
        window = SDL_CreateWindow(TITLE, width, height, SDL_WINDOW_OPENGL | SDL_WINDOW_HIGH_PIXEL_DENSITY);
        if (window) gl_context = SDL_GL_CreateContext(window);
        if (gl_context) {
            early_tests = SDL_GL_ExtensionSupported("GL_ARB_shader_image_load_store");
            SDL_GL_SetSwapInterval(0); /* Pace the retrace below. */
            gpu_ready = gfx_gl_start() != 0;
        }
        if (gpu_ready) return true;
        port_log("OpenGL unavailable, using the software rasterizer (%s)", SDL_GetError());
        if (gl_context) SDL_GL_DestroyContext(gl_context);
        if (window) SDL_DestroyWindow(window);
        gl_context = NULL;
        window = NULL;
    }
    if (!SDL_CreateWindowAndRenderer(TITLE, width, height, 0, &window, &renderer)) return false;
    picture = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_RGB24, SDL_TEXTUREACCESS_STREAMING, WIDTH, HEIGHT);
    if (!picture) return false;
    SDL_SetRenderLogicalPresentation(renderer, WIDTH, HEIGHT, SDL_LOGICAL_PRESENTATION_LETTERBOX);
    SDL_SetTextureScaleMode(picture, SDL_SCALEMODE_NEAREST);
    return true;
}

static bool open_window(int scale, int mute)
{
    int width, height;
    live_window_dimensions(scale, &width, &height);
    SDL_SetMainReady();
    if (!SDL_Init(SDL_INIT_VIDEO) || !open_graphics(width, height)) {
        fprintf(stderr, "[port] cannot open a window: %s\n", SDL_GetError());
        return false;
    }
    if (!mute && SDL_InitSubSystem(SDL_INIT_AUDIO)) {
        const SDL_AudioSpec spec = { .format = SDL_AUDIO_S16, .channels = 2, .freq = 32000 };
        audio = SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, NULL, NULL);
        if (audio) SDL_ResumeAudioStreamDevice(audio);
    }
    if (!mute && !audio) fprintf(stderr, "[port] cannot open sound: %s\n", SDL_GetError());
    SDL_InitSubSystem(SDL_INIT_GAMEPAD);
    sample_start = last_frame = next_frame = SDL_GetTicksNS();
    fprintf(stderr, "[port] macOS window open (%dx%d)\n", width, height);
    return true;
}

static int present(const uint8_t *rgb, bool fast)
{
    SDL_Event event;
    while (SDL_PollEvent(&event)) {
        if (event.type == SDL_EVENT_QUIT || event.type == SDL_EVENT_WINDOW_CLOSE_REQUESTED ||
            (event.type == SDL_EVENT_KEY_DOWN && event.key.scancode == SDL_SCANCODE_ESCAPE)) return 1;
        if (event.type == SDL_EVENT_GAMEPAD_ADDED && !gamepad) gamepad = SDL_OpenGamepad(event.gdevice.which);
        if (event.type == SDL_EVENT_GAMEPAD_REMOVED && gamepad &&
            SDL_GetGamepadID(gamepad) == event.gdevice.which) {
            SDL_CloseGamepad(gamepad);
            gamepad = NULL;
        }
    }
    if (fast) {
        sample_start = last_frame = next_frame = SDL_GetTicksNS();
        busy = 0;
        display_frames = 0;
        return 0;
    }
    if (!gpu_ready && (!SDL_UpdateTexture(picture, NULL, rgb, WIDTH * 3) ||
        !SDL_RenderClear(renderer) || !SDL_RenderTexture(renderer, picture, NULL, NULL) || !SDL_RenderPresent(renderer))) {
        fprintf(stderr, "[port] cannot present the frame: %s\n", SDL_GetError());
        return -1;
    }
    next_frame += FRAME_NS;
    Uint64 now = SDL_GetTicksNS();
    busy += now - last_frame;
    if (now < next_frame) SDL_DelayPrecise(next_frame - now);
    else if (now - next_frame > 250000000ull) next_frame = now;
    last_frame = SDL_GetTicksNS();
    if (++port_frame % 180 == 0) {
        if (port_trace("time")) {
            double seconds = (double)(last_frame - sample_start) / 1.0e9;
            port_log("macOS frame %u: %.1f retraces/s, %.2f ms of work per retrace, %u GL presents in %.1f s",
                     port_frame, 180.0 / seconds, (double)busy / 180000000.0, display_frames, seconds);
        }
        sample_start = last_frame;
        display_frames = 0;
        busy = 0;
    }
    return 0;
}

static int8_t stick(SDL_GamepadAxis axis, bool reverse)
{
    int value = SDL_GetGamepadAxis(gamepad, axis);
    if (value > -4096 && value < 4096) return 0;
    return (int8_t)((reverse ? -value : value) * 100 / 32768);
}

static uint8_t trigger(SDL_GamepadAxis axis)
{
    int value = SDL_GetGamepadAxis(gamepad, axis);
    return value > 0 ? (uint8_t)(value * 255 / 32767) : 0;
}

static int keyboard_code(const char *name)
{
    return SDL_GetScancodeFromName(strcmp(name, "Enter") == 0 ? "Return" : name);
}

static int key_held(int code, const void *state)
{
    return ((const bool *)state)[code];
}

static void read_pad(PortPad *pad)
{
    static const struct { SDL_GamepadButton button; GamepadInput input; } buttons[] = {
        {SDL_GAMEPAD_BUTTON_SOUTH,GP_SOUTH}, {SDL_GAMEPAD_BUTTON_EAST,GP_EAST}, {SDL_GAMEPAD_BUTTON_WEST,GP_WEST},
        {SDL_GAMEPAD_BUTTON_NORTH,GP_NORTH}, {SDL_GAMEPAD_BUTTON_START,GP_START}, {SDL_GAMEPAD_BUTTON_BACK,GP_BACK},
        {SDL_GAMEPAD_BUTTON_LEFT_SHOULDER,GP_LB}, {SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER,GP_RB},
        {SDL_GAMEPAD_BUTTON_LEFT_STICK,GP_LS}, {SDL_GAMEPAD_BUTTON_RIGHT_STICK,GP_RS},
        {SDL_GAMEPAD_BUTTON_DPAD_LEFT,GP_LEFT}, {SDL_GAMEPAD_BUTTON_DPAD_RIGHT,GP_RIGHT},
        {SDL_GAMEPAD_BUTTON_DPAD_DOWN,GP_DOWN}, {SDL_GAMEPAD_BUTTON_DPAD_UP,GP_UP}
    };
    memset(pad, 0, sizeof *pad);
    if (SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS) {
        live_read_keyboard(pad, keyboard_code, key_held, SDL_GetKeyboardState(NULL));
    }
    if (!gamepad) return;
    PhysicalGamepad g = {0};
    for (size_t i = 0; i < SDL_arraysize(buttons); ++i) {
        g.input[buttons[i].input] = SDL_GetGamepadButton(gamepad, buttons[i].button) ? 255 : 0;
    }
    g.input[GP_LT] = trigger(SDL_GAMEPAD_AXIS_LEFT_TRIGGER);
    g.input[GP_RT] = trigger(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER);
    g.lx = stick(SDL_GAMEPAD_AXIS_LEFTX, false);
    g.ly = stick(SDL_GAMEPAD_AXIS_LEFTY, true);
    g.rx = stick(SDL_GAMEPAD_AXIS_RIGHTX, false);
    g.ry = stick(SDL_GAMEPAD_AXIS_RIGHTY, true);
    live_apply_gamepad(pad, &g);
}

static void *guest_memory(wasmtime_caller_t *caller, uint32_t offset, size_t length)
{
    wasmtime_extern_t item;
    if (!wasmtime_caller_export_get(caller, "memory", 6, &item) || item.kind != WASMTIME_EXTERN_MEMORY) return NULL;
    wasmtime_context_t *context = wasmtime_caller_context(caller);
    size_t size = wasmtime_memory_data_size(context, &item.of.memory);
    void *data = NULL;
    if (offset <= size && length <= size - offset) data = wasmtime_memory_data(context, &item.of.memory) + offset;
    wasmtime_extern_delete(&item);
    return data;
}

static void update_gl_state(wasmtime_caller_t *caller, GfxGlState *input)
{
    GfxTexture textures[8] = {0};
    memcpy(&gfx_state, input->state, sizeof input->state);
    memcpy(gfx.tev_register, input->tev_register, sizeof input->tev_register);
    memcpy(gfx.tev_konst, input->tev_konst, sizeof input->tev_konst);
    memcpy(&gfx.xf_register[0x1A], input->viewport, sizeof input->viewport);
    gfx.texture_epoch = gfx_state.epoch;
    for (unsigned i = 0; i < 8; i++) {
        const GfxGlTexture *in = &input->texture[i];
        GfxTexture *texture = &textures[i];
        if (in->pixels) {
            if (in->width > 1024 || in->height > 1024) port_fatal("invalid GX texture size");
            texture->pixels = guest_memory(caller, in->pixels, (size_t)in->width * in->height * 4);
            if (!texture->pixels) port_fatal("invalid GX texture address");
            texture->width = in->width;
            texture->height = in->height;
            texture->version = in->version;
            texture->gl_name = in->name;
            texture->gl_version = in->gpu_version;
            for (unsigned j = 0; j < i; j++) {
                if (input->texture[j].pixels == in->pixels) {
                    texture = gfx_state.map[j].texture;
                    break;
                }
            }
        } else {
            texture = NULL;
        }
        gfx_state.map[i] = (GfxBinding){texture, in->wrap_s, in->wrap_t, in->linear};
    }
    gfx_gl_apply();
    for (unsigned i = 0; i < 8; i++) {
        GfxTexture *texture = gfx_state.map[i].texture;
        if (texture) {
            input->texture[i].name = texture->gl_name;
            input->texture[i].gpu_version = texture->gl_version;
        }
        gfx_state.map[i].texture = NULL;
    }
}

static void read_gl_pixels(const GfxGlRect *rect, uint32_t *color, uint32_t *depth)
{
    int left = SDL_max(0, rect->left), top = SDL_max(0, rect->top);
    int right = SDL_min(EFB_WIDTH, rect->left + rect->width);
    int bottom = SDL_min(EFB_HEIGHT, rect->top + rect->height);
    if (right <= left || bottom <= top) return;
    gfx_gl_read(left, top, right - left, bottom - top, depth != NULL);
    size_t bytes = (size_t)(right - left) * sizeof *color;
    for (int y = top; y < bottom; y++) {
        size_t index = (size_t)y * EFB_WIDTH + (size_t)left;
        memcpy(color + index, gfx.color + index, bytes);
        if (depth) memcpy(depth + index, gfx.depth + index, bytes);
    }
}

enum Import { OPEN, FRAME, SOUND, PAD, RUMBLE, SET_TITLE, GL_START, GL_STATE, GL_DRAW, GL_CLEAR, GL_READ, GL_PRESENT };

static wasm_trap_t *host_call(void *data, wasmtime_caller_t *caller, const wasmtime_val_t *args,
                              size_t nargs, wasmtime_val_t *results, size_t nresults)
{
    (void)nresults;
    uint32_t first = nargs ? (uint32_t)args[0].of.i32 : 0;
    uint32_t second = nargs > 1 ? (uint32_t)args[1].of.i32 : 0;
    switch (*(const enum Import *)data) {
    case OPEN:
        results[0] = (wasmtime_val_t){.kind = WASMTIME_I32, .of.i32 = open_window(args[0].of.i32, args[1].of.i32)};
        break;
    case FRAME: {
        bool fast = second != 0;
        const uint8_t *rgb = gpu_ready || fast ? NULL : guest_memory(caller, first, WIDTH * HEIGHT * 3);
        int status = gpu_ready || fast || rgb ? present(rgb, fast) : -1;
        results[0] = (wasmtime_val_t){.kind = WASMTIME_I32, .of.i32 = status};
        break;
    }
    case SOUND: {
        uint32_t frames = (uint32_t)args[1].of.i32;
        size_t bytes = (size_t)frames * 2 * sizeof(int16_t);
        if (audio && frames <= 32000 && SDL_GetAudioStreamQueued(audio) < 51200) {
            const void *samples = guest_memory(caller, first, bytes);
            if (samples) SDL_PutAudioStreamData(audio, samples, (int)bytes);
        }
        break;
    }
    case PAD: {
        void *buffer = guest_memory(caller, first, sizeof(PortPad));
        PortPad pad;
        read_pad(&pad);
        if (buffer) memcpy(buffer, &pad, sizeof pad);
        break;
    }
    case RUMBLE:
        if (gamepad) SDL_RumbleGamepad(gamepad, first ? UINT16_MAX : 0, first ? UINT16_MAX : 0, first ? 1000 : 0);
        break;
    case SET_TITLE: {
        char title[160];
        uint32_t length = (uint32_t)args[1].of.i32;
        const char *note = length ? guest_memory(caller, first, length) : NULL;
        if (note) {
            int limit = (int)SDL_min(length, sizeof title - sizeof(TITLE " - "));
            snprintf(title, sizeof title, TITLE " - %.*s", limit, note);
        } else {
            snprintf(title, sizeof title, TITLE);
        }
        SDL_SetWindowTitle(window, title);
        break;
    }
    case GL_START:
        results[0] = (wasmtime_val_t){.kind = WASMTIME_I32, .of.i32 = gpu_ready};
        break;
    case GL_STATE: {
        GfxGlState *state = guest_memory(caller, first, sizeof *state);
        if (!state) port_fatal("invalid GX state address");
        update_gl_state(caller, state);
        break;
    }
    case GL_DRAW: {
        const GfxVertex *vertices = guest_memory(caller, first, (size_t)second * sizeof(GfxVertex));
        if (!vertices || second > INT_MAX) port_fatal("invalid GX vertex batch");
        gfx_gl_submit(vertices, second);
        break;
    }
    case GL_CLEAR:
    case GL_READ:
    case GL_PRESENT: {
        const GfxGlRect *rect = guest_memory(caller, first, sizeof *rect);
        if (!rect) port_fatal("invalid GX copy rectangle");
        enum Import command = *(const enum Import *)data;
        if (command == GL_CLEAR) {
            const void *bp = guest_memory(caller, second, sizeof gfx.bp);
            if (!bp) port_fatal("invalid GX register address");
            memcpy(gfx.bp, bp, sizeof gfx.bp);
            gfx_gl_clear(rect->left, rect->top, rect->width, rect->height);
        } else if (command == GL_READ) {
            uint32_t *color = guest_memory(caller, second, sizeof gfx.color);
            uint32_t address = (uint32_t)args[2].of.i32;
            uint32_t *depth = address ? guest_memory(caller, address, sizeof gfx.depth) : NULL;
            if (!color || (address && !depth)) port_fatal("invalid GX readback address");
            read_gl_pixels(rect, color, depth);
        } else {
            gfx_gl_present(rect->left, rect->top, rect->width, rect->height);
        }
        break;
    }
    }
    return NULL;
}

static int report_error(wasmtime_error_t *error, wasm_trap_t *trap)
{
    wasm_name_t message;
    if (error) {
        int status;
        if (wasmtime_error_exit_status(error, &status)) {
            wasmtime_error_delete(error);
            return status;
        }
        wasmtime_error_message(error, &message);
        wasmtime_error_delete(error);
    } else {
        wasm_trap_message(trap, &message);
        wasm_trap_delete(trap);
    }
    fprintf(stderr, "[port] %.*s\n", (int)message.size, message.data);
    wasm_name_delete(&message);
    return 1;
}

static void require(wasmtime_error_t *error)
{
    if (error) exit(report_error(error, NULL));
}

static void define_imports(wasmtime_linker_t *linker)
{
    static struct {
        const char *name;
        enum Import id;
        size_t nargs, nresults;
    } imports[] = {
        { "open", OPEN, 2, 1 }, { "frame", FRAME, 2, 1 }, { "sound", SOUND, 2, 0 },
        { "pad", PAD, 1, 0 }, { "rumble", RUMBLE, 1, 0 }, { "title", SET_TITLE, 2, 0 },
        { "gl_start", GL_START, 0, 1 }, { "gl_state", GL_STATE, 1, 0 }, { "gl_draw", GL_DRAW, 2, 0 },
        { "gl_clear", GL_CLEAR, 2, 0 }, { "gl_read", GL_READ, 3, 0 }, { "gl_present", GL_PRESENT, 1, 0 },
    };
    for (size_t i = 0; i < SDL_arraysize(imports); i++) {
        wasm_valtype_t *args[3];
        for (size_t index = 0; index < imports[i].nargs; index++) args[index] = wasm_valtype_new_i32();
        wasm_valtype_t *results[] = { imports[i].nresults ? wasm_valtype_new_i32() : NULL };
        wasm_valtype_vec_t parameters, returns;
        wasm_valtype_vec_new(&parameters, imports[i].nargs, args);
        wasm_valtype_vec_new(&returns, imports[i].nresults, results);
        wasm_functype_t *type = wasm_functype_new(&parameters, &returns);
        wasmtime_error_t *error = wasmtime_linker_define_func(linker, "soal", 4, imports[i].name,
            strlen(imports[i].name), type, host_call, &imports[i].id, NULL);
        wasm_functype_delete(type);
        require(error);
    }
}

static void find_game_directory(void)
{
    const char *dol = getenv("SOAL_DOL");
    if (!dol) dol = "orig/GEAE8P/sys/main.dol";
    if (access(dol, R_OK) == 0) return;

    char path[PATH_MAX];
    uint32_t size = sizeof path;
    if (_NSGetExecutablePath(path, &size) != 0) return;
    // Finder starts the bundle outside the checkout. Both build outputs live under its root.
    char *slash;
    while ((slash = strrchr(path, '/')) && slash != path) {
        *slash = '\0';
        int directory = open(path, O_RDONLY | O_DIRECTORY);
        if (directory < 0) continue;
        bool found = faccessat(directory, dol, R_OK, 0) == 0 && fchdir(directory) == 0;
        close(directory);
        if (found) return;
    }
}

int main(void)
{
    find_game_directory();
    // Only load the AOT image embedded at link time by the build.
    unsigned long image_size;
    const uint8_t *image = getsectiondata(&_mh_execute_header, "__DATA_CONST", "__soal_guest", &image_size);
    wasm_config_t *config = wasm_config_new();
    wasmtime_config_wasm_exceptions_set(config, true);
    wasm_engine_t *engine = wasm_engine_new_with_config(config);
    wasmtime_module_t *module;
    require(wasmtime_module_deserialize(engine, image, image_size, &module));
    wasmtime_store_t *store = wasmtime_store_new(engine, NULL, NULL);
    wasmtime_context_t *context = wasmtime_store_context(store);
    wasi_config_t *wasi = wasi_config_new();
    wasi_config_inherit_env(wasi);
    wasi_config_inherit_stdout(wasi);
    wasi_config_inherit_stderr(wasi);
    if (!wasi_config_preopen_dir(wasi, ".", ".", true)) {
        fprintf(stderr, "[port] cannot open the current directory\n");
        return 1;
    }
    require(wasmtime_context_set_wasi(context, wasi));

    wasmtime_linker_t *linker = wasmtime_linker_new(engine);
    require(wasmtime_linker_define_wasi(linker));
    define_imports(linker);
    wasmtime_instance_t instance;
    wasm_trap_t *trap = NULL;
    wasmtime_error_t *error = wasmtime_linker_instantiate(linker, context, module, &instance, &trap);
    if (error || trap) return report_error(error, trap);
    wasmtime_extern_t entry;
    if (!wasmtime_instance_export_get(context, &instance, "_start", 6, &entry) || entry.kind != WASMTIME_EXTERN_FUNC) {
        fprintf(stderr, "[port] the embedded program has no entry point\n");
        return 1;
    }
    error = wasmtime_func_call(context, &entry.of.func, NULL, 0, NULL, 0, &trap);
    int status = error || trap ? report_error(error, trap) : 0;
    wasmtime_extern_delete(&entry);
    wasmtime_linker_delete(linker);
    wasmtime_store_delete(store);
    wasmtime_module_delete(module);
    wasm_engine_delete(engine);
    if (gamepad) SDL_CloseGamepad(gamepad);
    if (audio) SDL_DestroyAudioStream(audio);
    if (gl_context) SDL_GL_DestroyContext(gl_context);
    SDL_Quit();
    return status;
}
