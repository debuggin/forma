//! Functions and types, with the lines they go over, as each language writes them.

use forma::holders::{at, holders, known, language};
use std::path::Path;
use std::sync::Arc;

fn read(file: &str, text: &str) -> Vec<String> {
    let lang = language(Path::new(file)).expect("a language with functions");
    let all = holders(lang, text.as_bytes());
    all.iter().map(|h| format!("{} {}-{}", h.name, h.first, h.last)).collect()
}

#[test]
fn cpp() {
    let text = "\
namespace a {
class Box {
    int size() const { return 1; }
    explicit operator bool() const noexcept { return true; }
    void only_declared();
};
template <typename T>
T* Box::get(int i) {
    auto inner = [&] { return i; };
    return nullptr;
}
Box::operator int*() const { return nullptr; }
Box& Box::operator=(const Box&) { return *this; }
API other::Code name_of(int i) { return {}; }
}
struct Box;
enum class Color { red, green };
";
    let all = read("a.h", text);
    let want = [
        "Box 2-6",
        "Box::size 3-3",
        "Box::operator bool 4-4",
        "Box::get 7-11",
        "Box::operator int* 12-12",
        "Box::operator= 13-13",
        "name_of 14-14",
        "Color 17-17",
    ];
    assert_eq!(all, want);
}

#[test]
fn csharp() {
    let text = "\
namespace N;
public class Box
{
    [Test]
    public int Size => 1;
    public Box() { }
    void Fill(int a)
    {
        void Inner() { }
    }
}
";
    assert_eq!(
        read("a.cs", text),
        ["Box 2-11", "Box.Size 4-5", "Box.Box 6-6", "Box.Fill 7-10", "Box.Inner 9-9"]
    );
}

#[test]
fn go() {
    let text = "\
package a

type (
	One struct{ a int }
	Two struct{ b int }
)

type Box struct {
	a int
}

func (b *Box) Get() int {
	return 1
}
func Free[T any](t T) {}
";
    assert_eq!(read("a.go", text), ["One 4-4", "Two 5-5", "Box 8-10", "Box.Get 12-14", "Free 15-15"]);
}

#[test]
fn lua() {
    let text = "\
local M = {}
function M.one() end
function M:two()
end
M.three = function() end
local function four() end
local x = 1
";
    assert_eq!(read("a.lua", text), ["M.one 2-2", "M:two 3-4", "M.three 5-5", "four 6-6"]);
}

#[test]
fn arrow_functions_of_objects_and_classes() {
    let text = "const x = {\n  run: () => 4,\n  note: 'a'\n}\nclass A {\n  say = () => x.run()\n}\n";
    for file in ["a.ts", "a.jsx", "a.mjs", "a.cts"] {
        assert_eq!(read(file, text), ["run 2-2", "A 5-7", "A.say 6-6"]);
        assert_eq!(read(file, "export default () => 7\n"), ["default 1-1"]);
    }
}

#[test]
fn rust_python_script_and_shell() {
    let text = "struct A;\nimpl A {\n    fn new() -> A { A }\n}\nfn free() {}\n";
    assert_eq!(read("a.rs", text), ["A 1-1", "A 2-4", "A::new 3-3", "free 5-5"]);
    let text = "class A:\n    @cached\n    def b(self):\n        pass\n\ndef c():\n    pass\n";
    assert_eq!(read("a.py", text), ["A 1-4", "A.b 2-4", "c 6-7"]);
    let text = "export const a = (x) => {\n  return x\n}\nconst b = 1\nclass C { d() {} }\n";
    assert_eq!(read("a.ts", text), ["a 1-3", "C 5-5", "C.d 5-5"]);
    assert_eq!(read("a.sh", "one() {\n  ls\n}\nfunction two { ls; }\n"), ["one 1-3", "two 4-4"]);
}

