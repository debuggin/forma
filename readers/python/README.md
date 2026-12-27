# The Python reader

Python has no compiler that settles which function a call reaches. Pyrefly, a type checker by Meta under the MIT
licence, works out what a name, an attribute or an operator refers to, even without annotations, and says where it
can't. This reader asks Pyrefly for its call graph and writes it in Forma's line format. Whatever Pyrefly knows is
reported as a link and whatever it doesn't as not settled; nothing is connected just because the names match. The rest
comes from the syntax: where a function begins and ends, and which function a call is written in.

Build it with `cargo build --release -p forma-python`. To run, it needs Pyrefly 1.5.3, a single program that requires no
installation, given as the argument `--pyrefly <program>`. The format of Pyrefly's report is its own and carries a
version number; the reader rejects any other version. `--packages <folder>`, which can be repeated, names a folder of
third-party packages, such as site-packages. Without it, a call into a package counts as a call to code outside the
tree, and what it returns is unknown.

An import is taken to mean the nearest matching file: first next to the importing file, then in each folder above it.

Some things to know when reading an answer:

- A function that is also used as a value may be the one that runs wherever a value is called.
- What runs when a decorated function is called may be whatever the decorator has made of it.
- A method such as `__len__` is called by Python itself, without any place in the code that says so.
- Python embedded in a shell script isn't read. If such a script contains the name, the answer says so.

Reads and writes of attributes are not reported, nor are class names in annotations. On Windows, Pyrefly 1.5.3 can't
report on a module with a one-letter name if a file next to it imports it. In that case nothing is read, and the answer
says why.

`cargo test -p forma-python -- --ignored`, with `FORMA_PYREFLY` set to the path of Pyrefly, runs the made-up program in
`cases` and compares the reader's output with every call Python makes.
