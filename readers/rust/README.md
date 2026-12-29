# The Rust reader

cargo builds a workspace as it always does but calls this program in place of rustc, just as it does for clippy. The
program runs the compiler and has it print its internal trees. These are the compiler's own debugging output, so their
format is tied to a compiler version. If something isn't where the reader expects it, that is an error.

Like any `cargo check`, this runs the workspace's build scripts and procedural macros.

Build it with `cargo build --release -p forma-rust`. To run, it needs `cargo` and `rustc` in the PATH, the dependencies
in cargo's cache, a `Cargo.lock`, and whatever else the workspace needs in order to be checked. The first run checks the
dependencies, and later runs check only what has changed; `CARGO_TARGET_DIR` in the reader's environment says where
those results are kept. Its arguments are passed on to cargo, for example `--all-features`.

`cargo test -p forma-rust` compares the facts about `cases` with the calls in rustc's MIR.
