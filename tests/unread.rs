//! What an answer says of code no compiler has told of as it is now: where the name stands, and never that nobody calls it.

use forma::facts::{
    Facts, Written,
    store::{Store, state},
};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Tree {
    folder: tempfile::TempDir,
    told: String,
}

impl Tree {
    fn new() -> Self {
        let tree = Self { folder: tempfile::tempdir().unwrap(), told: String::new() };
        std::fs::create_dir_all(tree.root().join(".git")).unwrap();
        tree
    }

    fn root(&self) -> PathBuf {
        self.folder.path().join("tree")
    }

    fn put(&self, file: &str, text: &str) {
        std::fs::write(self.root().join(file), text).unwrap();
    }

    /// Writes a file and what a reader tells of it: `end` is whole or errors.
    fn read(&mut self, file: &str, text: &str, facts: &str, end: &str) {
        self.put(file, text);
        self.told += &format!("H\t{file}\t{}\n{facts}Z\t{file}\t{end}\n", state(text));
    }

    fn facts(&self) -> Facts {
        let store = self.folder.path().join("facts.db");
        Store::open(&store).unwrap().take(self.told.as_bytes()).unwrap();
        Facts::open(Store::open(&store).unwrap(), &self.root(), None).unwrap()
    }

    /// Who calls the function in these lines, in short and in full.
    fn asked(&self, file: &str, name: &str, first: usize, last: usize) -> [String; 2] {
        let (facts, path) = (self.facts(), self.root().join(file));
        let (_, short) = short(&facts, &path, name, first, last);
        let full = facts.answer(&path, first, last, Instant::now()).unwrap_or_default();
        [short[0].clone().unwrap_or_default(), full]
    }
}

fn short(
    facts: &Facts,
    file: &Path,
    name: &str,
    first: usize,
    last: usize,
) -> (Option<String>, Vec<Option<String>>) {
    let one = Written {
        file: file.to_path_buf(),
        first,
        last,
        name: name.into(),
        is_function: true,
        is_in_type: false,
    };
    facts.in_short(&facts.moment(vec![one], Instant::now()))
}

fn function(id: &str, file: &str, first: usize, last: usize) -> String {
    format!("F\tx|{id}\t{file}\t{first}\t{last}\td\t{id}\tvoid ()\n")
}

fn edge(from: &str, to: &str, kind: &str, file: &str, line: usize) -> String {
    format!("E\tx|{from}\tx|{to}\t{kind}\t{file}\t{line}\t-\n")
}

const FARE: &str = "int fare() {\n    return 9;\n}\n";
const SELL: &str = "int sell() {\n    return fare();\n}\n";

/// A tree with `fare`, that `sell` calls.
fn harbour() -> Tree {
    let mut tree = Tree::new();
    tree.read("fare.cpp", FARE, &function("fare", "fare.cpp", 1, 3), "whole");
    let sell = function("sell", "sell.cpp", 1, 3) + &edge("sell", "fare", "call", "sell.cpp", 2);
    tree.read("sell.cpp", SELL, &sell, "whole");
    tree
}

#[test]
fn nothing_calls_it_only_when_all_is_read() {
    let mut tree = harbour();
    assert_eq!(tree.asked("sell.cpp", "sell", 1, 3)[0], "called by nothing\n");
    tree.put("note.cpp", "// sell\nconst char* a = \"sell\"; int resell();\n");
    let nowhere = "called by nothing a compiler has read, and its name stands nowhere in the rest\n";
    let [short, full] = tree.asked("sell.cpp", "sell", 1, 3);
    assert_eq!(short, nowhere, "a comment, a text and a part of a word are no uses");
    assert!(full.starts_with(nowhere), "{full}");
    tree.put("other.cpp", "int sell();\nint x = sell() + ship.sell() + *p->sell;\nvoid* y =\n    &sell;\n");
    let text = "called by nothing a compiler has read\nname also at, by the text alone: called at other.cpp:2; \
                declared at other.cpp:1; named at other.cpp:4\n";
    let [short, full] = tree.asked("sell.cpp", "sell", 1, 3);
    assert_eq!(short, text);
    assert!(full.starts_with(text), "{full}");
    let [short, full] = tree.asked("fare.cpp", "fare", 1, 3);
    assert_eq!(short, "called by 1: sell.cpp:1-3 sell @2\n", "the name is in none of the others");
    assert_eq!(full, "called by 1:\n sell.cpp:1-3 sell @2\na change reaches 1 function: . 1\n");
    tree.read("note.cpp", "", "", "whole");
    tree.read("other.cpp", "", "", "whole");
    assert_eq!(tree.asked("sell.cpp", "sell", 1, 3)[0], "called by nothing\n");
}

