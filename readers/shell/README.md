# The reader of scripts

It reads shell (`.sh`, `.bash`), PowerShell (`.ps1`, `.psm1`) and batch (`.bat`, `.cmd`). All of it comes from their syntax,
and a call is a link only where the scripts themselves say which function it is.

`cargo build --release -p forma-shell` builds it. It needs nothing else to run and has no arguments of its own. One program
is named for the three languages: `shell`, `powershell` and `batch`.

A script is read together with what it takes in: a file behind `.` or `source`, and in PowerShell a module behind
`Import-Module` or `using module`, with its manifest. The path may be put together from the script's own folder, from variables
and loops that the script sets itself, and with `dirname`, `cd ... && pwd`, `Join-Path` or `Split-Path`. A path without a folder
known beforehand counts when only one of the script's folder and the root has the file.

| | Told as a link | Named as not settled |
|---|---|---|
| all | a command that is the name of a function, when only one can be meant there: one defined before, in a subshell only in there | a name that several can have; a name nobody defines, when a script that is taken in cannot be found |
| shell | also in `trap`, and in `bash -c` for a function that is exported; `run f` where `run` calls its arguments, as a name | a variable, `"$@"`, `eval`, an alias |
| PowerShell | also `& Name`, a method on `$this`, on a class or on a variable that only ever has that class | `& $variable`, `Invoke-Expression`, an alias, a method on any other value |
| batch | `call :label`; `goto label`, as a name | a label with a variable in it |

What runs is never guessed from a word that looks like a function: it stands as not settled, or, when the script does not run
it, nowhere. Commands of the system are X lines. A script without an ending and scripts inside of other files are not read.

`cargo test -p forma-shell` holds the facts of `cases` against the marks in them. Bash, PowerShell and cmd run these files.
