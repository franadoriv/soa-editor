"""SCT script bytecode: command table, decoder and whole-corpus checks.

The format and the evidence for every rule are in docs/scripts.md. This module
never returns or prints game text or embedded names: text blocks and name
strings are reported by position and length only.

Code is a stream of big-endian 32-bit words. An instruction is an optional
parallel prefix 0x0D, an opcode word (0..265) and operands. Operand grammar
(one string per opcode in OPS, derived from the handler's start path):

  E      one expression: a sentinel word, or words up to 0x1D (see expression())
  En     n expressions
  E0     an expression that starts at the opcode word itself (the evaluator
         ignores the opcode value)
  R      a raw word: byte offset, relative to that word, of a text block or name
  W      a raw word used as a value
  C *n   a raw count word, then count groups of n expressions
  E C *n / C E *n   the same with one expression before or after the count
  C *3stop  count groups of 3 expressions; reading stops after the first group
         whose third expression is 0 (op 153)
  E L    an expression, then a byte length and a block of that many bytes that
         holds one deferred instruction (op 129)
  IF SWITCH SKIP GOTO GOSUB END  control flow, decoded in instruction()
  HALT   handler never advances the cursor
  STUB   error stub (never valid in data)
"""
import collections
import struct

TERM = 0x1D
PREFIX = 0x0D
COUNT = 266
SENTINELS = frozenset((0x7F7FFFFF, 0x00800000, 0x7FFFFFFF, 0x7FFFFFFE))
OPERATORS = ('<', '<=', '>', '>=', '==', '!=', '&', '|', '&&', '||', '=', '*', '/', '%', '+', '-',
             '&', '|', '*', '/', '%', '+', '-')
M32 = 0xFFFFFFFF

