# The Rust reader

cargo builds a workspace as it always does and calls this program in rustc's place, as it does for clippy. The program runs
the compiler and lets it print the trees it has made. Those are the compiler's own debugging output, so their form belongs to
a version: what isn't found where it has to be is an error.

`cargo build --release -p forma-rust` builds it. When it runs it needs `cargo` and `rustc` in the PATH, the dependencies in
cargo's cache, a `Cargo.lock`, and what the workspace itself needs to be checked. The first run checks the dependencies, the
next ones only what has changed: `CARGO_TARGET_DIR` in its environment says where that is kept. Its own arguments go on to
cargo, as `--all-features`.

`cargo test -p forma-rust` holds the facts of `cases` against the calls in rustc's MIR.
