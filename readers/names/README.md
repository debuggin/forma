# The names reader

Tells what is tied by a registered name and by no call a compiler sees:

| Name | Offered by | Used by |
|---|---|---|
| of a script | what C++ hands to Lua, through its own interface or through Lua's C interface | Lua |
| of a C export | the readers of C++ and Rust | C# (`DllImport`, `LibraryImport`), functions that look a symbol up |
| of a table, column, view or function in a database | `CREATE` and `ALTER`, for SQLite and Postgres | statements in the code and in `.sql` files |
| of a setting | a JSON schema | the functions that read settings, and the files that give them values |
| of a file | the tree | CMake, Dockerfiles and their ignore files, shell and batch, Lua, lists in the settings |

A name is followed from where it is written to where it is used: through variables, fields, parameters, loops, `require` and
texts that are joined. Nothing is told by likeness. What is known only at run time is told as not settled, and a name that
is used and offered nowhere as absent.

SQL is read by the databases' own parsers. SQLite compiles each statement against the tables the code makes. Postgres' parser,
from the crate `pg_query`, reads the statements, and the bodies of functions in PL/pgSQL.

`cargo build --release -p forma-names` builds it, with a C compiler and nothing else: `parsers/postgres` compiles the C sources
of `pg_query` and leaves its Rust side out, which would need libclang. To run, it needs `git`.

## The names file

Its unit is a file of the project that says what the project's own interfaces are called. `{}` is enough for everything that
goes by a common interface. A function in it that no file defines is told as `no function`.

```json
{
  "leave_out": ["generated/"],
  "scripts": {
    "tables": ["Table"], "set": ["set"], "install": ["install"],
    "function_type": "HostFunction", "function_field": "call",
    "object": ["ObjectType", "name", "methods", "name", "function"]
  },
  "settings": {
    "schema": "settings/schema.jsonc", "values": ["settings/"],
    "readers": [{ "language": "cpp", "function": "read_setting", "arguments": [0] }]
  },
  "symbols": [{ "language": "go", "function": "server::Library.Symbol", "arguments": [1] }],
  "files": { "context": "", "settings": ["build.sources"] }
}
```

- `scripts`: `tables` are the C++ types that are tables of the scripts, `set` the methods that put a function or a table into
  one, `install` those that make a table's fields the globals. `function_type` is what a registered function is wrapped in, and
  `function_field` its member that holds it. `object` is the type of a script object, its members for the name and the methods,
  and a method's members for name and function. `transparent` are types and functions that only hand their argument on, `member`
  the methods that read a field by its key. `calls` names a function of a script file that the host calls, with the C++ function
  that makes its argument. `root_functions` and `root_fields` give a script the tree's own folder, and `runs` are functions that
  run a program, each with the field of its result that holds the output.
- `settings`: `schema` is the JSON schema, `values` the folders of the files with values, `readers` the functions that are asked
  for a setting, with the arguments that make its key.
- `symbols`: the functions that look a native symbol up. A function of Go is named with its package's folder, and the receiver
  of a method is argument 0.
- `files`: `context` is the folder images are built from, `settings` the settings that hold paths of the tree.

## Tests

`cargo test -p forma-names` reads the made-up project in `cases/kiosk` and holds what is told against `cases/kiosk.tsv`.