#[test]
fn a_line_is_held_by_the_innermost_and_a_comment_by_what_it_stands_above() {
    let text = "\
// About Box,
// in two lines.
class Box {
    // Its size.
    int size() { return 1; }

    // Alone.

    int a;
};
int b; // beside b
void f() {}
";
    let all = holders(language(Path::new("a.cpp")).unwrap(), text.as_bytes());
    let held = |line| at(&all, line).map(|h| h.name.as_str());
    let want = [
        Some("Box"),
        Some("Box"),
        Some("Box"),
        Some("Box::size"),
        Some("Box::size"),
        Some("Box"),
        Some("Box"),
        Some("Box"),
        Some("Box"),
        Some("Box"),
        None,
        Some("f"),
    ];
    assert_eq!((1..=12).map(held).collect::<Vec<_>>(), want);
}

#[test]
fn a_file_of_another_kind_has_no_language() {
    for file in ["a.txt", "a.csv", "Makefile", "a"] {
        assert_eq!(language(Path::new(file)), None, "{file}");
    }
}

#[test]
fn settings() {
    let text = r#"{
  // What is used.
  "tools": [
    { "name": "one" },
    {
      "name": "two",
      "a.b": [
        1
      ]
    }
  ],
  "last": 1
}
"#;
    assert_eq!(read("a.jsonc", text), ["tools 3-11", "tools[1] 5-10", "tools[1][\"a.b\"] 7-9"]);

    let text = "\
jobs:
  build:
    steps:
      - name: get
      - name: make
        run: |
          one
          two

  # About test.
  test: {a: 1}
note: \"a \\\"b\\\"
  c\"
last: 1
";
    let want = [
        "jobs 1-11",
        "jobs.build 2-8",
        "jobs.build.steps 3-8",
        "jobs.build.steps[1] 5-8",
        "jobs.build.steps[1].run 6-8",
        "note 12-13",
    ];
    assert_eq!(read("a.yml", text), want);
}

#[test]
fn a_comment_before_the_next_key_is_not_of_the_one_before() {
    let text = "one:\n  - a\n# About two.\ntwo:\n  - b\nthree: |\n  # in the text\nfour:\n  - c\n";
    let all = holders(language(Path::new("a.yaml")).unwrap(), text.as_bytes());
    let held = |line| at(&all, line).map(|h| h.name.as_str());
    let want = ["one", "one", "two", "two", "two", "three", "three", "four", "four"].map(Some);
    assert_eq!((1..=9).map(held).collect::<Vec<_>>(), want);
}

#[test]
fn toml() {
    let text = "\
top = [
  1,
]
one.\"b c\" = 1

# About a.
[a]
x = 1

[[a.list]]
name = 'one'
[[a.list]]
name = 'two'
files = [
  { p = 1 },
]
[a.list.more]
y = \"\"\"
[no]
\"\"\"
# About z.
[z]
[on.'cfg(a = \"b\")'.c]
x = 1
";
    let want = [
        "top 1-3",
        "a 7-8",
        "a.list[0] 10-11",
        "a.list[1] 12-16",
        "a.list[1].files 14-16",
        "a.list[1].more 17-20",
        "a.list[1].more.y 18-20",
        "on['cfg(a = \"b\")'].c 23-24",
    ];
    assert_eq!(read("a.toml", text), want);
}

#[test]
fn proto() {
    let text = "\
syntax = \"proto3\";
// A box.
message Box {
  enum Kind { SMALL = 0; }
  message Side {
    int32 a = 1;
  }
  oneof what {
    int32 b = 2;
  }
}
service Boxes {
  rpc Get(Box) returns (Box);
  rpc Put(Box) returns (Box) {
    option deprecated = true;
  }
}
";
    let want = [
        "Box 3-11",
        "Box.Kind 4-4",
        "Box.Side 5-7",
        "Box.what 8-10",
        "Boxes 12-17",
        "Boxes.Get 13-13",
        "Boxes.Put 14-16",
    ];
    assert_eq!(read("a.proto", text), want);
    let all = holders(language(Path::new("a.proto")).unwrap(), text.as_bytes());
    assert_eq!(all[0].from, 2);
}

