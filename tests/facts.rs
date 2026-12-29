//! What a reader told is kept once, taken back when it is told anew, and answered in full.

use forma::facts::{
    Both, Facts, Graph,
    store::{Store, state},
};
use std::path::Path;
use std::time::Instant;

/// A tree with a header and the sources that see it, and what a reader tells of them.
struct Tree {
    folder: tempfile::TempDir,
}

impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        let tree = Self { folder: tempfile::tempdir().unwrap() };
        std::fs::create_dir(tree.root()).unwrap();
        for (name, text) in files {
            std::fs::write(tree.root().join(name), text).unwrap();
        }
        tree
    }

    fn root(&self) -> std::path::PathBuf {
        self.folder.path().join("tree")
    }

    fn store(&self) -> std::path::PathBuf {
        self.folder.path().join("facts.db")
    }

    fn state(&self, file: &str) -> String {
        format!("H\t{file}\t{}\n", state(std::fs::read(self.root().join(file)).unwrap()))
    }

    fn take(&self, told: &str) -> Graph {
        let mut store = Store::open(&self.store()).unwrap();
        store.take(told.as_bytes()).unwrap();
        Graph::load(&store, &self.root(), &self.root()).unwrap()
    }
}

fn function(id: &str, file: &str, first: usize, last: usize, flags: &str) -> String {
    format!("F\tcpp|{id}\t{file}\t{first}\t{last}\t{flags}\tspace::{id}\tvoid ()\n")
}

fn edge(from: &str, to: &str, kind: &str, file: &str, line: usize) -> String {
    format!("E\tcpp|{from}\tcpp|{to}\t{kind}\t{file}\t{line}\t-\n")
}

fn asked(graph: &Graph, name: &str) -> String {
    let found = graph.named(name);
    assert_eq!(found.len(), 1, "functions called {name}");
    graph.answer(found[0])
}

const HEADER: (&str, &str) = ("a.h", "void base();\ninline void twice() {\n base();\n}\n");

#[test]
fn javascript_tells_a_passed_function_from_a_call_on_the_same_line() {
    let tree = Tree::new(&[("a.js", "function offer() {}\nfunction send(x) { x.pay(offer) }\n")]);
    let graph = tree.take(
        &(tree.state("a.js")
            + "F\tts|a|offer\ta.js\t1\t1\td\ta.offer\t-\nF\tts|a|send\ta.js\t2\t2\td\ta.send\t-\n\
           E\tts|a|send\tts|a|offer\tnames\ta.js\t2\t-\nU\tts|a|send\ta.js\t2\tpay\nZ\ta.js\twhole\n"),
    );
    let short = graph.callers_in_short(graph.named("offer")[0]).unwrap();
    assert_eq!(short, "referenced by 1: line 2-2 a.send @2");
    let answer = asked(&graph, "offer");
    assert!(
        answer.contains("referenced by 1 without a call:\n a.js:2-2 a.send @2\n")
            && !answer.contains("called by 1"),
        "{answer}"
    );
    let answer = asked(&graph, "send");
    assert!(
        answer.contains("references 1 without a call:\n a.js:1-1 a.offer\n")
            && answer.contains("not settled: line 2 calls pay"),
        "{answer}"
    );
    let change = graph.untouched("--- a/a.js\n+++ b/a.js\n@@ -1 +1 @@\n-old\n+new\n", &Both::default());
    assert!(
        change.contains("a.js:1-1 a.offer is used by 1 function unchanged:\n a.js:2-2 a.send @2\n"),
        "{change}"
    );
}

