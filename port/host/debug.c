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
 * in the window's title and in the log.
 *
 * SOAL_SCENE=me201a starts the game in that scene. At boot the game enters the field for the attract
 * demo's scene (me299a); in state 1 of that first entry the scene it chose is replaced by this one, as
 * mapParseWarpName would write it. Only the first entry: later scene changes are the game's own. A new
 * game is set up then as the title's New Game does it (titleInitNewGame: the script's saved variables
 * cleared, partyInitNewGameState), and Vyse put in the party (partyInsertCharacter(0)), which the opening
 * scene's script does in a real new game: without anyone in the party the menu (X) read widget tasks that
 * were never made, and the port crashed. Nothing else of the story is set up (items, flags, other members).
 * Until the scene runs (state 8 of
 * the field mode, where its script is updated) the port goes as fast as it can, drawing nothing and
 * playing no sound (port_fast): the logos take no time, and the scene starts about a second after the
 * window opens. */
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>

#include "port_host.h"

/* Words of the game's memory in this build (GEAE8P), by the symbols that name them. */
#define MAIN_MODE 0x803475CCu    /* lbl_803475CC: the main loop's mode; 6 is the field (main.c) */
#define FIELD_STATE 0x80311AECu  /* lbl_80311AD4[6]: the state of mode 6 */
#define SCENE_CHOSEN 0x803475D4u /* lbl_803475D4 */
#define FIELD_CLOSING 0x803475D8u /* lbl_803475D8: 1 sends the field mode to its last state */
#define SCENE_PREVIOUS 0x80311AC0u /* lbl_80311AC0.previous */
#define SCENE_NUMBER 0x80311AC4u /* lbl_80311AC0.number */
#define SCENE_PART 0x80311AC8u   /* lbl_80311AC0.part, a letter */

int port_fast;

/* The game's own new-game setup (src/game/graphics/presentation.c, src/game/system/party_inventory.c). */
void scptClearSavedVariables(void);
void partyInitNewGameState(void);
int partyInsertCharacter(int index);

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

/* "me201a", "ME201A" or "me201a.sct": number and part, as the game reads a scene name. */
static int parse_scene(const char *name, long *number, int *part)
{
    char *end;

    if (tolower((unsigned char)name[0]) != 'm' || tolower((unsigned char)name[1]) != 'e') return 0;
    *number = strtol(name + 2, &end, 10);
    *part = tolower((unsigned char)name[5]);
    return end == name + 5 && *number >= 0 && *number <= 599 && *part >= 'a' && *part <= 'z';
}

static void start_scene(const char *name)
{
    static int done;
    long number;
    int part;

    if (done == 1 && word(MAIN_MODE) == 6 && word(FIELD_STATE) == 8) {
        done = 2;
        port_fast = 0;
        port_log("retrace %u: the scene runs; real time from here", port_frame);
    }
    if (done == 0 && port_frame > 6000) { /* the field never came: stop hurrying */
        done = 2;
        port_fast = 0;
    }
    if (done || word(MAIN_MODE) != 6 || word(FIELD_STATE) != 1 || word(SCENE_CHOSEN) != 1) return;
    done = 1;
    if (!parse_scene(name, &number, &part)) {
        done = 2;
        port_fast = 0;
        port_log("SOAL_SCENE=%s is not a scene name (me, three digits, a letter): the game's own scene", name);
        return;
    }
    put_be32(port_ram(SCENE_PREVIOUS, 4), (uint32_t)number);
    put_be32(port_ram(SCENE_NUMBER, 4), (uint32_t)number);
    *port_ram(SCENE_PART, 1) = (uint8_t)part;
    scptClearSavedVariables();
    partyInitNewGameState();
    partyInsertCharacter(0);
    port_log("retrace %u: starting in scene me%03ld%c instead (SOAL_SCENE), a new game with Vyse in the party", port_frame, number, part);
}

void port_script_trace_frame(void);

void port_debug_frame(void)
{
    static int select = -1;
    static const char *scene;

    port_script_trace_frame();
    if (select < 0) {
        select = port_setting_number("SOAL_SCENE_SELECT", 0) != 0;
        scene = port_setting("SOAL_SCENE", NULL);
        port_fast = scene != NULL;
    }
    if (scene) start_scene(scene);
    if (select) scene_select();
}
