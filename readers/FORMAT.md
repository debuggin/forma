# What a reader writes

UTF-8, lines ended by LF, fields parted by a tab, no tab or line break inside a field. The same line stands at most once in
a unit. Paths go from the root of the tree, with forward slashes, spelled as git spells them. Lines count from 1. The first
letter says what a line is.

| Line | Fields | Meaning |
|---|---|---|
| F | id, file, first, last, flags, name, type | A function, with the first and last line of the whole of it. Flags: `d` has a body, `v` virtual or of an interface, `t` a template or generic, `l` a lambda, `c` exported with a C name, `i` made by the compiler, `=` defaulted; `-` for none |
| E | from, to, kind, file, line, `i` or `-` | From calls to at this place. Kinds: `call`; `virtual`, where another may stand in for it; `builds`, a constructor; `ends`, a destructor or Dispose that runs here; `names`, it is taken as a value or only named; `lambda`, it is written inside. `i`: true only for some of the types a template is made with |
| O | id, base id | It overrides or implements the other |
| I | id, type | It is taken as a value of this type, and may be called through one. For a function of ours that stands in for one of a library, `type` is that function as P names it |
| N | id, file, line, kind, name, `named` or `-` | A type, field, constant or global. `named`: only declared here |
| R | from, id, kind, file, line | A use of an N. Kinds: `reads`, `writes`, `type`, `builds`, and `names` where only its name is taken |
| G | space, name, `offers` or `uses`, id, file, line | A name that joins languages, see below. For `bound` also the variable it is put into, or `-`, and the function's type |
| L | from, file, line, text | A whole string in the code, neighbouring pieces joined. `\t`, `\n`, `\r` and `\\` are escaped, other control characters are `\xNN`, and what is no character `\xNNNN` or `\uNNNN`. Empty ones are left out |
| H | file, sha256 | A file this unit depends on, with the hash of its bytes in small letters. An empty hash: it was looked for and is not there, and the unit is read anew when it comes |
| Z | unit, `whole` or `errors` | The last line of a unit. Without it the unit was not read. A reader that cannot read one of its units hands over the others, says `<unit>: <why>` on its standard error and ends with an error |

What is not known is written too:

| Line | Fields | Meaning |
|---|---|---|
| P | from, file, line, type | A call through a pointer, a callable or an interface: what runs is not settled. The functions with an `I` of the same type can. In Python there is one type for all, `a value` |
| U | from, file, line, name | A call the compiler, or the language, does not settle |
| S | file, first, last | Lines this build leaves out. A source in the unit's folder that no build takes has all its lines here, and an H |
| X | from, file, line, name | A call of something that is not ours. For checks; never shown |

`from` is an id. Code outside any function has `outside:<file>`; where a library calls ours it is `other:<name>`.

## Ids

An id is compared and never taken apart or shown. It is `<language>|<the compiler's own full name>`, with `cpp`, `go`, `cs`,
`rust`, `lua`, `py`, `sh`, `ps` or `bat`. Where that name can stand for several functions, `@@<file>:<line>` or `@@<file>` follows.

- C++: clang's USR and the place of the first declaration.
- C#: the documentation id and the file, not the assembly: a file is often compiled into several programs and is one
  function in all of them. Of a type in several parts it is the file of ours with the shortest path.
- Go: package and name, with the receiver. Rust: crate, path and name. Lua, Python and scripts: file and name.
- An instance of a generic has the id of the function as it is written.
- A lambda has an id of its own, and calls inside it count for the function around it.
- Every id that an E, O or R names is declared by an F or N of some unit.

## Names between languages

A G joins two languages by equal space and name, and nothing else does. `offers`: the id is what the name stands for, `-` if
that is no function. `uses`: the id is the function that uses it.

| Space | Name | Offered by | Used by |
|---|---|---|---|
| c | an exported symbol | C++, Rust | C# (DllImport, LibraryImport), Go (cgo), Rust (extern) |
| bound | the text a function is registered beside: `t.set("name", &f)`, `{"name", f}` | C++ | |
| lua | a name as a script calls it, with its table; `type:name` for a method of a script object | names | names, Lua |
| setting | the key with dots, `[]` for the items of a list | names, `-` for the id | names; `writes` in a further field where a file gives it a value |
| sql | `table`, `table.column` or `function()`, without the schema | names | names, with `reads` or `writes` in a further field |
| file | the path from the root; with a slash at its end a folder and everything in it | names, `-` for the id | names |

The names reader knows no compiler's ids. Where an id would stand it writes `at:<file>:<line>`: the function that begins there,
or else the innermost one around that line, or no function. In its U lines the name begins with the space, and then: `absent`,
nothing offers it; `read`, it is read and not called, on a value nobody knows; `refused`, SQL that its database does not take.
`...` stands for what is only known at run time. `no function` is one of the names file that no file defines.

## When something has changed

A unit is out of date when the hash of a file in its H lines differs, or its command line does, or the reader that read it
is not the one there is now: its program, the files beside it with the same name before the dot, or its arguments. It is
read anew as a whole, and its new lines take the place of all its old ones. A new source belongs to the unit whose folder it stands in.

Only a unit with errors also keeps the lines of its last whole reading, until it is whole again. So a reader ends a unit
with `errors` whenever something it depends on is broken, also in another file: `whole` says that nothing is missing.