#[test]
fn callers_callees_and_reach() {
    let tree = Tree::new(&[HEADER, ("a.cpp", ""), ("b.cpp", "")]);
    let header =
        tree.state("a.h") + &function("twice", "a.h", 2, 4, "d") + &edge("twice", "base", "call", "a.h", 3);
    let a = header.clone() + &function("base", "a.cpp", 2, 2, "d") + "Z\ta.cpp\twhole\n";
    let b = header
        + &function("user", "b.cpp", 5, 9, "d")
        + &edge("user", "twice", "call", "b.cpp", 7)
        + "Z\tb.cpp\twhole\n";
    let graph = tree.take(&(a + &b));
    assert_eq!(
        asked(&graph, "twice"),
        "called by 1:\n b.cpp:5-9 space::user @7\ncalls 1:\n a.cpp:2-2 space::base\na change reaches 1 function: . 1\n"
    );
    assert_eq!(
        asked(&graph, "base"),
        "called by 1:\n a.h:2-4 space::twice @3\na change reaches 2 functions: . 2\n"
    );
    let at = graph.functions_at(Path::new("b.cpp"), &[4, 5, 9, 10]);
    assert_eq!(at.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true, true, false]);
}

#[test]
fn the_range_belongs_to_the_caller_and_the_sites_to_their_own_file() {
    let tree = Tree::new(&[("a.cpp", ""), ("call.h", "")]);
    let told = function("work", "a.cpp", 1, 3, "d")
        + &function("twice", "a.cpp", 5, 10, "d")
        + &edge("twice", "work", "call", "a.cpp", 9)
        + &edge("twice", "work", "call", "a.cpp", 6)
        + &function("via", "a.cpp", 12, 15, "d")
        + &edge("via", "work", "call", "call.h", 2)
        + "E\toutside:a.cpp\tcpp|work\tcall\ta.cpp\t17\t-\nZ\ta.cpp\twhole\n";
    let graph = tree.take(&told);
    let callers = "17 outside any function, 5-10 space::twice @6,9, 12-15 space::via @call.h:2";
    let short = graph.callers_in_short(graph.named("work")[0]).unwrap();
    assert_eq!(short, format!("called by 3: line {callers}"));
    assert!(asked(&graph, "work").starts_with(&format!("called by 3:\n a.cpp:{callers}\n")));
    let changed = graph.untouched("--- a/a.cpp\n+++ b/a.cpp\n@@ -2 +2 @@\n-old\n+new\n", &Both::default());
    assert!(changed.contains(&format!("unchanged:\n a.cpp:{callers}\n")), "{changed}");
}

#[test]
fn what_is_told_anew_takes_the_place_of_the_old() {
    let tree = Tree::new(&[HEADER, ("a.cpp", ""), ("b.cpp", "")]);
    let header = function("twice", "a.h", 2, 4, "d");
    let both = |calls: &str| {
        let a = header.clone() + "Z\ta.cpp\twhole\n";
        a + &header + &function("user", "b.cpp", 1, 3, "d") + calls + "Z\tb.cpp\twhole\n"
    };
    let calls = edge("user", "twice", "call", "b.cpp", 2);
    assert!(asked(&tree.take(&both(&calls)), "twice").starts_with("called by 1:"));
    // Told twice, kept once.
    let size = tree.take(&both(&calls)).size();
    assert_eq!(size, (2, 1));
    assert!(asked(&tree.take(&both("")), "twice").starts_with("called by nothing"));
    let mut store = Store::open(&tree.store()).unwrap();
    store.forget("b.cpp").unwrap();
    let graph = Graph::load(&store, &tree.root(), &tree.root()).unwrap();
    assert_eq!(
        (graph.named("user").len(), graph.named("twice").len()),
        (0, 1),
        "a.cpp still tells of the header"
    );
}

#[test]
fn a_virtual_call_reaches_what_overrides() {
    let tree = Tree::new(&[("a.cpp", "")]);
    let told = function("Base::run", "a.cpp", 1, 1, "dv")
        + &function("Left::run", "a.cpp", 2, 2, "dv")
        + "O\tcpp|Left::run\tcpp|Base::run\n"
        + &function("user", "a.cpp", 4, 6, "d")
        + &edge("user", "Base::run", "virtual", "a.cpp", 5)
        + "Z\ta.cpp\twhole\n";
    let graph = tree.take(&told);
    assert!(asked(&graph, "user").contains("a.cpp:1-1 Base::run (or what overrides it: a.cpp:2-2 Left::run"));
    assert!(asked(&graph, "Left::run").starts_with("called by 1:\n a.cpp:4-6 space::user @5 (virtual)"));
}

