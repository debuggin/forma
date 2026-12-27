# The Lua reader

Lua has no compiler that settles which function a call reaches, so the reader reports only what the syntax makes
certain: calls to local functions, and calls to a module's functions through its table or its `require`. Every other
call is reported as not settled.

Build it with `cargo build --release -p forma-lua`; it needs nothing else to run. Its arguments describe the programs
that run your Lua code, one argument per program, in the form `folder,folder[:folder,folder]`. The folders before the
colon are those that `require` searches, in that order. The folders after it hold further files that run in the same
program. Without these arguments, no `require` is settled.

`cargo test -p forma-lua` compares the facts about `cases` with the marks in those files: `--> name` for a settled call
and `--?` for one that isn't.