# Command names (docs/scripts.md, 'Command names'). ORIGINAL holds the identifiers the handlers
# use in their own diagnostic strings (e.g. 'scptMV: malloc failed'); KIND says where each display
# name comes from: 'original', 'control' (interpreter keywords), 'descriptive' (ours, with evidence
# and confidence in the docs) or 'stub'.
ORIGINAL = {
    11: 'GOSUB', 24: 'PRINT', 25: 'SELECT1', 26: 'Enter', 27: 'LetsTalk', 28: 'DefMO', 29: 'PlayMO',
    30: 'Face', 31: 'PutA', 32: 'PutP', 33: 'MVCB2', 34: 'MVR', 35: 'MV', 36: 'RollA', 37: 'RollP',
    38: 'NecM', 39: 'NecA', 41: 'Ret', 42: 'Cl', 53: 'MVJ', 57: 'INS_BG', 58: 'DELL_BG', 61: 'Hopen',
    62: 'Hclose', 63: 'Hchange', 64: 'Hread', 65: 'Hset', 67: 'Kill', 78: 'PlayColMO', 85: 'UkisuguR',
    86: 'Ukisugu1', 87: 'Ukinoru', 88: 'Ukitome', 89: 'MVF', 90: 'MVS', 97: 'ChangeParts',
    99: 'TaskOff', 100: 'TextChange', 106: 'ParentOn', 107: 'ParentOff', 108: 'MVSF', 117: 'CWait',
    118: 'Fin', 119: 'ClF', 120: 'PlayMO3', 121: 'MVCA', 123: 'TrackUp', 128: 'PlayMO2', 129: 'WWW',
    130: 'MV2', 134: 'Proll', 136: 'Scale', 139: 'MVCALP', 144: 'PRINT_MES', 154: 'OP_TREASURE',
    155: 'SELECT', 159: 'MVCA3', 161: 'MV3', 164: 'HCLR', 176: 'PartsScale', 177: 'GetHakken',
    180: 'HSetTask', 190: 'MapDefMO', 195: 'KeyWait', 198: 'SetShadow', 199: 'ReSetShadow',
    220: 'ParentOnD', 221: 'ParentOffD', 246: 'TaskOff', 249: 'NormalFace', 259: 'SENNIN',
    261: 'SENNIN', 265: 'PRINT_MES',
}
NAMES = {
    0: 'if', 1: 'stub', 2: 'stub', 3: 'switch', 4: 'stub', 5: 'set_byte', 6: 'set_system',
    7: 'set_float', 8: 'stub', 9: 'skip', 10: 'goto', 11: 'gosub', 12: 'end', 13: 'stub', 14: 'stub',
    15: 'yield', 16: 'wait', 17: 'flag_set', 18: 'flag_clear', 19: 'flag_toggle',
    20: 'inventory_add_item', 21: 'inventory_remove_item', 22: 'halt', 23: 'model_load_wait',
    24: 'PRINT', 25: 'SELECT1', 26: 'Enter', 27: 'LetsTalk', 28: 'DefMO', 29: 'PlayMO', 30: 'Face',
    31: 'PutA', 32: 'PutP', 33: 'MVCB2', 34: 'MVR', 35: 'MV', 36: 'RollA', 37: 'RollP', 38: 'NecM',
    39: 'NecA', 40: 'camera_track_actor', 41: 'Ret', 42: 'Cl', 43: 'map_change', 44: 'halt_b',
    45: 'camera_capture_game_pose', 46: 'camera_rotate_to', 47: 'camera_look_at_smooth',
    48: 'selector_set', 49: 'camera_fov_set', 50: 'camera_set_pose', 51: 'sound_play_ranked',
    52: 'camera_set_look_at', 53: 'MVJ', 54: 'sound_file_pair_load', 55: 'bgm_request',
    56: 'bgm_fade_out', 57: 'INS_BG', 58: 'DELL_BG', 59: 'screen_fade_in', 60: 'screen_fade_out',
    61: 'Hopen', 62: 'Hclose', 63: 'Hchange', 64: 'Hread', 65: 'Hset', 66: 'sound_play', 67: 'Kill',
    68: 'selector_player_state', 69: 'sound_bank_load_wait', 70: 'camera_set_position',
    71: 'camera_set_offset', 72: 'camera_deferred_offset', 73: 'camera_offset_limits',
    74: 'camera_position_offset', 75: 'camera_target_orbit', 76: 'camera_release', 77: 'player_place',
    78: 'PlayColMO', 79: 'fog_set', 80: 'fog_off', 81: 'light_primary_set', 82: 'light_ambient_set',
    83: 'light_directional_set', 84: 'light_point_set', 85: 'UkisuguR', 86: 'Ukisugu1', 87: 'Ukinoru',
    88: 'Ukitome', 89: 'MVF', 90: 'MVS', 91: 'ground_objects_set', 92: 'env_object_inherit',
    93: 'env_object_enable', 94: 'env_object_select', 95: 'camera_chase_position',
    96: 'camera_chase_offset', 97: 'ChangeParts', 98: 'task_on', 99: 'TaskOff', 100: 'TextChange',
    101: 'sound_stop_handle', 102: 'sound_stop', 103: 'sound_stop_effects', 104: 'camera_shake_start',
    105: 'camera_shake_fade', 106: 'ParentOn', 107: 'ParentOff', 108: 'MVSF', 109: 'fog_set_levels',
    110: 'model_unload', 111: 'camera_object_percent', 112: 'battle_start', 113: 'model_wait_loaded',
    114: 'collision_object_key', 115: 'map_change_fixed', 116: 'sound_play_task', 117: 'CWait',
    118: 'Fin', 119: 'ClF', 120: 'PlayMO3', 121: 'MVCA', 122: 'camera_orbit_angles', 123: 'TrackUp',
    124: 'camera_fov_blend', 125: 'camera_release_script', 126: 'actor_cancel_move',
    127: 'actor_stop_motion', 128: 'PlayMO2', 129: 'defer', 130: 'MV2', 131: 'light_ambient_keys',
    132: 'light_directional_keys', 133: 'light_point_keys', 134: 'Proll', 135: 'actor_depth_test',
    136: 'Scale', 137: 'player_model_swap', 138: 'save_menu', 139: 'MVCALP',
    140: 'fade_in_gray', 141: 'fade_out_gray', 142: 'fade_in_color', 143: 'stall', 144: 'PRINT_MES',
    145: 'random_variable', 146: 'actor_transform_get', 147: 'object_sound_pan',
    148: 'light_primary_keys', 149: 'task_members_enter', 150: 'task_members_ret',
    151: 'task_effect_flag', 152: 'actor_restore_home', 153: 'vibration_pattern', 154: 'OP_TREASURE',
    155: 'SELECT', 156: 'player_restore_position', 157: 'party_member_add', 158: 'party_member_remove',
    159: 'MVCA3', 160: 'player_place_pose', 161: 'MV3', 162: 'camera_mode9', 163: 'camera_actor_orbit',
    164: 'HCLR', 165: 'sb_scene', 166: 'sb_ship_path_set', 167: 'sb_menu_begin',
    168: 'light_brightness_mode', 169: 'capture_region_set', 170: 'sb_clock_run', 171: 'sb_clock_stop',
    172: 'sb_scene_table_start', 173: 'sb_scene_table_end', 174: 'sb_set_current_scene',
    175: 'actor_particle_burst', 176: 'PartsScale', 177: 'GetHakken', 178: 'camera_track_actor_from',
    179: 'camera_set_offset_flagged', 180: 'HSetTask', 181: 'shop_open', 182: 'stub',
    183: 'item_count_get', 184: 'camera_set_style', 185: 'flight_hud_show', 186: 'flight_hud_hide',
    187: 'flight_hud_extra_show', 188: 'flight_hud_extra_hide', 189: 'stub', 190: 'MapDefMO',
    191: 'sb_get_info', 192: 'sb_stub_192', 193: 'sb_stub_193', 194: 'sb_stub_194', 195: 'KeyWait',
    196: 'camera_keep_state', 197: 'sb_camera_root_set', 198: 'SetShadow', 199: 'ReSetShadow',
    200: 'stub', 201: 'party_restore_hp', 202: 'party_restore_mp', 203: 'sound_emitter_stop',
    204: 'sb_stub_204', 205: 'sb_stub_205', 206: 'sb_get_frame', 207: 'music_volume_fade',
    208: 'sb_camera_motion_on', 209: 'sb_camera_motion_off', 210: 'sb_battle_enter',
    211: 'sb_battle_return', 212: 'sb_command_enemy', 213: 'sb_bt_menu_entries',
    214: 'map_change_reset', 215: 'stream_prepare', 216: 'stream_start', 217: 'sonar_ui_mode',
    218: 'crew_join', 219: 'skymap_convert', 220: 'ParentOnD', 221: 'ParentOffD', 222: 'ship_set_type',
    223: 'sb_camera_phase_table', 224: 'sb_camera_define', 225: 'sb_scene_route',
    226: 'sb_menu_set_rows', 227: 'party_remove_member', 228: 'party_swap_backup',
    229: 'party_merge_backup', 230: 'camera_chase_offset_alt', 231: 'shop_open_ship_parts',
    232: 'sb_camera_group', 233: 'item_pickup_fixed_once', 234: 'nop', 235: 'minimap_select',
    236: 'minimap_marker_set', 237: 'field_exit_to_title', 238: 'sky_map_warp',
    239: 'vibration_set_value', 240: 'screen_wave_start', 241: 'screen_wave_stop',
    242: 'party_skill_flag', 243: 'object_sound_player', 244: 'item_award_once',
    245: 'object_trigger_start', 246: 'TaskOff', 247: 'sound_stop_all', 248: 'sound_bank_load',
    249: 'NormalFace', 250: 'sound_bank_wait', 251: 'light_directional_flicker',
    252: 'light_ambient_flicker', 253: 'light_point_flicker', 254: 'sb_menu_show', 255: 'sb_menu_hide',
    256: 'skip_expression', 257: 'sb_exit_to_script', 258: 'actor_delete_list', 259: 'SENNIN',
    260: 'ship_repair_full', 261: 'SENNIN', 262: 'fade_out_color', 263: 'sb_call_hook',
    264: 'actor_child_set_pose', 265: 'PRINT_MES',
}
KIND = {
    0: 'control', 1: 'stub', 2: 'stub', 3: 'control', 4: 'stub', 5: 'control', 6: 'control',
    7: 'control', 8: 'stub', 9: 'control', 10: 'control', 11: 'control', 12: 'control', 13: 'stub',
    14: 'stub', 15: 'control', 16: 'control', 17: 'control', 18: 'control', 19: 'control',
    20: 'descriptive', 21: 'descriptive', 22: 'control', 23: 'descriptive', 24: 'original',
    25: 'original', 26: 'original', 27: 'original', 28: 'original', 29: 'original', 30: 'original',
    31: 'original', 32: 'original', 33: 'original', 34: 'original', 35: 'original', 36: 'original',
    37: 'original', 38: 'original', 39: 'original', 40: 'descriptive', 41: 'original', 42: 'original',
    43: 'descriptive', 44: 'control', 45: 'descriptive', 46: 'descriptive', 47: 'descriptive',
    48: 'descriptive', 49: 'descriptive', 50: 'descriptive', 51: 'descriptive', 52: 'descriptive',
    53: 'original', 54: 'descriptive', 55: 'descriptive', 56: 'descriptive', 57: 'original',
    58: 'original', 59: 'descriptive', 60: 'descriptive', 61: 'original', 62: 'original',
    63: 'original', 64: 'original', 65: 'original', 66: 'descriptive', 67: 'original',
    68: 'descriptive', 69: 'descriptive', 70: 'descriptive', 71: 'descriptive', 72: 'descriptive',
    73: 'descriptive', 74: 'descriptive', 75: 'descriptive', 76: 'descriptive', 77: 'descriptive',
    78: 'original', 79: 'descriptive', 80: 'descriptive', 81: 'descriptive', 82: 'descriptive',
    83: 'descriptive', 84: 'descriptive', 85: 'original', 86: 'original', 87: 'original',
    88: 'original', 89: 'original', 90: 'original', 91: 'descriptive', 92: 'descriptive',
    93: 'descriptive', 94: 'descriptive', 95: 'descriptive', 96: 'descriptive', 97: 'original',
    98: 'descriptive', 99: 'original', 100: 'original', 101: 'descriptive', 102: 'descriptive',
    103: 'descriptive', 104: 'descriptive', 105: 'descriptive', 106: 'original', 107: 'original',
    108: 'original', 109: 'descriptive', 110: 'descriptive', 111: 'descriptive', 112: 'descriptive',
    113: 'descriptive', 114: 'descriptive', 115: 'descriptive', 116: 'descriptive', 117: 'original',
    118: 'original', 119: 'original', 120: 'original', 121: 'original', 122: 'descriptive',
    123: 'original', 124: 'descriptive', 125: 'descriptive', 126: 'descriptive', 127: 'descriptive',
    128: 'original', 129: 'control', 130: 'original', 131: 'descriptive', 132: 'descriptive',
    133: 'descriptive', 134: 'original', 135: 'descriptive', 136: 'original', 137: 'descriptive',
    138: 'descriptive', 139: 'original', 140: 'descriptive', 141: 'descriptive', 142: 'descriptive',
    143: 'control', 144: 'original', 145: 'descriptive', 146: 'descriptive', 147: 'descriptive',
    148: 'descriptive', 149: 'descriptive', 150: 'descriptive', 151: 'descriptive', 152: 'descriptive',
    153: 'descriptive', 154: 'original', 155: 'original', 156: 'descriptive', 157: 'descriptive',
    158: 'descriptive', 159: 'original', 160: 'descriptive', 161: 'original', 162: 'descriptive',
    163: 'descriptive', 164: 'original', 165: 'descriptive', 166: 'descriptive', 167: 'descriptive',
    168: 'descriptive', 169: 'descriptive', 170: 'descriptive', 171: 'descriptive', 172: 'descriptive',
    173: 'descriptive', 174: 'descriptive', 175: 'descriptive', 176: 'original', 177: 'original',
    178: 'descriptive', 179: 'descriptive', 180: 'original', 181: 'descriptive', 182: 'stub',
    183: 'descriptive', 184: 'descriptive', 185: 'descriptive', 186: 'descriptive', 187: 'descriptive',
    188: 'descriptive', 189: 'stub', 190: 'original', 191: 'descriptive', 192: 'descriptive',
    193: 'descriptive', 194: 'descriptive', 195: 'original', 196: 'descriptive', 197: 'descriptive',
    198: 'original', 199: 'original', 200: 'stub', 201: 'descriptive', 202: 'descriptive',
    203: 'descriptive', 204: 'descriptive', 205: 'descriptive', 206: 'descriptive', 207: 'descriptive',
    208: 'descriptive', 209: 'descriptive', 210: 'descriptive', 211: 'descriptive', 212: 'descriptive',
    213: 'descriptive', 214: 'descriptive', 215: 'descriptive', 216: 'descriptive', 217: 'descriptive',
    218: 'descriptive', 219: 'descriptive', 220: 'original', 221: 'original', 222: 'descriptive',
    223: 'descriptive', 224: 'descriptive', 225: 'descriptive', 226: 'descriptive', 227: 'descriptive',
    228: 'descriptive', 229: 'descriptive', 230: 'descriptive', 231: 'descriptive', 232: 'descriptive',
    233: 'descriptive', 234: 'descriptive', 235: 'descriptive', 236: 'descriptive', 237: 'descriptive',
    238: 'descriptive', 239: 'descriptive', 240: 'descriptive', 241: 'descriptive', 242: 'descriptive',
    243: 'descriptive', 244: 'descriptive', 245: 'descriptive', 246: 'original', 247: 'descriptive',
    248: 'descriptive', 249: 'original', 250: 'descriptive', 251: 'descriptive', 252: 'descriptive',
    253: 'descriptive', 254: 'descriptive', 255: 'descriptive', 256: 'descriptive', 257: 'descriptive',
    258: 'descriptive', 259: 'original', 260: 'descriptive', 261: 'original', 262: 'descriptive',
    263: 'descriptive', 264: 'descriptive', 265: 'original',
}

