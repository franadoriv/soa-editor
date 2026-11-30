/* The port run live: a window with the picture, the sound on the speakers and a controller, in real
 * time. Host code (docs/port.md, "Running live").
 *
 * This file is the Windows form, on the system's own interfaces (a window with GDI, waveOut, the
 * keyboard and XInput), so that the program needs nothing beside itself. On macOS these functions
 * call the native SDL frontend. Linux uses the headless implementation.
 *
 * SOAL_WINDOW=1 or 0 asks for the window or forbids it; unset, a run that is not scripted (no
 * SOAL_FRAMES, SOAL_DUMP, SOAL_VIDEO or SOAL_WAV) gets one. SOAL_SCALE is the window's size in
 * multiples of 640x480 (default 2); SOAL_MUTE=1 keeps the speakers silent.
 *
 * Keys: Enter is START; Z, X, A, S are A, B, X, Y; C is Z; Q and W are L and R; the arrows are the
 * control pad; T, F, G, H the main stick; I, J, K, L the C stick; Escape leaves. An XInput controller
 * maps as it is laid out: its sticks, pad and face buttons, Start, the triggers as L and R, the right
 * shoulder as Z. The controller is the first of the system's four that answers, whichever slot it
 * has, and one plugged in later is found within a second. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "port_host.h"

#ifdef _WIN32
#include "live_settings.h"
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <mmsystem.h>
#include <xinput.h>

#define WIDTH 640
#define HEIGHT 480
#define TITLE "Skies of Arcadia Legends (PC port)"
#define SOUND_BUFFERS 16
#define SOUND_FRAMES 800 /* 25 ms each at 32 kHz */

static int live = -1, with_gl;
static HWND window;
static HDC window_dc;
static int window_width, window_height;
static LARGE_INTEGER frequency, due, last_end;
static HWAVEOUT wave;
static WAVEHDR headers[SOUND_BUFFERS];
static int16_t sound[SOUND_BUFFERS][SOUND_FRAMES * 2];
static int filling = -1, filled;
static unsigned sound_written, sound_failed, sound_dropped;

static LRESULT CALLBACK on_message(HWND handle, UINT message, WPARAM wparam, LPARAM lparam)
{
    if (message == WM_CLOSE || (message == WM_KEYDOWN && wparam == VK_ESCAPE)) {
        port_log("the window was closed at frame %u", port_frame);
        exit(0);
    }
    return DefWindowProcA(handle, message, wparam, lparam);
}

static void open_sound(void)
{
    WAVEFORMATEX format;
    int i;

    memset(&format, 0, sizeof format);
    format.wFormatTag = WAVE_FORMAT_PCM;
    format.nChannels = 2;
    format.nSamplesPerSec = 32000;
    format.wBitsPerSample = 16;
    format.nBlockAlign = 4;
    format.nAvgBytesPerSec = 32000 * 4;
    if (waveOutOpen(&wave, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) != MMSYSERR_NOERROR) {
        port_log("no sound output: the run goes on without sound");
        wave = NULL;
        return;
    }
    /* Muted, the sound still goes all the way to the device, at no volume: the same path, silent. */
    if (port_setting_number("SOAL_MUTE", 0)) waveOutSetVolume(wave, 0);
    else waveOutSetVolume(wave, 0xFFFFFFFF);
    for (i = 0; i < SOUND_BUFFERS; i++) {
        headers[i].lpData = (char *)sound[i];
        headers[i].dwBufferLength = sizeof sound[i];
        headers[i].dwFlags = 0;
    }
}