#[test]
fn what_is_not_settled_or_not_seen_is_named() {
    let tree = Tree::new(&[
        ("a.cpp", "#if X\n work();\n#endif\n"),
        ("b_linux.cpp", "// work\nvoid x() { work(); }\n"),
    ]);
    let told = tree.state("a.cpp")
        + "S\ta.cpp\t1\t3\n"
        + &function("work", "a.cpp", 10, 20, "d")
        + "I\tcpp|work\tvoid ()\nP\tcpp|user\ta.cpp\t32\tvoid ()\nU\tcpp|user\ta.cpp\t33\twork\n"
        + &function("user", "a.cpp", 30, 40, "d")
        + "Z\ta.cpp\twhole\n";
    let graph = tree.take(&told);
    let work = asked(&graph, "work");
    assert!(work.contains("may be called through a pointer of its type at a.cpp:32"), "{work}");
    assert!(work.contains("not settled: a template calls something named work at a.cpp:33"), "{work}");
    assert!(work.contains("files that are not indexed: b_linux.cpp:2\n"), "{work}");
    assert!(work.contains("lines this build leaves out: a.cpp:2\n"), "{work}");
    let user = asked(&graph, "user");
    assert!(user.contains("line 32 calls through void (); it can hold a.cpp:10-20 space::work"), "{user}");
}

#[test]
fn a_function_of_one_name_in_two_programs() {
    let tree = Tree::new(&[("a.cpp", ""), ("b.cpp", "")]);
    let told = function("start@@a.cpp:1", "a.cpp", 1, 1, "d")
        + "Z\ta.cpp\twhole\n"
        + &function("start@@b.cpp:1", "b.cpp", 1, 1, "d")
        + "Z\tb.cpp\twhole\n"
        + &function("start@@c.h:1", "c.h", 1, 1, "-")
        + &function("user", "c.cpp", 1, 3, "d")
        + &edge("user", "start@@c.h:1", "call", "c.cpp", 2)
        + "Z\tc.cpp\twhole\n";
    let graph = tree.take(&told);
    for program in ["start@@a.cpp:1", "start@@b.cpp:1"] {
        let answer = asked(&graph, program);
        assert!(answer.contains("user @2 (or another program's function of this name)"), "{answer}");
    }
}

#[test]
fn without_a_reader_a_changed_file_is_named() {
    let tree = Tree::new(&[("a.cpp", "one")]);
    tree.take(&(tree.state("a.cpp") + &function("work", "a.cpp", 1, 1, "d") + "Z\ta.cpp\twhole\n"));
    let facts = Facts::open(Store::open(&tree.store()).unwrap(), &tree.root(), None).unwrap();
    let answer = || facts.answer(&tree.root().join("a.cpp"), 1, 1, Instant::now()).unwrap();
    assert_eq!(answer(), "called by nothing the compiler sees\n");
    std::fs::write(tree.root().join("a.cpp"), "other").unwrap();
    assert!(
        answer().ends_with("indexing has not completed: 1 source left; a.cpp can change this answer\n"),
        "{}",
        answer()
    );
}

