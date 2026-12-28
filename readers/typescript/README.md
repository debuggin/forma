# The TypeScript, JavaScript and Svelte reader

Node.js 18 or newer runs this reader. It reads `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` and `.svelte`.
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

## Components

The module script, instance script and markup belong to the same file in the compiler. TypeScript resolves
imports in both directions. The default export stands for the component. A tag or an event handler passed
by name is a reference. Calls in expressions count towards the surrounding function, snippet or component.
A read or assignment of `$store` goes to the declaration of the store when the checker can find it.

Only trees with components load the converter. It gives the compiler TypeScript and the reader the spans
copied verbatim from the source. A call must also stand in the original syntax. This keeps the converter's
helpers out and gives each use its own source line. A component the parser or converter cannot read counts
as a syntax error, including for its importers. No preprocessor or project configuration program runs.
Aliases that depend on generated configuration need those files present for TypeScript to follow them.

## The compiler

The reader looks up `node_modules/typescript/lib/typescript.js` from the project up to the root of the tree.
Only the published files whose hashes are in `forma-typescript.sha256` can run. The reader checks the very
bytes it loads, since the repository can supply any code under that name. With another compiler, including the
native compiler, or none, it uses the copy beside the reader. It never runs project scripts or installs packages.

`python readers/typescript/install.py <folder>` stages the reader as the build does. It fetches the TypeScript
6.0.3 archive once, checks its SHA-256 and takes the compiler, declarations, licence and notices from it.
It also stages svelte2tsx 0.7.68, Svelte 5.63.0, dedent-js 1.0.1 and scule 1.3.0 with their licences.
The same checked code can come from the project. Only the listed imports are available to the converter.

To test with a supported package already on disk, run `node readers/typescript/test.cjs path/to/node_modules/typescript`.
Run `node readers/typescript/svelte.test.cjs <folder>` on the staged reader. An optional second argument
gives the path to a project's TypeScript package.
