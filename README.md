# Forma

[![Windows x64 tests on main](https://github.com/debuggin/forma/actions/workflows/windows.yml/badge.svg?branch=main)](https://github.com/debuggin/forma/actions/workflows/windows.yml)
[![Linux x64 tests on main](https://github.com/debuggin/forma/actions/workflows/linux-x64.yml/badge.svg?branch=main)](https://github.com/debuggin/forma/actions/workflows/linux-x64.yml)
[![Linux arm64 tests on main](https://github.com/debuggin/forma/actions/workflows/linux-arm64.yml/badge.svg?branch=main)](https://github.com/debuggin/forma/actions/workflows/linux-arm64.yml)
[![macOS Intel tests on main](https://github.com/debuggin/forma/actions/workflows/macos.yml/badge.svg?branch=main)](https://github.com/debuggin/forma/actions/workflows/macos.yml)
[![Release and its tests](https://github.com/debuggin/forma/actions/workflows/release.yml/badge.svg?event=push)](https://github.com/debuggin/forma/actions/workflows/release.yml)
[![Latest version](https://img.shields.io/github/v/release/debuggin/forma)](https://github.com/debuggin/forma/releases/latest)
[![MIT licence](https://img.shields.io/github/license/debuggin/forma)](LICENSE)

Forma is a code search server for AI agents that also shows them what a change could break. Agents grep as they always
have and get the same hits, grouped by function. Forma fills the remaining space with complete definitions and
shows callers and calls where the compiler knows them. It speaks
[MCP](https://modelcontextprotocol.io), runs on your own machine and doesn't upload your code.

Say you have a small Rust repository called `harbour` that sells ferry tickets, and you ask an agent to lower the child
fare. The code has two functions called `price`, one for passengers and one for freight. The agent greps for `fn price`,
and this is the part of the answer about passengers:

```
src/tickets.rs
 in price 2-4
1-/// What a crossing costs, in cents.
2:pub fn price(adults: u32, children: u32) -> u32 {
3-    adults * 900 + children * 450
4-}
called by 2:
 src/refunds.rs:4-6 refunds::give_back @5
 src/tickets.rs:6-8 tickets::sell @7
a change reaches 3 functions: src 3
```

Before changing anything, the agent now knows to check that refunds and ticket sales still work with the new fare. The
last line counts indirect callers too: two functions call `price` directly, and a third calls one of those two. The
freight version is in the same answer with its own caller, so the two never get mixed up.

After the edit, the agent can call `check_change`. It compares the code with the last commit and lists the callers that
haven't been touched, so the agent can go through them before it calls the job done:

```
changed: 1 functions, types and fields; 1 of them are used where nothing is changed
src/tickets.rs:2-4 tickets::price is called by 2 functions unchanged:
 src/refunds.rs:4-6 refunds::give_back @5
 src/tickets.rs:6-8 tickets::sell @7
```

We can't promise that this leads to fewer broken changes: our first comparison, with an early version and only some of
our test tasks, showed no gain. And if your whole codebase fits into a few files that an agent reads in full anyway, you
don't need Forma.

The name is Latin for the wooden form that a shoemaker builds a shoe around. Here, the form is what the compiler knows,
and the agent's change has to fit it.

## Start it

You need Git, Python 3.11 or newer and OpenSSL. Run these commands in a shell on Linux or macOS, or in Git Bash
on Windows. Git Bash comes with OpenSSL. On Linux, Forma uses `ps` to check which process it is about to stop.
If `ps` is missing, install it (`procps` on Debian and Ubuntu).

Forma runs on the machine with your working copies and compilers.

### Install from a release

Download the archive for your machine from the [latest release](https://github.com/debuggin/forma/releases/latest).
Compare its SHA-256 hash with the line for that file in `SHA256SUMS`.

| System | Archive ends in |
|---|---|
| Windows x64 | `-windows-x64.tar.gz` |
| Linux x64 or Arm64 | `-linux-x64.tar.gz` or `-linux-arm64.tar.gz` |
| macOS on Intel | `-macos-x64.tar.gz` |

On a Mac with Apple silicon, [build Forma from source](#build-from-source); we don't test it there.

In the download folder, use the name of the archive in place of `FILE.tar.gz`.

```sh
mkdir -p ~/.forma
tar -xzf FILE.tar.gz -C ~/.forma
cd ~/.forma
```

### Build from source

For a source build you also need Rust 1.96 or newer, a C compiler and its development headers.
[The build instructions](deploy/README.md#build) list the tools for the optional readers.

```sh
git clone https://github.com/debuggin/forma.git && cd forma
sh deploy/build.sh                             # takes several minutes
```

### Start the server

After either installation, stay in that folder. Generate a token on the first install only.

```sh
test -f ~/.forma/token.txt || openssl rand -hex 32 > ~/.forma/token.txt
sh deploy/run.sh
```

Everything ends up in `.forma` in your home directory, on every system: the programs, the token, your settings and what
Forma knows about your code. If you want it elsewhere, [deploy/README.md](deploy/README.md) says how.

`run.sh` starts the server in the background and returns as soon as it is up. If it prints nothing, it worked; otherwise
it tells you what went wrong, and the server's own output is in `forma.log`, next to the token. The server keeps running
when you close the shell.

The server listens on `http://127.0.0.1:8771/mcp`. If that port is taken, create a file named `forma.env` next to the
token with a line such as `FORMA_LISTEN=127.0.0.1:8780`, and start it again. Keep the token safe, because anyone who has
it can read every file the server can read.

### Your projects

`grep` and `searches` work in any folder. When an agent starts a session in a Git working tree, or searches a path in one,
Forma records the project in `~/.forma/projects`, picks a reader for each language it finds, and reads the code in the
background. All worktrees of a repository share one project.

The project has to be ready for a local build: C++ needs a `compile_commands.json`, Rust a `Cargo.lock`, Go its modules,
and C# restored projects. For TypeScript and JavaScript, Forma needs Node.js 18 or newer and brings its own copy of the
TypeScript compiler. If a tool is missing, the session hook and searches in that language tell you how to get it.
After installing it, run `sh deploy/run.sh anew`. If you built from source and the build skipped a reader,
run `sh deploy/build.sh` first. [deploy/README.md](deploy/README.md#settings) explains which folders Forma skips and
how to set a project up ahead of time with `sh deploy/run.sh add ../harbour`.

**Reading a project can run code from it.** To learn what the compiler knows, Forma starts `cargo check` for Rust, which runs
the project's build scripts and procedural macros, and MSBuild for C# projects that have been restored, which runs the
targets in their project files. This happens in the background, as soon as an agent starts a session in the repository or
searches it. If you don't trust a repository, [leave it out](deploy/README.md#leaving-a-project-out) before an agent goes
there. You can still search it, but without callers.

You can add as many projects as you like, and each gets an index of its own. The path an agent searches decides which
one answers, so an agent working in one project can look something up in another by naming its path, and otherwise never
hears of it.

### Connect your agents

The next step registers the server with Claude Code, Codex and Antigravity, whichever of them you have. Be aware that `put`
edits the settings of these agents and gives each a hook that starts the server if it isn't running. It then starts each one
once, on the account you are logged in with, and has it send a small request to check the connection:

```sh
sh deploy/install.sh put          # to preview the changes, use show instead of put
```

For each agent you should see a line that says `answered`. If it says `NOT answered`, the reason follows. Your agents
need no extra instructions, because they search the way they always do. Restart any sessions that were already open.

Any other MCP client has to send the token with every request, as `Authorization: Bearer <token>`. To set up Claude Code
by hand for a single project, put this into a file named `.mcp.json` in the project's folder:

```json
{ "mcpServers": { "forma": { "type": "http", "url": "http://127.0.0.1:8771/mcp",
    "headers": { "Authorization": "Bearer <token>" } } } }
```

If Forma takes the place of another index or graph of the code, [docs/migrating.md](docs/migrating.md) says how to keep what
was written into the old one, and how to check that no answer is lost.

## Why Forma exists

I have a lot of AI coding agents working on my code, and they all find their way around it with grep. So an agent
changes a function, the build is green, the tests are green, and it reports a job well done. A week later I'm looking
at something broken at the other end of the codebase, in a caller that nobody had touched, and another agent has to be
sent in to fix it. Grep did nothing wrong, which is the irritating part. It tells you where a name appears, and the
agent never asked who depends on the code behind it.

After enough rounds of this I wanted to know how bad it was, so I had the agents go through the repository's history.
They came back with 58 fixes for something an earlier change had missed. In 13 of them, nothing in the code would have
warned anybody, and you simply had to know a colleague who knew. Another 12, by their count, were tied together only by
a shared name, like an SQL column. The other 33 were plain calls and types, the kind of connection a computer is
supposed to be good at.

What made the 33 hard to take was that I already had the cure. There was a graph of the entire codebase, showing what
calls what, and I could not get the agents to use it. You can offer an agent whatever you like, and it will thank you
and run grep. The graph had also fallen nearly two weeks behind the code by then, so any agent that did consult it was
getting a history lesson.

A sensible team might have asked why nobody was using the graph. My agents and I went shopping for a more accurate one
that nobody would use either. We found a promising candidate, and the agents tested it on 60 calls to functions that
share their name with some other function. It got 41 of them wrong. Faced with a call to `price` and several functions
named `price`, it just picked one. What landed on my desk after that was a careful report on how accurate the graph
was, with suggestions for making it more so. I wrote back one line: "how can a graph be wrong, it's fact".

I still don't see what else there was to say. The compiler knows which `price` a call means, every single time, because
knowing that is its job. If your graph disagrees with the compiler, what you have is a graph of words that happen to be
in the code. My agents had put real work into measuring how often a fact was true, and then written up the results.

That was the end of the report, and we did what we should have done in the first place, which was to ask the compiler.
Forma has a small program for each language, which we call a reader, and its whole job is to ask the compiler, or a
type checker in the case of Python, which function each call refers to. Lua and shell have neither, so there the reader
goes by the syntax and admits it when it can't tell. Another reader follows shared names, such as those SQL columns.

Now the graph was right, and then it tried to kill my machine. Each agent works in its own git worktree, and we had
been responsible adults and put a limit on how many readers could run at once. What we hadn't noticed was that every
worktree got a limit of its own. One night a server had 184 readers going and the machine ran out of memory. We killed
the server, and the readers carried on without it. There is now one limit for the whole server, identical files are
read only once, and when the server dies it takes its readers with it, which is rather the point of killing one.

That still left the problem we'd been avoiding since the beginning, which was that I could own the most truthful graph
in the world and the agents would thank me and run grep. Fine, then: grep it is. Forma's search is called `grep`, takes
the same arguments, and returns the same matches as ripgrep, and when a search comes down to a few functions, it slips
their callers in underneath. We gave Claude 268 small coding tasks, left its built-in search where it was, and never
mentioned Forma. In 267 of them, its first search went to Forma. I'd love to claim it saw the quality, but my best
guess is that it saw the word grep.

After all that, you'd hope I could tell you it works. I can tell you that I had seven of the old misses replayed, and
that Forma found everything for both of the broken calls and for three of the five shared names. The other two had no
shared name in them at all, because my agents had counted them wrong. What I can't tell you is whether agents make
fewer mistakes with it. Our first comparison, with an early version and only some of our test tasks, showed no gain at
all, and the full one is still to come. For now, when an agent searches for the function it's about to change, the
caller I would have been hearing about a week later is sitting right there in the results, with its file and line
number. It can still ignore it, but at least now it has to do it on purpose.

## Tools

| Tool | What it does |
|---|---|
| `grep` | Searches all text files for a regular expression, with the same hits as `rg --engine auto` in ripgrep 16.0.0 |
| `searches` | Searches and reads files together, including syntax searches with `ast-grep`. Give it the working folder in `path` and a list of shell-style `commands` |
| `check_change` | Lists changed functions, types and fields that are still used by code the edit didn't touch. Works in every project recorded in `~/.forma/projects`, unless you have [left it out](deploy/README.md#leaving-a-project-out) |

Agents get the full list of arguments from the server through MCP. Two things may surprise you: paths must be absolute,
because the server can't know which folder an agent is working in, and `check_change` can compare with any commit, not
just the last one, if you pass it as `since`.

Lines with a hit are printed as `number:text` and the code around them as `number-text`. A hit in code comes with the name
and line range of the function or type it is in, while logs, JSON, settings and prose are shown as plain numbered lines. A
reply has at most 30,000 bytes. The lines that were asked for come first, and Forma uses the remaining space for complete
definitions. If only part of a function is shown, and there is room for it, the reply includes a `sed` command. Passed to
`searches`, it reads the lines of that function, along with its callers and calls as far as they fit. Hits that don't fit are
counted by file or folder.

An agent can give `searches` several commands in one call, for example:

```json
["rg -n 'price' src | grep -v test | head -20", "sed -n '2,14p' src/tickets.rs"]
```

Commands can be combined with `;` or `&&`, and a `cd` applies to the rest of its entry in the list. Forma understands
`grep`, `git grep`, `rg`, `ast-grep`, `cat`, `nl`, `head`, `tail`, `sed -n` with line numbers, `cut`, `wc -l` and
`Get-Content`. A pipe works on the same lines as it would in a shell, before Forma adds locations and callers, so
`cut -c1-80` after `grep -n` counts the line number too. After a pipe or a command that reads a file, only the selected lines
are shown. Forma interprets the commands itself and never starts a shell. If it doesn't support something, it says what.

## Who calls whom

When there is room, Forma lists who calls a function, what it calls, and how many functions a change to it can affect, even
if only part of the function was asked for. A broad search may show just a summary of the callers, or only the function's name
and lines. For a type, Forma lists the code that constructs it and the code that reads and writes its fields. Where this
information comes from depends on the language:

| What | Source of the information |
|---|---|
| C, C++, Go, C#, Rust | their own compilers |
| TypeScript, JavaScript | [the TypeScript compiler](readers/typescript/README.md), with the types it can infer for JavaScript |
| Python | Pyrefly, a type checker |
| Lua | its syntax, when that is enough to resolve a call |
| shell, PowerShell, batch | their syntax, when that is enough to resolve a call |
| a script and the host function it calls, SQL and its tables, settings, files named in a list or a script | a registered name that is the same on both sides |

A registered name is defined in one part of a project and looked up in another, like a function that a program exposes
to its scripts. Forma keeps connections made by name separate from calls that the compiler has resolved. To get them, list
the `names` reader in the project's file, as [readers/names/README.md](readers/names/README.md) explains; it is the one reader
that Forma doesn't set up by itself.

If Forma doesn't know something, it says so on a line of its own:

| The line begins | Meaning |
|---|---|
| `called by nothing` | Every file was read and nobody calls it. If some code wasn't read, the line goes on `a compiler has read` |
| `name also at, by the text alone` | The name appears here in code that no compiler has read in its current state: files that aren't part of any build, files with errors, files that changed a moment ago, lines the build leaves out, or a language without a reader. It could be this function or another one with the same name. `has its own` marks a file with a function of that name in it |
| `stored, passed or exported, not called` | This code uses the function as a value, so the call may happen elsewhere |
| `not settled` | This code might refer to the function or type, but no compiler can tell |
| `not seen` | These lines of the function are left out of this build, or no compiler has read a file you changed |
| `callers and callees can't be indexed` | No build compiles this file, or the build leaves these lines out |
| `indexing has not completed` | Forma still has to read this many source files; what follows is what it knew before. A changed file is named only if it can change this answer: it is shown, or it contains the name you asked about |
| `indexing callers has not completed` | Forma is still loading what it knows about this worktree. The same is said of callees and of uses by name |
| `not looked at` | Another program has the file locked, so Forma uses what it last knew about that file |
| `indexing ... failed` | The part named there could not be read or loaded, for the reason given, such as a missing `Cargo.lock`. If it names files, the rest was read normally |
| `with errors for the compiler` | A changed file doesn't compile right now, so Forma can't tell what the change added |

If some of the code hasn't been read in its current state, that warning comes first, and what Forma does know follows
after the words `without that,`.

The names are found by syntax, not by a plain text search. Comments and strings don't count, and neither do places the
language rules out: in C++, `ship.fare()` can't call a function outside a class. If not everything fits into the reply,
its last line says for how many functions the callers are missing.

No answer waits for a reader. When files have changed, Forma re-reads them in the background and answers from what it knew
before; until it has finished, it searches the changed files by name. The hits themselves always come from the files as they
are now. Forma also re-reads changed files after every answer and, in the folder an agent works in, at the start of the
session, so there is rarely much left to do. Halfway through a change, when much of the code doesn't compile, it falls back
on what it learned the last time it did. That way, `check_change` still lists the callers
of `price` after you add a parameter, delete the function or remove the whole file. Such results are marked `as it was`,
meaning either before the change or when the code was last read. Code that has never compiled since Forma first read it
has no earlier version to fall back on.

One server handles all your projects, each a repository with all its git worktrees, plus any script folders you add.
Projects share nothing. Within one, each worktree has its own results, but content that is identical in several of them
is read only once.

## Running it

[deploy/README.md](deploy/README.md) lists all settings and explains how to install a new version while agents are
working and what happens after a reboot. [readers/README.md](readers/README.md) describes what each reader needs. If a
language's reader is missing, search still works, and Forma tells you what to install for the callers.

## Build and test

`cargo test --workspace --locked` runs the tests that need only Rust, a C compiler and Git. The tests that need
another compiler are listed in [readers/README.md](readers/README.md#tests). Run `python -m unittest discover -s deploy`
for tool discovery, setup and startup. Set `FORMA_TEST_PROGRAM` to the built server beside its readers to include the
test that starts Forma and asks it who calls a TypeScript function. `cargo clippy --workspace --all-targets --locked
-- -D warnings` and `cargo fmt --all --check` must both pass cleanly.

Every push to `main` runs these checks, builds the archives and tries out each one in a fresh home. For a release,
set the version in the root package in [Cargo.toml](Cargo.toml) according to [Semantic Versioning](https://semver.org/)
and write the changes for users in [RELEASE.md](RELEASE.md). Run **Release** by hand on `main` with the proposed
tag (`v` followed by that version) to try everything without publishing. Pushing the matching tag runs the same
checks and publishes the tested files with their SHA-256 checksums. The server reports its version at startup and
in the MCP `initialize` reply.

## Origin and licence

[NOTICE](NOTICE) says where Forma comes from and what is built into it. Forma is released under the MIT licence; see
[LICENSE](LICENSE).
