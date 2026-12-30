# Migrating to Forma

This guide is for the agent that replaces an index or a graph of the code with Forma. By the end, every agent uses
Forma, nothing an agent reads still refers to the old tool, and everything a person ever wrote into it has been kept.

Nothing of the index itself is migrated. It was computed from the files, and Forma computes its own. That makes this a
short job with two places to be careful: some of these tools also hold notes, which no program can compute again, and
some do more for your agents than answer questions about the code.

The old tool stays in service until Forma is running and has been compared with it. Work in a directory outside any
repository, and keep it private, because it will hold copies of your agents' settings.

## Save what was written

Look for what a person or an agent *wrote* into the old tool, as opposed to what it worked out from the code. We ran
these versions on a small project of our own in December 2026. If yours is different, look before you trust a path.

| Tool | Written by hand or by an agent | What it leaves behind |
|---|---|---|
| Graphify 0.9.138 | `graphify-out/memory/*.md`: saved questions and answers with an `outcome`. `graphify-out/reflections/LESSONS.md` is generated from them | `graphify-out/`, its skill, and its Git hooks if they were installed |
| CodeGraph 1.6.7 | nothing | `.codegraph/` |
| GitNexus 1.6.12 | nothing | `.gitnexus/`, `~/.gitnexus/`, its own skills among those in `.claude/skills/` and `.agents/skills/`, and the block between `gitnexus:start` and `gitnexus:end` in `CLAUDE.md` and `AGENTS.md` |
| codebase-memory-mcp 0.13.0 | one architecture document per project: `codebase-memory-mcp cli manage_adr --project <name> --mode get`. Deleting the project from the index deletes it too | its folder in `~/.cache`, with every project's index |
| Serena 2.1.0 | memories: Markdown files in `.serena/memories/` in each project and in `~/.serena/memories/global/` for all projects | `.serena/` and `~/.serena/`, with its settings |

For any other tool, search its folder in the project and in your home directory, its settings and its documentation for
notes, decisions, descriptions of components and reasons given in saved answers.

Copy what you find to your working directory, and count the files or entries in both places. Forma has no place for
notes, so they need another home before the old tool goes: wherever your agents keep their rules and decisions, or the
project's documentation. Check each against the code as it is today, because notes about code go out of date faster than
anything else. An answer that an agent saved ("`price` is called only by `sell`") was true on the day it was written.
Ask Forma instead, and leave it out. A reason ("we don't call it from the import, because prices are already rounded
there") can't be computed, and is worth keeping if it is still true.

If agents still use the old tool for something else, such as Serena for editing code or for its memories, it stays for
that. Then skip only the steps below that would take it away from them.

## Set Forma up beside it

Build and start Forma as the [README](../README.md#start-it) describes, on the system where the code and the agents are,
but don't connect it to your agents yet. That has been tried on Windows and Linux, not on macOS.

Forma sets a project up by itself as soon as an agent starts a session in the repository or searches it. To have it
ready before the agents arrive, run this in the clone of Forma for each project:

```sh
sh deploy/run.sh add <repository>
```

A repository that you don't trust is better [left out](../deploy/README.md#leaving-a-project-out), because reading it
can run code from it. Forma picks a reader for each language it finds. A language without one can still be searched, but
Forma can't say who calls what in it. If the old map followed connections that are made only by a name, such as a
setting and the code that reads it, add the [`names` reader](../readers/names/README.md) to the project's file yourself.

## Compare the two

To make sure that nothing the old map could answer is lost, take up to ten questions that your agents really asked it,
such as "who calls this function?" or "where is this setting read?". Past conversations have them: Claude Code keeps
these in `~/.claude/projects`, and Codex in `~/.codex/sessions`. If you find only two, use two.

Put the questions to both, and settle every difference by reading the code. Until Forma is connected to your agents, ask
it with a small program:

```python
import json, os, sys, urllib.request

def ask(tool, arguments):
    """Return the text of Forma's answer."""
    token = open(os.path.expanduser("~/.forma/token.txt")).read().strip()
    body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}}
    headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json",
               "Accept": "application/json, text/event-stream"}
    request = urllib.request.Request("http://127.0.0.1:8771/mcp", json.dumps(body).encode(), headers)
    with urllib.request.urlopen(request, timeout=300) as answer:
        reply = json.load(answer)
    return reply["error"]["message"] if "error" in reply else reply["result"]["content"][0]["text"]

print(ask("grep", {"pattern": sys.argv[1], "path": [sys.argv[2]]}))
```

Saved as `ask.py`, it takes a pattern and the absolute path of the repository, on Windows in the form
`C:/Users/<you>/harbour`:

```sh
python3 ask.py 'fn price' <repository>
```

The callers are listed below the function that was found. If the answer says that indexing has not completed, Forma is
still reading the project; ask again later. [Who calls whom](../README.md#who-calls-whom) explains the other lines.

Forma doesn't summarise an architecture or explain a design. If your agents relied on the old tool for that, the
explanation belongs in the project's documentation.

## Switch over

1. **Find what refers to the old tool.** Agents load instruction files such as `CLAUDE.md`, `AGENTS.md` and `GEMINI.md`,
   rules, skills, commands, hooks, settings and `.mcp.json`. Search them all, in every project and in the agents' own
   folders, along with Git hooks and scheduled jobs that update the old index:

   ```sh
   grep -rnoIiE --exclude-dir=.git --exclude-dir=jobs --exclude-dir=brain --exclude-dir=.tmp --exclude='*.jsonl' \
     '<old tool>' <project> ~/.claude* ~/.codex ~/.gemini
   find <project> ~/.claude* ~/.codex ~/.gemini -iname '*<old tool>*' -not -path '*/.git/*'
   grep -liE '<old tool>' <project>/.git/hooks/*; git -C <project> config core.hooksPath
   ```

   The first command prints only the matching words, not whole lines, because settings files may contain tokens. On
   Windows, run it in Git Bash if your agents run on Windows, because WSL has a home folder of its own.
2. **Show the user** the notes you saved and where they are now, the comparison, and the list of files that will change.
   Wait for their approval, and copy each of these files to your working directory first.
3. **Connect Forma.** `show` prints the planned changes without making them. If they are right, run the command again
   with `put`. The name of the old server is optional. With it, the installer removes that server's entries from the
   agents' settings, so leave it out if they still need the server.

   ```sh
   sh deploy/install.sh show <old server>
   ```

   Every agent must report `answered`. If you use Codex, open `/hooks` in it, look at the new hook and trust it.
4. **Remove what agents or Git would still load:** the old tool's skills, its blocks in the instruction files,
   instructions such as "query the graph before you search", and its Git hooks. Graphify removes its own hooks with
   `graphify hook uninstall`. Agents need no instructions for Forma, because they search the way they always do.
5. **Start a new session** in one folder of each project, and have the agent search for a function. Its answer should
   name the callers. Then repeat the search from step 1.

To go back, run `sh deploy/install.sh out`, and restore the files you copied. The `out` command takes Forma's entries
out, but doesn't bring the old ones back.

## Clean up

Leave everything else of the old tool where it is, stopped and unused, until your agents have worked with Forma for a
few days. Then give the user a list of what remains, and delete only what they approve. The folders in the home
directory are shared by all projects, so deleting one can destroy work that has nothing to do with this one, and
`~/.serena` also holds the memories for all projects.

Before the installer first changes a settings file, it saves a copy named `<file>.before-forma`, and the copy of a
project's `.mcp.json` in `~/.claude`, with the project's path in its name. These copies may contain tokens, and so do
the ones in your working directory. Delete them one by one once everything works.
