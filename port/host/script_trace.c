/* SOAL_SCT_TRACE=FILE: which instructions of the loaded field script have run, and the one the script's
 * main thread ran last, written to FILE ten times a second for the editor (soa-editor's Play). Host code;
 * nothing runs without the setting.
 *
 * The port's copy of scptDispatchCommand reports every instruction it is given (tools/port/build.py,
 * PATCHES): its address, the script's code (lbl_8030CEA0.bytecode: the file after its header and label
 * directory, as scptLoad copies it) and whether the cursor is the main thread's (lbl_8030CEA0.cursor).
 * Deferred commands and the commands of the Lua bridge have cursors of their own; theirs count as run,
 * and those outside the script's code are left out.
 *
 * The file, all numbers little-endian 32-bit: "SCTTRACE", version 1, a count that grows with every script
 * loaded, the retrace, the main thread's last instruction (a word index into the code, or 0xFFFFFFFF),
 * the length of the script's file name and the name, the number of code words, then one bit per word
 * (bit k of byte k/8 for word k), set when an instruction started there. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "port_host.h"

#define LIMIT_WORDS (1u << 20)

static const char *path;
static int checked, dirty;
static uint8_t *ran;
static uint32_t words, generation, current = 0xFFFFFFFFu;
static char name[64];

static int enabled(void)
{
    if (!checked) {
        checked = 1;
        path = port_setting("SOAL_SCT_TRACE", NULL);
    }
    return path != NULL;
}

void port_script_trace_load(const char *file)
{
    if (!enabled()) return;
    snprintf(name, sizeof name, "%s", file);
    generation++;
    if (ran) memset(ran, 0, (words + 7) / 8);
    words = 0;
    current = 0xFFFFFFFFu;
    dirty = 1;
}

void port_script_trace(const void *pc, const void *bytecode, int main_thread)
{
    uintptr_t at = (uintptr_t)pc, base = (uintptr_t)bytecode;
    uint32_t word;

    if (!enabled() || !bytecode || at < base || at - base >= LIMIT_WORDS * 4u) return;
    word = (uint32_t)((at - base) / 4);
    if (word >= words) {
        uint32_t grown = (word + 1024) & ~1023u;
        uint8_t *bigger = realloc(ran, (grown + 7) / 8);
        if (!bigger) return;
        memset(bigger + (words + 7) / 8, 0, (grown + 7) / 8 - (words + 7) / 8);
        ran = bigger;
        words = grown;
    }
    ran[word / 8] |= (uint8_t)(1u << (word % 8));
    if (main_thread) current = word;
    dirty = 1;
}

static void put32(FILE *file, uint32_t value)
{
    uint8_t b[4] = {(uint8_t)value, (uint8_t)(value >> 8), (uint8_t)(value >> 16), (uint8_t)(value >> 24)};
    fwrite(b, 1, 4, file);
}

/* Called at every retrace (debug.c). */
void port_script_trace_frame(void)
{
    FILE *file;
    uint32_t length = (uint32_t)strlen(name);

    if (!enabled() || !dirty || port_frame % 6 != 0) return;
    file = fopen(path, "wb");
    if (!file) return;
    fwrite("SCTTRACE", 1, 8, file);
    put32(file, 1);
    put32(file, generation);
    put32(file, port_frame);
    put32(file, current);
    put32(file, length);
    fwrite(name, 1, length, file);
    put32(file, words);
    if (words) fwrite(ran, 1, (words + 7) / 8, file);
    fclose(file);
    dirty = 0;
}