/// A callee, a caller or a use can stand in a file that has changed and doesn't name what was asked for.
#[test]
fn a_changed_file_that_the_answer_shows_is_named() {
    let tree = Tree::new(&[("a.cpp", "base"), ("b.cpp", "user"), ("c.cpp", "other")]);
    let told = tree.state("a.cpp") + &function("base", "a.cpp", 2, 4, "d") + "Z\ta.cpp\twhole\n";
    let told = told + &tree.state("b.cpp") + &function("user", "b.cpp", 1, 1, "d");
    let told = told + &edge("user", "base", "call", "b.cpp", 1) + "Z\tb.cpp\twhole\n";
    tree.take(&(told + &tree.state("c.cpp") + "Z\tc.cpp\twhole\n"));
    let facts = Facts::open(Store::open(&tree.store()).unwrap(), &tree.root(), None).unwrap();
    for file in ["a.cpp", "c.cpp"] {
        std::fs::write(tree.root().join(file), "gone").unwrap();
    }
    let answer = facts.answer(&tree.root().join("b.cpp"), 1, 1, Instant::now()).unwrap();
    assert!(answer.contains("calls 1:\n a.cpp:2-4 space::base\n"), "{answer}");
    assert!(
        answer.starts_with("indexing has not completed: 2 sources left; a.cpp can change this answer\n"),
        "{answer}"
    );
}

#[test]
fn a_question_looks_at_the_files_once() {
    let tree = Tree::new(&[("a.cpp", "one")]);
    tree.take(&(tree.state("a.cpp") + &function("work", "a.cpp", 1, 1, "d") + "Z\ta.cpp\twhole\n"));
    let facts = Facts::open(Store::open(&tree.store()).unwrap(), &tree.root(), None).unwrap();
    let began = Instant::now();
    let is_behind = |since| {
        let answer = facts.answer(&tree.root().join("a.cpp"), 1, 1, since).unwrap();
        answer.contains("indexing has not completed")
    };
    assert!(!is_behind(began));
    std::fs::write(tree.root().join("a.cpp"), "other").unwrap();
    assert_eq!((is_behind(began), is_behind(Instant::now())), (false, true));
}

#[test]
fn a_type_with_its_builders_and_fields() {
    let tree = Tree::new(&[("a.h", ""), ("a.cpp", "")]);
    let told = "N\tcpp|T\ta.h\t1\ttype\tspace::T\t-\nN\tcpp|T@size\ta.h\t2\tfield\tspace::T::size\t-\n"
        .to_string()
        + "N\tcpp|T@depth\ta.h\t3\tfield\tspace::T::depth\t-\n"
        + &function("make", "a.cpp", 1, 5, "d")
        + "R\tcpp|make\tcpp|T\tbuilds\ta.cpp\t2\nR\tcpp|make\tcpp|T\ttype\ta.cpp\t2\n"
        + "R\tcpp|make\tcpp|T@size\twrites\ta.cpp\t2\nR\tcpp|make\tcpp|T@size\treads\ta.cpp\t3\n"
        + "Z\ta.cpp\twhole\n";
    tree.take(&told);
    let facts = Facts::open(Store::open(&tree.store()).unwrap(), &tree.root(), None).unwrap();
    assert_eq!(
        facts.answer(&tree.root().join("a.h"), 1, 4, Instant::now()).unwrap(),
        "built in 1 function:\n a.cpp:1-5 space::make @2\nnamed in 1 function:\n a.cpp:1-5 space::make @2\n \
         size: written at a.cpp:2; read at a.cpp:3\n depth: written nowhere; read nowhere\n"
    );
}

