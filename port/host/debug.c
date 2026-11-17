/* Optional debugging aids of the port: nothing here runs unless a setting asks for it, and no game
 * source is changed for it. Host code (docs/port.md, "The scene selector").
 *
 * SOAL_SCENE_SELECT=1 opens the scene selector that the game still carries. The field mode's update
 * (src/game/field/map_scene.c, mapUpdateFieldMode) starts in state 0, and in state 1 looks at one word:
 * when it is 1 a scene was chosen before the field began (a new game, a loaded save, a warp) and
 * that scene is loaded; when it is 0 the game goes to state 2, where the controller picks a scene
 * number (0 to 599) and a part (a to z) and START loads it (mapUpdateSceneSelector, an inferred
 * name). Every way into the field sets the word to 1, so the selector never shows. With the setting,
 * the word is cleared between state 0 and state 1, which is all it takes.
 *
 * The selector draws the scene's name when its table has one. The line with the number goes to a
 * debug text function whose body the release build left empty, so the number is shown here instead:
 * in the window's title and in the log. */
#include <stdio.h>

#include "port_host.h"

/* Words of the game's memory in this build (GEAE8P), by the symbols that name them. */
#define MAIN_MODE 0x803475CCu    /* lbl_803475CC: the main loop's mode; 6 is the field (main.c) */
#define FIELD_STATE 0x80311AECu  /* lbl_80311AD4[6]: the state of mode 6 */
#define SCENE_CHOSEN 0x803475D4u /* lbl_803475D4 */
#define FIELD_CLOSING 0x803475D8u /* lbl_803475D8: 1 sends the field mode to its last state */
#define SCENE_NUMBER 0x80311AC4u /* lbl_80311AC0.number */
#define SCENE_PART 0x80311AC8u   /* lbl_80311AC0.part, a letter */

static uint32_t word(uint32_t address) { return be32(port_ram(address, 4)); }

static void scene_select(void)
{
    static long shown = -1;
    uint32_t state;
    long now;
    char note[48];

    if (word(MAIN_MODE) != 6) {
        if (shown >= 0) port_live_title(NULL);
        shown = -1;
        return;
    }
    state = word(FIELD_STATE);
    if (state == 1 && word(SCENE_CHOSEN) == 1 && word(FIELD_CLOSING) != 1) {
        put_be32(port_ram(SCENE_CHOSEN, 4), 0);
        port_log("retrace %u: the scene selector opens (SOAL_SCENE_SELECT)", port_frame);
    }
    if (state != 2) {
        if (shown >= 0) {
            port_log("retrace %u: the scene selector closes with scene %ld%c", port_frame, shown >> 8, (int)(shown & 0xFF));
            port_live_title(NULL);
        }
        shown = -1;
        return;
    }
    now = (long)((word(SCENE_NUMBER) & 0xFFFF) << 8 | *port_ram(SCENE_PART, 1));
    if (now == shown) return;
    shown = now;
    snprintf(note, sizeof note, "scene %ld%c", now >> 8, (int)(now & 0xFF));
    port_live_title(note);
    port_log("retrace %u: scene selector at %s", port_frame, note);
}

void port_debug_frame(void)
{
    static int select = -1;

    if (select < 0) select = port_setting_number("SOAL_SCENE_SELECT", 0) != 0;
    if (select) scene_select();
}
