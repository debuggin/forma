# The names reader

Finds connections that are made by a registered name and not by a call that a compiler sees:

| Name of | Offered by | Used by |
|---|---|---|
| a script function | what C++ exposes to Lua, through the project's own interface or Lua's C API | Lua |
| a C export | the C++ and Rust readers | C# (`DllImport`, `LibraryImport`), functions that look up a symbol |
| a table, column, view or function in a database | `CREATE` and `ALTER`, for SQLite and Postgres | statements in the code and in `.sql` files |
| a setting | a JSON schema | the functions that read settings, and the files that give them values |
| a file | the tree | CMake, Dockerfiles and their ignore files, shell and batch, Lua, lists in the settings |

A name is followed from where it is written to where it is used, through variables, fields, parameters, loops, `require`
and concatenated strings. Nothing is ever reported because two names look alike. A name known only at run time is
reported as not settled, and a name that is used but offered nowhere as absent.

SQL is read by the databases' own parsers. SQLite compiles each statement against the tables that the code creates.
Postgres' parser, from the crate `pg_query`, reads the statements and the bodies of PL/pgSQL functions.

Build it with `cargo build --release -p forma-names`, which needs a C compiler besides Rust and nothing else:
`parsers/postgres` compiles the C sources of `pg_query` and leaves out its Rust side, which would need libclang. To run,
the reader needs `git`.

## The names file

The reader has a single unit, a file in your project that says what the project's own interfaces are called. You name it
under `file` when you list the reader in the project's file, as shown in [Setting them
up](../README.md#setting-them-up). `{}` is enough if everything goes through widely used interfaces. The reader also
checks some of the functions you name: those in `settings.readers`, `symbols`, `root_functions` and `runs`, and those
under `with` in `calls`. If one of them isn't defined anywhere, it is reported as `no function`.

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

`scripts` describes how C++ exposes functions to Lua:

- `tables`: the C++ types that represent script tables.
- `set`: the methods that put a function or a table into such a table.
- `install`: the methods that turn a table's fields into globals.
- `function_type` and `function_field`: the type a registered function is wrapped in, and the member of that type that
  holds the function.
- `object`: the type of a script object, its members for the name and the methods, and a method's members for the name
  and the function.
- `new_object`: the methods that create a script object of the type given as their first argument.
- `globals`: the names of the C++ tables whose fields all become globals of the scripts.
- `transparent`: types and functions that only pass their argument on.
- `through`: the members that lead from a wrapped value to the value itself.
- `member`: the methods that read a field by its key.
- `calls`: the functions in script files that the host calls, each as `{"export": "run", "with": "make_scene", "name":
  "scene", "files": ["scenes/"]}`: the script's function, the C++ function that produces its argument, a name for that
  argument, and the folders or files of the scripts.
- `root_functions` and `root_fields`: functions and fields that give a script the root folder of the tree.
- `runs`: functions that run a program, each with the field of its result that holds the output.

The other sections:

- `settings`: `schema` is the JSON schema, `values` lists the folders of the files that contain values, and `readers`
  lists the functions that look up a setting, with the positions of the arguments that form its key.
- `symbols`: the functions that look up a native symbol. A Go function is written with the folder of its package, and
  the receiver of a method is argument 0.
- `files`: `context` is the folder container images are built from, and `settings` lists the settings that hold paths
  within the tree.

## Tests

`cargo test -p forma-names` reads the made-up project in `cases/kiosk` and compares the result with `cases/kiosk.tsv`.