#[test]
fn a_diff_names_who_depends_on_it_untouched() {
    let tree = Tree::new(&[("a.h", ""), ("a.cpp", ""), ("b.cpp", "")]);
    let told = tree.state("a.h")
        + &tree.state("a.cpp")
        + "N\tcpp|T@size\ta.h\t2\tfield\tspace::T::size\t-\n"
        + &function("work", "a.cpp", 1, 5, "d")
        + &function("near", "a.cpp", 10, 12, "d")
        + &function("far", "b.cpp", 1, 9, "d")
        + &edge("near", "work", "call", "a.cpp", 11)
        + &edge("far", "work", "call", "b.cpp", 4)
        + "R\tcpp|far\tcpp|T@size\twrites\tb.cpp\t7\n"
        + "E\tother:std::sort\tcpp|work\tcall\t-\t0\ti\nE\tother:std::sort\tcpp|near\tcall\t-\t0\ti\n"
        + "Z\ta.cpp\twhole\n";
    let graph = tree.take(&told);
    let part =
        |file: &str, line: usize| format!("--- a/{file}\n+++ b/{file}\n@@ -{line} +{line} @@\n-old\n+new\n");
    let answer = graph.untouched(
        &(part("a.h", 2) + &part("a.cpp", 3) + &part("a.cpp", 11) + &part("run.lua", 1)),
        &Both::default(),
    );
    assert_eq!(
        answer,
        "changed: 3 functions, types and fields; 3 of them are used where nothing is changed\n\
         a.cpp:1-5 space::work is called by 1 function unchanged:\n b.cpp:1-9 space::far @4\n also by code of others: std::sort\n\
         a.cpp:10-12 space::near is called by code of others: std::sort\n\
         T::size is used by 1 function unchanged:\n b.cpp:1-9 space::far @7\n\
         not seen: changed, and no compiler has told of them: run.lua\n"
    );
}

#[test]
fn each_language_in_its_own_words() {
    let tree = Tree::new(&[("a.go", ""), ("b.go", "// get\nget()\n"), ("c.cs", "get()\n"), ("d.lua", "")]);
    let told = tree.state("a.go")
        + "F\tgo|x/deep.Box.get\ta.go\t1\t2\td\tdeep.Box.get\tfunc()\nI\tgo|x/deep.Box.get\tio.Reader.Read\n"
        + "F\tgo|x/deep.use\ta.go\t4\t9\td\tdeep.use\tfunc()\n"
        + "E\tgo|x/deep.use\tgo|x/deep.Box.get\tnames\ta.go\t5\t-\n"
        + "P\tgo|x/deep.use\ta.go\t6\tio.Reader.Read\nP\tgo|x/deep.use\ta.go\t7\tio.Writer.Write\n"
        + "Z\tgo.mod\twhole\n"
        + &tree.state("d.lua")
        + "F\tlua|d.lua|M:run\td.lua\t1\t3\td\tM:run\tfunction M:run()\n"
        + "U\tlua|d.lua|M:run\td.lua\t2\trun\nU\tlua|d.lua|M:run\td.lua\t2\tsub\n"
        + "Z\td.lua\twhole\n";
    let graph = tree.take(&told);
    let get = asked(&graph, "Box.get");
    assert!(get.contains("a.go:4-9 deep.use @5 (names it without a call)\n"), "{get}");
    assert!(get.contains(" may be called through a pointer of its type at a.go:6\n"), "{get}");
    assert!(get.contains(" code of others may call it as io.Reader.Read\n"), "{get}");
    assert!(get.contains("not seen: get also stands in files that are not indexed: b.go:2\n"), "{get}");
    let user = asked(&graph, "use");
    assert!(user.contains("line 6 calls through io.Reader.Read; it can hold a.go:1-2 Box.get\n"), "{user}");
    assert!(!user.contains("Writer"), "nothing of ours fits it: {user}");
    let run = asked(&graph, "M:run");
    assert!(run.contains("line 2 calls run, on a value that is only known when it runs\n"), "{run}");
    assert!(run.contains("not settled: something is called that is named run at d.lua:2\n"), "{run}");
    assert!(!run.contains("calls sub"), "no function here is called so: {run}");
}

