# Running Forma

Forma is one program for each machine, and every agent there asks the same one. It does not run in a container, because it
reads the files where the agents work on them.

| File | What it is for |
|---|---|
| `build.sh FOLDER` | Builds the server and the readers |
| `run.sh PROGRAM` | Starts the server, unless it runs already, and puts in what `build.sh` has made |
| `install.sh` | Puts the server and its hook into every agent on this machine, or takes them out |
| `hooks.json` | The hooks for each agent |
| `build.py`, `hooks/forma_start.py` | What does the work of `build.sh`, and of `run.sh` and the hook |

## Build

```
sh build.sh <the folder the programs run from>
```

The folder is outside the clone, because Windows does not replace a program that runs. What is built waits there in `new`
until `run.sh` is said. A reader is built when its compiler is in the PATH. For every other one a line says what is missing;
the server works without it, and names in its answers what it does not know.

| Program | Needs |
|---|---|
| `forma`, `forma-lua`, `forma-names`, `forma-python`, `forma-rust`, `forma-shell` | Rust 1.96 or newer and a C compiler |
| `pyrefly`, which `forma-python` asks | Rust; it is built from its makers' source, release 1.5.3, unless a `pyrefly` lies in the folder already |
| `forma-go` | the Go that builds your code |
| `forma-csharp` | the .NET SDK that builds your code |
| `forma-cpp` | CMake, a C++ compiler, and LLVM's archive of release 23.1 for this system, unpacked and named by `CMAKE_PREFIX_PATH` |

The compilers read their own variables: CMake takes `CMAKE_GENERATOR` and `CMAKE_TOOLCHAIN_FILE`, for example.

## Settings

A folder outside any repository holds them. Write a secret into its `token.txt`, for example with `openssl rand -hex 32`, and
the rest into `forma.env`, a line for each; `${NAME}` is what a line above has set. Without `FORMA_BUILT` the server searches, and knows no callers.

```
FORMA_BUILT=/home/me/project
FORMA_STORES=/home/me/forma/stores
FORMA_CPP=/home/me/forma/forma-cpp
FORMA_COMMANDS=${FORMA_BUILT}/build
FORMA_READERS=/home/me/forma/readers.json
FORMA_FOLDERS=/home/me/scripts
```

| Name | What it says |
|---|---|
| `FORMA_LISTEN` | The address, `127.0.0.1:8771` when it is left out |
| `FORMA_BUILT` | The working tree that was built. All other working trees of its repository are known with it |
| `FORMA_STORES` | An empty folder, where the server keeps who calls whom |
| `FORMA_CPP`, `FORMA_COMMANDS` | The reader of C++, and the folder with the build's `compile_commands.json` |
| `FORMA_READERS` | A file that names the other readers; [readers/README.md](../readers/README.md) tells its form |
| `FORMA_FOLDERS` | More folders whose Lua, Python and scripts are read, parted as those of PATH are |

The folder in `FORMA_STORES` belongs to the tree that was built. When another tree is built, name it in `FORMA_BUILT` and say
`run.sh PROGRAM anew`: what is the same in both is not read again, and what is not is forgotten or read anew.

Code that only another build takes, such as tests with a build of their own, has no callers and callees here. When a name
that is asked for stands in it, the answer says so in the line `not seen`, with file and line.

For C#, say this once after the projects were restored, and again when a build has changed how they are built or another tree
is named in `FORMA_BUILT`:
`forma-csharp commands <the working tree> <the folder that readers.json names as commands>`.

## Start

```
FORMA_CREDENTIALS=<the folder with token.txt> sh run.sh <the folder of the programs>/forma
```

The server has no window, normal priority, and goes on when the shell or the session that started it ends. What it says goes
into `forma.log` beside the token.

For a new version say `build.sh` and then `run.sh`. The running server answers what it was asked and ends, its readers with
it, and the new one starts: an agent that asks in that second loses one answer at most. When the new one does not start, the
old one is put back. After a change of the settings, `sh run.sh PROGRAM anew` starts the server again.

## Put it into the agents

```
export FORMA_CREDENTIALS=<that folder> FORMA_PROGRAM=<the program forma>
sh install.sh            says what would change in which file, and changes nothing
sh install.sh put        changes it, then makes each agent call the server and says which was answered
sh install.sh out        takes it out again
sh install.sh ask        only makes each agent call
```

Run it where the agents run, on Windows (in the shell of Git), Linux or macOS; it needs Python 3.11 or newer. Start the server
before `put`, so that the agents can be asked. The program behind it is `deploy/agents.py` of
[Pensum](https://github.com/debuggin/pensum), whose clone lies beside this one (`../pensum`); its README says which entries
it makes. When Forma takes the place of another server, `sh install.sh put <name of that one>` takes the entries of that one
out.

## After a start of the machine

Nothing starts Forma with the machine. The hook does it when a session of Claude Code begins, in about a second; when the
server runs, it only looks. Of several sessions that begin at once one starts it, and the others wait for that. When the server cannot start, the
agent is told so with the cause, and the session goes on.

Claude Code asks for its servers before the hook is done:

| The first session after a start of the machine | Has Forma |
|---|---|
| with a person at the keys | from two to four seconds after its beginning, if the server was there within about five |
| `claude -p` | only when a slower server keeps it waiting; to be sure, run `run.sh` before |
| Codex, Antigravity | not at all, they have no such hook: run `run.sh` before |

Every later session has it from its beginning.
