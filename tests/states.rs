//! While code is being changed there are facts of several states: a header that one source has read anew and another has
//! not, and sources that no longer compile. None may be taken for the others, and no caller may be lost.

use forma::facts::{
    Both, Graph, Lines, Now,
    store::{Store, state},
};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const WAS: &str = "// what it does\nint work(int);\n";

/// A header `a.h` with `work`, which `a.cpp` has and `b.cpp` and `c.cpp` call.
struct Tree {
    folder: tempfile::TempDir,
}

impl Tree {
    fn new() -> Self {
        let tree = Self { folder: tempfile::tempdir().unwrap() };
        for (file, text) in [("a.h", WAS), ("a.cpp", "a"), ("b.cpp", "b"), ("c.cpp", "c")] {
            std::fs::write(tree.root().join(file), text).unwrap();
        }
        tree
    }

    fn root(&self) -> PathBuf {
        self.folder.path().to_path_buf()
    }

    /// Takes in what a source tells that sees `work` of this type in this line of the header, as the header is now.
    fn read(&self, unit: &str, kind: &str, line: usize, more: &str, end: &str) {
        let now = |file: &str| state(std::fs::read(self.root().join(file)).unwrap());
        let work = format!("cpp|work({kind})@@a.h:{line}");
        let told = format!("H\ta.h\t{}\nH\t{unit}\t{}\n", now("a.h"), now(unit))
            + &format!("F\t{work}\ta.h\t{line}\t{line}\t-\twork\tint ({kind})\n")
            + &more.replace("WORK", &work)
            + &format!("Z\t{unit}\t{end}\n");
        Store::open(&self.root().join("facts.db")).unwrap().take(told.as_bytes()).unwrap();
    }

    /// All three with the header as it was.
    fn read_all(&self) {
        self.read("a.cpp", "int", 2, OWN, "whole");
        self.read("b.cpp", "int", 2, B, "whole");
        self.read("c.cpp", "int", 2, C, "whole");
    }

    fn graph(&self) -> Graph {
        Graph::load(&Store::open(&self.root().join("facts.db")).unwrap(), &self.root(), &self.root()).unwrap()
    }

    /// The change of the header to this text, and what is said of it.
    fn untouched(&self, diff: &str, names: &[&str]) -> String {
        let path = "a.h".to_string();
        let now = state(std::fs::read(self.root().join("a.h")).unwrap());
        let names: BTreeSet<String> = names.iter().map(ToString::to_string).collect();
        let both = Both {
            was: HashMap::from([(path.clone(), state(WAS))]),
            now: HashMap::from([(path.clone(), now)]),
            names: HashMap::from([(path, names)]),
        };
        self.graph().untouched(&format!("--- a/a.h\n+++ b/a.h\n{diff}"), &both)
    }
}

const OWN: &str = "F\tWORK\ta.cpp\t3\t5\td\twork\tint (int)\n";
const B: &str = "F\tcpp|b@@b.cpp:4\tb.cpp\t4\t6\td\tb\tint ()\nE\tcpp|b@@b.cpp:4\tWORK\tcall\tb.cpp\t5\t-\n";
const C: &str = "F\tcpp|c@@c.cpp:7\tc.cpp\t7\t9\td\tc\tint ()\nE\tcpp|c@@c.cpp:7\tWORK\tcall\tc.cpp\t8\t-\n";

fn answer(graph: &Graph, file: &Path) -> String {
    let lines = Lines { first: 3, last: 5, state: None, name: None };
    graph.answer(graph.function_at(file, &lines).expect("work is there"), None, &Now::default())
}

#[test]
fn a_declaration_that_has_moved_keeps_all_its_callers() {
    let tree = Tree::new();
    tree.read_all();
    std::fs::write(tree.root().join("a.h"), format!("\n{WAS}")).unwrap();
    // Whoever is read first: the one that has it, or one that calls it.
    for (unit, more) in [("b.cpp", B), ("a.cpp", OWN)] {
        tree.read(unit, "int", 3, more, "whole");
        let told = answer(&tree.graph(), Path::new("a.cpp"));
        assert!(told.starts_with("called by 2:\n b.cpp:4-6 b @5\n c.cpp:7-9 c @8\n"), "after {unit}: {told}");
    }
}