int port_live_open(void)
{
    WNDCLASSA class;
    RECT box;
    long wanted;

    if (live >= 0) return live;
    live = 0;
    wanted = port_setting_number("SOAL_WINDOW", -1);
    if (wanted < 0) {
        wanted = !getenv("SOAL_FRAMES") && !getenv("SOAL_DUMP") && !getenv("SOAL_VIDEO") && !getenv("SOAL_WAV");
    }
    if (!wanted) return 0;
    live_window_dimensions((int)port_setting_number("SOAL_SCALE", 2), &window_width, &window_height);
    memset(&class, 0, sizeof class);
    class.lpfnWndProc = on_message;
    class.hInstance = GetModuleHandleA(NULL);
    class.hCursor = LoadCursorA(NULL, IDC_ARROW);
    class.lpszClassName = "soal-port";
    RegisterClassA(&class);
    box.left = box.top = 0, box.right = window_width, box.bottom = window_height;
    AdjustWindowRect(&box, WS_OVERLAPPEDWINDOW & ~(WS_THICKFRAME | WS_MAXIMIZEBOX), FALSE);
    window = CreateWindowExA(0, class.lpszClassName, TITLE,
                             WS_OVERLAPPEDWINDOW & ~(WS_THICKFRAME | WS_MAXIMIZEBOX), CW_USEDEFAULT, CW_USEDEFAULT,
                             box.right - box.left, box.bottom - box.top, NULL, NULL, class.hInstance, NULL);
    if (!window) {
        port_log("cannot open a window (error %lu): the run goes on without one", GetLastError());
        return 0;
    }
    ShowWindow(window, SW_SHOWNORMAL);
    window_dc = GetDC(window);
    timeBeginPeriod(1); /* so that Sleep waits a millisecond when asked to */
    QueryPerformanceFrequency(&frequency);
    QueryPerformanceCounter(&due);
    open_sound();
    live = 1;
    port_log("running live in a %dx%d window", window_width, window_height);
    return 1;
}

/* Called once per retrace with the last finished frame (640x480, R G B bytes, top row first): shows
 * it, lets the window answer the system, and waits until a 59.94th of a second has passed since the
 * last call, so that the game runs at the console's speed. */
void port_live_frame(const uint8_t *rgb)
{
    static uint8_t pixels[WIDTH * HEIGHT * 4];
    static BITMAPINFO info;
    LARGE_INTEGER now;
    MSG message;
    int i;

    if (!port_live_open()) return;
    if (port_fast) { /* the boot before SOAL_SCENE's scene: no picture, no waiting */
        while (PeekMessageA(&message, NULL, 0, 0, PM_REMOVE)) {
            TranslateMessage(&message);
            DispatchMessageA(&message);
        }
        QueryPerformanceCounter(&due);
        return;
    }
    if (!with_gl) { /* the software rasterizer's frame; the graphics card shows its own (gfx_gl.c) */
        for (i = 0; i < WIDTH * HEIGHT; i++) { /* the system's bitmaps are blue, green, red */
            pixels[4 * i] = rgb[3 * i + 2], pixels[4 * i + 1] = rgb[3 * i + 1], pixels[4 * i + 2] = rgb[3 * i];
        }
        info.bmiHeader.biSize = sizeof info.bmiHeader;
        info.bmiHeader.biWidth = WIDTH;
        info.bmiHeader.biHeight = -HEIGHT; /* top row first */
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        int w, h;
        live_content_size(window_width, window_height, &w, &h);
        if (w != window_width || h != window_height) PatBlt(window_dc, 0, 0, window_width, window_height, BLACKNESS);
        StretchDIBits(window_dc, (window_width - w) / 2, (window_height - h) / 2, w, h, 0, 0, WIDTH, HEIGHT, pixels, &info,
                      DIB_RGB_COLORS, SRCCOPY);
    }
    while (PeekMessageA(&message, NULL, 0, 0, PM_REMOVE)) {
        TranslateMessage(&message);
        DispatchMessageA(&message);
    }
    due.QuadPart += frequency.QuadPart * 1001 / 60000;
    QueryPerformanceCounter(&now);
    if (port_trace("time")) { /* how long the game and the drawing took, without the waiting */
        static double total, longest;
        static unsigned count, late;
        double busy = last_end.QuadPart ? (double)(now.QuadPart - last_end.QuadPart) / (double)frequency.QuadPart : 0.0;
        total += busy, count++;
        if (busy > longest) longest = busy;
        if (now.QuadPart > due.QuadPart) late++;
        if (count == 600) {
            port_log("live: frame %u, last 600 retraces: %.2f ms of work each on average, %.1f ms the longest, %u late; "
                     "sound so far: %u buffers to the device, %u refused, %u frames dropped", port_frame,
                     total / 600.0 * 1000.0, longest * 1000.0, late, sound_written, sound_failed, sound_dropped);
            total = longest = 0.0, count = late = 0;
        }
    }
    if (now.QuadPart > due.QuadPart + frequency.QuadPart / 4) {
        due = now; /* far behind (a slow frame, a dragged window): do not try to catch up */
    } else {
        while (now.QuadPart < due.QuadPart) {
            LONGLONG left = (due.QuadPart - now.QuadPart) * 1000 / frequency.QuadPart;
            Sleep(left > 1 ? (DWORD)(left - 1) : 0);
            QueryPerformanceCounter(&now);
        }
    }
    if (port_trace("time")) QueryPerformanceCounter(&last_end);
}

