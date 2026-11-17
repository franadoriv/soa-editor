#ifndef GAME_MODEL_ACTOR_DRAW_H
#define GAME_MODEL_ACTOR_DRAW_H

#include "types.h"

/* [V] Field widths and array strides below are from GEAE8P loads/stores in
 * itemGetEffectValueByKind, inventoryGetItemCount..inventoryCompareEntriesBySortA. Names describe access roles only. */
typedef struct E4C70Effect {
    s8 kind;
    u8 reserved;
    s16 value;
} E4C70Effect;

typedef struct E4C70Item20 {
    u8 prefix[0x11];
    s8 owner;
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u8 reserved15;
    u16 value;
    s16 base18;
    s16 base1A;
    E4C70Effect effect;
} E4C70Item20;

typedef struct E4C70Item28 {
    u8 prefix[0x11];
    s8 owner;
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u8 reserved15;
    u16 value;
    E4C70Effect effects[4];
} E4C70Item28;

typedef struct E4C70Item24A {
    u8 prefix[0x11];
    u8 flags;
    s8 effect;
    u8 magnitude;
    s8 consume;
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u16 value;
    u8 reserved1A[2];
    s16 amount;
    u8 reserved1E[6];
} E4C70Item24A;

typedef struct E4C70Item16 {
    u8 prefix[0x11];
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u16 value;
} E4C70Item16;

typedef struct E4C70Item24B {
    u8 prefix[0x11];
    s8 owner;
    u8 kind;
    u8 reserved13;
    s16 base14;
    s16 base16;
    u8 reserved18[2];
    E4C70Effect effect;
    u16 value;
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u8 tail;
} E4C70Item24B;

typedef struct E4C70Item28B {
    u8 prefix[0x11];
    s8 owner;
    E4C70Effect effects[4];
    u16 value;
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u8 tail;
} E4C70Item28B;

typedef struct E4C70Item24C {
    u8 prefix[0x11];
    u8 flags;
    u8 effect;
    u8 reserved13;
    s8 consume;
    u8 reserved15;
    u16 value;
    u8 queryByte;
    u8 sortA;
    u8 sortB;
    u8 reserved1B;
    s16 amount;
    u8 reserved1E[6];
} E4C70Item24C;

typedef struct E4C70InventoryEntry {
    s16 item;
    s8 count;
    u8 reserved;
} E4C70InventoryEntry;

typedef union E4C70Inventory {
    E4C70InventoryEntry entries[510];
    struct {
        E4C70InventoryEntry inventory0[0x50];
        E4C70InventoryEntry inventory1[0x50];
        E4C70InventoryEntry inventory2[0x50];
        E4C70InventoryEntry inventory3[0x50];
        E4C70InventoryEntry inventory4[0x50];
        E4C70InventoryEntry inventory7[0x1E];
        E4C70InventoryEntry inventory5[0x28];
        E4C70InventoryEntry inventory6[0x28];
    } groups;
} E4C70Inventory;

typedef struct E4C70Character {
    u8 name[11];
    s8 level;
    u8 unkC;
    s8 currentMP;
    s8 maximumMP;
    u8 unkF;
    s16 equipment0;
    s16 equipment1;
    s16 equipment2;
    s16 tier;
    s16 current;
    s16 maximum;
    s16 stat1C;
    s16 stat1E;
    s16 stat20;
    s16 stat22;
    u32 experience;
    f32 mpGrowth;
    u8 learned[8];
    s8 skillLevels[6];
    s16 stats[5];
    s32 skillExperience[6];
} E4C70Character;

typedef struct E4C70Party {
    s8 members[5];
    u8 count;
    u8 kind;
    s8 stage;
    s8 progress;
    u8 name[17];
    s16 value1A;
    s16 value1C;
    s16 value1E;
    s16 value20;
    u8 reserved22[2];
    u32 money;
    u32 value28;
    E4C70Inventory inventory;
    u8 trailing[8];
} E4C70Party;

typedef struct E4C70GameState {
    E4C70Character characters[8];
    u8 reserved2E0[0x48];
    s8 party[5];
    u8 reserved32D[0x1B];
    s16 unk348;
    u8 reserved34A[2];
    s32 unk34C;
    s32 unk350;
    E4C70Inventory inventory;
    u8 eventB4C;
    u8 reservedB4D[2];
    u8 transition;
    u8 flagsB50;
    u8 reservedB51[0xF7];
    E4C70Party backup;
    u8 reserved1474[0xF4];
    s8 vehicleKind;
    u8 vehicleUpgrade;
    u8 reserved156A[0x12];
    s32 vehicleCurrent;
    s16 vehicleEquipment0[5];
    s16 vehicleEquipment1[3];
} E4C70GameState;

/* [V] actorSequenceSetCursor/801E5F1C access all fields of this sequence header. */
typedef struct actorDrawSequence {
    s16 current;
    s16 count;
    const u32 *table;
    u32 wrapped;
    s16 cursor;
    s16 timer;
    s16 delay;
    s16 step;
} actorDrawSequence;

typedef struct actorMotion {
    const void **data;
    u32 frameCount;
    u16 channels;
    u16 format;
} actorMotion;

typedef struct actorMotionTable {
    u32 count;
    actorMotion *entries[1];
} actorMotionTable;

typedef struct actorModelResources {
    u8 prefix[0x10];
    struct actorModelHeader *header;
    struct moonfishModelResources *resources;
    u8 reserved18[4];
    actorMotionTable *motions;
    void *texture;
    u8 reserved24[0x20];
    f32 origin[3];
} actorModelResources;

