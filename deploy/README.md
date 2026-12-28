# Running Forma

Forma runs as a single server per machine, shared by all the agents on it. It doesn't run in a container, because it
reads files where the agents work on them and calls the compilers installed there. The scripts in this folder build the
server, start it, and register it with your agents. They run on Linux and, in Git Bash, on Windows, and need Python 3.11
or newer. Nobody has tried them on macOS yet.

| Script | What it does |
|---|---|
| `build.sh [FOLDER]` | Builds the server and the readers into a program folder |
| `run.sh [PROGRAM] [anew]` | Starts the server unless it is already running, and installs anything new that `build.sh` has built |
| `run.sh [PROGRAM] add FOLDER` | Finds the readers for a Git working tree and restarts the server with that project |
| `install.sh show\|put\|out\|ask` | Registers the server with every agent on this machine, together with its hook, or removes them |

The other files here are used by these three scripts.

Unless you say otherwise, Forma lives in `.forma` in your home directory, on every system:

| In `~/.forma` | What it is |
|---|---|
| `token.txt` | The secret that every request has to carry. You provide it |
| `projects` | One file per project, written on first use, by `run.sh add` or by hand |
| `forma.env` | Other settings, optional |
| `forma`, `forma-rust` and so on | The programs that `build.sh` built |
| `stores` | What the readers have found. It can always be regenerated |
| `forma.log`, `forma.pid`, `forma.lock` | Written while the server runs |

To keep it elsewhere, set `FORMA_CREDENTIALS` to another folder outside any repository, whenever you use `run.sh` or
`install.sh`. If the programs are to lie in a folder of their own, give that folder to `build.sh`, the program in it to
`run.sh`, and set `FORMA_PROGRAM` to that program for `install.sh`.

Run everything on the system where the agents and the code are. If your agents run on Windows, that means Windows, even
if Docker and much else runs in WSL.

## Build

```sh
sh build.sh
```

Windows can't replace a program while it is running, so newly built
programs wait in a subfolder named `new` until `run.sh` installs them. That folder only appears once everything in it is
built, so `run.sh` can be called at any time. The build prints its choices and gives an installation command or download
address for each missing tool. A reader may be skipped only if no configured project needs it and it is neither
installed nor waiting in `new`. Otherwise the build fails and the previous programs stay together.

| Program | Needs |
|---|---|
| `forma`, `forma-rust`, `forma-lua`, `forma-python`, `forma-names`, `forma-shell` | Rust 1.96 or newer and a C compiler |
| `pyrefly`, which `forma-python` calls | Rust. The source of release 1.5.3 is fetched from GitHub, unless the folder already contains a `pyrefly` |
| `forma-go` | Go 1.27.4 or newer |
| `forma-csharp` | The .NET 11 SDK |
| `forma-typescript`, for TypeScript and JavaScript | Node.js 18 or newer. The build fetches a checked copy of TypeScript 6.0.3 for projects without a supported compiler |
| `forma-cpp` | CMake 3.28 or newer and the full LLVM 23.1 archive for your system, including Clang headers and static libraries. On Windows also install Ninja and Visual Studio's Desktop development with C++ workload |

Unpack the LLVM archive under your home directory or `/opt`, keeping its release folder name. A compiler-only
installer can lack the libraries. Forma looks beside compilers on PATH and in the project's compile database, in
the usual installation folders and on Windows in Visual Studio's and the SDK's installation records. It looks in
both Homebrew prefixes on macOS and asks `xcrun` for the SDK. This has not been tried on macOS.

The newest suitable version wins. To pin a tool, set its location in `forma.env` or in a reader's
`environment` in the project file. Forma tries inherited settings such as `GOROOT`, `DOTNET_ROOT`, `CARGO`,
`RUSTC` and `CMAKE_PREFIX_PATH` first. If one cannot supply a suitable tool, Forma says so and keeps looking.
The scripts try the shell's `PYTHON` first and look for another interpreter if that one cannot run them.

## Settings

The first session in a Git working tree or search of a path in it sets up the project while the server keeps
answering. The project's file names the main working tree, even when the session is in another one. Forma only
looks where an agent works. It skips repositories inside another project's named folders and
trees without a language it reads. To set one up by hand, run `sh run.sh add "/path/to/project"` from this folder.

Both ways use the languages in the working tree, including untracked files that Git doesn't ignore.
For C++ generate the compilation database, for example with
`cmake -S . -B build -G Ninja -DCMAKE_EXPORT_COMPILE_COMMANDS=ON`. Forma takes the newest database naming sources
in this tree, including in ignored build folders. For C#, restore the projects first. The reader then asks MSBuild
for the command lines. Go modules and Rust workspaces are found by their readers. For TypeScript and JavaScript,
Forma finds Node.js and passes its path to the reader, which uses a supported compiler from the project or the
copy installed with the reader.

Forma picks up new languages at session start or when a search hits them. It supplies the extra readers in memory
and leaves the file as you wrote it. To take a project out, set `"disabled": true` alongside `built` and run
`sh run.sh anew`. Keep the file there so the next session knows to leave it out. Remove that setting and restart to
bring it back. Forma silently skips projects whose working tree has gone.

