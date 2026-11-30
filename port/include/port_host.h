/* Host side of the PC port: code compiled normally, outside the big-endian world (docs/port.md).
 * Game memory is big-endian, so host code reads and writes it only through the helpers below. */
#ifndef PORT_HOST_H
#define PORT_HOST_H

#include <stddef.h>
#include <stdint.h>

#define GUEST_RAM_BASE 0x80000000u
#define GUEST_RAM_SIZE 0x01800000u /* 24 MB, the retail console */
#define GUEST_UNCACHED_BASE 0xC0000000u
#define GUEST_HW_BASE 0xCC000000u
#define GUEST_HW_SIZE 0x00010000u

typedef struct PortFunctionSlot {
    uint32_t address;       /* a word of the DOL image that holds a function's address */
    void (*function)(void); /* the PC function that replaces it */
} PortFunctionSlot;
extern const PortFunctionSlot port_function_slots[];
extern const unsigned port_function_slot_count;

static inline uint16_t be16(const void *p)
{
    const uint8_t *b = p;
    return (uint16_t)(b[0] << 8 | b[1]);
}
static inline uint32_t be32(const void *p)
{
    const uint8_t *b = p;
    return (uint32_t)b[0] << 24 | (uint32_t)b[1] << 16 | (uint32_t)b[2] << 8 | b[3];
}
static inline void put_be16(void *p, uint16_t v)
{
    uint8_t *b = p;
    b[0] = (uint8_t)(v >> 8);
    b[1] = (uint8_t)v;
}
static inline void put_be32(void *p, uint32_t v)
{
    uint8_t *b = p;
    b[0] = (uint8_t)(v >> 24);
    b[1] = (uint8_t)(v >> 16);
    b[2] = (uint8_t)(v >> 8);
    b[3] = (uint8_t)v;
}

/* Console memory by a cached, uncached or physical address; NULL when outside RAM. */
static inline uint8_t *port_ram(uint32_t address, uint32_t size)
{
    address &= 0x3FFFFFFF;
    if (address >= GUEST_RAM_SIZE || size > GUEST_RAM_SIZE - address) return 0;
    return (uint8_t *)(uintptr_t)(GUEST_RAM_BASE + address);
}

/* main.c */
extern uint32_t port_arena_lo, port_arena_hi;
const char *port_setting(const char *name, const char *fallback);
long port_setting_number(const char *name, long fallback);
int port_trace(const char *topic);
void port_log(const char *format, ...) __attribute__((format(printf, 1, 2)));
void port_fatal(const char *format, ...) __attribute__((format(printf, 1, 2), noreturn));
int port_stub(const char *name);

/* sys_posix.c, sys_windows.c: what differs between systems */
void port_sys_map_memory(void);   /* the console's RAM, its mirror and the hardware area, at their addresses */
void port_sys_catch_faults(void); /* a fault is reported with the frame number and ends the program */
void port_sys_backtrace(void);    /* where the program is, to stderr */
double port_sys_seconds(void);    /* real time, from some fixed moment */
/* Find a file of the disc under `root`, ignoring case; fills its host path, size and kind. */
int port_sys_find_file(const char *root, const char *path, char *host, size_t size, uint32_t *bytes, int *directory);
void port_sys_make_folder_for(const char *path); /* the folders a file's path names, if they are missing */

/* live.c: the port with a window, sound output and a controller */
typedef struct PortPad {
    uint16_t buttons;                    /* the bits of PADStatus.button */
    int8_t stick_x, stick_y, c_x, c_y;   /* about -100..100, up and right positive */
    uint8_t trigger_left, trigger_right; /* 0..255 */
} PortPad;
int port_live_open(void);                /* 1 when the run is live (opens the window at the first call) */
void port_live_frame(const uint8_t *rgb); /* once per retrace: show 640x480 R G B bytes, wait for real time */
/* 1 while the port runs ahead of real time, drawing nothing and playing no sound: the boot before the
 * scene of SOAL_SCENE runs (debug.c). */
extern int port_fast;
extern uint16_t port_pad_press;          /* buttons the port presses for the player this retrace (debug.c) */
void port_live_sound(const int16_t *frames, unsigned count); /* 32 kHz stereo frames, left then right */
void port_live_pad(PortPad *pad);        /* the controller now */
void port_live_rumble(int on);           /* the controller's motor */
void port_live_title(const char *note);  /* a note after the window's title, or none (NULL) */

/* vi.c */
extern uint32_t port_frame;

/* debug.c: optional aids, off unless a setting asks for them */
void port_debug_frame(void);             /* once per retrace */

/* os.c */
void port_os_start(void);
void port_post(void (*handler)(void)); /* queue an event the console would deliver by interrupt */
void port_post_first(void (*handler)(void)); /* the same, ahead of the events already waiting */
void port_deliver(void);               /* run the queued events, if interrupts are enabled */

/* audio.c, sound.c */
uint8_t *port_aram(uint32_t *size);    /* the audio RAM */
void port_sound_frame(void);           /* a video frame of time has passed */

/* gfx_fifo.c */
void port_video_frame(void);           /* the same, for the video file */

/* The game's entry point (src/game/system/main.c, renamed by the build). */
void game_main(void);

#endif
