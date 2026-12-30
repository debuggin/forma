# The readers

A reader is a program that extracts facts from the code of one language. It uses that language's own compiler where
there is one, finds out who calls whom, and writes the result in the line format described in [FORMAT.md](FORMAT.md).
When a query comes in, the server runs the readers on whatever has changed, and answers without waiting for them. If a
reader is missing, answers say what to install for it, and the other languages work as usual.

| Folder | Language | One unit is | Source of its facts | Needed to build it | Needed to run it |
|---|---|---|---|---|---|
| `cpp` | C, C++ | a source file in `compile_commands.json` | clang | the LLVM archive, CMake | the compilation database |
| `go` | Go | a `go.mod` | go/types | Go | the same Go, and the modules' dependencies on disk |
| `csharp` | C# | a `.csproj` | Roslyn | the .NET SDK | the same SDK, and one run of `forma-csharp commands` after a restore |
| `rust` | Rust | the outermost `Cargo.toml` | rustc, through cargo | Rust | the same Rust, and the dependencies on disk |
| `lua` | Lua | a file | its syntax | Rust | nothing |
| `python` | Python | a file | Pyrefly 1.5.3 | Rust | Pyrefly |
| [`typescript`](typescript/README.md) | TypeScript, JavaScript | a file | the TypeScript compiler | Node.js 18 or newer | the same Node.js |
| `shell` | shell, PowerShell, batch | a file | its syntax | Rust | nothing |
| `names` | whatever is connected by a registered name | its names file | syntax, SQLite, Postgres' parser | Rust, a C compiler | git |

A unit is the piece of code a reader processes as a whole. The `lines` folder holds the code shared by the readers
written in Rust.

## Setting them up

Each project lists its readers in its file in `~/.forma/projects`, under `readers`;
[deploy/README.md](../deploy/README.md#settings) describes the rest of that file. If the working tree contains a language that
isn't listed, Forma uses that language's reader with its usual settings and leaves the file as it is. Only the `names` reader
has to be listed to run, because it needs a file of its own. These are the possible entries:

```json
{
  "cpp": { "program": "/opt/forma/forma-cpp", "commands": "/home/me/harbour/build" },
  "go": { "program": "/opt/forma/forma-go", "environment": { "PATH": "/opt/go/bin:/usr/bin" } },
  "csharp": { "program": "/opt/forma/forma-csharp/forma-csharp", "commands": "/var/forma/csharp", "arguments": ["--others", "third_party"] },
  "rust": { "program": "/opt/forma/forma-rust", "arguments": ["--all-features"] },
  "lua": { "program": "/opt/forma/forma-lua", "arguments": ["scripts/lib,scripts:scripts/jobs"] },
  "python": { "program": "/opt/forma/forma-python", "arguments": ["--pyrefly", "/opt/forma/pyrefly"] },
  "typescript": { "program": "/opt/forma/forma-typescript/forma-typescript.cjs" },
  "shell": { "program": "/opt/forma/forma-shell" },
  "powershell": { "program": "/opt/forma/forma-shell" },
  "batch": { "program": "/opt/forma/forma-shell" },
  "names": { "program": "/opt/forma/forma-names", "file": "tools/names.json" }
}
```

- `program` is required.
- `commands` applies only to C++ and C#, which need it, and is the folder containing their `compile_commands.json`.
- `arguments` are passed on to the reader; each reader's README describes the ones it accepts.
- `environment` is added to the environment of the server, and takes precedence over it.
- `file` applies only to `names` and is the path of its names file within the working tree. If git ignores that file,
  a worktree without a copy of its own uses the one in the tree named by `built`. A file that lies elsewhere is
  given by its absolute path.

Answers never wait for a reader. They use its last results and say what has changed since, while a new run proceeds in the
background.

No reader fetches anything from the network.

`folders` in the project's file lists additional folders whose Lua, Python, TypeScript, JavaScript, shell, PowerShell and
batch scripts are read too. Such a folder can be a separate repository, a folder outside any repository, or one that git
ignores in the tree named by `built`. Each has its own set of facts.

## How the server calls one

`<program> --root <tree> --built <tree that was built> --units <file with a unit in each line> --out <file> [--commands
<folder>] [arguments]`. The C++ reader has a command line of its own. For TypeScript, `node` comes before `<program>`.

- `--root` is the working tree the query is about. Files that only a build produces and git ignores are taken from
  `--built`.
- The reader writes everything it could read to `--out`. If anything is missing from that, it exits with a non-zero code
  and prints `<unit>: <why>` to stderr for each unit it couldn't read. The reason is included in the answer to the
  agent.
- It lists every file whose contents could affect its results, including files it looked for and didn't find, and every
  source file in its unit's folder that isn't part of any build.

## When to read again

What a reader has found is kept until the code changes or the reader reports something new about the same code. The file
`readers/versions` says when that is the case. Each line has three columns: the name of a reader, the SHA-256 of its sources,
and the version of its facts.

If you change a reader, the build prints the new hash of its sources and uses it as the version for the time being, so all
code in that language is read again. The tests in `deploy` fail for every reader whose hash doesn't match. Put the new hash
in the second column. Then give the third column a new value of your choice, unless you have checked that the reader still
reports exactly the same facts; in that case leave it, and nothing has to be read again.

The hash covers the code that the readers share, the locked Rust dependencies and the TypeScript installer, but not the
compilers and the environment used for the build. If a change to those affects the facts, change the third column yourself.

The build writes the version into a file next to each program, together with a hash of the program. If the two don't match,
because the program was built in some other way or replaced, its own contents count as its version. A reader's results also
count only for the arguments, compile commands and file contents they were made with.

## Tests

Each reader has made-up code in `cases` and a test that compares the reader's output with an independent account of the
same code. For the compiled languages that is what the compiler generates: every call the compiler emits must be
reported, and none that it doesn't emit. For Python it is the calls made when the code runs. The expected results for
Lua and the scripts are marked in the cases themselves, and those for `names` are in a file next to them.

| | |
|---|---|
| C++ | `cargo test --test cpp -- --ignored`, with `FORMA_CPP` set |
| C# | `cargo test --test csharp -- --ignored`, with `FORMA_CSHARP` set and `dotnet` in the PATH |
| Go | `go test` in `readers/go` |
| Python | `cargo test -p forma-python -- --ignored`, with `FORMA_PYREFLY` set and Python in the PATH, since the test runs the code |
| TypeScript, JavaScript | `node readers/typescript/test.cjs <folder of the typescript package>` |
| Svelte | `node readers/typescript/svelte.test.cjs <folder of the installed reader>` |
| Rust, Lua, shell, names | `cargo test --workspace` |