For custom arguments, extra folders or registered names, edit the project's file in `~/.forma/projects`.
Here is an example for `harbour.json`.

```json
{
  "built": "/home/me/harbour",
  "folders": ["/home/me/scripts"],
  "readers": {
    "cpp": { "program": "/home/me/.forma/forma-cpp", "commands": "/home/me/harbour/build" },
    "lua": { "program": "/home/me/.forma/forma-lua" }
  }
}
```

| Name | Meaning |
|---|---|
| `built` | The repository, given as the working tree in which you build it. All other worktrees of that repository are covered as well |
| `readers` | The program for each language; [readers/README.md](../readers/README.md#setting-them-up) describes them |
| `folders` | Additional folders whose Lua, Python, TypeScript, JavaScript, shell, PowerShell and batch scripts should be read |
| `disabled` | Set to `true` to leave this project out, including its other working trees |

Paths must be absolute, on Windows in the form `C:/Users/me/harbour`; `~` is not expanded.

Projects know nothing of each other. The path in a query decides which project answers, and the answer contains nothing
from the others. Only the number of readers that run at once is shared, so that several projects together don't use more
of the machine than one: at most one per processor, and fewer when less than an eighth of the memory would stay free.
Worktrees are read one after the other: first those somebody has asked about, then the one with the least left to read,
so a small change doesn't wait behind a whole worktree. A large one is overtaken by at most as many sources as it has
itself. If a project can't be opened, for example because its settings are malformed, `run.sh` and the answers
in that project say so, and the others work as usual.

`forma.env` contains one setting per line, such as `FORMA_LISTEN=127.0.0.1:8780`, the address to listen on, which
defaults to `127.0.0.1:8771`. Anything else you put there goes into the environment of the server and its readers.
`${NAME}` refers to a value set on an earlier line.

The server keeps what it knows about a worktree in memory, from the first query about it until the worktree is deleted
or the server stops. For a large C++ codebase that is about 0.35 GB per worktree; twenty of them took 7.5 GB.

A worktree that you have built has a `compile_commands.json` of its own, in the same place as in the tree named by `built`,
and its C++ sources are read with that one. Sources it doesn't list, and worktrees without one, go by the file of the tree in
`built`. Changes to either are picked up at the next query. A new C++ source file is therefore known once its own worktree or
the tree in `built` has been configured with it.

What the readers found is kept once for all worktrees of a repository. A worktree with the same content as another, or as
itself at an earlier time, isn't read again. Results that no worktree uses any more are deleted after two days.

This refreshes the C# command lines after a change to the build.

```sh
~/.forma/forma-csharp/forma-csharp commands <the working tree> <a folder>
```

The last argument is the folder given as `commands` in the project's file. Run the command again whenever the way the
projects are built has changed.

After editing a file by hand, restart the server with `sh run.sh anew`. When you point `built` at
another working tree, whatever is identical in both isn't read a second time. If you want to change the address, do so
before running `install.sh put`, or run `put` again afterwards, because the agents store the address in their own
settings.

## Start

```sh
sh run.sh
```

If the script prints nothing, the server is up and answering. It has no window, runs at normal priority, and keeps
running after the shell that started it closes. Two files then appear next to the token: `forma.log`, with the server's
output, and `forma.pid`, with its process ID. To stop the server, end that process; its readers end with it:

```sh
kill "$(cat ~/.forma/forma.pid)"                  # Linux
taskkill //F //PID "$(cat ~/.forma/forma.pid)"    # Windows, in the shell of Git, whose kill doesn't know it
```

To install a new version, run `build.sh` and then `run.sh`. The running server finishes the requests it has already
accepted and exits, the new one takes its place, and the previous programs are moved to a folder named `old`. If the new
server doesn't start, `run.sh` says why, restores and starts the old one, and leaves the programs that failed in a
folder named `failed`.

## Put it into the agents

```sh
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

Each agent also gets a hook, `hooks/forma_start.py`. Nothing starts Forma when the machine boots, so the hook starts the
server at the beginning of a session if it isn't running yet. If the server can't start, the agent is told so, along
with the reason, and the session continues. The hook also tells the server the folder of the session, so that whatever has
changed there is read before the first query. It doesn't wait for that. It reports missing tools for this project
once at session start. Searches give the same advice only for the languages with hits. Once the C++ reader is
installed, only the build checks for its LLVM archive and development headers.

When a session starts the server, the server accepts searches while Git and the compilers are being checked.
If those checks outlast the hook's wait, the first session can miss the advice. Searches and later sessions
get it as soon as the checks finish. Starting with `run.sh` waits for the checks to finish.

Each worktree is brought up
to date by one run at a time; further requests join it. `forma.log` has a line for each run that found something to read. When
the server starts, it begins with the trees and folders that the settings name. `put` copies the hook into the settings folder of each agent and writes the
absolute path of `~/.forma` into it, so run `put` again if you move that folder. Codex runs a new or changed hook only
after you have looked at it there with `/hooks`.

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
