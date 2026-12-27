# Running Forma

Forma is one program on the machine, and every agent there asks the same one. It doesn't run in a container, because it reads
the files where the agents work on them and asks the compilers that are there. These scripts build it, start it, and put it
into the agents. They run on Windows, in the shell of Git, and on Linux, and need Python 3.11 or newer; on macOS nobody has
tried them yet.

| Script | What it does |
|---|---|
| `build.sh FOLDER` | Builds the server and the readers into a folder of programs |
| `run.sh PROGRAM [anew]` | Starts the server unless it runs already, and puts in what `build.sh` has made |
| `install.sh show\|put\|out\|ask` | Puts the server and its hook into every agent on this machine, or takes them out |

The rest is what these call.

| Setting | Taken by | What it names |
|---|---|---|
| `FORMA_CREDENTIALS` | `run.sh`, `install.sh` | The folder with `token.txt` and `forma.env`; keep it outside any repository |
| `FORMA_PROGRAM` | `install.sh` | The program `forma` in the folder of programs |

Run all of it where the agents and the code are. For agents on Windows that is Windows, also when Docker and much else runs in
WSL.

## Build

```sh
sh build.sh <the folder of programs>
```

The folder lies outside the clone, because Windows doesn't replace a program that runs. What is built waits there in `new`
until `run.sh` puts it in. A reader is built when its compiler is in the PATH, and for each other one a line says what is
missing. The server works without it, and says in its answers what it doesn't know.

| Program | Needs |
|---|---|
| `forma`, `forma-rust`, `forma-lua`, `forma-python`, `forma-names`, `forma-shell` | Rust 1.96 or newer and a C compiler |
| `pyrefly`, which `forma-python` asks | Rust; its source, release 1.5.3, is fetched from GitHub, unless a `pyrefly` lies in the folder already |
| `forma-go` | The Go that builds your code |
| `forma-csharp` | The .NET SDK that builds your code |
| `forma-cpp` | CMake 3.28, a C++ compiler, and LLVM's archive of release 23.1 for this system, unpacked and named by `CMAKE_PREFIX_PATH` |

The compilers read variables of their own, such as `CMAKE_GENERATOR` for CMake.

## Settings

The folder in `FORMA_CREDENTIALS` holds two files of yours. `token.txt` is the secret that every request has to bring.
`forma.env` has the rest, a line for each, and may be left out:

```
FORMA_BUILT=/home/me/harbour
FORMA_STORES=/home/me/forma-settings/stores
FORMA_READERS=/home/me/forma-settings/readers.json
FORMA_CPP=/home/me/forma-programs/forma-cpp
FORMA_COMMANDS=${FORMA_BUILT}/build
```

Paths are whole, on Windows like `C:/Users/me/harbour`; `~` means nothing here. `${NAME}` is what a line above has set.

| Name | What it says |
|---|---|
| `FORMA_LISTEN` | The address, `127.0.0.1:8771` when left out |
| `FORMA_BUILT` | The folder of the repository whose code is to be known, the one in which it was built. All its other working trees are known with it. Without this line the server only searches, and knows no callers |
| `FORMA_STORES` | A folder for what the readers have found. It belongs to `FORMA_BUILT`, is needed with it, and can be made again |
| `FORMA_READERS` | The file that names the readers; [readers/README.md](../readers/README.md#setting-them-up) has its form |
| `FORMA_CPP`, `FORMA_COMMANDS` | The reader of C and C++, and the folder with the build's `compile_commands.json`; both or neither |
| `FORMA_FOLDERS` | More folders whose Lua, Python and scripts are read, parted with `:`, on Windows with `;` |

The server keeps what it knows of a working tree in memory from the first question about it until that tree is deleted or the
server ends. With a large C++ code base that is about 0.35 GB for each tree, so twenty of them took 7.5 GB.

The build's `compile_commands.json` counts for all working trees, and a change of it is seen at the next question. A new C++
source in a second working tree is therefore known once the build of the tree in `FORMA_BUILT` lists it.

For C# the reader has to be told once how the projects are built, after they were restored:

```sh
<the folder of programs>/forma-csharp/forma-csharp commands <the working tree> <a folder>
```

The folder is the one that `readers.json` names as `commands`. Say it again when a build has changed how the projects are
built.

After a change of the settings, `sh run.sh <the folder of programs>/forma anew` starts the server again with them. That goes
for another `FORMA_BUILT` too: what is the same in both trees isn't read a second time. When you change the address, do it
before `install.sh put`, or say `put` again, because the agents have it in their own settings.

## Start

```sh
export FORMA_CREDENTIALS=<the folder with token.txt>
sh run.sh <the folder of programs>/forma
```

When it says nothing, the server answers. It has no window, runs at normal priority, and goes on when the shell that started
it ends. Beside the token lie then `forma.log`, with what the server says, and `forma.pid`, with the number of its process.
To end it, end that process, and its readers go with it:

```sh
kill "$(cat "$FORMA_CREDENTIALS/forma.pid")"                       # Linux
taskkill //F //PID "$(cat "$FORMA_CREDENTIALS/forma.pid")"         # Windows, in the shell of Git, whose kill doesn't know it
```

For another version, say `build.sh` and then `run.sh`. The running server answers what it was asked and ends, the new one
takes its place, and the programs from before go into the folder `old`. When the new one doesn't start, `run.sh` says why,
puts the old one back and starts it, and what didn't start lies in `failed`.

## Put it into the agents

```sh
export FORMA_CREDENTIALS=<the folder with token.txt> FORMA_PROGRAM=<the folder of programs>/forma
sh install.sh            # says what would change in which file, and changes nothing
sh install.sh put        # changes it, then has each agent call the server and says which was answered
sh install.sh ask        # only has each agent call
sh install.sh out        # takes it out again
```

Start the server first, so that the agents have somebody to ask. The program behind it is `deploy/agents.py` of
[Pensum](https://github.com/debuggin/pensum), so a clone of Pensum has to lie beside this one, as `../pensum` seen from the
root of the repository. Without it `install.sh` stops and names the path. Nothing else of Pensum is needed.
[Pensum's page](https://github.com/debuggin/pensum/blob/main/deploy/README.md#put-it-into-the-agents) says which agents it
finds, which files it changes, and how it takes the place of another server. `put` and `ask` start each agent once, with a
small request on the account it is logged in with. All agents get the same token, since Forma only reads.

Claude Code also gets a hook, `hooks/forma_start.py`. It starts the server when a session begins and none is there, because
nothing starts Forma with the machine. When the server can't start, the agent is told so with the cause, and the session goes
on. The hook knows both folders by their paths, so when you move one, say `put` again.

### The first session after a start of the machine

Claude Code asks for its servers before the hook is done, so the first session may be too early:

| Session | Has Forma |
|---|---|
| Claude Code with a person at the keys | From two to four seconds after its beginning |
| `claude -p` | Only when something else keeps it waiting |
| Codex, Antigravity | Not at all, since they have no such hook |

To be sure, say `run.sh` first. Every later session has it from its beginning.
