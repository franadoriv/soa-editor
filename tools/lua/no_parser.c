/* Bytecode-only Lua runtime: satisfy the two parser entry points without
 * linking the lexer, parser or code generator. The cooker links upstream Lua. */
#include "lua.h"
#include "ldebug.h"
#include "llex.h"
#include "lparser.h"

void luaX_init(lua_State *L)
{
    (void)L;
}

Closure *luaY_parser(lua_State *L, ZIO *z, Mbuffer *buffer,
                     Dyndata *data, const char *name, int first)
{
    (void)z;
    (void)buffer;
    (void)data;
    (void)name;
    (void)first;
    luaG_runerror(L, "Lua source is disabled in this bytecode-only runtime");
    return 0;
}