#[test]
fn python_says_what_only_a_run_decides() {
    let tree =
        Tree::new(&[("a.py", ""), ("run.sh", "python - <<X\nimport a\na.work()\nX\n"), ("b.sh", "work\n")]);
    let told = tree.state("a.py")
        + "F\tpy|a.py|work\ta.py\t1\t2\td\ta.work\tdef work()\nI\tpy|a.py|work\ta value\n"
        + "F\tpy|a.py|Box.__len__\ta.py\t4\t5\td\ta.Box.__len__\tdef __len__(self)\nI\tpy|a.py|Box.__len__\t__len__\n"
        + "F\tpy|a.py|use\ta.py\t7\t9\td\ta.use\tdef use(what)\nP\tpy|a.py|use\ta.py\t8\ta value\n"
        + "Z\ta.py\twhole\n";
    let graph = tree.take(&told);
    let work = asked(&graph, "a.work");
    assert!(
        work.contains(" it is also taken as a value, and may be the one that is called at a.py:8\n"),
        "{work}"
    );
    assert!(
        work.contains("not seen: work also stands in scripts of the shell with Python in them: run.sh:3\n"),
        "{work}"
    );
    let user = asked(&graph, "a.use");
    assert!(
        user.contains("not settled: line 8 calls through a value; it can hold a.py:1-2 a.work\n"),
        "{user}"
    );
    assert!(asked(&graph, "Box.__len__").contains(" Python or code of others may call it as __len__\n"));
}

#[test]
fn a_command_is_called_by_its_whole_name() {
    let tree = Tree::new(&[
        ("a.sh", "python a.py\nlog::info\n"),
        ("b.ps1", ""),
        ("c.bat", ""),
        ("d.sh", "log::info\n"),
    ]);
    let line = |id: &str, file: &str, name: &str| format!("F\t{id}\t{file}\t1\t2\td\t{name}\t{name}\n");
    let told = tree.state("a.sh")
        + &line("sh|1", "a.sh", "log::info")
        + &line("sh|2", "a.sh", "info")
        + "U\toutside:a.sh\ta.sh\t9\tlog::info\nU\tsh|2\ta.sh\t2\tlog::info\nU\tsh|2\ta.sh\t2\t$cmd\nZ\ta.sh\twhole\n"
        + &tree.state("b.ps1")
        + &line("ps|1", "b.ps1", "Get-Box")
        + &line("ps|2", "b.ps1", "Box.Size")
        + "U\toutside:b.ps1\tb.ps1\t7\tget-box\nU\toutside:b.ps1\tb.ps1\t8\tSize\nZ\tb.ps1\twhole\n"
        + &tree.state("c.bat")
        + &line("bat|1", "c.bat", ":one")
        + &line("bat|2", "c.bat", ":two")
        + "E\tbat|1\tbat|2\tnames\tc.bat\t2\t-\nZ\tc.bat\twhole\n";
    let graph = tree.take(&told);
    let changed =
        graph.untouched("--- a/a.sh\n+++ b/a.sh\n@@ -1 +1 @@\n-x\n+python a.py\n", &Both::default());
    assert!(
        !changed.contains("not seen"),
        "that it has Python in it does not mean that it is not read: {changed}"
    );
    let log = asked(&graph, "log::info");
    assert!(log.contains("not settled: something is called that is named log::info at a.sh:2,9\n"), "{log}");
    assert!(log.contains("not seen: log::info also stands in files that are not indexed: d.sh:1\n"), "{log}");
    let info = graph.answer(graph.named("info").into_iter().find(|id| graph.short(*id) == "info").unwrap());
    assert!(!info.contains("is named info"), "another function: {info}");
    assert!(
        info.contains(
            " not settled: line 2 calls log::info, and which one that is shows only when it runs\n"
        ),
        "{info}"
    );
    assert!(!info.contains("$cmd"), "nothing that was asked for: {info}");
    assert!(asked(&graph, "Get-Box").contains("is named Get-Box at b.ps1:7\n"), "capitals do not count");
    assert!(asked(&graph, "Box.Size").contains("is named Size at b.ps1:8\n"));
    assert!(asked(&graph, ":two").contains(" c.bat:1-2 :one @2 (goes there and does not come back)\n"));
}

