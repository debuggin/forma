# The TypeScript, JavaScript and Svelte reader

This reader needs Node.js 18 or newer. It reads `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` and `.svelte`
files. Each file is a unit, but all the files of a project are checked in a single run of the TypeScript compiler, which
writes no output files.

The compiler reads every `tsconfig.json` and `jsconfig.json`, along with the configurations they extend and the projects they
refer to. Those projects don't have to be built; their sources are enough. If two configurations list the same file, it
belongs to the one with the longer path, which is usually the one deeper in the folder tree. Files that no configuration
lists are treated as one more project, or as one for each TypeScript compiler if the tree contains several. JavaScript, JSX
and module resolution for bundlers are turned on for them. Scripts without imports or exports share their global names, as
they do in a browser, so a syntax error in one of them can affect the others.

The reader follows names through imports and re-exports, and records overrides and explicit implementations. A call through an
interface is reported as not settled, because there may be other implementations, and so is a call on a value that the
compiler can't identify. A function passed as a callback and a component used in JSX count as references. Calls inside an
unnamed function count towards the enclosing function. Code in `node_modules` supplies types, but isn't listed itself.

## Components

To the compiler, the module script, the instance script and the markup of a Svelte component are one file, which can import
other files and be imported by them. The default export stands for the component. A tag is a reference to its component, and so
is an event handler that is passed by name. Calls in expressions count towards the surrounding function, snippet or component.
Reading or assigning `$store` counts as a use of the store's declaration, if the compiler can find it.

Components are first converted to TypeScript. The converter, which is loaded only if the tree contains components, also reports
which parts it copied unchanged from the source. The reader accepts a call only if it is also in the original, so the
converter's own helper functions never appear and every use has its real line number. If a component can't be parsed or
converted, that counts as a syntax error, for the files that import it too. The reader never runs a preprocessor or a
project's configuration scripts. If import aliases depend on generated configuration files, those files have to exist.

## The compiler

The reader looks for `node_modules/typescript/lib/typescript.js` in the project's folder and in each folder above it, up to the
root of the tree. A repository could contain any code under that name, so the reader runs the file only if its hash is one of
the published versions listed in `forma-typescript.sha256`. If it finds no such file, or another compiler, such as the native
one, it uses the copy installed next to it. It never runs scripts of the project and never installs packages.

`python readers/typescript/install.py <folder>` puts the reader together in a folder, as the build does. It downloads
TypeScript 6.0.3 once, checks its SHA-256, and takes the compiler, the type declarations, the licence and the notices from the
archive. For Svelte it does the same with svelte2tsx 0.7.68, Svelte 5.63.0, dedent-js 1.0.1 and scule 1.3.0. If the project has
the same files, checked by the same hashes, the reader uses those. The converter can't load anything else.

There are two tests:

- `node readers/typescript/test.cjs <path to node_modules/typescript>` tests the reader with a supported TypeScript package that
  you already have.
- `node readers/typescript/svelte.test.cjs <folder>` tests the reader that `install.py` has put into that folder. The path to a
  project's TypeScript package can be given as a second argument.
