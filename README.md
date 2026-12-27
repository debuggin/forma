# Forma

An MCP server that searches code for agents. It has two tools:

| Tool | Finds | Same hits as |
|---|---|---|
| `grep` | a regular expression in all text files | `rg --engine auto` of ripgrep 16.0.0 |
| `ast_grep` | a piece of syntax in the files of a language | `ast-grep run` 0.51.3, where `.h` counts as C++ too |

Both leave out what git ignores. Each hit stands under its file and what it is in, with the lines that goes over:

| In | A hit stands under |
|---|---|
| code in 16 languages, shell, PowerShell, proto | the function or type, the message or rpc |
| JSON, YAML, TOML | the nearest key or list entry over several lines, with its path: `tools[3].files` |
| SQL | the statement, as Postgres' own parser reads it; a file that Postgres cannot read has none |
| Markdown | the headings above it |
| CMake | the function, or the command over several lines |
| Dockerfile, batch | the stage; the label |

When the hits lead to at most 3 functions or types with at most 120 lines together, these come whole. After about 30,000
characters the other hits are counted for each file or folder, so none is passed over in silence.

```
3 hits in 2 files, from /home/me/project
data/items.sql
1:select word
src/box.cpp
 in Box::fill 2-4
1-// Fills it.
2-void Box::fill() {
3:    word();
4-}
 outside
5:int word = 1;
```

A line with a hit is `number:text`, any other `number-text`. The files are read at each question, so an answer is never
older than the files. Which functions a file has is kept in memory by the SHA-256 of its content, so nothing is parsed
twice. Paths are given whole, because the server does not know the folder an agent works in.

## Start

`FORMA_TOKEN=<secret> forma` listens on `http://127.0.0.1:8771/mcp`; `FORMA_LISTEN` names another address. Every request
needs `Authorization: Bearer <secret>`: who has the token can read every file the server can. One server answers all
agents of a machine. Start it with normal priority: below that, a busy machine lets each question wait for seconds.

## Build and test

`cargo test --locked`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo fmt --check`. It needs Rust 1.96 and a
C compiler, on Windows, Linux or macOS.

## Where things are

| File | What it does |
|---|---|
| `src/find.rs` | Finds the hits, with the parts of ripgrep and ast-grep |
| `src/holders/` | Reads what the lines of a file stand in, and where each part ends |
| `src/show.rs` | Writes the answer |
| `src/calls.rs` | The place where callers and callees come in |
| `src/facts/` | Keeps who calls whom for each working tree, and answers from it |
| `readers/` | The programs that tell it, one for each language; `readers/README.md` says how to build and name them |
| `src/tools.rs` | What an agent reads about the tools, and their arguments |
| `src/main.rs` | The server |