#[test]
fn a_file_with_errors_and_left_out_lines_are_not_read() {
    let mut tree = harbour();
    let broken = "int a() { return fare(); }\nint b() { return fare(1); }\n";
    let known = function("a", "broken.cpp", 1, 1) + &edge("a", "fare", "call", "broken.cpp", 1);
    tree.read("broken.cpp", broken, &known, "errors");
    let parts = "int c = fare;\n#ifdef TOLL\nint d = fare();\n#endif\n";
    tree.read("parts.cpp", parts, "S\tparts.cpp\t2\t4\n", "whole");
    let [short, full] = tree.asked("fare.cpp", "fare", 1, 3);
    let names = "\nname also at, by the text alone: called at broken.cpp:2, parts.cpp:3\n";
    assert!(short.starts_with("called by 2: ") && short.ends_with(names), "{short}");
    assert!(full.starts_with("called by 2:\n") && full.contains(names), "{full}");
}

/// What a compiler told of a file holds for the text it has read. What is there now is found by the name.
#[test]
fn a_changed_file_counts_as_it_is_now() {
    let tree = harbour();
    let facts = tree.facts();
    tree.put("sell.cpp", &format!("\n\n{SELL}"));
    let path = tree.root().join("fare.cpp");
    let ask = || short(&facts, &path, "fare", 1, 3);
    let (behind, told) = ask();
    let changed = "indexing has not completed: 1 source left; sell.cpp can change this answer\n";
    assert_eq!(behind.unwrap(), changed);
    let text =
        "called by nothing a compiler has read\nname also at, by the text alone: called at sell.cpp:4\n";
    assert_eq!(told[0].as_ref().unwrap(), text);
    // The call is gone. That it was there says which file matters.
    tree.put("sell.cpp", "int sell();\n");
    let (behind, told) = ask();
    assert_eq!(behind.unwrap(), changed);
    let text = "called by nothing a compiler has read, and its name stands nowhere in the rest\n";
    assert_eq!(told[0].as_ref().unwrap(), text);
}

#[test]
fn a_place_that_only_takes_it_is_no_call() {
    let mut tree = harbour();
    let table = function("table", "table.cpp", 1, 1) + &edge("table", "fare", "names", "table.cpp", 1);
    tree.read("table.cpp", "auto table() { return &fare; }\n", &table, "whole");
    let [short, full] = tree.asked("fare.cpp", "fare", 1, 3);
    assert_eq!(
        short,
        "called by 1: sell.cpp:1-3 sell @2\nstored, passed or exported, not called, by 1: table.cpp:1-1 table @1\n"
    );
    assert!(
        full.starts_with(
            "called by 1:\n sell.cpp:1-3 sell @2\nstored, passed or exported, not called, by 1:\n table.cpp:1-1 table @1\n"
        ),
        "{full}"
    );
}

/// The rules of a language say what can be meant without knowing any type.
#[test]
fn a_name_that_cannot_be_meant_is_not_told() {
    let mut tree = Tree::new();
    let text = "struct Ship {\n    int fare() { return 1; }\n};\nint fare() { return 2; }\n";
    let told = "F\tcpp|c:@S@Ship@F@fare#\ta.cpp\t2\t2\td\tShip::fare\tint ()\nF\tcpp|c:@F@fare#\ta.cpp\t4\t4\td\tfare\tint ()\n";
    tree.read("a.cpp", text, told, "whole");
    let other = "int a = fare();\nint b = ship.fare();\nint c = std::fare();\nauto d = &fare;\nauto e = &Ship::fare;\n\
                 void f() { int fare = 1; }\nstruct Boat { int fare(); };\nint fare() {}\n";
    tree.put("b.cpp", other);
    let names = "called by nothing a compiler has read\nname also at, by the text alone: called at b.cpp:1";
    let method = tree.asked("a.cpp", "Ship::fare", 2, 2);
    assert_eq!(
        method[0],
        "called by nothing a compiler has read\nname also at, by the text alone: called as a member at b.cpp:2 (has its own); \
         named at b.cpp:5 (has its own)\n",
        "without an object it is called in its own type only"
    );
    let function = tree.asked("a.cpp", "fare", 4, 4);
    assert_eq!(function[0], format!("{names} (has its own); named at b.cpp:4,5 (has its own)\n"));
}

#[test]
fn an_operator_is_not_looked_for_by_its_name() {
    let mut tree = Tree::new();
    let told = "F\tcpp|c:@S@Ship@F@operator==#\ta.cpp\t2\t2\td\tShip::operator==\tbool (int)\n";
    let text = "struct Ship {\n    bool operator==(int) const { return true; }\n};\n";
    tree.read("a.cpp", text, told, "whole");
    tree.put("b.cpp", "bool x = ship == 1;\n");
    assert_eq!(tree.asked("a.cpp", "Ship::operator==", 2, 2)[0], "called by nothing a compiler has read\n");
}

