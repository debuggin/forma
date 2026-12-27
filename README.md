# Forma

Forma is a code search for AI agents that also tells them what a change would affect. An agent greps as it always has
and gets the same hits, each listed under the function that contains it. When a search comes down to a few functions,
each of them arrives with its callers, as the compiler knows them. After an edit, the agent can ask what depends on the
changed code and hasn't been changed with it. Forma is a single server that speaks
[MCP](https://modelcontextprotocol.io) and has three tools, and no code leaves your machine.

In Rome, a *forma* was a shoemaker's last, the wooden foot that a shoe is built around. In our case the compiler's facts
are the last and an agent's change is the shoe. When the two don't fit, it isn't the last that is wrong.

If all your code fits into a few files that an agent reads in full anyway, you don't need this.

## Start it

You need Git, Rust 1.96 or newer, a C compiler, Python 3.11 or newer and OpenSSL (Git Bash includes it), on Windows or
Linux. Nobody has tried it on macOS yet. The lack of a Dockerfile is deliberate: Forma reads files where your agents
work on them and calls the compilers installed there, so it runs directly on the host. You also clone
[Pensum](https://github.com/debuggin/pensum), our task store for agents, next to it, because the script that registers
either server with your agents lives in that repository. You don't have to run Pensum itself.

On Windows, run all of these commands in Git Bash:

```sh
git clone https://github.com/debuggin/pensum.git
git clone https://github.com/debuggin/forma.git && cd forma

sh deploy/build.sh ~/forma-programs                     # takes some minutes

export FORMA_CREDENTIALS=~/forma-settings               # outside any repository
mkdir "$FORMA_CREDENTIALS"
openssl rand -hex 32 > "$FORMA_CREDENTIALS/token.txt"
sh deploy/run.sh ~/forma-programs/forma
```

The server listens on `http://127.0.0.1:8771/mcp`, and its two search tools, `grep` and `ast_grep`, already work on any
folder. If that port is taken, create a file named `forma.env` next to the token before the first start, with a line
such as `FORMA_LISTEN=127.0.0.1:8780`. Anyone who has the token can read every file the server can read, so look after
it.

To report who calls whom, Forma needs to know which repository your code is in and which compilers to ask. For a Rust
repository called `harbour`, add these lines to the same `forma.env`. Paths must be absolute; on Windows they look like
`C:/Users/me/harbour`:

```
FORMA_BUILT=/home/me/harbour
FORMA_STORES=/home/me/forma-settings/stores
FORMA_READERS=/home/me/forma-settings/readers.json
```

Then create the `readers.json` file that the last line refers to:

```json
{ "rust": { "program": "/home/me/forma-programs/forma-rust" } }
```

For Rust, the repository must contain a `Cargo.lock`, and `cargo` must be in the PATH of the shell that starts the
server. The other languages are covered in [readers/README.md](readers/README.md). Now restart the server so that it
picks up the new settings, and register it with Claude Code, Codex and Antigravity:

```sh
sh deploy/run.sh ~/forma-programs/forma anew
export FORMA_PROGRAM=~/forma-programs/forma
sh deploy/install.sh put          # show in place of put only says what it would change
```

As its last step, `put` starts each of these agents once and sends a small request, using the account the agent is
logged in with, to check that it gets an answer from Forma. Any other MCP client has to send the token with every
request, as `Authorization: Bearer <token>`. To set up Claude Code by hand for a single project, put this into a file
named `.mcp.json` in the project's folder:

```json
{ "mcpServers": { "forma": { "type": "http", "url": "http://127.0.0.1:8771/mcp",
    "headers": { "Authorization": "Bearer <token>" } } } }
```

The agents need no instructions; they search as they always do. Suppose one of them has been asked to lower the child
fare on a ferry. The `harbour` repository has two functions called `price`, and this is what a `grep` for `fn price`
returns for the one it is after:

```
src/tickets.rs
 in price 2-4
1-/// What a crossing costs, in cents.
2:pub fn price(adults: u32, children: u32) -> u32 {
3-    adults * 900 + children * 450
4-}
called by 2:
 src/refunds.rs:5 refunds::give_back
 src/tickets.rs:7 tickets::sell
a change reaches 3 functions: src 3
```

The last line also counts the callers of those callers, by folder. The other `price` is for freight. It appears in the
same answer with its own caller listed below it, and the two are never mixed up. Once the agent has changed the fare,
`check_change` compares the files with the last commit, or with the commit given in `since`, and reports which callers
were left untouched:

```
changed: 1 functions, types and fields; 1 of them are used where nothing is changed
tickets::price is called by 2 functions unchanged:
 src/refunds.rs:5 refunds::give_back
 src/tickets.rs:7 tickets::sell
```

## Why Forma exists

You ask an agent to change a function, and it does everything you could reasonably expect: it greps for the name, edits
the lines it finds, and hands you a build with green tests. A week later somebody is repairing a caller in some other
corner of the code, which the change had broken and which nothing had thought to mention. Grep can't be blamed for that,
since it was asked where a word appears and not who depends on it.

We had seen this happen often enough to go back through our own repository and count, and we found 58 repairs of
something that an earlier change had overlooked. In 33 of them the two places were joined by a call or a type, so
anybody who had bothered to ask "who uses this?" would have been told. In 12 they were joined only by a name written
down twice, such as an SQL column or a file in a list. In the other 13 nothing in the code joins them at all, and for
those you still need a colleague.

What made the 33 embarrassing was that we already owned a tool that could answer the question. It held a graph of the
entire codebase, and our agents hardly ever went near it, because agents grep. They have always grepped, and you can put
something better next to grep for as long as you like. The graph was also nearly two weeks behind the code, so they had
a point.

Naturally we concluded that what we needed was a better graph. We found one that read code well, took 60 of its calls,
all to names that more than one function has, and looked them up in the code, where 41 of them turned out to lead to the
wrong function. Faced with a call to `price` and several functions of that name, the graph had simply picked one and
reported it with a straight face. We wrote up with great care how often it was right and how it might be improved, and
the owner of the project replied with a single line:

> how can a graph be wrong, it's fact

There isn't much to say to that, because when a program is built, something settles which `price` is meant every single
time. If our graph saw it differently, it wasn't a graph of the code but of the words in the code, and we had been
carefully measuring how often a fact was true.

### Ask the compiler, answer in grep

So Forma leaves the question to the one program that has to get it right. For each language it has a small helper, which
we call a reader, that asks the compiler which function every call means and writes down the answer. For Python it has
to make do with a type checker, and for Lua and shell scripts, which have neither, it goes by the syntax and admits it
when the syntax doesn't settle a call.

That gave us a graph that was right, which nobody was going to ask any more often than the one that was wrong. Rather
than teach agents a better habit, we put the graph inside the one they have. Forma's search tool is called `grep`, takes
the arguments they already use and finds what ripgrep finds, and it lists a function's callers whether or not anybody
thought to ask.

To see whether they would take to it, we gave Claude small coding tasks, left its own search switched on and never
mentioned Forma. In 267 of 268 runs its first search went to Forma, which is the kind of number that ought to make you
suspicious. It proves that agents will use the thing, and nothing about whether it does them any good.

The answers themselves were another matter, because they were honest to a fault: every one of them ended with a list of
everything Forma couldn't be sure of, like the small print on a loan. The owner read one and asked, "Why doesn't it say
nothing extra?", and we had no good answer. An unsettled place is now mentioned only when it could really be a use of
the function you asked about.

The next mistake cost us the machine's entire memory. Each of our agents works in a git worktree of its own, and we had
sensibly limited how many readers could run at once. The limit worked perfectly, in every worktree separately, until one
server had 184 readers going, and when we killed that server, the readers, whom nobody had told, carried on. There is
now one limit for the whole server, a file that is the same in several worktrees is read once, and when the server goes,
its readers go with it.

### What it can't do

Forma follows calls, types and registered names. A registered name is one that one side makes known and the other side
asks for: a function that a program exposes to its scripts, a database table, a setting, a file in a list.

That accounts for the kind of link behind the 33 repairs, but only for some of the 12. We replayed five of those 12, and
in three of them Forma named every place that had been overlooked. In the other two there turned out to be no name to
follow, because a container image lacked a newly included header, and a script sent one folder but not the new one
beside it. As for the 13 where nothing in the code joins the two places, they are still a matter for the colleague.

Whether agents break less with Forma is the question that matters, and we don't know yet. Our first comparison showed no
gain, and although it used an early version and only part of our test tasks, we are not going to promise that the full
one will look any better. For now the forgotten caller is in the answer, with file and line, and we claim nothing beyond
that.

## Tools

| Tool | What it does |
|---|---|
| `grep` | Searches all text files for a regular expression, with the same hits as `rg --engine auto` in ripgrep 16.0.0 |
| `ast_grep` | Searches the files of one language for a syntax pattern, with the same hits as `ast-grep run` 0.51.3, except that `.h` files also count as C++ |
| `check_change` | Lists what an edit has changed that is also used in places the edit didn't touch. Available only when `FORMA_BUILT` is set |

Agents learn the arguments from the server itself, through MCP, and the names match those of the search tools they
already know. Paths must be absolute, because the server doesn't know which folder an agent is working in. Files that
git ignores are skipped.

Each hit is listed under its file and the element that contains it, along with that element's line range:

| In | A hit is listed under |
|---|---|
| code in 16 languages, shell, PowerShell, proto | the function or type, or the message or rpc |
| JSON, YAML, TOML | the nearest enclosing key or list entry that spans several lines, with its path: `tools[3].files` |
| SQL | the statement, as parsed by Postgres' own parser; in a file that Postgres can't parse, hits are listed without one |
| Markdown | the headings above it |
| CMake | the function, or the command if it spans several lines |
| Dockerfile | the build stage |
| batch | the label, which counts as a function |

A line containing a hit is printed as `number:text`, any other line as `number-text`. If the hits fall in no more than 3
functions or types that together have no more than 120 lines, those are shown in full. After about 30,000 characters,
the remaining hits are counted per file or folder, so none is dropped silently. The files are searched afresh for each
query, so the hits are never older than the files.

## Who calls whom

A function shown in full is followed by its callers, the functions it calls, and the number of functions a change to it
can reach. A type is followed by the places that construct it and the places where its fields are read and written.

| What | Source of the information |
|---|---|
| C, C++, Go, C#, Rust | their own compilers |
| Python | Pyrefly, a type checker |
| Lua | its syntax, as far as that settles a call |
| shell, PowerShell, batch | their syntax, as far as that settles a call |
| a script and the host function it calls, SQL and its tables, settings, files named in a list or a script | a registered name that is the same on both sides |

Connections made by name are reported separately from what the compiler knows. When something isn't known, the answer
says so on a line of its own:

| The line begins | Meaning |
|---|---|
| `not settled` | This place could be a use, but no compiler can tell |
| `not seen` | This place is not part of any build, or is in lines that this build leaves out |
| `not read yet` | A file has changed and is still being read; ask again in a moment |
| `not looked at` | Another program has the file locked, so Forma relies on what it last knew about it until the file is free |
| `not read as it is now` | The reader couldn't read this part and says why, for example because `Cargo.lock` is missing. The other parts have been read |
| `with errors for the compiler` | A changed file doesn't compile at the moment, so what is new in it isn't known |

Whatever is known despite the gap follows after `without that,`.

An edited file is re-read at the next query, and so is a new file or one whose compiler flags have changed. In the
middle of a change, much of the code doesn't compile, and a compiler says little about a call that no longer fits. Forma
therefore keeps what it knew when the code last compiled. Add a parameter to `price`, or delete the function, alone or
together with its file, and `check_change` still lists its callers. It marks this information `as it was`, meaning
either before the change or when the code was last read. Only code that has never compiled since Forma first saw it has
no earlier state to fall back on.

One server does this for one repository, including all its git worktrees, and for any script folders you name. Each
worktree has its own set of facts, and whatever is identical in two of them is read once.

## Running it

[deploy/README.md](deploy/README.md) lists all settings and explains how to install a new version while agents are
working and what happens after a reboot. [readers/README.md](readers/README.md) describes what each reader needs. If a
language has no reader, answers say that its callers are not known, and the other languages work as usual.

## Build and test

`cargo test --workspace --locked` runs all tests that need nothing but Rust, a C compiler and Git. The tests that need
another compiler are listed in [readers/README.md](readers/README.md#tests), and `python deploy/test_forma_start.py`
tests the script that starts the server. `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo fmt
--check` must both pass cleanly.

## Origin and licence

[NOTICE](NOTICE) says where Forma comes from and what is built into it. Forma is released under the MIT licence; see
[LICENSE](LICENSE).
