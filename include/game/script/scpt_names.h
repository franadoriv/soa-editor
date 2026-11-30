#ifndef GAME_SCRIPT_SCPT_NAMES_H
#define GAME_SCRIPT_SCPT_NAMES_H

/* Names for numbers that field scripts (.sct) use, shared by this source and the editor.
 *
 * The game only sees the numbers. tools/soa-editor reads this file (src/sct/names.rs) to show the names
 * in the Lua form of a script and to read them back to the same numbers, so a script compiles to the
 * same bytes with or without them. Add a name here and both sides have it.
 *
 * The editor reads only `#define SCPT_<...> <number>` lines, in three forms:
 *   SCPT_FLAG_<NAME> n      flag n.                     Lua: flag[NAME], flag_set(NAME)
 *   SCPT_SYS_<NAME> n       system variable n.          Lua: sys[NAME]
 *   SCPT_<NAME>_<VALUE> v   a value of sys[NAME].       Lua: NAME_VALUE, in sys[NAME] == NAME_VALUE and
 *                                                      in switch(sys[NAME], {[NAME_VALUE] = ...})
 * A comment after the number is the description the editor shows. Write numbers as decimal or 0x hex. */

/* --- flags ---------------------------------------------------------------------------------------- */

/* An event is running: no random encounters and no free player control (battleUpdateFieldEncounter).
 * Event blocks set it at their start and clear it at their end. */
#define SCPT_FLAG_EVENT_LOCK 0x43F /* an event is running: no random battles, no free player control */

/* --- system variable 15: how the player reached this scene ----------------------------------------- */

/* The engine sets it before a scene loads; the scene's script reads it to place the player. Walking in
 * from another scene sets the scene number * 10 + its part (a = 0, b = 1, ...): 1092 is from me109c. */
#define SCPT_SYS_ARRIVAL 15 /* how the player reached this scene */

#define SCPT_ARRIVAL_NEW_GAME 0             /* a new game from the title screen */
#define SCPT_ARRIVAL_FROM_BATTLE 10000      /* back from a normal battle */
#define SCPT_ARRIVAL_FROM_SAVE 20000        /* a saved game was loaded */
#define SCPT_ARRIVAL_FROM_FLIGHT 30000      /* went from flying the ship onto its bridge */
#define SCPT_ARRIVAL_FROM_SHIP_BATTLE 40000 /* left a ship battle (also set by map_change_reset) */

/* --- C helpers ------------------------------------------------------------------------------------- */

/* Flags are bits of 32-bit words, flag n at bit (n & 31) of word n >> 5. */
#define SCPT_FLAG_WORD(n) ((n) >> 5)
#define SCPT_FLAG_MASK(n) (1U << ((n) & 31))

#endif