/// Then its callers are not known in any file, also in those that are read.
#[test]
fn a_function_no_compiler_has_told_of_is_looked_for_everywhere() {
    let tree = harbour();
    tree.put("ferry.cpp", "int fare() {\n    return fare(1);\n}\nint x = fare();\n");
    tree.put("fare.h", "int fare();\nstruct Ship { int fare(); };\n");
    let [short, full] = tree.asked("ferry.cpp", "fare", 1, 3);
    let text = "callers and callees can't be indexed: nothing in this build compiles this file\nname also at, by the text \
                alone: called at ferry.cpp:4, sell.cpp:2; declared at fare.h:1\n";
    assert_eq!([&short, &full], [text, text], "fare.cpp has one of its own");
}

#[test]
fn a_language_without_a_reader_is_told_by_name() {
    let tree = harbour();
    tree.put("Fare.kt", "fun fare(): Int {\n    return 9\n}\n");
    tree.put("Sell.kt", "fun sell() = fare() // fare\nval ship = harbour.fare()\n");
    let [short, full] = tree.asked("Fare.kt", "fare", 1, 3);
    let text = "no compiler has told who calls it\nname also at, by the text alone: called at Sell.kt:1; called as a member at Sell.kt:2\n";
    assert_eq!([&short, &full], [text, text]);
    let [short, _] = tree.asked("Sell.kt", "sell", 1, 1);
    assert_eq!(short, "no compiler has told who calls it; its name stands nowhere else in code\n");
}

/// The Go reader tells of a literal that it names its type, and not that it builds one.
#[test]
fn a_type_is_built_nowhere_only_when_its_reader_would_tell() {
    let mut tree = Tree::new();
    let text = "package a\ntype Fare struct {\n\tN int\n}\nfunc one() Fare { return Fare{} }\n";
    let told = "N\tgo|a.Fare\ta.go\t2\ttype\ta.Fare\t-\nN\tgo|a.N\ta.go\t3\tfield\ta.Fare.N\t-\n".to_string()
        + "F\tgo|a.one\ta.go\t5\t5\td\ta.one\tfunc()\nR\tgo|a.one\tgo|a.Fare\ttype\ta.go\t5\n";
    tree.read("a.go", text, &told, "whole");
    let answer = "named in 1 function:\n a.go:5-5 a.one @5\n N: written nowhere; read nowhere\n";
    assert_eq!(tree.asked("a.go", "Fare", 2, 4)[1], answer);
    tree.put("b.go", "package a\nvar x = Fare{}\n");
    let answer = "named in 1 function:\n a.go:5-5 a.one @5\n N: written nowhere a compiler has read; read nowhere a \
                  compiler has read\nname also at, by the text alone: named at b.go:2\n";
    assert_eq!(tree.asked("a.go", "Fare", 2, 4)[1], answer);
}

/// A property without code of its own is no function for the compiler of C#.
#[test]
fn a_property_says_where_it_is_written_and_read() {
    let mut tree = Tree::new();
    let text = "class Ship {\n    int Fare { get; set; }\n    int Sell() => Fare;\n}\n";
    let told = "N\tcs|Ship.Fare\tShip.cs\t2\tfield\tShip.Fare\t-\nF\tcs|Ship.Sell\tShip.cs\t3\t3\td\tShip.Sell\tint ()\n"
        .to_string()
        + "R\tcs|Ship.Sell\tcs|Ship.Fare\treads\tShip.cs\t3\n";
    tree.read("Ship.cs", text, &told, "whole");
    assert_eq!(tree.asked("Ship.cs", "Ship.Fare", 2, 2)[0], "written nowhere; read at Ship.cs:3\n");
}

#[test]
fn python_in_a_script_is_code_that_is_not_read() {
    let mut tree = Tree::new();
    tree.read("a.py", "def fare():\n    pass\n", &function("fare", "a.py", 1, 2), "whole");
    tree.put("build.sh", "make fare\n");
    assert_eq!(tree.asked("a.py", "fare", 1, 2)[0], "called by nothing\n", "it has no Python in it");
    tree.put("run.sh", "python - <<X\nimport a # fare\na.fare()\nX\n");
    let text = "called by nothing a compiler has read\nname also at, by the text alone: named at run.sh:3\n";
    assert_eq!(tree.asked("a.py", "fare", 1, 2)[0], text);
}

#[test]
fn a_change_names_where_its_names_stand_in_code_that_is_not_read() {
    let tree = harbour();
    let changed = FARE.replace('9', "8");
    tree.put("fare.cpp", &changed);
    tree.put("ferry.cpp", "int x = fare();\n");
    let old = |_: &[&String]| [("fare.cpp".to_string(), FARE.as_bytes().to_vec())].into();
    let diff = "--- a/fare.cpp\n+++ b/fare.cpp\n@@ -2 +2 @@\n-    return 9;\n+    return 8;\n";
    let told = tree.facts().untouched(diff, &old);
    assert!(told.contains("is called by 1 function unchanged:\n sell.cpp:1-3 sell @2\n"), "{told}");
    assert!(told.contains("\nfare: name also at, by the text alone: called at ferry.cpp:1\n"), "{told}");
}
