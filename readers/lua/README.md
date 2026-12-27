# The Lua reader

Lua has no compiler that settles a call, so only what the syntax makes certain is told: a call of a local function, and of a
function of a module through its table or its `require`. Every other call is named as not settled.

`cargo build --release -p forma-lua` builds it; it needs nothing else to run. Its own arguments are the programs that run
Lua code, each as `folder,folder[:folder,folder]`: where its `require` looks, in this order, and after the colon other
folders whose files run in it. Without them no `require` is settled.

`cargo test -p forma-lua` holds the facts of `cases` against the marks in them: `--> name` for a settled call and `--?` for
one that is not.
