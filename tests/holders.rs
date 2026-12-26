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
fn a_file_without_functions_has_no_language() {
    for file in ["a.sql", "a.json", "a.md", "Makefile"] {
        assert_eq!(language(Path::new(file)), None, "{file}");
    }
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
