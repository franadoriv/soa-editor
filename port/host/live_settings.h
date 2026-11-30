#ifndef SOAL_LIVE_SETTINGS_H
#define SOAL_LIVE_SETTINGS_H

#include <string.h>
#include "port_host.h"

/* Physical controls in the common SDL/XInput layout. Triggers carry their full analog value. */
typedef enum {
    GP_NONE, GP_SOUTH, GP_EAST, GP_WEST, GP_NORTH, GP_LB, GP_RB, GP_LT, GP_RT,
    GP_START, GP_BACK, GP_LS, GP_RS, GP_UP, GP_DOWN, GP_LEFT, GP_RIGHT, GP_COUNT
} GamepadInput;

typedef struct {
    uint8_t input[GP_COUNT];
    int8_t lx, ly, rx, ry;
} PhysicalGamepad;

static inline void live_apply_gamepad(PortPad *pad, const PhysicalGamepad *g)
{
    static const char *const names[GP_COUNT] = {
        "none","south","east","west","north","lb","rb","lt","rt","start","back","ls","rs","up","down","left","right"
    };
    static const struct { const char *setting; uint16_t bit; GamepadInput input; } actions[] = {
        {"SOAL_BIND_A",0x0100,GP_SOUTH}, {"SOAL_BIND_B",0x0200,GP_EAST},
        {"SOAL_BIND_X",0x0400,GP_WEST}, {"SOAL_BIND_Y",0x0800,GP_NORTH},
        {"SOAL_BIND_Z",0x0010,GP_RB}, {"SOAL_BIND_L",0x0040,GP_LT}, {"SOAL_BIND_R",0x0020,GP_RT},
        {"SOAL_BIND_START",0x1000,GP_START}, {"SOAL_BIND_UP",0x0008,GP_UP}, {"SOAL_BIND_DOWN",0x0004,GP_DOWN},
        {"SOAL_BIND_LEFT",0x0001,GP_LEFT}, {"SOAL_BIND_RIGHT",0x0002,GP_RIGHT}
    };
    enum { COUNT = sizeof actions / sizeof actions[0] };
    static GamepadInput binding[COUNT];
    static int initialized, swap;
    if (!initialized) {
        for (int i = 0; i < COUNT; i++) {
            binding[i] = actions[i].input;
            const char *name = port_setting(actions[i].setting, NULL);
            for (int j = 0; name && j < GP_COUNT; j++) {
                if (strcmp(name, names[j]) == 0) { binding[i] = (GamepadInput)j; break; }
            }
        }
        swap = port_setting_number("SOAL_SWAP_STICKS", 0) != 0;
        initialized = 1;
    }
    for (int i = 0; i < COUNT; i++) {
        uint8_t value = g->input[binding[i]];
        if (value > 200) pad->buttons |= actions[i].bit;
        if (actions[i].bit == 0x0040 && value > pad->trigger_left) pad->trigger_left = value;
        if (actions[i].bit == 0x0020 && value > pad->trigger_right) pad->trigger_right = value;
    }
    const int8_t x = swap ? g->rx : g->lx, y = swap ? g->ry : g->ly;
    const int8_t cx = swap ? g->lx : g->rx, cy = swap ? g->ly : g->ry;
    if (x) pad->stick_x = x;
    if (y) pad->stick_y = y;
    if (cx) pad->c_x = cx;
    if (cy) pad->c_y = cy;
}

/* Resolve portable key names once, then sample the focused window each time the game polls. */
static inline int8_t live_keyboard_axis(int positive, int negative)
{
#ifdef _WIN32
    /* Match the original Win32 keyboard when both directions are down. */
    return positive ? 100 : negative ? -100 : 0;
#else
    return (int8_t)(100 * (positive - negative));
#endif
}

static inline void live_read_keyboard(PortPad *pad, int (*resolve)(const char *),
                                      int (*held)(int, const void *), const void *state)
{
    static const struct { const char *setting, *fallback; } actions[] = {
        {"SOAL_KEY_A", "Z"}, {"SOAL_KEY_B", "X"}, {"SOAL_KEY_X", "A"}, {"SOAL_KEY_Y", "S"},
        {"SOAL_KEY_Z", "C"}, {"SOAL_KEY_L", "Q"}, {"SOAL_KEY_R", "W"}, {"SOAL_KEY_START", "Enter"},
        {"SOAL_KEY_UP", "Up"}, {"SOAL_KEY_DOWN", "Down"}, {"SOAL_KEY_LEFT", "Left"}, {"SOAL_KEY_RIGHT", "Right"},
        {"SOAL_KEY_STICK_UP", "T"}, {"SOAL_KEY_STICK_DOWN", "G"}, {"SOAL_KEY_STICK_LEFT", "F"}, {"SOAL_KEY_STICK_RIGHT", "H"},
        {"SOAL_KEY_C_UP", "I"}, {"SOAL_KEY_C_DOWN", "K"}, {"SOAL_KEY_C_LEFT", "J"}, {"SOAL_KEY_C_RIGHT", "L"}
    };
    static const uint16_t buttons[] = {
        0x0100, 0x0200, 0x0400, 0x0800, 0x0010, 0x0040, 0x0020, 0x1000, 0x0008, 0x0004, 0x0001, 0x0002
    };
    enum { BUTTON_COUNT = sizeof buttons / sizeof buttons[0], STICK_UP = BUTTON_COUNT, STICK_DOWN,
           STICK_LEFT, STICK_RIGHT, C_UP, C_DOWN, C_LEFT, C_RIGHT, KEY_COUNT };
    static int codes[KEY_COUNT], initialized;
    if (!initialized) {
        for (int i = 0; i < KEY_COUNT; ++i) {
            const char *name = port_setting(actions[i].setting, actions[i].fallback);
            if (strcmp(name, "Unassigned") != 0) codes[i] = resolve(name);
        }
        initialized = 1;
    }
    int down[KEY_COUNT];
    for (int i = 0; i < KEY_COUNT; ++i) down[i] = codes[i] && held(codes[i], state);
    for (int i = 0; i < BUTTON_COUNT; ++i) {
        if (down[i]) pad->buttons |= buttons[i];
    }
    if (pad->buttons & 0x0040) pad->trigger_left = 255;
    if (pad->buttons & 0x0020) pad->trigger_right = 255;
    pad->stick_x = live_keyboard_axis(down[STICK_RIGHT], down[STICK_LEFT]);
    pad->stick_y = live_keyboard_axis(down[STICK_UP], down[STICK_DOWN]);
    pad->c_x = live_keyboard_axis(down[C_RIGHT], down[C_LEFT]);
    pad->c_y = live_keyboard_axis(down[C_UP], down[C_DOWN]);
}

static inline void live_window_dimensions(int scale, int *width, int *height)
{
    long w = port_setting_number("SOAL_WINDOW_WIDTH", 0), h = port_setting_number("SOAL_WINDOW_HEIGHT", 0);
    if (w >= 320 && w <= 7680 && h >= 240 && h <= 4320) {
        *width = (int)w;
        *height = (int)h;
    } else {
        if (scale < 1) scale = 1;
        if (scale > 2147483647 / 640) scale = 2;
        *width = 640 * scale;
        *height = 480 * scale;
    }
}

static inline void live_content_size(int width, int height, int *w, int *h)
{
    *w = (int64_t)width * 3 > (int64_t)height * 4 ? (int)((int64_t)height * 4 / 3) : width;
    *h = (int64_t)width * 3 < (int64_t)height * 4 ? (int)((int64_t)width * 3 / 4) : height;
}
#endif