typedef struct actorWork {
    s32 unk0;
    s32 kind;
    s32 unk8;
    u8 reservedC[8];
    u32 mask;
    u32 flags;
    f32 color[4];
    u32 fogEnabled;
    u32 sourceBlend;
    u32 destinationBlend;
    f32 translation[3];
    u32 angles[3];
    f32 scale[3];
    f32 velocity[3];
    u32 angularVelocity[3];
    u16 flags74;
    u8 reserved76[2];
    u8 reserved78[0x3C];
    f32 pivot[3];
    u32 orientation[3];
    u8 reservedCC[0x18];
    void *model;
    actorMotion *motion;
    void *secondaryMotion;
    actorMotion *previousMotion;
    void *previousSecondaryMotion;
    u8 reservedF8[8];
    actorMotion *textureList;
    f32 previousPosition[3];
    u32 previousAngles[3];
    u8 reserved11C[0x48];
    f32 movementSpeed;
    s16 state;
    u8 reserved16A[2];
    s16 usePivotTransform;
    s16 billboard;
    u16 motionIndex;
    u16 desiredMotion;
    u16 reserved174;
    u16 drawMode;
    u16 reserved178;
    u16 id;
    u32 field17C;
    s32 wait;
    s32 hidden;
    u8 reserved188[4];
    f32 frame;
    f32 speed;
    u8 reserved194[4];
    s32 wrapped;
    s32 motionBlendComplete;
    f32 previousFrame;
    f32 blend;
    f32 blendStep;
    void *drawData;
    actorDrawSequence *sequence;
    u32 field1B4[2];
    void *collision;
    u8 reserved1C0[8];
    actorModelResources *modelData;
    u8 reserved1CC[0x20];
    s8 phase;
    s8 phaseTimer;
    u8 savedMotion;
    u8 reserved1EF[0xD];
    s16 timer;
    s16 timer2;
    s16 savedState;
    s16 substate;
    s16 stage;
    s16 phaseAngle;
    s16 ready;
    s16 phaseFrames;
    u32 targetAngle;
    u32 indicatorAngle;
    u8 reserved214[8];
    u8 idleMotion;
    s8 nextState;
    u8 soundOn0, soundOn1;
    u8 reserved220[0xC];
    u16 colorTimer, colorIndex, field230, objectIndex;
    u8 reserved234[8];
    s32 sound0, sound1;
    u8 reserved244[8];
    f32 origin[3];
} actorWork;

typedef struct actorModelNode actorModelNode;
typedef struct actorModelMesh {
    u32 unk0;
    s16 *commands;
} actorModelMesh;
struct actorModelNode {
    u32 flags;
    actorModelMesh *mesh;
    f32 translation[3];
    u32 rotation[3];
    f32 scale[3];
    actorModelNode *child;
    actorModelNode *sibling;
};
typedef struct actorModelTree {
    u8 prefix[8];
    actorModelNode root;
} actorModelTree;

/* [V] Compile-time stride checks for target MWCC's layout. */
typedef char E4C70CheckItem20[sizeof(E4C70Item20) == 0x20 ? 1 : -1];
typedef char E4C70CheckItem28[sizeof(E4C70Item28) == 0x28 ? 1 : -1];
typedef char E4C70CheckItem24A[sizeof(E4C70Item24A) == 0x24 ? 1 : -1];
typedef char E4C70CheckItem16[sizeof(E4C70Item16) == 0x16 ? 1 : -1];
typedef char E4C70CheckItem24B[sizeof(E4C70Item24B) == 0x24 ? 1 : -1];
typedef char E4C70CheckItem28B[sizeof(E4C70Item28B) == 0x28 ? 1 : -1];
typedef char E4C70CheckItem24C[sizeof(E4C70Item24C) == 0x24 ? 1 : -1];
typedef char E4C70CheckCharacter[sizeof(E4C70Character) == 0x5C ? 1 : -1];
typedef char E4C70CheckInventory[sizeof(E4C70Inventory) == 0x7F8 ? 1 : -1];
typedef char E4C70CheckParty[sizeof(E4C70Party) == 0x82C ? 1 : -1];
typedef char E4C70CheckGameState[sizeof(E4C70GameState) == 0x1590 ? 1 : -1];
typedef char E4C70CheckSequence[sizeof(actorDrawSequence) == 0x14 ? 1 : -1];
typedef char E4C70CheckActor[sizeof(actorWork) == 0x258 ? 1 : -1];
typedef char E4C70CheckNode[sizeof(actorModelNode) == 0x34 ? 1 : -1];

s32 itemGetCategory(s16 item);
s32 itemGetCategoryFirstId(s16 item);
s32 inventoryGetCategoryEntryCount(s16 item);
s32 inventoryGetItemCount(s16 item);
u32 itemGetSellRatePercent(s16 item);
u32 itemGetPrice(s16 item);
void *itemGetHelpText(s16 item);
const void *itemGetName(s16 item);
s32 inventoryCompareItemsBySortB(const void *left, const void *right);
s32 inventoryCompareEntriesBySortA(const void *left, const void *right);
void inventoryDecrementItem(s16 item, u32 group);
s32 inventoryGetItemCountInGroup(s16 item, u32 group);
void inventoryAddItemToGroup(s16 item, u32 group);
void inventoryRemoveItem(s16 item);
void inventoryAddItem(s16 item);
s32 partyRecalcDerivedStats(void);
void actorDrawTextureRangeWithWrapOffset(actorWork *, u8, u8, u32);

#endif
