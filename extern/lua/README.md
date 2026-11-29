# Lua 5.2.4 source

The `src/` C and header files are unmodified from the official
[Lua 5.2.4 release](https://www.lua.org/ftp/lua-5.2.4.tar.gz), released on 2015-02-25.
The downloaded archive's SHA-256 is
`b9e2e4aad6789b3b63a056d442f7b39f0ecfca3ae0f1fc0ae4e9614401b69f4b`.

Lua is distributed under the MIT license. The complete copyright and permission notice is at the end of
`src/lua.h` and applies to these files. Keep the notice when distributing a build that includes Lua.

This copy is for optional authored scripts and their bytecode tools. It is not part of the retail matching
build. `lua.c` and `luac.c` are the upstream command-line front ends and are not linked into the PC port.