/* Sound as it leaves the mixer: 32 kHz stereo frames, left then right. Buffers of 25 ms are handed
 * to the system as they fill; when all are still playing, the sound that does not fit is dropped. */
void port_live_sound(const int16_t *frames, unsigned count)
{
    unsigned i;

    if (!port_live_open() || !wave || port_fast) return;
    for (i = 0; i < count; i++) {
        if (filling < 0) {
            int k;
            for (k = 0; k < SOUND_BUFFERS; k++) {
                if (!(headers[k].dwFlags & WHDR_PREPARED) || (headers[k].dwFlags & WHDR_DONE)) break;
            }
            if (k == SOUND_BUFFERS) {
                sound_dropped += count - i;
                return;
            }
            if (headers[k].dwFlags & WHDR_PREPARED) waveOutUnprepareHeader(wave, &headers[k], sizeof headers[k]);
            filling = k, filled = 0;
        }
        sound[filling][2 * filled] = frames[2 * i];
        sound[filling][2 * filled + 1] = frames[2 * i + 1];
        if (++filled == SOUND_FRAMES) {
            headers[filling].dwFlags = 0;
            if (waveOutPrepareHeader(wave, &headers[filling], sizeof headers[filling]) != MMSYSERR_NOERROR ||
                waveOutWrite(wave, &headers[filling], sizeof headers[filling]) != MMSYSERR_NOERROR) {
                sound_failed++;
            }
            sound_written++;
            filling = -1;
        }
    }
}

/* An OpenGL context on the window, for gfx_gl.c: the only part of that renderer that is system code. */
int port_live_gl_start(void)
{
    PIXELFORMATDESCRIPTOR format;
    HGLRC context;
    BOOL (WINAPI *swap_interval)(int);

    if (!port_live_open()) return 0;
    memset(&format, 0, sizeof format);
    format.nSize = sizeof format;
    format.nVersion = 1;
    format.dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
    format.iPixelType = PFD_TYPE_RGBA;
    format.cColorBits = 32;
    if (!SetPixelFormat(window_dc, ChoosePixelFormat(window_dc, &format), &format)) return 0;
    context = wglCreateContext(window_dc);
    if (!context || !wglMakeCurrent(window_dc, context)) return 0;
    swap_interval = (BOOL (WINAPI *)(int))wglGetProcAddress("wglSwapIntervalEXT");
    if (swap_interval) swap_interval(0); /* port_live_frame keeps the time, not the display */
    with_gl = 1;
    return 1;
}

void *port_live_gl_function(const char *name)
{
    void *function = (void *)wglGetProcAddress(name);
    return function ? function : (void *)GetProcAddress(GetModuleHandleA("opengl32.dll"), name);
}

void port_live_gl_swap(void)
{
    SwapBuffers(window_dc);
}

void port_live_size(int *width, int *height)
{
    *width = window_width, *height = window_height;
}

