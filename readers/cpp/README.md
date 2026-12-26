# The C++ reader

Tells who calls whom from clang's own tree. `facts.cpp` lists the lines it writes. It needs nothing but LLVM's published
archive (23.1): `cmake -G Ninja -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=<archive>` and
`cmake --build build`.

`cases/calls.cpp` holds each kind of call that was once told wrongly. `cargo test --test cpp -- --ignored`, with
`FORMA_CPP` naming the program, holds its facts against the calls clang generates for Windows, Linux and macOS.