# scptCommandTable: (continue flag, tag, handler, operand grammar). A continue flag
# of 1 lets the dispatcher start the next instruction in the same frame.
OPS = (
    (1, 0x0000, 'scptCmdIf', 'IF'),  # 0
    (1, 0x0000, 'scptSTUB', 'STUB'),  # 1
    (1, 0x0000, 'scptSTUB', 'STUB'),  # 2
    (1, 0x0000, 'scptCmdSwitch', 'SWITCH'),  # 3
    (1, 0x0000, 'scptSTUB', 'STUB'),  # 4
    (1, 0x0000, 'scptCmdSetByte', 'E'),  # 5
    (1, 0x0000, 'scptCmdSetSystemVar', 'E'),  # 6
    (1, 0x0000, 'scptCmdSetFloat', 'E'),  # 7
    (1, 0x0000, 'scptSTUB', 'STUB'),  # 8
    (1, 0x0000, 'scptCmdSkipExpression', 'SKIP'),  # 9
    (1, 0x0000, 'scptCmdGoto', 'GOTO'),  # 10
    (1, 0x0000, 'scptCmdGosub', 'GOSUB'),  # 11
    (0, 0x0000, 'scptCmdReturnOrEnd', 'END'),  # 12
    (1, 0x0000, 'scptSTUB', 'STUB'),  # 13
    (1, 0x0000, 'scptSTUB', 'STUB'),  # 14
    (0, 0x0000, 'scptCmdYield', ''),  # 15
    (1, 0x0000, 'scptCmdWaitFrames', 'E'),  # 16
    (1, 0x0000, 'scptCmdSetFlag', 'E'),  # 17
    (1, 0x0000, 'scptCmdClearFlag', 'E'),  # 18
    (1, 0x0000, 'scptCmdToggleFlag', 'E'),  # 19
    (1, 0x0000, 'scptCmdInventoryAddItem', 'E'),  # 20
    (1, 0x0000, 'scptCmdInventoryRemoveItem', 'E'),  # 21
    (1, 0x0000, 'scptCmdHalt', 'HALT'),  # 22
    (0, 0x0000, 'scptCmdModelLoadWait', 'R'),  # 23
    (0, 0x0001, 'scptCmdPrint', 'R'),  # 24
    (0, 0x0001, 'scptCmdSelect1', 'E R'),  # 25
    (1, 0x0001, 'scptEnter', 'E'),  # 26
    (1, 0x0001, 'scptLetsTalk', 'E'),  # 27
    (1, 0x0002, 'scptDefMO', 'E4'),  # 28
    (0, 0x0002, 'scptPlayMO', 'E4'),  # 29
    (0, 0x0002, 'scptFace', 'E2'),  # 30
    (0, 0x0005, 'scptPutA', 'E8'),  # 31
    (0, 0x0005, 'scptPutP', 'E8'),  # 32
    (0, 0xFFFE, 'scptMVCB2', 'C *7'),  # 33
    (0, 0x0005, 'scptMVR', 'E C *9'),  # 34
    (0, 0x0005, 'scptMV', 'E C *9'),  # 35
    (0, 0x0005, 'scptRollA', 'E8'),  # 36
    (0, 0x0005, 'scptRollP', 'E8'),  # 37
    (0, 0x0002, 'scptCmdNecM', 'E5'),  # 38
    (0, 0x0002, 'scptNecA', 'E2'),  # 39
    (0, 0x0001, 'scptCmdCameraTrackActor', 'E3'),  # 40
    (1, 0x0001, 'scptRet', 'E'),  # 41
    (1, 0x0001, 'scptCl', 'E C *1'),  # 42
    (0, 0x0000, 'scptCmdMapChange', 'R'),  # 43
    (1, 0x0006, 'scptCmdHaltThread', 'HALT'),  # 44
    (0, 0x0001, 'scptCmdCameraCaptureGamePose', ''),  # 45
    (0, 0xFFFE, 'scptCmdCameraRotateTo', 'E4'),  # 46
    (0, 0xFFFE, 'scptCameraLookAtSmooth', 'E4'),  # 47
    (0, 0x0001, 'scptCmdSetSelector', 'E'),  # 48
    (0, 0xFFFE, 'scptCmdCameraSetFov', 'E'),  # 49
    (1, 0xFFFE, 'scptCmdCameraSetPose', 'E6'),  # 50
    (1, 0x0001, 'scptCmdSoundPlayRanked', 'E4'),  # 51
    (1, 0xFFFE, 'scptCmdCameraSetLookAt', 'E6'),  # 52
    (1, 0x0005, 'scptMVJ', 'E20'),  # 53
    (1, 0x0001, 'scptCmdSoundBankPairLoadStub', 'E R'),  # 54
    (1, 0x0001, 'scptCmdBgmRequest', 'E3'),  # 55
    (1, 0x0001, 'scptCmdBgmFadeOut', 'E'),  # 56
    (1, 0x0001, 'scptCmdInsertBackgroundUnsupported', 'STUB'),  # 57
    (1, 0x0001, 'scptCmdDeleteBackgroundUnsupported', 'STUB'),  # 58
    (0, 0x0001, 'scptCmdScreenFadeIn', 'E'),  # 59
    (0, 0x0001, 'scptCmdScreenFadeOut', 'E'),  # 60
    (0, 0x0004, 'scptHopen', 'E3'),  # 61
    (0, 0x0004, 'scptHclose', 'E2'),  # 62
    (0, 0x0004, 'scptHchange', 'E2'),  # 63
    (0, 0x0004, 'scptHread', 'E'),  # 64
    (0, 0x0004, 'scptHset', 'E'),  # 65
    (0, 0x0001, 'scptCmdSoundPlay', 'E3'),  # 66
    (0, 0x0001, 'scptKill', 'STUB'),  # 67
    (0, 0x0001, 'scptCmdSelectorFromPlayerState', ''),  # 68
    (0, 0x0001, 'scptCmdSoundBankLoadWait', 'R'),  # 69
    (0, 0x0001, 'scptCmdCameraPosition', 'E4'),  # 70
    (0, 0x0001, 'scptCmdCameraDisplacement', 'E4'),  # 71
    (0, 0x0001, 'scptCmdCameraDeferredFollow', 'E9'),  # 72
    (0, 0x0001, 'scptCmdCameraCollisionSearch', 'E10'),  # 73
    (0, 0x0001, 'scptCmdCameraPositionTargetOffset', 'E7'),  # 74
    (0, 0x0001, 'scptCmdCameraTargetOrbit', 'E12'),  # 75
    (0, 0x0001, 'scptCmdCameraRestoreSavedState', 'E'),  # 76
    (0, 0x0001, 'scptCmdPlayerPlace', 'E5'),  # 77
    (0, 0x0002, 'scptPlayColMO', 'E4'),  # 78
    (1, 0x0001, 'scptCmdFogSet', 'E7'),  # 79
    (1, 0x0001, 'scptCmdDisableFog', ''),  # 80
    (1, 0x0001, 'scptCmdSetPrimaryLight', 'E9'),  # 81
    (1, 0x0001, 'scptLightAmbientSet', 'E4'),  # 82
    (1, 0x0001, 'scptCmdSetDirectionalLight', 'E7'),  # 83
    (1, 0x0001, 'scptCmdSetPointLight', 'E10'),  # 84
    (1, 0x0001, 'scptUkisuguR', 'E C *1'),  # 85
    (1, 0x0001, 'scptCmdUkisugu1', 'E C *1'),  # 86
    (1, 0x0001, 'scptCmdUkinoru', 'E C *1'),  # 87
    (1, 0x0001, 'scptCmdUkitome', 'E C *1'),  # 88
    (0, 0x0005, 'scptMVF', 'E C *9'),  # 89
    (0, 0x0005, 'scptMVS', 'E C *9'),  # 90
    (1, 0x0001, 'scptCmdSetGroundObjectIds', 'E2'),  # 91
    (1, 0x0001, 'scptCmdSetEnvironmentPlayerSource', 'E'),  # 92
    (1, 0x0001, 'scptCmdSetEnvironmentVisibility', 'E'),  # 93
    (1, 0x0001, 'scptCmdSetEnvironmentSource', 'E'),  # 94
    (1, 0x0001, 'scptCmdCameraChasePosition', 'E7'),  # 95
    (1, 0x0001, 'scptCmdCameraChaseDisplacement', 'E7'),  # 96
    (1, 0x0001, 'scptChangeParts', 'E3'),  # 97
    (1, 0x0001, 'scptCmdTaskOn', 'C *1'),  # 98
    (1, 0x0001, 'scptCmdTaskOff', 'C *1'),  # 99
    (0, 0x0001, 'scptCmdTextChange', 'E2'),  # 100
    (1, 0x0001, 'scptCmdSoundStopExceptMusic', 'E'),  # 101
    (1, 0x0001, 'scptCmdSoundStop', 'E'),  # 102
    (1, 0x0001, 'scptCmdSoundStopEffects', ''),  # 103
    (1, 0xFFFE, 'scptCmdCameraShakeStart', 'E3'),  # 104
    (1, 0xFFFE, 'scptCmdCameraShakeFadeOut', 'E'),  # 105
    (1, 0x0001, 'scptParentOn', 'E9'),  # 106
    (1, 0x0001, 'scptParentOff', 'E2'),  # 107
    (1, 0x0005, 'scptMVSF', 'E C *9'),  # 108
    (1, 0x0001, 'scptCmdFogSetLevels', 'E9'),  # 109
    (1, 0x0001, 'scptCmdModelUnload', 'R'),  # 110
    (1, 0xFFFE, 'scptCmdCameraPlayObjectMotions', 'E2'),  # 111
    (1, 0x0001, 'scptCmdRequestBattle', 'E4'),  # 112
    (0, 0x0001, 'scptCmdWaitModelFileLoaded', 'R'),  # 113
    (0, 0x0001, 'scptCmdSetCollisionObjectKey', 'E2'),  # 114
    (0, 0x0001, 'scptCmdMapChangeFixed', ''),  # 115
    (0, 0x0001, 'scptCmdSoundCreateSequenceTask', 'E7'),  # 116
    (0, 0x0001, 'scptCmdCWait', 'E2'),  # 117
    (0, 0x0001, 'scptFin', 'E C *1'),  # 118
    (0, 0x0001, 'scptClF', 'E C *1'),  # 119
    (0, 0x0002, 'scptPlayMO3', 'E7'),  # 120
    (0, 0xFFFE, 'scptMVCA', 'C *7'),  # 121
    (0, 0x0001, 'scptCmdCameraOrbitAngles', 'E0 E4'),  # 122
    (0, 0xFFFE, 'scptCmdTrackUp', 'E2'),  # 123
    (0, 0xFFFE, 'scptCmdFovBlend', 'E2'),  # 124
    (0, 0xFFFE, 'scptCmdCameraCancelCommands', ''),  # 125
    (0, 0x0001, 'scptCmdCancelActorMoveCommands', 'C *1'),  # 126
    (0, 0x0001, 'scptCmdStopActorMotion', 'C *1'),  # 127
    (0, 0x0002, 'scptPlayMO2', 'E6'),  # 128
    (0, 0x0001, 'scptCmdDefer', 'E L'),  # 129
    (0, 0x0005, 'scptMV2', 'E C *7'),  # 130
    (0, 0x0001, 'scptCmdLightAmbientKeys', 'C *4'),  # 131
    (0, 0x0001, 'scptCmdLightDirectionalKeys', 'C *7'),  # 132
    (0, 0x0001, 'scptCmdLightPointKeys', 'C E *9'),  # 133
    (0, 0x0002, 'scptCmdProll', 'E7'),  # 134
    (0, 0x0001, 'scptCmdActorDepthTest', 'E C *1'),  # 135
    (0, 0x0005, 'scptCmdScale', 'E5'),  # 136
    (0, 0x0001, 'scptCmdPlayerModelSwap', 'E'),  # 137
    (0, 0x0001, 'scptCmdSaveMenu', ''),  # 138
    (0, 0xFFFE, 'scptMVCALP', 'C *7'),  # 139
    (0, 0x0001, 'scptCmdFadeInGray', 'E'),  # 140
    (0, 0x0001, 'scptCmdFadeOutGray', 'E'),  # 141
    (0, 0x0001, 'scptCmdFadeInColor', 'E5'),  # 142
    (0, 0x0001, 'scptCmdStall', 'HALT'),  # 143
    (0, 0x0001, 'scptCmdPrintMessage', 'R E'),  # 144
    (0, 0x0001, 'scptCmdRandomVariable', 'E'),  # 145
    (0, 0x0001, 'scptActorTransformGet', 'E'),  # 146
    (0, 0x0001, 'scptCmdSoundCreateCameraEmitter', 'E10'),  # 147
    (0, 0x0001, 'scptCmdLightPrimaryKeys', 'C *9'),  # 148
    (0, 0x0001, 'scptCmdEnterResourceActors', 'E'),  # 149
    (0, 0x0001, 'scptCmdReleaseResourceActors', 'E'),  # 150
    (0, 0x0001, 'fn_801FF380', 'E2'),  # 151
    (0, 0x0001, 'scptCmdActorRestoreHome', 'C *1'),  # 152
    (1, 0x0001, 'scptCmdSetVibrationPattern', 'C *3stop'),  # 153
    (0, 0x0001, 'scptCmdOpenTreasure', 'E'),  # 154
    (0, 0x0001, 'scptCmdSelect', 'E R E'),  # 155
    (0, 0x0001, 'scptCmdRestorePlayerPose', ''),  # 156
    (1, 0x0001, 'scptCmdPartyMemberAdd', 'E'),  # 157
    (1, 0x0001, 'scptCmdPartyOutMember', 'E'),  # 158
    (0, 0xFFFE, 'scptMVCA3', 'C *8'),  # 159
    (0, 0x0001, 'scptCmdPlayerPlacePose', 'E7'),  # 160
    (0, 0x0005, 'scptCmdActorMoveTimedCurveWithRotation', 'E C *9'),  # 161
    (1, 0x0001, 'fn_80205E48', 'E0'),  # 162
    (1, 0x0001, 'scptCmdCameraFrameActor', 'E0 E8'),  # 163
    (1, 0x0001, 'scptCmdHclr', 'E2'),  # 164
    (1, 0x0001, 'scptCmdSbScene', 'E19'),  # 165
    (1, 0x0001, 'scptCmdSbSetShipOrCameraPath', 'E2'),  # 166
    (1, 0x0001, 'scptCmdSbBeginCommandMenu', ''),  # 167
    (1, 0x0001, 'scptCmdDisableAutomaticBrightness', 'E'),  # 168
    (1, 0x0001, 'scptCmdSetModelCaptureRegion', 'E4'),  # 169
    (1, 0x0001, 'scptCmdSbRunClock', ''),  # 170
    (1, 0x0001, 'scptCmdSbStopClock', ''),  # 171
    (1, 0x0001, 'scptCmdSbSceneTableStart', 'E'),  # 172
    (1, 0x0001, 'scptCmdSbSceneTableEnd', 'E'),  # 173
    (1, 0x0001, 'scptCmdSbSetCurrentScene', 'E'),  # 174
    (0, 0x0001, 'scptCmdActorParticleEffect', 'E2'),  # 175
    (0, 0x0001, 'scptCmdPartsScale', 'E6'),  # 176
    (0, 0x0001, 'scptGetHakken', 'E13'),  # 177
    (1, 0x0001, 'scptCmdCameraTrackActorFromPosition', 'E8'),  # 178
    (1, 0x0001, 'scptCmdCameraDisplacementResetPitch', 'E4'),  # 179
    (0, 0x0001, 'scptHSetTask', 'E'),  # 180
    (0, 0x0001, 'scptCmdShopOpen', 'E'),  # 181
    (0, 0x0001, 'scptSTUB', 'STUB'),  # 182
    (1, 0x0001, 'scptCmdItemCountGet', 'E'),  # 183
    (1, 0x0001, 'scptCmdCameraSetGridView', 'E2'),  # 184
    (1, 0x0001, 'scptCmdShowFlightHud', 'E'),  # 185
    (1, 0x0001, 'scptCmdHideFlightHud', 'E'),  # 186
    (1, 0x0001, 'scptCmdShowFlightHudExtra', 'E'),  # 187
    (1, 0x0001, 'scptCmdHideFlightHudExtra', 'E'),  # 188
    (0, 0x0001, 'scptSTUB', 'STUB'),  # 189
    (1, 0x0001, 'scptMapDefMO', 'E3'),  # 190
    (1, 0x0001, 'scptCmdSbGetInfo', 'E'),  # 191
    (1, 0x0001, 'fn_80214D6C', 'E'),  # 192
    (1, 0x0001, 'fn_80214CDC', 'E'),  # 193
    (1, 0x0001, 'fn_80214C04', 'E2'),  # 194
    (0, 0x0001, 'scptKeyWait', 'E2'),  # 195
    (1, 0x0001, 'scptCmdCameraKeepState', ''),  # 196
    (1, 0x0001, 'scptCmdSbSetCameraRootTasks', 'E2'),  # 197
    (1, 0x0001, 'scptCmdSetShadow', 'E2'),  # 198
    (1, 0x0001, 'scptCmdReSetShadow', 'E'),  # 199
    (0, 0x0001, 'scptSTUB', 'STUB'),  # 200
    (1, 0x0001, 'scptCmdPartyRestoreHp', ''),  # 201
    (1, 0x0001, 'scptCmdPartyRestoreMp', ''),  # 202
    (0, 0x0001, 'scptCmdSoundEmitterStop', 'E'),  # 203
    (1, 0x0001, 'fn_80214B28', 'E2'),  # 204
    (1, 0x0001, 'fn_80214AA0', 'E'),  # 205
    (1, 0x0001, 'scptCmdSbGetFrame', ''),  # 206
    (1, 0x0001, 'scptCmdSequenceVolumeFade', 'E3'),  # 207
    (1, 0x0001, 'scptCmdSbEnableCameraMotion', ''),  # 208
    (1, 0x0001, 'scptCmdSbDisableCameraMotion', ''),  # 209
    (1, 0x0001, 'scptCmdSbEnterBattleScript', 'R'),  # 210
    (1, 0x0001, 'scptCmdSbReturnToFieldScript', ''),  # 211
    (1, 0x0001, 'scptCmdSbCommandEnemy', 'E5'),  # 212
    (1, 0x0001, 'scptCmdSbSetMenuOptions', 'E17'),  # 213
    (0, 0x0001, 'scptCmdMapChangeReset', 'R'),  # 214
    (1, 0x0001, 'scptCmdStreamPrepare', 'E R'),  # 215
    (1, 0x0001, 'scptCmdStartPreparedStream', 'E'),  # 216
    (1, 0x0001, 'scptCmdSonarUiMode', 'E'),  # 217
    (1, 0x0001, 'scptCmdCrewJoin', 'E'),  # 218
    (1, 0x0001, 'scptCmdSkyMapConvert', 'E'),  # 219
    (1, 0x0001, 'scptParentOnD', 'E9'),  # 220
    (1, 0x0001, 'scptParentOffD', 'E2'),  # 221
    (1, 0x0001, 'scptCmdShipSetType', 'E'),  # 222
    (1, 0x0001, 'scptCmdSbSetCameraPhaseTable', 'E25'),  # 223
    (1, 0x0001, 'scptCmdSbDefineCamera', 'E25'),  # 224
    (1, 0x0001, 'scptCmdSbSetSceneRoute', 'E7'),  # 225
    (1, 0x0001, 'scptCmdSbSetMenuRows', 'E2'),  # 226
    (1, 0x0001, 'scptCmdPartyRemoveMemberAndEquipment', 'E'),  # 227
    (1, 0x0001, 'scptCmdPartySwapBackup', ''),  # 228
    (1, 0x0001, 'scptCmdPartyMergeBackup', ''),  # 229
    (1, 0x0001, 'scptCmdCameraMode11Displacement', 'E7'),  # 230
    (0, 0x0001, 'scptCmdOpenRankedShop', 'E'),  # 231
    (1, 0x0001, 'scptCmdSbSetCameraGroup', 'E14'),  # 232
    (0, 0x0001, 'scptCmdGiveFixedItemOnce', 'E2'),  # 233
    (0, 0x0001, 'scptCmdNop', ''),  # 234
    (1, 0x0001, 'scptCmdMinimapSelect', 'E'),  # 235
    (1, 0x0001, 'scptCmdSetMinimapMarker', 'E6'),  # 236
    (0, 0x0001, 'scptCmdExitFieldToTitle', ''),  # 237
    (0, 0x0001, 'scptCmdSkyMapWarp', 'E3'),  # 238
    (1, 0x0001, 'scptCmdSetRumbleFadeDivisor', 'E'),  # 239
    (1, 0x0001, 'scptCmdScreenEffectStart', 'E6'),  # 240
    (1, 0x0001, 'scptCmdScreenEffectStop', ''),  # 241
    (1, 0x0001, 'scptCmdPartySkillFlag', 'E3'),  # 242
    (0, 0x0001, 'scptCmdSoundCreatePlayerEmitter', 'E10'),  # 243
    (0, 0x0001, 'scptCmdAwardItemOnce', 'E2'),  # 244
    (1, 0x0001, 'scptCmdTaskOnListContinue', 'C *1'),  # 245
    (1, 0x0001, 'scptCmdTaskOffListContinue', 'C *1'),  # 246
    (0, 0x0001, 'scptCmdSoundStopAll', ''),  # 247
    (0, 0x0001, 'scptCmdSoundBankLoadAsync', 'R'),  # 248
    (1, 0x0001, 'scptNormalFace', 'E2'),  # 249
    (0, 0x0001, 'scptCmdSoundBankWaitIdle', 'R'),  # 250
    (1, 0x0001, 'scptCmdDirectionalLightFlicker', 'E2'),  # 251
    (1, 0x0001, 'scptCmdAmbientLightFlicker', 'E2'),  # 252
    (1, 0x0001, 'scptCmdPointLightFlicker', 'E3'),  # 253
    (1, 0x0001, 'scptCmdSbShowTurnHud', ''),  # 254
    (1, 0x0001, 'scptCmdSbHideTurnHud', ''),  # 255
    (0, 0x0001, 'scptSkipExpression', 'E'),  # 256
    (1, 0x0001, 'scptCmdSbExitToScript', 'R'),  # 257
    (1, 0x0001, 'scptCmdDeleteTaskList', 'C *1'),  # 258
    (0, 0x0001, 'scptCmdProgressMessage', 'E'),  # 259
    (0, 0x0001, 'scptCmdShipRestoreHp', ''),  # 260
    (0, 0x0001, 'scptCmdDiscoveryCountMessage', ''),  # 261
    (0, 0x0001, 'scptCmdFadeOutColor', 'E5'),  # 262
    (0, 0x0001, 'scptCmdSbCallHook', 'C *1'),  # 263
    (0, 0x0005, 'scptCmdActorChildSetPose', 'E8'),  # 264
    (0, 0x0001, 'scptCmdMessageWithTitleList', 'E R'),  # 265
)
assert len(OPS) == COUNT


