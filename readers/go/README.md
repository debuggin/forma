# The Go reader

Tells who calls whom from go/types, for every package of a module with its tests. `go build -trimpath` builds it. When it
runs it needs `go` in the PATH and the dependencies of the modules in the module cache; it fetches nothing. Code that a build
generates, and a module that a `replace` puts into such a folder, are taken from the tree that was built. It has no
arguments of its own.

`go test` holds the facts of `cases` against the calls in the assembly the Go compiler writes for them.
