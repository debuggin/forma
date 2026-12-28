# The TypeScript and JavaScript reader

Node.js 18 or newer runs this reader. It reads `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs` and `.cjs`.
Each file is a unit. All the files of one project share a run of the TypeScript compiler. It emits no code.

The compiler reads each `tsconfig.json` and `jsconfig.json`, including what it extends and the projects it refers
to. The sources of those projects suffice. When two configurations list the same file, the more specific one
gets it. Files left over share a project with JavaScript, JSX and bundler module resolution enabled. As in a
browser, scripts without imports or exports can share globals. A syntax error in such a script can affect them all.

The reader follows symbols through imports and re-exports. It records overrides and explicit implementations.
A call through an interface can have other implementations too. It leaves that dispatch open, as it does a call
on a value whose identity the compiler cannot tell. A callback passed to a function and a component in JSX
are references. Calls inside an unnamed function count towards the enclosing function. Code in `node_modules`
can supply types but has no entries of its own.

## The compiler

The reader looks up `node_modules/typescript/lib/typescript.js` from the project up to the root of the tree.
Only the published files whose hashes are in `forma-typescript.sha256` can run. The reader checks the very
bytes it loads, since the repository can supply any code under that name. With another compiler, including the
native compiler, or none, it uses the copy beside the reader. It never runs project scripts or installs packages.

`python readers/typescript/install.py <folder>` stages the reader as the build does. It fetches the TypeScript
6.0.3 archive once, checks its SHA-256 and takes the compiler, declarations, licence and notices from it.
To test with a supported package already on disk, run `node readers/typescript/test.cjs path/to/node_modules/typescript`.
