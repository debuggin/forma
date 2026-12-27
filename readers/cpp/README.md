# The C++ reader

Finds out who calls whom from clang's own syntax tree. The lines it writes are listed at the top of `facts.cpp`. Apart
from CMake and a C++ compiler, the build needs only LLVM's published archive (23.1): `cmake -G Ninja -B build
-DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=<archive>` and `cmake --build build`.

`cases/calls.cpp` contains an example of every kind of call that the reader once got wrong. `cargo test --test cpp --
--ignored`, with `FORMA_CPP` set to the path of the program, compares its output with the calls clang generates for
Windows, Linux and macOS.
