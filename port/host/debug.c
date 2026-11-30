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
 * window opens.
 *
 * SOAL_NEW_GAME_SCENE=me034z makes the title's New Game start in that scene. New Game warps to the game's
 * first scene (me201a, titleNewGameScriptPath) after its own setup (titleInitNewGame); in state 1 of that
 * entry into the field, coming from the title, that scene is replaced by this one and Vyse is put in the
 * party, as for SOAL_SCENE. A loaded save comes from the title too, with its own scene: it is left alone.
 *
 * SOAL_ATTRACT=0 leaves out the demos the title plays before it shows (me299a, then me297a after a wait
 * at the title): when the title's own mode is about to start one (7 or 8 of titleModeHandlers), it is
 * set to 9, the title screen, where the game goes when a demo ends. With SOAL_SCENE the first demo is
 * still started, since its entry into the field is the one that scene takes. An export without the
 * demos' files needs this (tools/port/web_export.py).
 *
 * SOAL_SAVES=0 is for a build without saved games: START at the title's PRESS START begins a new game.
 * The game opens its menu there (New Game, Continue: mode 12, titleUpdateMenu) with New Game chosen; the
 * port presses A for the player while that menu is up, so the game's own New Game runs. The menu shows
 * for the moment it takes to open. It expects a memory card without saves, as an export's is. */
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>

#include "port_host.h"

/* Words of the game's memory in this build (GEAE8P), by the symbols that name them. */
#define MAIN_MODE 0x803475CCu    /* lbl_803475CC: the main loop's mode; 3 is the title, 6 the field (main.c) */
#define TITLE_STATE 0x80311AE0u  /* lbl_80311AD4[3]: the state of mode 3 (title.c's MODE) */
#define FIELD_STATE 0x80311AECu  /* lbl_80311AD4[6]: the state of mode 6 */
#define SCENE_CHOSEN 0x803475D4u /* lbl_803475D4 */
#define FIELD_CLOSING 0x803475D8u /* lbl_803475D8: 1 sends the field mode to its last state */
#define SCENE_PREVIOUS 0x80311AC0u /* lbl_80311AC0.previous */
#define SCENE_NUMBER 0x80311AC4u /* lbl_80311AC0.number */
#define SCENE_PART 0x80311AC8u   /* lbl_80311AC0.part, a letter */
#define PAD_A 0x0100u            /* PAD_BUTTON_A */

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

static int scene_started; /* SOAL_SCENE: 0 before the field's first entry, 1 when the scene was set, 2 when it runs */

static void start_scene(const char *name)
{
    long number;
    int part;

    if (scene_started == 1 && word(MAIN_MODE) == 6 && word(FIELD_STATE) == 8) {
        scene_started = 2;
        port_fast = 0;
        port_log("retrace %u: the scene runs; real time from here", port_frame);
    }
    if (scene_started == 0 && port_frame > 6000) { /* the field never came: stop hurrying */
        scene_started = 2;
        port_fast = 0;
    }
    if (scene_started || word(MAIN_MODE) != 6 || word(FIELD_STATE) != 1 || word(SCENE_CHOSEN) != 1) return;
    scene_started = 1;
    if (!parse_scene(name, &number, &part)) {
        scene_started = 2;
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

static void new_game_scene(const char *name)
{
    static uint32_t before; /* the main mode the field was entered from */
    uint32_t mode = word(MAIN_MODE);
    long number;
    int part;

    if (mode != 6) {
        before = mode;
        return;
    }
    if (before != 3 || word(FIELD_STATE) != 1 || word(SCENE_CHOSEN) != 1) return;
    before = 6; /* once for this entry */
    if (word(SCENE_NUMBER) != 201 || *port_ram(SCENE_PART, 1) != 'a') return; /* a loaded save */
    if (!parse_scene(name, &number, &part)) {
        port_log("SOAL_NEW_GAME_SCENE=%s is not a scene name (me, three digits, a letter): the game's own scene", name);
        return;
    }
    if (number == 201 && part == 'a') return; /* the game's own: its script puts Vyse in the party */
    put_be32(port_ram(SCENE_PREVIOUS, 4), (uint32_t)number);
    put_be32(port_ram(SCENE_NUMBER, 4), (uint32_t)number);
    *port_ram(SCENE_PART, 1) = (uint8_t)part;
    partyInsertCharacter(0);
    port_log("retrace %u: New Game starts in scene me%03ld%c instead (SOAL_NEW_GAME_SCENE), with Vyse in the party", port_frame, number, part);
}

static void no_saves(void)
{
    static int told;

    port_pad_press = 0;
    if (word(MAIN_MODE) != 3 || word(TITLE_STATE) != 12) {
        told = 0;
        return;
    }
    if (!told) port_log("retrace %u: New Game is chosen for the player (SOAL_SAVES=0)", port_frame);
    told = 1;
    if (port_frame % 4 < 2) port_pad_press = PAD_A; /* pressed for two retraces, released for two */
}

static void skip_attract(void)
{
    uint32_t state;

    if (word(MAIN_MODE) != 3) return;
    state = word(TITLE_STATE);
    if (state != 7 && state != 8) return;
    put_be32(port_ram(TITLE_STATE, 4), 9);
    port_log("retrace %u: the title's demo is left out (SOAL_ATTRACT=0)", port_frame);
}

void port_script_trace_frame(void);

void port_debug_frame(void)
{
    static int select = -1;
    static const char *scene, *new_game;
    static int attract, saves;

    port_script_trace_frame();
    if (select < 0) {
        select = port_setting_number("SOAL_SCENE_SELECT", 0) != 0;
        scene = port_setting("SOAL_SCENE", NULL);
        new_game = port_setting("SOAL_NEW_GAME_SCENE", NULL);
        attract = port_setting_number("SOAL_ATTRACT", 1) != 0;
        saves = port_setting_number("SOAL_SAVES", 1) != 0;
        port_fast = scene != NULL;
    }
    if (scene) start_scene(scene);
    if (new_game) new_game_scene(new_game);
    /* SOAL_SCENE's scene takes the place of the first demo's: that one entry into the field is needed */
    if (!attract && (!scene || scene_started)) skip_attract();
    if (!saves) no_saves();
    if (select) scene_select();
}