class ScriptError(ValueError):
    pass


def swap(word):
    return struct.unpack('<I', struct.pack('>I', word))[0]


def parse_file(data):
    """Directory and code of a decompressed SCT file.

    Returns (version, labels, words): labels are (index, code byte offset);
    names are not returned.
    """
    if len(data) < 12:
        raise ScriptError('short SCT header')
    version = struct.unpack_from('>4H', data, 0)
    count = struct.unpack_from('>I', data, 8)[0]
    base = 12 + 20 * count
    if base > len(data):
        raise ScriptError('directory exceeds file')
    labels = [(i, struct.unpack_from('>I', data, 12 + 20 * i)[0]) for i in range(count)]
    code = data[base:]
    words = struct.unpack('>%dI' % (len(code) // 4), code[:len(code) // 4 * 4])
    return version, labels, words


def expression(words, k, at_opcode=False, ignored=None):
    """Index after one expression operand starting at word k.

    scptAnarize consumes a lone sentinel word, or words up to and including
    0x1D: 0..22 are operators, 0x04000000 is followed by a float word, other
    words >= 0x08000000 are literals or variables, and the rest (23..0x03FFFFFF)
    are ignored by the evaluator. Without an `ignored` counter such words are
    rejected, which keeps trial decoding strict.
    """
    if not at_opcode and words[k] in SENTINELS:
        return k + 1
    start = k
    if at_opcode:
        k += 1
    while True:
        w = words[k]
        if w == TERM:
            return k + 1
        if 0x04000000 <= w < 0x08000000:
            k += 2
        elif w <= 22 or w >= 0x08000000:
            k += 1
        elif ignored is not None:
            ignored[w] += 1
            k += 1
        else:
            raise ScriptError('word %08x is ignored by the evaluator (expression at %d)' % (w, start))


def literal(words, k, end):
    """Value of an expression made of one literal, else None."""
    if end - k == 3 and 0x04000000 <= words[k] < 0x08000000 and words[k + 2] == TERM:
        return struct.unpack('>f', struct.pack('>I', words[k + 1]))[0]
    if end - k == 2 and 0x08000000 <= words[k] < 0x10000000 and words[k + 1] == TERM:
        high = (words[k] >> 8) & 0xFFFF
        return (high - 0x10000 if high & 0x8000 else high) + (words[k] & 0xFF) / 255.0
    return None


def relative(k, value):
    """Byte address of `value` added to the address of word k (wrapping)."""
    return (k * 4 + value) & M32


class Instruction:
    __slots__ = ('start', 'end', 'op', 'parallel', 'swapped', 'targets', 'pointers', 'block',
                 'text', 'falls', 'notes', 'operands')

    def __init__(self, start):
        self.start = start
        self.parallel = False
        self.swapped = False
        self.targets = []    # word indices of branch targets
        self.pointers = []   # byte addresses of text blocks or names
        self.block = None    # (first, end) words of a deferred block
        self.text = None     # (first, end) words of message text
        self.falls = True
        self.notes = []
        self.operands = []   # (kind, first word, end word)


def _grammar(op):
    tokens = []
    for t in OPS[op][3].split():
        if t[0] == 'E' and t[1:].isdigit() and t != 'E0':
            tokens.extend(['E'] * int(t[1:]))
        else:
            tokens.append(t)
    return tokens


def _operands(words, k, ins, ignored):
    tokens = _grammar(ins.op)
    count = None
    i = 0
    while i < len(tokens):
        t = tokens[i]
        i += 1
        if t.startswith('*'):
            stop = t.endswith('stop')
            size = int(t[1:-4] if stop else t[1:])
            if count == 0x10000:
                ins.notes.append('count 0x10000 (no list)')
                count = 0
            for n in range(count):
                first = k
                for _ in range(size):
                    a = k
                    k = expression(words, k, ignored=ignored)
                    ins.operands.append(('E', a, k))
                if stop:
                    value = literal(words, ins.operands[-1][1], k)
                    if value is None:
                        ins.notes.append('op 153 entry %d has a computed frame count' % n)
                    elif int(value) & 0xFFFF == 0:
                        if n != count - 1:
                            ins.notes.append('op 153 stops before its last entry')
                        break
                del first
        elif t == 'E':
            a = k
            k = expression(words, k, ignored=ignored)
            ins.operands.append(('E', a, k))
        elif t == 'E0':
            a = k - 1
            k = expression(words, k - 1, at_opcode=True, ignored=ignored)
            ins.operands.append(('E', a, k))
        elif t == 'R':
            ins.pointers.append(relative(k, words[k]))
            ins.operands.append(('R', k, k + 1))
            k += 1
        elif t == 'W':
            ins.operands.append(('W', k, k + 1))
            k += 1
        elif t == 'C':
            count = words[k]
            if count > 0x10000:
                raise ScriptError('implausible count %08x' % count)
            ins.operands.append(('C', k, k + 1))
            k += 1
        elif t == 'L':
            length = words[k]
            if length & 3 or length > 0x10000:
                raise ScriptError('bad deferred block length %08x' % length)
            ins.block = (k + 1, k + 1 + length // 4)
            ins.operands.append(('L', k, k + 1 + length // 4))
            k += 1 + length // 4
        else:
            raise ScriptError('bad grammar token %r' % t)
    return k


def instruction(words, k, ignored=None):
    """Decode the instruction at word k."""
    ins = Instruction(k)
    if words[k] == PREFIX:
        ins.parallel = True
        k += 1
    op = words[k]
    if op > 0x10000:
        # scptDispatchCommand byte-swaps an opcode word above 0x10000 in place
        op = swap(op)
        ins.swapped = True
    if op >= COUNT:
        raise ScriptError('opcode %08x out of range' % words[k])
    ins.op = op
    k += 1
    kind = OPS[op][3]
    if kind == 'STUB':
        raise ScriptError('error-stub opcode %d' % op)
    if kind == 'HALT':
        ins.falls = False
    elif kind == 'SKIP':
        while words[k] != TERM:
            k += 1
        k += 1
        nxt = words[k] if k < len(words) else 0
        if nxt > 0x10000 and swap(nxt) >= COUNT:
            # a message block: text follows the header, up to a NUL byte
            raw = struct.pack('>%dI' % min(len(words) - k, 8192), *words[k:k + 8192])
            nul = raw.find(b'\0')
            if nul < 0:
                raise ScriptError('unterminated text block')
            ins.text = (k, k + nul // 4 + 1)
            k = ins.text[1]
            ins.falls = False
    elif kind == 'IF':
        a = k
        k = expression(words, k, ignored=ignored)
        ins.operands.append(('E', a, k))
        ins.targets.append(relative(k, words[k] & ~3) // 4)
        ins.operands.append(('J', k, k + 1))
        k += 1
    elif kind == 'SWITCH':
        a = k
        k = expression(words, k, ignored=ignored)
        ins.operands.append(('E', a, k))
        count = words[k]
        if count > 0x1000:
            raise ScriptError('implausible switch count %08x' % count)
        ins.operands.append(('C', k, k + 1))
        k += 1
        for i in range(count):
            if words[k] == M32 and i != count - 1:
                ins.notes.append('switch default is not the last case')
            ins.targets.append(relative(k + 1, words[k + 1] & ~3) // 4)
            ins.operands.append(('case', k, k + 2))
            k += 2
    elif kind == 'GOTO':
        w = words[k]
        if 0x10000 < w < 0xFFFF0000:
            # scptCmdGoto byte-swaps such an offset before using it
            if relative(k, swap(w) & ~3) // 4 < len(words):
                w = swap(w)
                ins.notes.append('goto offset stored little-endian')
            else:
                ins.notes.append('goto offset big-endian beyond 64 KiB: the runtime swap misreads it')
        ins.targets.append(relative(k, w & ~3) // 4)
        ins.operands.append(('J', k, k + 1))
        ins.falls = False
        k += 1
    elif kind == 'GOSUB':
        ins.targets.append(relative(k, words[k] & ~3) // 4)
        ins.operands.append(('J', k, k + 1))
        k += 1
    elif kind == 'END':
        ins.falls = False
    else:
        k = _operands(words, k, ins, ignored)
    ins.end = k
    return ins


def _decodes_as_run(words, first, end):
    k = first
    try:
        while k < end:
            k = instruction(words, k).end
    except (ScriptError, IndexError):
        return False
    return k == end


def walk(words, labels):
    """Decode everything reachable from the labels and classify the rest.

    labels: code byte offsets. Returns (instructions by start, report dict).
    """
    stats = collections.Counter()
    problems = []
    ignored = collections.Counter()
    found = {}
    blocks = []
    work = [(off // 4, False) for off in labels]
    while work:
        k, in_block = work.pop()
        if k in found:
            continue
        if not 0 <= k < len(words):
            problems.append((k, 'branch target outside the code'))
            continue
        try:
            ins = instruction(words, k, ignored)
        except (ScriptError, IndexError) as exc:
            problems.append((k, str(exc)))
            continue
        found[k] = ins
        stats['instructions'] += 1
        stats['parallel prefixes'] += ins.parallel
        stats['little-endian opcodes'] += ins.swapped
        for note in ins.notes:
            stats[note] += 1
        if ins.text:
            stats['text blocks'] += 1
        if ins.block:
            blocks.append(ins.block)
            work.append((ins.block[0], True))
        work.extend((t, False) for t in ins.targets)
        if in_block:
            # scptUpdate runs a deferred job with scptDispatchCommand(..., 1): one instruction
            if ins.targets:
                problems.append((k, 'branch inside a deferred block'))
            continue
        if ins.falls:
            work.append((ins.end, False))
    # deferred blocks: one instruction, possibly followed by a little-endian copy
    nested = set()
    for first, end in blocks:
        nested.add(first)
        head = found.get(first)
        if head is None or head.end == end:
            continue
        rest = [swap(w) for w in words[head.end:end]]
        if _decodes_as_run(rest, 0, len(rest)):
            stats['deferred blocks with extra little-endian instructions'] += 1
        else:
            problems.append((first, 'deferred block holds more than one instruction'))
    # overlaps and coverage
    kind = bytearray(len(words))   # 1 instruction, 2 text, 3 name
    last_end = -1
    for s in sorted(found):
        ins = found[s]
        if s not in nested:
            if s < last_end:
                problems.append((s, 'instruction starts inside another'))
            last_end = max(last_end, ins.end)
        for i in range(s, min(ins.end, len(words))):
            kind[i] = 1
        if ins.text:
            for i in range(*ins.text):
                kind[i] = 2
    raw = struct.pack('>%dI' % len(words), *words)
    for ins in found.values():
        for addr in ins.pointers:
            k = addr // 4
            if addr >= len(raw):
                problems.append((ins.start, 'pointer outside the file'))
            elif addr % 4 == 0 and k in found and found[k].text:
                stats['pointers to text blocks'] += 1
            elif kind[k] in (0, 3):
                stats['pointers to names'] += 1
                nul = raw.find(b'\0', addr)
                for i in range(k, min(len(words), (nul if nul >= 0 else len(raw)) // 4 + 1)):
                    kind[i] = 3
            else:
                problems.append((ins.start, 'pointer into an instruction'))
    i = 0
    gap_kinds = collections.Counter()
    while i < len(words):
        if kind[i]:
            stats[('code', 'text', 'names')[kind[i] - 1] + ' words'] += 1
            i += 1
            continue
        j = i
        while j < len(words) and not kind[j]:
            j += 1
        piece = raw[i * 4:j * 4]
        if not piece.strip(b'\0'):
            gap_kinds['zero padding'] += j - i
        elif all(32 <= c < 127 or c == 0 for c in piece) and i and kind[i - 1] == 3:
            gap_kinds['unreferenced names'] += j - i
        elif _decodes_as_run(words, i, j):
            gap_kinds['unreachable code'] += j - i
        elif _decodes_as_run([swap(w) for w in words[i:j]], 0, j - i):
            gap_kinds['unreachable little-endian code'] += j - i
        else:
            gap_kinds['unclassified'] += j - i
        i = j
    report = dict(stats)
    report['unreached words'] = dict(gap_kinds)
    report['ignored expression words'] = sum(ignored.values())
    report['problems'] = problems
    return found, report


def operand_text(words, kind, first, end, base=0):
    """Render one operand without game text: expressions as RPN tokens."""
    if kind == 'E':
        out = []
        k = first
        while k < end:
            w = words[k]
            if k == first and w in SENTINELS and end == first + 1:
                out.append('default')
            elif w == TERM:
                pass
            elif 0x04000000 <= w < 0x08000000:
                out.append('%g' % struct.unpack('>f', struct.pack('>I', words[k + 1]))[0])
                k += 1
            elif 0x08000000 <= w < 0x10000000:
                out.append('%g' % literal(words, k, k + 2) if words[k + 1] == TERM else '%08x' % w)
            elif w >= 0x50000000:
                out.append('sys[%d]' % (w & 0xFFFFFF))
            elif w >= 0x40000000:
                out.append('float[%d]' % (w & 0xFFFFFF))
            elif w >= 0x20000000:
                out.append('flag[0x%x]' % (w & 0xFFFFFF))
            elif w >= 0x10000000:
                out.append('byte[0x%x]' % (w & 0xFFFFFF))
            elif w <= 22:
                out.append(OPERATORS[w])
            else:
                out.append('?%x' % w)
            k += 1
        return '(' + ' '.join(out) + ')'
    if kind == 'J':
        return '-> %d' % (relative(first, words[first] & ~3) // 4)
    if kind == 'R':
        return '@%d' % relative(first, words[first])
    if kind in ('W', 'C'):
        return '#%d' % words[first]
    if kind == 'case':
        value = words[first]
        return '%s->%d' % ('default' if value == M32 else value,
                           relative(first + 1, words[first + 1] & ~3) // 4)
    if kind == 'L':
        return '[block %d words]' % (end - first - 1)
    return kind


def disassemble(words, labels, first=None, last=None):
    """Lines of a listing; text and names are shown by length only."""
    found, _ = walk(words, [off for _, off in labels])
    by_word = collections.defaultdict(list)
    for index, off in labels:
        by_word[off // 4].append(index)
    lines = []
    for s in sorted(found):
        if (first is not None and s < first) or (last is not None and s > last):
            continue
        ins = found[s]
        if s in by_word:
            lines.append('label %s:' % ','.join('#%d' % i for i in by_word[s]))
        name = NAMES.get(ins.op, 'op%d' % ins.op)
        parts = [operand_text(words, *o) for o in ins.operands]
        if ins.text:
            parts.append('<text %d bytes>' % ((ins.text[1] - ins.text[0]) * 4))
        flags = ('&' if ins.parallel else ' ') + ('~' if ins.swapped else ' ')
        lines.append('%7d %s %s %s' % (s, flags, name, ' '.join(parts)))
    return lines


def verify_corpus(items):
    """items: iterable of (name, decompressed data). Aggregate report."""
    total = collections.Counter()
    unreached = collections.Counter()
    usage = collections.Counter()
    files_per_op = collections.defaultdict(int)
    versions = collections.Counter()
    problems = []
    files = 0
    for name, data in items:
        files += 1
        version, labels, words = parse_file(data)
        versions[version] += 1
        found, report = walk(words, [off for _, off in labels])
        total['words'] += len(words)
        total['labels'] += len(labels)
        for key, value in report.items():
            if key == 'unreached words':
                unreached.update(value)
            elif key == 'problems':
                problems.extend((name, k, msg) for k, msg in value)
            else:
                total[key] += value
        seen = collections.Counter(ins.op for ins in found.values())
        usage.update(seen)
        for op in seen:
            files_per_op[op] += 1
    return dict(files=files, versions={'%d.%d.%d.%d' % v: n for v, n in sorted(versions.items())},
                totals=dict(total), unreached_words=dict(unreached),
                opcode_uses={op: [usage[op], files_per_op[op]] for op in range(COUNT)},
                unused_opcodes=[op for op in range(COUNT) if not usage[op]],
                problems=problems)
