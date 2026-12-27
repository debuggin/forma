# The C# reader

Tells who calls whom from Roslyn's own trees, generated code included. `dotnet build -c Release` builds it. It uses the
compiler of the SDK that builds it, so build it with the SDK that builds the code, and nothing has to be fetched.

It runs in the .NET it finds, as every .NET program: `DOTNET_ROOT` in its environment names another. That one must have the
SDK. The first line of a compilation is what MSBuild tells the compiler, and that is asked once, after the projects were
restored:

`forma-csharp commands <tree> <folder> [words for msbuild]`

It writes `<folder>/compile_commands.json` for every `.csproj` git knows, compiles nothing, and names each project it had to
leave out. A property that a project needs goes into the words, as `-p:Name=value`. Do it again after a build that changed
how projects are built. Until then the reader asks MSBuild itself for a project whose files have come or gone, or whose
`.csproj`, `Directory.*` or simple imports have changed.

Its own argument is `--others <folder>`, as often as needed: a folder in the tree with code of others, or that a build makes.

`cases` are made-up projects. `cargo test --test csharp -- --ignored`, with `FORMA_CSHARP` naming the program, holds their
facts against the instructions in the assemblies the compiler makes of them (`forma-csharp calls <assembly>`).
