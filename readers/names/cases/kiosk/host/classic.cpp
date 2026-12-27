#include <lua.h>

static int stamp(lua_State* state) { return 0; }
static int seal(lua_State* state) { return 0; }

void open_post(lua_State* state) {
    static const luaL_Reg functions[] = {
        {"stamp", stamp},
        {nullptr, nullptr},
    };
    lua_newtable(state);
    luaL_setfuncs(state, functions, 0);
    lua_pushcfunction(state, seal);
    lua_setfield(state, -2, "seal");
    lua_setglobal(state, "post");
}
