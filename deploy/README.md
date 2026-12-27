# Running Forma

Forma runs as a single server per machine, shared by all the agents on it. It doesn't run in a container, because it
reads files where the agents work on them and calls the compilers installed there. The scripts in this folder build the
server, start it, and register it with your agents. They run on Linux and, in Git Bash, on Windows, and need Python 3.11
or newer. Nobody has tried them on macOS yet.

| Script | What it does |
|---|---|
| `build.sh FOLDER` | Builds the server and the readers into a program folder |
| `run.sh PROGRAM [anew]` | Starts the server unless it is already running, and installs anything new that `build.sh` has built |
| `install.sh show\|put\|out\|ask` | Registers the server with every agent on this machine, together with its hook, or removes them |

The other files here are used by these three scripts.

| Environment variable | Used by | What it points to |
|---|---|---|
| `FORMA_CREDENTIALS` | `run.sh`, `install.sh` | The folder containing `token.txt` and `forma.env`; keep it outside any repository |
| `FORMA_PROGRAM` | `install.sh` | The `forma` program in the program folder |

Run everything on the system where the agents and the code are. If your agents run on Windows, that means Windows, even
if Docker and much else runs in WSL.

## Build

```sh
sh build.sh <the folder of programs>
```

The program folder must be outside the clone. Windows can't replace a program while it is running, so newly built
programs wait in a subfolder named `new` until `run.sh` installs them. Each reader is built only if its compiler is in
the PATH; for every reader that is skipped, a line of output says what is missing. The server works without it, and its
answers say what it doesn't know.

| Program | Needs |
|---|---|
| `forma`, `forma-rust`, `forma-lua`, `forma-python`, `forma-names`, `forma-shell` | Rust 1.96 or newer and a C compiler |
| `pyrefly`, which `forma-python` calls | Rust. The source of release 1.5.3 is fetched from GitHub, unless the folder already contains a `pyrefly` |
| `forma-go` | The version of Go that builds your code |
| `forma-csharp` | The .NET SDK that builds your code |
| `forma-cpp` | CMake 3.28, a C++ compiler, and the LLVM 23.1 release archive for your system, unpacked, with `CMAKE_PREFIX_PATH` pointing to it |

The build tools also honour their own environment variables, such as `CMAKE_GENERATOR` for CMake.

## Settings

The folder in `FORMA_CREDENTIALS` holds two files that you provide. `token.txt` contains the secret that every request
has to carry. `forma.env` contains all other settings, one per line, and is optional:

```
FORMA_BUILT=/home/me/harbour
FORMA_STORES=/home/me/forma-settings/stores
FORMA_READERS=/home/me/forma-settings/readers.json
FORMA_CPP=/home/me/forma-programs/forma-cpp
FORMA_COMMANDS=${FORMA_BUILT}/build
```

Paths must be absolute, on Windows in the form `C:/Users/me/harbour`; `~` is not expanded. `${NAME}` refers to a value
set on an earlier line.

