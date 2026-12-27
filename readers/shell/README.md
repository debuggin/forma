# The script reader

Reads shell (`.sh`, `.bash`), PowerShell (`.ps1`, `.psm1`) and batch (`.bat`, `.cmd`) scripts. Everything it reports
comes from their syntax, and a call is reported as a link only where the scripts themselves determine which function it
reaches.

Build it with `cargo build --release -p forma-shell`. It needs nothing else to run and has no arguments of its own. The
same program is entered for three languages: `shell`, `powershell` and `batch`.

A script is read together with the files it includes: those after `.` or `source`, and in PowerShell also modules loaded
with `Import-Module` or `using module`, along with their manifests. The path may be built from the script's own folder,
from variables and loops that the script sets itself, and with `dirname`, `cd ... && pwd`, `Join-Path` or `Split-Path`.
A relative path whose starting folder isn't known counts only if the file exists in exactly one of two places, the
script's folder and the root.

| | Reported as a link | Reported as not settled |
|---|---|---|
| all | a command that is the name of a function, if only one function can be meant there. The function has to be defined by the time the call runs, and one defined in a subshell counts only inside it | a name that several functions can have; a name nobody defines, if an included script can't be found |
| shell | also in `trap`, and in `bash -c` for an exported function; in `run f`, where `run` calls its arguments, `f` is recorded as mentioned, not as called | a variable, `"$@"`, `eval`, an alias |
| PowerShell | also `& Name`, and a method on `$this`, on a class, or on a variable that only ever holds that class | `& $variable`, `Invoke-Expression`, an alias, a method on any other value |
| batch | `call :label`; the label in `goto label` is recorded as mentioned, not as called | a label that contains a variable |

The reader never guesses what runs from a word that merely looks like a function. Such a word is reported as not
settled, or not at all if the script doesn't run it. System commands are written as X lines (see
[FORMAT.md](../FORMAT.md)). Scripts without a file extension and scripts embedded in other files are not read.

`cargo test -p forma-shell` compares the facts about `cases` with the marks in those files. Bash, PowerShell and cmd
also run the files.
