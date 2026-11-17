#include "game/battle/b_escape_check.h"

extern s32 rand(void);
extern s32 playerCalcRank(void);
extern s32 lbl_80347344;
extern bEscapeEncounterStateView *lbl_80347390;
extern bEscapePlayerStateView lbl_8030B7F4;
extern const bEscapeRankBonusView lbl_802C8E54[24];
extern bEscapeActorStatsView *lbl_80309DE4[];

s32 bRollEscapeSuccess(s32 actorSlot)
{
    s32 escapeRoll = rand() % 101;
    s32 escapeChance;

    if (actorSlot < 4) {
        if (lbl_80347344 == 2) return 1;
        escapeChance = lbl_80347390->partyEscapeChanceOverride;
        if (escapeChance == -1) {
            s8 characterId = lbl_8030B7F4.slots.partyMembers[actorSlot];
            s32 baseEscapeChance = 80 - lbl_80347390->escapeDifficulty;
            escapeChance = 4 * lbl_8030B7F4.characters[characterId].level + baseEscapeChance;
            if (lbl_8030B7F4.slots.partyMembers[actorSlot] == 0)
                escapeChance += lbl_802C8E54[(s8)playerCalcRank()].escapeChanceBonus;
        }
    } else {
        escapeChance = lbl_80347390->enemyEscapeChanceOverride;
        if (escapeChance == -1) {
            s32 partyToEnemyStatPercent = lbl_80309DE4[0]->unk88 * 100;
            partyToEnemyStatPercent /= lbl_80309DE4[actorSlot]->unk88;
            escapeChance = 200 - partyToEnemyStatPercent;
        }
    }
    return escapeRoll <= escapeChance;
}
