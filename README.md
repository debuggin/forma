# Forma

Forma searches code for AI agents, and tells them with each hit what it will touch. An agent greps as it always has. It gets
the same hits, each in the function it stands in, and below it who calls that function, as the compiler knows it. After an
edit it can ask what still depends on the change and wasn't looked at. It is one server over
[MCP](https://modelcontextprotocol.io) with three tools, and no code leaves the machine.

A *forma* was a shoemaker's last in Rome, the wooden foot that a shoe is built around. When the two don't fit, it isn't the
last that is wrong.

If all your code fits into a few files that an agent reads whole anyway, you don't need this.

## Start it

You need Git, Rust 1.96 or newer, a C compiler and Python 3.11 or newer, on Windows or Linux. On macOS nobody has tried it
yet. There is no Dockerfile, and that is on purpose: Forma reads the files where your agents work on them, and asks the
compilers that are there, so it runs on the machine itself. [Pensum](https://github.com/debuggin/pensum), which keeps the
tasks for the same agents, is cloned beside it, because the program that puts either of them into your agents lives there.
You don't have to run it.

On Windows, say all this in the shell of Git:

```sh
git clone https://github.com/debuggin/pensum.git
git clone https://github.com/debuggin/forma.git && cd forma

sh deploy/build.sh ~/forma-programs                     # takes some minutes

export FORMA_CREDENTIALS=~/forma-settings               # outside any repository
mkdir "$FORMA_CREDENTIALS"
openssl rand -hex 32 > "$FORMA_CREDENTIALS/token.txt"
sh deploy/run.sh ~/forma-programs/forma
```

It listens on `http://127.0.0.1:8771/mcp`, and the two searches work already, on any folder. If something else has that port,
put a line like `FORMA_LISTEN=127.0.0.1:8780` into a file `forma.env` beside the token before the first start. Whoever has
the token can read every file that the server can, so look after it.

Who calls whom needs a word about your code: which repository it is, and which compilers to ask. For a repository `harbour`
in Rust that is in the same `forma.env`, with whole paths, on Windows like `C:/Users/me/harbour`:

```
FORMA_BUILT=/home/me/harbour
FORMA_STORES=/home/me/forma-settings/stores
FORMA_READERS=/home/me/forma-settings/readers.json
```

and the file `readers.json` that it names:

```json
{ "rust": { "program": "/home/me/forma-programs/forma-rust" } }
```

Rust needs a `Cargo.lock` in the repository, and `cargo` in the PATH of the shell that starts the server.
[readers/README.md](readers/README.md) has the other languages. Then start the server anew with that, and put it into Claude
Code, Codex and Antigravity:

```sh
sh deploy/run.sh ~/forma-programs/forma anew
export FORMA_PROGRAM=~/forma-programs/forma
sh deploy/install.sh put          # show in place of put only says what it would change
```

At the end `put` starts each of these agents once, with a small request on the account it is logged in with, to see that it
gets an answer. Any other client brings the token with every request, as `Authorization: Bearer <token>`. To set up Claude
Code by hand, for one project, write this into the file `.mcp.json` in its folder:

```json
{ "mcpServers": { "forma": { "type": "http", "url": "http://127.0.0.1:8771/mcp",
    "headers": { "Authorization": "Bearer <token>" } } } }
```

There is nothing to tell the agents. They search as they always do. Say one of them is to lower what a child pays for the
ferry. The harbour has two functions called `price`, and this is what a `grep` for `fn price` says of the one it is after:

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

The other `price` is for freight. It comes in the same answer, with its own caller below it, and the two are never mixed up.
When the new price is in, `check_change` compares the files with the last commit, or with the one named in `since`, and says
what nobody has looked at:

```
changed: 1 functions, types and fields; 1 of them are used where nothing is changed
tickets::price is called by 2 functions unchanged:
 src/refunds.rs:5 refunds::give_back
 src/tickets.rs:7 tickets::sell
```

## How can a graph be wrong?

A search does its job. You ask for a name and get forty lines, and they are the right forty. You change one of them. It
builds, the tests you thought of are green, and next week somebody repairs a place that nobody had looked at, because nothing
had said that it was there.

We went through our own history for repairs like that and found fifty-eight. In thirty-three the forgotten place hung on a
call or a type, so anybody who had asked "who uses this?" would have had it. In twelve it hung on a name that is written
down twice: a script calls what the program behind it offers, a statement names a column, a list names a file. In the other
thirteen nothing in the code ties the two places at all, and for those you still need a colleague.

Now, we did have a tool that knew who uses what. It had a graph of the whole code, and agents hardly ever asked it. They
grep. They have always grepped, and you can put something better beside it for as long as you like. It was also thirteen days
behind the code, so they had a point.

We did the obvious thing and looked for a better graph. We found one that read code well. Then we checked sixty
of its calls, all to names that more than one function has, and forty-one led to the wrong function. It went like this: here
is a call of `price`, there are three functions called `price`, so one of them gets it. We wrote it all up properly, what
was right how often, where it was good enough, and what could be better. The answer was one line.

> how can a graph be wrong, it's fact

There isn't much to say to that. A call is no matter of opinion. When the program is built, something settles which `price`
is meant, every single time. If our graph saw it differently, then it wasn't a graph of the code. It was a graph of the
words in it, and we'd been measuring how often a fact was true.

### Ask the one that knows

So Forma has no opinion about your code. For each language a small program of its own asks the compiler that builds it, and
writes down what that one has settled. Where nobody can settle it, as in much of Lua, that is what it says, and equal names
prove nothing.

You'd think a compiler is hard to misquote, but we managed it in twelve different ways in C++ alone, until we had clang write
out every call it really makes and held our list against that: three hundred thousand calls between our functions, and two
were missing.

The other mistake was being too honest. At first every answer ended with all that Forma couldn't be sure of, like the small
print on a loan. Then the person it was all for read one of them, and asked us: "Why doesn't it say nothing extra?" Quite.
Now it speaks up only where the unsettled place could really be the one you asked about.

### Go where they already are

Nobody was going to ask a graph, so the graph went into grep. The tool is called `grep`, takes the arguments agents give
grep, and finds what ripgrep finds. We put thousands of searches that agents had really made through both, until not one line
was different. You ask where a word stands, and you're told on the way what it costs to touch it.

Nobody has to be told to use it. We gave Claude 267 small jobs in code, and not one of them mentioned Forma. In 266 its first
search went there, and in every job that changed code it called `check_change`.

For a while we could also say that it was faster than the real one. That was a lovely number. Then we saw that the two
hadn't been running on the same processor cores, and on the same ones they are about level. That will do. Nobody ever broke a
caller by finding it a few milliseconds late.

### Twenty copies of a good limit

Our agents each work in a copy of the code of their own, twenty of them on a busy evening. There was a limit on how many
readers may run at once, and it worked. It worked for each copy. Around midnight one server had 184 readers going, and the
machine had less than a tenth of a gigabyte left. We ended the server, and the readers, whom nobody had told, carried on.

Now there is one limit for the whole server, a file that is the same in twenty copies is read once, and when the server goes,
its readers go with it.

### What it can't do

It ties together what the compiler ties and what goes by a registered name, and nothing else. A registered name is one that
one side makes known and the other side asks for: a function that a program offers to its scripts, a table, a setting, a file
in a list.

We took seven of our old repairs that hung on such a name and played the change again as it was made. In five,
`check_change` names every place that had been forgotten. In the other two there is no name to go by: an image that lacks a
new header, and a script that sends one folder and not the new one beside it.

And whether agents break less with it, we can't tell you yet. We are trying it on our own old mistakes, and when there is a
number that holds, it will stand here, whichever way it went. What we can say is that the forgotten place stands in the
answer now, with file and line. Finding the line was never the hard part.

## Tools

| Tool | What it does |
|---|---|
| `grep` | Finds a regular expression in all text files: the hits of `rg --engine auto`, ripgrep 16.0.0 |
| `ast_grep` | Finds a piece of syntax in the files of a language: the hits of `ast-grep run` 0.51.3, where `.h` counts as C++ too |
| `check_change` | Names what an edit has changed that is used where nothing was changed; it is there when `FORMA_BUILT` is set |

The server tells every agent the arguments itself; they have the names agents know from the search they already use. Paths
are given whole, because the server doesn't know which folder an agent works in. What git ignores is left out.

Each hit stands under its file and what it is in, with the lines that goes over:

| In | A hit stands under |
|---|---|
| code in 16 languages, shell, PowerShell, proto | the function or type, the message or rpc |
| JSON, YAML, TOML | the nearest key or list entry over several lines, with its path: `tools[3].files` |
| SQL | the statement, as Postgres' own parser reads it; a file that Postgres cannot read has none |
| Markdown | the headings above it |
| CMake | the function, or the command over several lines |
| Dockerfile | the stage |
| batch | the label, which counts as a function |

A line with a hit is `number:text`, any other `number-text`. When the hits lead to at most 3 functions or types with at most
120 lines together, these come whole. After about 30,000 characters the other hits are counted for each file or folder, so
none is passed over in silence. The files are read at each question, so an answer is never older than the files.

## Who calls whom

Below a function that comes whole stand its callers, what it calls, and how many functions a change can reach; below a type
who builds it, and where its fields are written and read.

| What | Who says so |
|---|---|
| C, C++, Go, C#, Rust | their own compilers |
| Python | Pyrefly, a type checker |
| Lua | its syntax, as far as that settles a call |
| shell, PowerShell, batch | their syntax, as far as that settles a call |
| a script and the function of its host, SQL and its tables, settings, files that a list or a script names | a registered name, the same on both sides |

What is tied by a name is told apart from what the compiler knows. When something isn't known, the answer says so in a line:

| The line begins | It means |
|---|---|
| `not settled` | A place that could be a use, and no compiler can say |
| `not seen` | A place that no build takes, or that stands in lines this build leaves out |
| `not read yet` | A file has changed and is being read; ask again in a moment |
| `not looked at` | Another program holds the file, so what was last known of it counts until it is free |
| `not read as it is now` | The reader couldn't read this part and says why, such as a missing `Cargo.lock`. The other parts are read |
| `with errors for the compiler` | A changed file doesn't compile now, so what is new in it isn't known |

What is known all the same comes after `without that,`.

An edited file is read anew at the next question, and so is a new one, or one whose compiler flags have changed. In the
middle of a change much doesn't compile, and a compiler says little of a call that no longer fits. So Forma keeps what it
knew when the code last compiled. Give `price` one more parameter, or delete it, alone or with its file, and `check_change`
still names who calls it, and says that this is `as it was`, before the change or when it was last read. Only code that has
not compiled since Forma first saw it has nothing to go back to.

One server serves one repository in this way, with all its working trees, and the folders of scripts you name. Each working
tree has its own facts, and what is the same in two is read once.

## Running it

[deploy/README.md](deploy/README.md) has all settings, how a new version is put in while agents work, and what happens after
a restart of the machine. [readers/README.md](readers/README.md) says what each reader needs. A language without one is named
in the answer as not known, and the others go on.

## Build and test

`cargo test --workspace --locked` runs all tests that need nothing but Rust, a C compiler and Git;
[readers/README.md](readers/README.md#tests) has those that need another compiler, and `python deploy/test_forma_start.py`
tests how the server is started. `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo fmt --check`
have to be clean.

## Origin and licence

[NOTICE](NOTICE) says where Forma comes from and what is built into it. MIT, see [LICENSE](LICENSE).