#[test]
fn a_function_that_has_moved_is_found_in_its_new_lines() {
    let tree = Tree::new();
    let inline = |unit: &str, from: usize| {
        let to = from + 1;
        let more = format!("F\tgo|g\ta.h\t{from}\t{to}\td\tg\tfunc()\nE\tgo|g\tWORK\tcall\ta.h\t{to}\t-\n");
        tree.read(unit, "int", 2, &more, "whole");
    };
    inline("a.cpp", 10);
    inline("b.cpp", 10);
    std::fs::write(tree.root().join("a.h"), format!("{WAS}// more\n")).unwrap();
    inline("b.cpp", 12);
    let graph = tree.graph();
    assert_eq!(graph.functions_at(Path::new("a.h"), &[10, 12]).iter().flatten().count(), 1);
    let work = graph.answer(graph.named("work")[0], None, &Now::default());
    assert!(work.starts_with("called by 1:\n a.h:12-13 g @13\n"), "{work}");
}

#[test]
fn a_changed_signature_names_the_callers_that_no_longer_compile() {
    let tree = Tree::new();
    tree.read_all();
    std::fs::write(tree.root().join("a.h"), "// what it does\nint work(int, char);\n").unwrap();
    let diff = "@@ -2 +2 @@\n-int work(int);\n+int work(int, char);\n";
    let expected = "changed: 1 functions, types and fields; 1 of them are used where nothing is changed\n\
                    a.cpp:3-5 work, as it was before the change, is called by 2 functions unchanged:\n b.cpp:4-6 b @5\n c.cpp:7-9 c @8\n";
    assert_eq!(tree.untouched(diff, &[]), expected, "before anything is read anew");
    tree.read("a.cpp", "int, char", 2, OWN, "whole");
    // Of the old signature only its declaration remains in the other units.
    let expected = expected.replace("a.cpp:3-5", "a.h:2-2");
    assert_eq!(tree.untouched(diff, &[]), expected, "after the one that has it was read");
    // The compiler tells nothing of a call that doesn't fit.
    tree.read("b.cpp", "int, char", 2, B.split_once("E\t").unwrap().0, "errors");
    tree.read("c.cpp", "int, char", 2, C.split_once("E\t").unwrap().0, "errors");
    assert!(tree.untouched(diff, &[]).starts_with(&expected), "{}", tree.untouched(diff, &[]));
    let told = answer(&tree.graph(), Path::new("a.cpp"));
    let gone = "(calls one of this name that is not there any more)";
    assert!(
        told.starts_with(&format!("called by 2:\n b.cpp:4-6 b @5 {gone}\n c.cpp:7-9 c @8 {gone}\n")),
        "{told}"
    );
    // Once it compiles again nothing is left of what was.
    for (unit, more) in [("b.cpp", B), ("c.cpp", C)] {
        tree.read(unit, "int, char", 2, more, "whole");
    }
    let told = answer(&tree.graph(), Path::new("a.cpp"));
    assert!(told.starts_with("called by 2:\n b.cpp:4-6 b @5\n c.cpp:7-9 c @8\n"), "{told}");
}

#[test]
fn a_file_with_errors_is_told_of_as_it_was_before() {
    let tree = Tree::new();
    tree.read_all();
    std::fs::write(tree.root().join("a.h"), "// what it does\nint work(int;\n").unwrap();
    let diff = "@@ -2 +2 @@\n-int work(int);\n+int work(int;\n";
    let store = |unit: &str| {
        let now = state("// what it does\nint work(int;\n");
        let told = format!("H\ta.h\t{now}\nZ\t{unit}\terrors\n");
        Store::open(&tree.root().join("facts.db")).unwrap().take(told.as_bytes()).unwrap();
    };
    ["a.cpp", "b.cpp", "c.cpp"].into_iter().for_each(store);
    let told = tree.untouched(diff, &[]);
    assert!(
        told.contains("a.cpp:3-5 work, as it was before the change, is called by 2 functions unchanged:\n b.cpp:4-6 b @5\n"),
        "{told}"
    );
    assert!(
        told.contains("with errors for the compiler as it is now, so what is new there is not known: a.h\n"),
        "{told}"
    );
}

#[test]
fn a_state_between_two_changes_is_told_by_name() {
    let tree = Tree::new();
    std::fs::write(tree.root().join("a.h"), format!("\n\n\n{WAS}")).unwrap();
    tree.read("a.cpp", "int", 5, OWN, "whole");
    tree.read("b.cpp", "int", 5, B, "whole");
    std::fs::write(tree.root().join("a.h"), "int work(int, char);\n").unwrap();
    let diff = "@@ -1,2 +1 @@\n-// what it does\n-int work(int);\n+int work(int, char);\n";
    let told = tree.untouched(diff, &["work"]);
    assert!(
        told.contains(
            "a.cpp:3-5 work, as it was when it was last read, is called by 1 function unchanged:\n b.cpp:4-6 b @5\n"
        ),
        "{told}"
    );
}