| Name | Meaning |
|---|---|
| `FORMA_LISTEN` | The address to listen on; defaults to `127.0.0.1:8771` |
| `FORMA_BUILT` | The repository whose code Forma should know, given as the working tree in which you build it. All other worktrees of that repository are covered as well. Without this setting, the server only searches and knows no callers |
| `FORMA_STORES` | A folder for what the readers have found. Required with `FORMA_BUILT`; its contents can always be regenerated |
| `FORMA_READERS` | The file that lists the readers; its format is described in [readers/README.md](../readers/README.md#setting-them-up) |
| `FORMA_CPP`, `FORMA_COMMANDS` | The C and C++ reader, and the folder containing the build's `compile_commands.json`; set both or neither |
| `FORMA_FOLDERS` | Additional folders whose Lua, Python and shell, PowerShell and batch scripts should be read, separated by `:`, or by `;` on Windows |

The server keeps what it knows about a worktree in memory, from the first query about it until the worktree is deleted
or the server stops. For a large C++ codebase that is about 0.35 GB per worktree; twenty of them took 7.5 GB.

The build's `compile_commands.json` applies to all worktrees, and changes to it are picked up at the next query. A new
C++ source file in a second worktree is therefore known only once the build of the tree in `FORMA_BUILT` lists it.

For C#, the reader has to be told once how the projects are built. Do this after restoring them:

```sh
<the folder of programs>/forma-csharp/forma-csharp commands <the working tree> <a folder>
```

The last argument is the folder given as `commands` in `readers.json`. Run the command again whenever the way the
projects are built has changed.

After changing any setting, restart the server with `sh run.sh <the folder of programs>/forma anew`. This also applies
when you point `FORMA_BUILT` at another working tree, and whatever is identical in both isn't read a second time. If you
want to change the address, do so before running `install.sh put`, or run `put` again afterwards, because the agents
store the address in their own settings.

## Start

```sh
export FORMA_CREDENTIALS=<the folder with token.txt>
sh run.sh <the folder of programs>/forma
```

If the script prints nothing, the server is up and answering. It has no window, runs at normal priority, and keeps
running after the shell that started it closes. Two files then appear next to the token: `forma.log`, with the server's
output, and `forma.pid`, with its process ID. To stop the server, end that process; its readers end with it:

```sh
kill "$(cat "$FORMA_CREDENTIALS/forma.pid")"                       # Linux
taskkill //F //PID "$(cat "$FORMA_CREDENTIALS/forma.pid")"         # Windows, in the shell of Git, whose kill doesn't know it
```

To install a new version, run `build.sh` and then `run.sh`. The running server finishes the requests it has already
accepted and exits, the new one takes its place, and the previous programs are moved to a folder named `old`. If the new
server doesn't start, `run.sh` says why, restores and starts the old one, and leaves the programs that failed in a
folder named `failed`.

## Put it into the agents

```sh
export FORMA_CREDENTIALS=<the folder with token.txt> FORMA_PROGRAM=<the folder of programs>/forma
sh install.sh            # says what would change in which file, and changes nothing
sh install.sh put        # changes it, then has each agent call the server and says which was answered
sh install.sh ask        # only has each agent call
sh install.sh out        # takes it out again
```

Start the server first, so that the agents have something to call. The script needs Python 3.11 or newer. It finds
Codex, Antigravity and every Claude Code account (`~/.claude` and `~/.claude-<name>`), and tells you which of these
agents it did not find. `put` and `ask` each start every agent once and send a small request, using the account the
agent is logged in with. All agents share one token, since Forma only reads.

The server and its token are written into each agent's own settings: `.claude.json` and `settings.json` for Claude Code,
`~/.codex/config.toml` for Codex and `~/.gemini/config/mcp_config.json` for Antigravity. The hook of the last two goes
into `hooks.json` in the same folders. Everything else in these files is left as it was, and if the script doesn't
recognise the structure of a file, it leaves that file alone and says why.

Before changing a file for the first time it saves a copy as `<file>.before-forma`. `out` takes the entries out of the
file and then deletes the copy, even if the file has been changed by others in the meantime. If other servers were
installed with the same installer, their copies may contain Forma's entries as well; the script updates or removes those
too, so no old token stays behind in a copy.

Run `put` again whenever the token changes, and restart sessions that are already running so that they pick up the
change. If this server replaces another MCP server, `sh install.sh put <name of that server>` also removes that server's
entries; `out` does not bring them back.

Each agent also gets a hook, `hooks/forma_start.py`. Nothing starts Forma when the machine boots, so the hook starts
the server at the beginning of a session if it isn't running yet. If the server can't start, the agent is told so, along
with the reason, and the session continues. The hook stores the absolute paths of this clone and of the program folder,
so run `put` again if you move either of them. Codex runs a new or changed hook only after you have looked at it there
with `/hooks`.

### The first session after a reboot

The agents connect to their MCP servers before the hook has finished, so the first session may be too early:

| Session | Has Forma |
|---|---|
| Interactive Claude Code | From two to four seconds after it starts |
| `claude -p` | Only if something else delays it for long enough |
| Interactive Codex | Not in this session; after `/new`, yes |
| `codex exec` | Yes |
| Interactive Antigravity | From the third message at the latest, sometimes from the first |
| `agy -p` | No |

To be certain, run `run.sh` first. Every later session has Forma from the start. The hook was tried with Codex and
Antigravity on Windows, not yet on Linux.