static int keyboard_code(const char *name)
{
    static const struct { const char *name; int code; } keys[] = {
        {"Enter", VK_RETURN}, {"Space", VK_SPACE}, {"Tab", VK_TAB}, {"Backspace", VK_BACK},
        {"Up", VK_UP}, {"Down", VK_DOWN}, {"Left", VK_LEFT}, {"Right", VK_RIGHT},
        {"Insert", VK_INSERT}, {"Delete", VK_DELETE}, {"Home", VK_HOME}, {"End", VK_END},
        {"PageUp", VK_PRIOR}, {"PageDown", VK_NEXT}, {"Left Shift", VK_LSHIFT}, {"Right Shift", VK_RSHIFT},
        {"Left Ctrl", VK_LCONTROL}, {"Right Ctrl", VK_RCONTROL}
    };
    if (name[0] && !name[1] && ((name[0] >= 'A' && name[0] <= 'Z') || (name[0] >= '0' && name[0] <= '9')))
        return name[0];
    if (name[0] == 'F' && name[1] >= '1' && name[1] <= '9') {
        char *end;
        long n = strtol(name + 1, &end, 10);
        if (!*end && n <= 12) return VK_F1 + (int)n - 1;
    }
    for (size_t i = 0; i < sizeof keys / sizeof keys[0]; ++i) {
        if (strcmp(name, keys[i].name) == 0) return keys[i].code;
    }
    return 0;
}

static int key_held(int code, const void *state)
{
    (void)state;
    return (GetAsyncKeyState(code) & 0x8000) != 0;
}

static int8_t axis(int value)
{
    /* The console's sticks reach about 100 of 127; a dead zone keeps a resting stick at zero. */
    int scaled = value * 100 / 32767;
    return (int8_t)(scaled > -15 && scaled < 15 ? 0 : scaled);
}

/* A note after the window's title (the scene selector's number, debug.c), or none; nothing without
 * a window. */
void port_live_title(const char *note)
{
    char text[160];

    if (!window) return;
    if (note && *note) {
        snprintf(text, sizeof text, "%s - %s", TITLE, note);
        SetWindowTextA(window, text);
    } else {
        SetWindowTextA(window, TITLE);
    }
}

/* The XInput controller: the first of the four slots that answers. Asking an empty slot is slow, so
 * while there is none the slots are asked again only once in sixty calls (a second of frames). */
static int controller_slot = -1;

static int controller(XINPUT_STATE *state)
{
    static unsigned wait;
    DWORD slot;

    if (controller_slot >= 0) {
        if (XInputGetState((DWORD)controller_slot, state) == ERROR_SUCCESS) return 1;
        port_log("the controller in XInput slot %d left", controller_slot);
        controller_slot = -1;
        wait = 0;
    }
    if (wait) {
        wait--;
        return 0;
    }
    wait = 60;
    for (slot = 0; slot < XUSER_MAX_COUNT; slot++) {
        if (XInputGetState(slot, state) == ERROR_SUCCESS) {
            controller_slot = (int)slot;
            port_log("a controller answers in XInput slot %d", controller_slot);
            return 1;
        }
    }
    return 0;
}

/* The controller in port 1, in the console's terms: the button bits of PADStatus, the two sticks and
 * the two triggers. The keyboard counts only while the window is in front. */
