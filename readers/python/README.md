# The Python reader

Python has no compiler that settles a call. Pyrefly, a type checker by Meta under the MIT licence, works out what a name,
an attribute or an operator means, also without annotations, and says where it can't. This reader asks it for its call graph
and writes it as forma's lines. What Pyrefly knows is a link; what it doesn't is named as not settled, and nothing is tied by
its name. The syntax gives the rest: where a function begins and ends, and in whose code a call stands.

`cargo build --release -p forma-python` builds it. When it runs it needs Pyrefly 1.5.3, one program without anything to
install: `--pyrefly <program>` among its arguments. The form of its report is Pyrefly's own and has a number; another
number is refused. `--packages <folder>`, as often as needed, names folders with packages of others, as site-packages; without
that a call into a package is one of something that is not ours, and what it returns is unknown.

An import means the nearest file: beside the one that imports, then in each folder above it.

What an answer says beside the calls:

- A function that is also taken as a value may be the one that is called wherever a value is called.
- A function with a decorator may run as what the decorator has made of it.
- A method such as `__len__` is called by Python itself, and no place in the code says so.
- Python written into a script of the shell isn't read; where such a script has the name, the answer says so.

Not told: reads and writes of attributes, and names of classes in annotations. On Windows Pyrefly 1.5.3 can't write of a module
whose name is one letter, when another file imports it from beside it; then nothing is read, and the answer says why.

`cargo test -p forma-python -- --ignored`, with `FORMA_PYREFLY` naming the program, runs the made-up program in `cases` and
holds what is told against each call Python makes.
