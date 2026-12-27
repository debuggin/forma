# The readers

A reader is a program for one language. It reads the code with that language's own compiler and writes who calls whom, as
lines that `FORMAT.md` tells. The server starts a reader for what has changed when somebody asks. A language without a
reader is named in the answer as not known; the others go on.

| Folder | Language | One unit is | Its facts come from | To build it | To run it |
|---|---|---|---|---|---|
| `cpp` | C, C++ | a source of `compile_commands.json` | clang | LLVM's archive, CMake | the compile database |
| `go` | Go | a `go.mod` | go/types | Go | the same Go, and the modules' dependencies on the disk |
| `csharp` | C# | a `.csproj` | Roslyn | the .NET SDK | the same SDK, and `forma-csharp commands` after a restore |
| `rust` | Rust | the outermost `Cargo.toml` | rustc, through cargo | Rust | the same Rust, and the dependencies on the disk |
| `lua` | Lua | a file | its syntax | Rust | nothing |
| `python` | Python | a file | Pyrefly 1.5.3 | Rust | Pyrefly |
| `shell` | shell, PowerShell, batch | a file | its syntax | Rust | nothing |
| `names` | what is tied by a name | its names file | syntax, SQLite, Postgres' parser | Rust, a C compiler | git |

`lines` is the part that the readers written in Rust share.

## Setting them up

`FORMA_CPP` and `FORMA_COMMANDS` name the C++ reader and the folder of its compile database. `FORMA_READERS` names a file
for the others; a language that isn't in it is not read:

```json
{
  "go": { "program": "/opt/forma/forma-go", "environment": { "PATH": "/opt/go/bin:/usr/bin" } },
  "csharp": { "program": "/opt/forma/forma-csharp", "commands": "/var/forma/csharp", "arguments": ["--others", "third_party"] },
  "rust": { "program": "/opt/forma/forma-rust", "arguments": ["--all-features"] },
  "lua": { "program": "/opt/forma/forma-lua", "arguments": ["scripts/lib,scripts:scripts/jobs"] },
  "python": { "program": "/opt/forma/forma-python", "arguments": ["--pyrefly", "/opt/forma/pyrefly"] },
  "shell": { "program": "/opt/forma/forma-shell" },
  "powershell": { "program": "/opt/forma/forma-shell" },
  "batch": { "program": "/opt/forma/forma-shell" },
  "names": { "program": "/opt/forma/forma-names", "file": "tools/names.json" }
}
```

`program` is needed. `commands` is the folder with the `compile_commands.json` and belongs to C# alone. `arguments` are the
reader's own, and its README tells them. `environment` is added to what the server's own has. `file` belongs to `names` alone: its names file,
by its path in the tree. When git ignores it, that of the built tree counts for all.

No answer waits for the names. The last reading is used, what has changed since is said, and a new one is made behind it.

No reader fetches anything from the network.

`FORMA_FOLDERS` names more folders, parted with `:`, on Windows with `;`, whose Lua, Python and scripts are read too: a
repository of its own, a folder in no repository, or one that git ignores in the tree that was built. Each has facts of its
own.

## How the server calls one

`<program> --root <tree> --built <tree that was built> --units <file with a unit in each line> --out <file> [--commands
<folder>] [arguments]`. The C++ reader has a form of its own.

- `--root` is the working tree that is asked about. What only a build makes and git leaves out is taken from `--built`.
- It writes to `--out` what it could read. When something is missing from it, it ends with another code than 0 and says on
  stderr `<unit>: <why>` for each unit that it couldn't read; that comes into the answer.
- It names every file whose change could change what it tells, also one that it looked for and did not find, and every
  source in its unit's folder that no build takes.

## Tests

Each reader has made-up code in `cases` and a test that holds what it tells against what the compiler makes of the same
code: every call the compiler writes must be told, and none that it does not write.

| | |
|---|---|
| C++ | `cargo test --test cpp -- --ignored`, with `FORMA_CPP` |
| C# | `cargo test --test csharp -- --ignored`, with `FORMA_CSHARP`, and `dotnet` in the PATH |
| Go | `go test` in `readers/go` |
| Python | `cargo test -p forma-python -- --ignored`, with `FORMA_PYREFLY`, and Python in the PATH: there the code runs |
| Rust, Lua, shell, names | `cargo test --workspace` |
