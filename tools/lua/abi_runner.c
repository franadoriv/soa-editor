/* PowerPC Linux ABI probe for Lua chunks. This is a host test, not GameCube runtime code. */
#include <stdio.h>

#include "lua.h"
#include "lauxlib.h"

int main(int argc, char **argv)
{
    lua_State *vm;
    int status;
    double result;
    if (argc != 2) return 2;
    vm = luaL_newstate();
    if (!vm) return 3;
    status = luaL_loadfile(vm, argv[1]);
    if (status == LUA_OK) status = lua_pcall(vm, 0, 1, 0);
    if (status != LUA_OK) {
        fprintf(stderr, "%s\n", lua_tostring(vm, -1));
        lua_close(vm);
        return 4;
    }
    lua_getfield(vm, -1, "tick");
    lua_pushnumber(vm, 1.0);
    status = lua_pcall(vm, 1, 1, 0);
    if (status != LUA_OK) {
        fprintf(stderr, "%s\n", lua_tostring(vm, -1));
        lua_close(vm);
        return 5;
    }
    result = lua_tonumber(vm, -1);
    lua_close(vm);
    if (result != 1.5) return 6;
    puts("ok: PowerPC bytecode loaded and 1 + 0.5 = 1.5");
    return 0;
}