void port_live_pad(PortPad *pad)
{
    XINPUT_STATE state;

    memset(pad, 0, sizeof *pad);
    if (!port_live_open()) return;
    if (GetForegroundWindow() == window) {
        live_read_keyboard(pad, keyboard_code, key_held, NULL);
    }
    if (controller(&state)) {
        const XINPUT_GAMEPAD *g = &state.Gamepad;
        static const struct { WORD bit; GamepadInput input; } buttons[] = {
            {XINPUT_GAMEPAD_A,GP_SOUTH}, {XINPUT_GAMEPAD_B,GP_EAST}, {XINPUT_GAMEPAD_X,GP_WEST}, {XINPUT_GAMEPAD_Y,GP_NORTH},
            {XINPUT_GAMEPAD_START,GP_START}, {XINPUT_GAMEPAD_BACK,GP_BACK},
            {XINPUT_GAMEPAD_LEFT_SHOULDER,GP_LB}, {XINPUT_GAMEPAD_RIGHT_SHOULDER,GP_RB},
            {XINPUT_GAMEPAD_LEFT_THUMB,GP_LS}, {XINPUT_GAMEPAD_RIGHT_THUMB,GP_RS},
            {XINPUT_GAMEPAD_DPAD_LEFT,GP_LEFT}, {XINPUT_GAMEPAD_DPAD_RIGHT,GP_RIGHT},
            {XINPUT_GAMEPAD_DPAD_DOWN,GP_DOWN}, {XINPUT_GAMEPAD_DPAD_UP,GP_UP}
        };
        PhysicalGamepad physical = {0};
        for (size_t i = 0; i < sizeof buttons / sizeof buttons[0]; i++)
            physical.input[buttons[i].input] = (g->wButtons & buttons[i].bit) ? 255 : 0;
        physical.input[GP_LT] = g->bLeftTrigger;
        physical.input[GP_RT] = g->bRightTrigger;
        physical.lx = axis(g->sThumbLX);
        physical.ly = axis(g->sThumbLY);
        physical.rx = axis(g->sThumbRX);
        physical.ry = axis(g->sThumbRY);
        live_apply_gamepad(pad, &physical);
    }
}

/* The motor of the XInput controller, if there is one; nothing in a headless run. */
void port_live_rumble(int on)
{
    static int state;
    XINPUT_VIBRATION vibration;

    if (on == state || !port_live_open()) return;
    state = on;
    if (controller_slot < 0) return;
    vibration.wLeftMotorSpeed = vibration.wRightMotorSpeed = (WORD)(on ? 0xFFFF : 0);
    XInputSetState((DWORD)controller_slot, &vibration);
}

#elif defined(__wasi__)

#define HOST_IMPORT(name) __attribute__((import_module("soal"), import_name(#name)))
HOST_IMPORT(open) int macos_open(int scale, int mute);
HOST_IMPORT(frame) int macos_frame(const uint8_t *rgb, int fast);
HOST_IMPORT(sound) void macos_sound(const int16_t *frames, unsigned count);
HOST_IMPORT(pad) void macos_pad(PortPad *pad);
HOST_IMPORT(rumble) void macos_rumble(int on);
HOST_IMPORT(title) void macos_title(const char *note, unsigned length);

int port_live_open(void)
{
    static int live = -1;
    if (live >= 0) return live;
    long wanted = port_setting_number("SOAL_WINDOW", -1);
    if (wanted < 0) {
        wanted = !getenv("SOAL_FRAMES") && !getenv("SOAL_DUMP") && !getenv("SOAL_VIDEO") && !getenv("SOAL_WAV");
    }
    live = 0;
    if (wanted) {
        live = macos_open((int)port_setting_number("SOAL_SCALE", 2), port_setting_number("SOAL_MUTE", 0) != 0);
        if (!live) exit(1);
    }
    return live;
}

void port_live_frame(const uint8_t *rgb)
{
    if (port_live_open()) {
        int result = macos_frame(rgb, port_fast);
        if (result) exit(result < 0 ? 1 : 0);
    }
}

void port_live_sound(const int16_t *frames, unsigned count)
{
    if (port_live_open() && !port_fast) macos_sound(frames, count);
}

void port_live_pad(PortPad *pad)
{
    memset(pad, 0, sizeof *pad);
    if (port_live_open()) macos_pad(pad);
}

void port_live_rumble(int on)
{
    if (port_live_open()) macos_rumble(on);
}

void port_live_title(const char *note)
{
    if (port_live_open()) macos_title(note, note ? (unsigned)strlen(note) : 0);
}

#else /* Linux runs headless. */

int port_live_open(void) { return 0; }
void port_live_frame(const uint8_t *rgb) { (void)rgb; }
void port_live_sound(const int16_t *frames, unsigned count) { (void)frames; (void)count; }
void port_live_pad(PortPad *pad) { memset(pad, 0, sizeof *pad); }
void port_live_rumble(int on) { (void)on; }
void port_live_title(const char *note) { (void)note; }

#endif