#[test]
fn an_old_line_is_given_where_it_stands_now() {
    let tree = Tree::new();
    std::fs::write(tree.root().join("a.h"), WAS).unwrap();
    let more = "F\tcpp|g@@a.h:10\ta.h\t10\t12\td\tg\tint ()\nE\tcpp|g@@a.h:10\tWORK\tcall\ta.h\t11\t-\n";
    tree.read("a.cpp", "int", 2, more, "whole");
    std::fs::write(tree.root().join("a.h"), "changed").unwrap();
    let told = tree.untouched("@@ -2 +2,3 @@\n-int work(int);\n+int work(\n+    int,\n+    char);\n", &[]);
    assert!(told.contains("unchanged:\n a.h:12-14 g @13\n"), "{told}");
}

/// Two files of a language that finds a function only when it runs: `near` calls `work`, and each is a unit of its own.
struct Pair {
    folder: tempfile::TempDir,
}

const WORK: &str = "def work():\n    pass\n";
const NEAR: &str = "import work\ndef near():\n    work.work()\n";

impl Pair {
    fn new() -> Self {
        let pair = Self { folder: tempfile::tempdir().unwrap() };
        pair.put("work.py", Some(WORK));
        pair.put("near.py", Some(NEAR));
        pair.read("work.py", "F\tpy|work\twork.py\t1\t2\td\twork.work\tdef\n");
        pair.read("near.py", &format!("{NEAR_IS}{CALL}"));
        pair
    }

    fn put(&self, file: &str, text: Option<&str>) {
        let path = self.folder.path().join(file);
        match text {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    }

    fn store(&self) -> Store {
        Store::open(&self.folder.path().join("facts.db")).unwrap()
    }

    fn read(&self, unit: &str, more: &str) {
        let now = state(std::fs::read(self.folder.path().join(unit)).unwrap());
        self.store().take(format!("H\t{unit}\t{now}\n{more}Z\t{unit}\twhole\n").as_bytes()).unwrap();
    }

    /// What is said of a change of `work.py` to this text.
    fn untouched(&self, now: Option<&str>) -> String {
        let one = |text: &str| HashMap::from([("work.py".to_string(), state(text))]);
        let both = Both { was: one(WORK), now: now.map(one).unwrap_or_default(), names: HashMap::new() };
        let (new, part) = match now {
            None => ("/dev/null", "@@ -1,2 +0,0 @@\n"),
            Some(_) => ("b/work.py", "@@ -1,2 +1 @@\n"),
        };
        let put_in = now.map(|text| format!("+{text}")).unwrap_or_default();
        let diff = format!("--- a/work.py\n+++ {new}\n{part}-def work():\n-    pass\n{put_in}");
        let root = self.folder.path();
        Graph::load(&self.store(), root, root).unwrap().untouched(&diff, &both)
    }
}

const NEAR_IS: &str = "F\tpy|near\tnear.py\t2\t3\td\tnear.near\tdef\n";
const CALL: &str = "E\tpy|near\tpy|work\tcall\tnear.py\t3\t-\n";
const TOLD: &str = "work.py:1-2 work.work, as it was before the change, is called by 1 function unchanged:\n near.py:2-3 near.near @3\n";

#[test]
fn a_deleted_file_names_who_still_calls_into_it() {
    let pair = Pair::new();
    pair.put("work.py", None);
    pair.store().forget("work.py").unwrap();
    assert!(pair.untouched(None).contains(TOLD), "{}", pair.untouched(None));
    pair.read("near.py", NEAR_IS);
    assert!(pair.untouched(None).contains(TOLD), "{}", pair.untouched(None));
    // Whoever has given up the call is named no more.
    pair.put("near.py", Some("def near():\n    pass\n"));
    pair.read("near.py", NEAR_IS);
    assert!(!pair.untouched(None).contains("near.py"), "{}", pair.untouched(None));
}

#[test]
fn a_deleted_function_names_who_still_calls_it_in_whatever_order_they_are_read() {
    for near_first in [true, false] {
        let pair = Pair::new();
        let now = "other = 1\n";
        pair.put("work.py", Some(now));
        let units = [("near.py", NEAR_IS), ("work.py", "")];
        for (unit, more) in if near_first { units } else { [units[1], units[0]] } {
            pair.read(unit, more);
        }
        let told = pair.untouched(Some(now));
        assert!(told.contains(TOLD), "{told}");
        // It comes back, and all is as it was.
        pair.put("work.py", Some(WORK));
        pair.read("work.py", "F\tpy|work\twork.py\t1\t2\td\twork.work\tdef\n");
        pair.read("near.py", &format!("{NEAR_IS}{CALL}"));
        let root = pair.folder.path();
        let graph = Graph::load(&pair.store(), root, root).unwrap();
        let told = graph.answer(graph.named("work.work")[0], None, &Now::default());
        assert!(told.starts_with("called by 1:\n near.py:2-3 near.near @3\n"), "{told}");
    }
}
