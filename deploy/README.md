# Running Forma

Forma runs as a single server per machine, shared by all the agents on it. It doesn't run in a container, because it
reads files where the agents work on them and calls the compilers installed there. The scripts in this folder build the
server, start it, and register it with your agents. They run on Linux, macOS and Windows (in Git Bash), and need
Python 3.11 or newer. The [release archives](https://github.com/debuggin/forma#install-from-a-release) include
the built programs, `run.sh` and `install.sh`. Use `build.sh` only in a source checkout.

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

To keep it elsewhere, set `FORMA_CREDENTIALS` to another folder outside any repository whenever you use one of the three
scripts, and give `build.sh` the same folder as its argument, because without one it builds into `~/.forma`. If the programs
are to lie in a folder of their own, give that folder to `build.sh` instead, the program in it to `run.sh`, and set
`FORMA_PROGRAM` to that program for `install.sh`.

Run everything on the system where the agents and the code are. If your agents run on Windows, that means Windows, even
if Docker and much else runs in WSL.

A program in WSL, or in a container of a Docker that runs there, normally can't reach Forma on Windows at `127.0.0.1`,
because WSL has a `127.0.0.1` of its own. On Windows 11 22H2 or newer, the two are the same with
`networkingMode=mirrored` under `[wsl2]` in the file `.wslconfig` in your Windows user folder, once WSL has been
restarted.

## Build

```sh
sh build.sh
```

Windows can't replace a program while it is running, so newly built programs wait in a subfolder named `new` until `run.sh`
installs them. That folder only appears once everything in it is built, so you can call `run.sh` at any time.

The build prints which tools it uses and, for each one that is missing, how to install it or where to download it. It skips
a reader whose tools are missing if none of your projects needs it and no earlier version of it is installed or waiting in
`new`. Otherwise the build stops, and the programs you have stay as they are.

| Program | Needs |
|---|---|
| `forma`, `forma-rust`, `forma-lua`, `forma-python`, `forma-names`, `forma-shell` | Rust 1.96 or newer and a C compiler |
| `pyrefly`, which `forma-python` calls | Rust. The source of release 1.5.3 is fetched from GitHub, unless the folder already contains a `pyrefly` |
| `forma-go` | Go 1.27.4 or newer |
| `forma-csharp` | The .NET 11 SDK |
| `forma-typescript`, for TypeScript and JavaScript | Node.js 18 or newer. The build fetches a checked copy of TypeScript 6.0.3 for projects without a supported compiler |
| `forma-cpp` | CMake 3.28 or newer and the full LLVM 23.1 archive for your system, including Clang headers and static libraries. On Windows also install Ninja and Visual Studio's Desktop development with C++ workload |

Unpack the LLVM archive in your home directory or in `/opt`, and keep the name of its folder. An installer that contains only
the compiler may lack the libraries. Forma looks for tools next to the compilers on your `PATH` and in the project's
compilation database, in the usual installation folders, on Windows also where Visual Studio and the SDK say they are
installed, and on macOS in both of Homebrew's folders and wherever `xcrun` says the SDK is.

If there are several suitable versions, Forma takes the newest. To choose one yourself, set a variable such as `GOROOT`,
`DOTNET_ROOT`, `CARGO`, `RUSTC` or `CMAKE_PREFIX_PATH`. If it is set in several places, the first of these counts:

1. `environment` in the project's file, which applies only when that reader runs, not to the build
2. `forma.env`
3. the shell in which you call the script

A variable from the shell that doesn't lead to a suitable tool is reported and then ignored. One that you have set in the
first two places is binding: Forma reports the tool as missing instead of taking another.

The scripts themselves run in the Python that `PYTHON` names in the shell. If that one is unsuitable or not set, they look for
another.

## Settings

A project is set up the first time an agent starts a session in a Git working tree or searches a path in one. The server keeps
answering in the meantime. The project's file names the main working tree, even if the session is in another one. Forma never
goes looking for repositories by itself. It also passes over working trees without any language it reads, and repositories
that lie inside a folder another project has already named. To set a project up by hand, run
`sh run.sh add "/path/to/project"` in this folder.

Either way, Forma chooses the readers by the files in the working tree, including new ones that Git doesn't track yet but not
those it ignores. Some languages need preparation:

- **C++** needs a compilation database, which CMake writes with
  `cmake -S . -B build -G Ninja -DCMAKE_EXPORT_COMPILE_COMMANDS=ON`, for example. Forma takes the newest one that lists
  sources of this working tree, even if it is in a build folder that Git ignores.
- **C#** projects have to be restored first. The reader then asks MSBuild for the command lines.
- **TypeScript and JavaScript** need Node.js, which Forma finds by itself. The reader uses the project's own TypeScript
  compiler if it supports that version, and otherwise the copy installed with the reader.

The readers for Go and Rust find modules and workspaces by themselves.

When a new language appears in the project, Forma notices it at the start of a session or when a search finds something in it,
and uses the reader for it without changing the file. A project whose working tree no longer exists is ignored.

A project's file can name a reader that hasn't been built on this machine. That is on purpose: because Forma knows which
reader the project needs, it can say what is missing and how to install it. Until then, searches work there as
everywhere else, only without callers for that language.

For custom arguments, additional folders or registered names, edit the project's file in `~/.forma/projects`, here
`harbour.json`:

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

### Leaving a project out

Add `"disabled": true` to the project's file and run `sh run.sh anew`. Don't delete the file, or the next session will set the
project up again. Forma then runs no reader for the project or any of its worktrees. Searches still work there, but don't show
any callers, and `check_change` refuses to answer. To bring the project back, remove that line and restart the server.

Reading a Rust or C# project [can run code from it](../README.md#your-projects). For a repository you don't trust, create the
file yourself before an agent starts a session there or searches it. This is all it needs:

```json
{ "built": "/home/me/unknown", "disabled": true }
```

If the server is already running, restart it with `sh run.sh anew`. Otherwise it keeps saying in this repository that indexing
has not completed, although it reads nothing there.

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

The server keeps what it knows about a worktree in memory while somebody works with it: from the first query or the start
of a session there until every program that asked about it has ended, or the worktree is deleted. After that, the next query
loads it again from the store. What several worktrees of a repository have in common is in memory once.
As an example: with a repository of about 1,300 C++ sources and some smaller ones, the server took about 50 MB before
anybody asked, 1 GB for 12 worktrees in use at the same time, and 3.7 GB for 121.

The server sees which program is at the other end of a connection only on Windows and Linux, and only if that program runs
on the same machine. On macOS, or if the query comes from WSL or another machine, it keeps the worktree until the worktree
is deleted or the server stops.

A worktree that you have built has a `compile_commands.json` of its own, in the same place as in the tree named by `built`,
and its C++ sources are read with that one. Sources it doesn't list, and worktrees without one, go by the file of the tree in
`built`. Changes to either are picked up at the next query. A new C++ source file is therefore known once its own worktree or
the tree in `built` has been configured with it.

What the readers found is kept once for all worktrees of a repository. A worktree with the same content as another, or as
itself at an earlier time, isn't read again. Results that no worktree uses any more are deleted after two days.

The C# reader works with command lines that were recorded from MSBuild. To record them again after a change to the way the
projects are built, run:

```sh
~/.forma/forma-csharp/forma-csharp commands <the working tree> <a folder>
```

The last argument is the folder given as `commands` in the project's file.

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

To check from elsewhere whether the server is up, send it any request without the token. The answer is a 401, whatever
the address, and on purpose nothing more: whoever has no token learns nothing except that the server is there.

To install a new version, unpack its archive into `~/.forma` or run `build.sh` in a source checkout. Then run
`run.sh` from the corresponding `deploy` folder. The running server finishes the requests it has already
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

The server and its token are written into each agent's own settings: `.claude.json` for Claude Code,
`~/.codex/config.toml` for Codex and `~/.gemini/config/mcp_config.json` for Antigravity. The hook, which contains no
token, goes into `settings.json` for Claude Code and into `hooks.json` in the same folders for the other two. Everything
else in these files is left as it was, and if the script doesn't recognise the structure of a file, it leaves that file
alone and says why.

Before changing a settings file for the first time it saves a copy as `<file>.before-forma`. `out` takes the entries out
of the file and then deletes the copy, even if the file has been changed by others in the meantime. If other servers
were installed with the same installer, their copies may contain Forma's entries as well; the script updates or removes
those too, so no old token stays behind in a copy.

Run `put` again whenever the token changes, and restart sessions that are already running so that they pick up the
change. If this server replaces another MCP server, `sh install.sh put <name of that server>` also removes that server's
entries, including those in the `.mcp.json` files of projects that Claude Code knows about. The copies of those files
are kept in `~/.claude`, with the project's path in their names. `out` does not bring the entries back.

Each agent also gets a hook, `hooks/forma_start.py`. Nothing starts Forma when the machine boots, so the hook starts the
server at the beginning of a session if it isn't running yet. If the server can't start, the agent is told so, along
with the reason, and the session continues. The hook also tells the server the folder of the session, so that whatever has
changed there is read before the first query. The hook doesn't wait for that to finish.

If the project needs a tool that is missing, the hook says so once, at the start of the session. A search says the same, but
only about the languages in which it found something. When the hook itself has to start the server, the server already accepts
searches while it is still looking for Git and the compilers. If that takes longer than the hook waits, the first session
doesn't get the message, but searches and later sessions do. `run.sh`, on the other hand, waits until everything has been
checked. The LLVM archive and the development headers for C++ are needed only to build the reader, so once it is installed,
only the build checks for them.

Each worktree is brought up to date by one run at a time, and further requests join that run. `forma.log` has a line for each
run that found something to read. When the server starts, it begins with the working trees and folders named in the settings.

`put` copies the hook into the settings folder of each agent and writes the absolute path of `~/.forma` into the agent's
settings, so run `put` again if you move that folder. Codex runs a new or changed hook only after you have looked at it there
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
Antigravity on Windows. The release tests on all three systems use a test client in place of an agent account.