#[test]
fn sql() {
    let text = "\
-- The file.

-- What is kept; and why.
CREATE TABLE IF NOT EXISTS items (
    id int, -- a ; here
    name text DEFAULT ';'
); -- beside
CREATE OR REPLACE PROCEDURE fill(n int) LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO items VALUES (n, 'x');
END;
$$;
DELETE FROM items
WHERE id = 1
";
    let want = [
        "CREATE TABLE IF NOT EXISTS items 4-7",
        "CREATE OR REPLACE PROCEDURE fill 8-12",
        "DELETE FROM items WHERE id = 1 13-14",
    ];
    assert_eq!(read("a.sql", text), want);
    let all = holders(language(Path::new("a.sql")).unwrap(), text.as_bytes());
    assert_eq!(all[0].from, 3);
    assert_eq!(all[1].from, 8);
    // What Postgres cannot read is not guessed at.
    assert!(read("a.sql", "CREATE TABLEX a (b int);\n").is_empty());
}

#[test]
fn text_with_headings() {
    let text = "\
# Box

Text.

## Use it

```sh
# no heading
```

### On Linux

Text.

## Leave it
";
    let want = ["Box 1-15", "Box > Use it 5-13", "Box > Use it > On Linux 11-13", "Box > Leave it 15-15"];
    let all = read("a.md", text);
    assert_eq!(all.iter().map(|h| h.split(' ').next_back().unwrap()).collect::<Vec<_>>().len(), want.len());
    for (is, want) in all.iter().zip(want) {
        assert_eq!(is.rsplit_once('-').unwrap().0, want.rsplit_once('-').unwrap().0);
    }
}

#[test]
fn build_files() {
    let text = "\
project(box)
add_library(box
    a.cpp
    b.cpp)
function(add_all name)
    target_sources(box
        PRIVATE c.cpp)
endfunction()
";
    assert_eq!(read("CMakeLists.txt", text), ["add_library box 2-4", "function add_all 5-8"]);
    let text = "ARG A=1\n# To build.\nFROM rust:1 AS build\nRUN one\n\n# To run.\nFROM debian\nCOPY a b\n";
    assert_eq!(read("Dockerfile", text), ["stage build 3-5", "stage debian 7-8"]);
    assert_eq!(read("run.Dockerfile", text).len(), 2);
}

#[test]
fn windows_scripts() {
    let text = "\
function Get-Box {
    param($Name)
    $Name
}
class Box {
    [int] Size() { return 1 }
}
";
    assert_eq!(read("a.ps1", text), ["Get-Box 1-4", "Box 5-7", "Box.Size 6-6"]);
    let text = "@echo off\r\ncall :one\r\nexit /b 0\r\n:one\r\necho 1\r\nrem Two.\r\n:two\r\necho 2\r\n";
    assert_eq!(read("a.cmd", text), [":one 4-5", ":two 7-8"]);
}

#[test]
fn a_content_is_parsed_once_and_a_changed_one_anew() {
    let lang = language(Path::new("a.cpp")).unwrap();
    let before = "void kept_once() {}\n";
    let first = known(lang, before.as_bytes());
    assert_eq!(*first, holders(lang, before.as_bytes()));
    assert!(Arc::ptr_eq(&first, &known(lang, before.as_bytes())));

    // As long as before, but another function.
    let after = "void kept_anew() {}\n";
    assert_eq!(known(lang, after.as_bytes())[0].name, "kept_anew");
    assert_eq!(known(lang, before.as_bytes())[0].name, "kept_once");

    // The same signs in another language are another content.
    let script = language(Path::new("a.lua")).unwrap();
    assert_eq!(*known(script, before.as_bytes()), holders(script, before.as_bytes()));
}

#[test]
fn a_lua_text_that_looks_like_a_comment() {
    let text = "local a = f(\"--[[\")\nfunction one()\n  return '--[[' .. \"\\n--[[ x\"\nend\n--[[ a\ncomment ]]\nfunction two()\nend\n";
    assert_eq!(read("a.lua", text), ["one 2-4", "two 7-8"]);
}