#[test]
fn a_function_no_reader_has_understood_says_so() {
    let tree = Tree::new(&[("a.go", "a\nb\nc\nd\n"), ("b.go", "b\n"), ("c.go", "c\n")]);
    let told = tree.state("a.go")
        + "S\ta.go\t3\t4\nZ\tgo.mod\twhole\n"
        + &tree.state("b.go")
        + "Z\tb/go.mod\terrors\n";
    let graph = tree.take(&told);
    let why = |file: &str, first, last| graph.why_unknown(&tree.root().join(file), first, last);
    assert_eq!(why("a.go", 1, 2), None);
    assert_eq!(
        why("a.go", 4, 4),
        Some("callers and callees can't be indexed: this build leaves these lines out")
    );
    let failed =
        "indexing callers and callees failed: the compiler found errors here and did not come to an end";
    assert_eq!(why("b.go", 1, 1), Some(failed));
    let outside = "callers and callees can't be indexed: nothing in this build compiles this file";
    assert_eq!(why("c.go", 1, 1), Some(outside));
}

#[test]
fn all_callers_are_named_and_those_of_one_file_stand_together() {
    let tree = Tree::new(&[("a.cpp", "")]);
    let mut told = function("work", "a.cpp", 1, 5, "d");
    for i in 0..15 {
        told += &(function(&format!("f{i:02}"), "src/deep/b.cpp", 10 * i + 1, 10 * i + 9, "d")
            + &edge(&format!("f{i:02}"), "work", "call", "src/deep/b.cpp", 10 * i + 5));
    }
    told += &(function("check", "tests/c.cpp", 1, 9, "d") + &edge("check", "work", "call", "tests/c.cpp", 3));
    let graph = tree.take(&(told + "Z\ta.cpp\twhole\n"));
    let named: Vec<String> =
        (0..15).map(|i| format!("{}-{} space::f{i:02} @{}", 10 * i + 1, 10 * i + 9, 10 * i + 5)).collect();
    let named = format!("src/deep/b.cpp:{}", named.join(", "));
    let answer = asked(&graph, "work");
    let all = format!("called by 16, 1 in tests:\n {named}\n tests/c.cpp:1-9 space::check @3\n");
    assert!(answer.starts_with(&all), "{answer}");
    let short = graph.callers_in_short(graph.named("work")[0]).unwrap();
    assert_eq!(short, format!("called by 16: {named}; tests/c.cpp:1-9 space::check @3"));
}

/// A reader can name a piece it has told before by its hash alone.
#[test]
fn a_piece_that_is_told_once_counts_for_all_units_that_name_it() {
    let tree = Tree::new(&[HEADER, ("a.cpp", "a"), ("b.cpp", "b")]);
    let header = function("base", "a.h", 1, 1, "-");
    let twice = function("twice", "a.h", 2, 4, "d") + &edge("twice", "base", "call", "a.h", 3);
    let own = |name: &str| {
        let file = format!("{name}.cpp");
        format!("=\t0{name}\n") + &function(name, &file, 1, 1, "d") + &edge(name, "twice", "call", &file, 1)
    };
    let unit = |name: &str, header: &str| {
        let file = format!("{name}.cpp");
        tree.state("a.h") + &tree.state(&file) + header + &own(name) + &format!("Z\t{file}\twhole\n")
    };
    let told = unit("a", &format!("=\t01\n{header}=\t02\n{twice}")) + &unit("b", "=\t01\n=\t02\n");
    let graph = tree.take(&told);
    assert!(
        asked(&graph, "twice").starts_with("called by 2:\n a.cpp:1-1 space::a @1\n b.cpp:1-1 space::b @1\n")
    );
    assert!(asked(&graph, "base").starts_with("called by 1:\n a.h:2-4 space::twice @3\n"));
    // Without the first unit the second still holds them.
    Store::open(&tree.store()).unwrap().forget("a.cpp").unwrap();
    let graph = tree.take(&unit("b", "=\t01\n=\t02\n"));
    assert!(asked(&graph, "base").starts_with("called by 1:\n a.h:2-4 space::twice @3\n"));
    assert!(asked(&graph, "twice").starts_with("called by 1:\n b.cpp:1-1 space::b @1\n"));
}
