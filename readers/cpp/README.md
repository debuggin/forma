# The C++ reader

Finds out who calls whom from clang's own syntax tree. The lines it writes are listed at the top of `facts.cpp`. Apart
from CMake and a C++ compiler, the build needs only LLVM's published archive (23.1): `cmake -G Ninja -B build
-DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=<archive>` and `cmake --build build`.

One run reads several sources, and the headers of the C++ standard library that they share are compiled only once for all of
them (`library.h`), because more than half of what a compiler does for a typical source is reading the library. On a tree
of 1,387 sources that took a quarter off the processor time. Only headers that a source includes itself are shared with it, so it never sees a name it wouldn't see alone. When
a source does something that could make a difference, such as defining a macro that such a header looks at, it is read once
more by itself, and the output says why on stderr (`read alone, for ...`).

`cases/calls.cpp` contains an example of every kind of call that the reader once got wrong. `cargo test --test cpp --
--ignored`, with `FORMA_CPP` set to the path of the program, compares its output with the calls clang generates for
Windows, Linux and macOS.
