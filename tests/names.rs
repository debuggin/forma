//! What a reading of names adds to the answers, how it is renewed, and that nobody waits for it. A copy of this program
//! plays the reader: it tells what stands in the file beside it.

use forma::calls::TREES;
use forma::facts::{
    Base, Language, Places, Projects, Reader, Trees,
    store::{Store, state},
};
use forma::tools::call;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const HOST: &str = "int ring() {\n    return 1;\n}\nint hum() {\n    return 2;\n}\nvoid start() {\n    \
                    set(\"ring\", ring);\n    exec(\"UPDATE bells SET rung = 1\");\n}\n";
const SQL: &str = "CREATE TABLE bells (\n    rung INTEGER\n);\n";
const DAY: &str = "bell.ring()\nlocal other = ...\nother.ring()\n";
const NIGHT: &str = "exec('SELECT rung FROM bells')\n";

fn main() {
    let words: Vec<String> = std::env::args().collect();
    if let Some(at) = words.iter().position(|word| word == "--out") {
        let own = std::env::current_exe().unwrap();
        let mut runs =
            std::fs::File::options().create(true).append(true).open(own.with_file_name("runs")).unwrap();
        writeln!(runs, "run").unwrap();
        while own.with_file_name("slow").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        if own.with_file_name("broken").exists() {
            eprintln!("names.json is broken");
            std::process::exit(3);
        }
        std::fs::copy(own.with_extension("told"), &words[at + 1]).unwrap();
        return;
    }
    let tree = Tree::new();
    tree.tells(&tree.root, HOST, "ring");
    assert!(TREES.set(Projects { open: vec![tree.trees()].into(), ..Projects::default() }).is_ok());
    // It is in memory as long as somebody has it.
    let kept = TREES.get().unwrap().of(&tree.root).unwrap();
    assert!(kept.is_some());
    nobody_waits_for_the_first_reading(&tree);
    a_function_is_told_with_who_uses_it_by_name(&tree);
    a_function_is_told_with_what_it_uses_by_name(&tree);
    a_table_is_told_with_its_users(&tree);
    a_change_names_who_depends_on_it_by_name(&tree);
    another_tree_begins_with_the_reading_of_the_first(&tree);
    a_reading_that_failed_is_told_and_not_tried_again(&tree);
    println!("test result: ok. 7 passed; 0 failed; 0 ignored");
}

struct Tree {
    folder: tempfile::TempDir,
    root: PathBuf,
}

impl Tree {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap().join("tree");
        let text = root.to_string_lossy().replace(r"\\?\", "");
        let root = PathBuf::from(text);
        std::fs::create_dir(&root).unwrap();
        for (name, text) in [("host.cpp", HOST), ("bells.sql", SQL), ("day.lua", DAY), ("night.lua", NIGHT)] {
            std::fs::write(root.join(name), text).unwrap();
        }
        std::fs::write(root.join("names.json"), "{}\n").unwrap();
        let tree = Self { folder, root };
        tree.git(&["init", "-q"]);
        tree.git(&["add", "-A"]);
        tree.git(&["commit", "-q", "-m", "first"]);
        std::fs::create_dir(tree.folder.path().join("readers")).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), tree.program()).unwrap();
        tree
    }

    fn git(&self, words: &[&str]) {
        let mut run = Command::new("git");
        run.arg("-C")
            .arg(&self.root)
            .args(["-c", "core.autocrlf=false", "-c", "user.name=a", "-c", "user.email=a@example.org"])
            .args(words);
        assert!(run.output().unwrap().status.success(), "git {words:?}");
    }

    fn program(&self) -> PathBuf {
        self.folder.path().join(format!("readers/played{}", std::env::consts::EXE_SUFFIX))
    }

    /// What the reader tells from now on, of a tree whose host has this text and offers this name.
    fn tells(&self, root: &Path, host: &str, name: &str) {
        let told = |file: &str, text: &str| format!("H\t{file}\t{}\n", state(text));
        let read = |file: &str| told(file, &std::fs::read_to_string(root.join(file)).unwrap());
        let mut told = told("host.cpp", host) + &read("bells.sql") + &read("names.json");
        told += &(read("day.lua") + &read("night.lua"));
        told += &format!("G\tlua\tbell.{name}\toffers\tat:host.cpp:1\thost.cpp\t8\n");
        told += &match name {
            "ring" => "G\tlua\tbell.ring\tuses\tat:day.lua:1\tday.lua\t1\n".to_string(),
            _ => "U\tat:day.lua:1\tday.lua\t1\tlua absent bell.ring\n".to_string(),
        };
        told += "G\tc\thum\tuses\tat:night.lua:1\tnight.lua\t1\tlib\n";
        told += "U\tat:day.lua:3\tday.lua\t3\tlua ring\n";
        told += "G\tsql\tbells\toffers\tat:bells.sql:1\tbells.sql\t1\n";
        told += "G\tsql\tbells.rung\toffers\tat:bells.sql:2\tbells.sql\t2\n";
        for name in ["bells", "bells.rung"] {
            told += &format!("G\tsql\t{name}\tuses\tat:host.cpp:9\thost.cpp\t9\twrites\n");
            told += &format!("G\tsql\t{name}\tuses\tat:night.lua:1\tnight.lua\t1\treads\n");
        }
        std::fs::write(self.program().with_extension("told"), told + "Z\tnames.json\twhole\n").unwrap();
    }

    fn trees(&self) -> Trees {
        let stores = self.folder.path().join("stores");
        std::fs::create_dir(&stores).unwrap();
        let mut told = format!("H\thost.cpp\t{}\n", state(HOST));
        for (name, first, last, flags) in [("ring", 1, 3, "d"), ("hum", 4, 6, "dc"), ("start", 7, 10, "d")] {
            told += &format!("F\tcpp|{name}\thost.cpp\t{first}\t{last}\t{flags}\t{name}\tint ()\n");
        }
        Store::open(&stores.join("base.db"))
            .unwrap()
            .take((told + "Z\thost.cpp\twhole\n").as_bytes())
            .unwrap();
        let reader = |language: Language, program: PathBuf| Reader {
            language,
            program,
            database: None,
            arguments: Vec::new(),
            environment: Vec::new(),
        };
        let names = Some((reader(Language::Names, self.program()), "names.json".to_string()));
        Trees::new(Base {
            root: self.root.clone(),
            folder: stores,
            readers: Vec::new(),
            names,
            places: Places::new(1),
            folders: Vec::new(),
        })
        .unwrap()
    }

    fn ask(&self, tool: &str, args: serde_json::Value) -> String {
        call(tool, args.as_object().unwrap(), &AtomicBool::new(false)).unwrap()
    }

    fn grep(&self, pattern: &str, file: &str) -> String {
        self.ask("grep", json!({ "pattern": pattern, "path": self.root.join(file) }))
    }

    /// Asks until the reading behind it has come in.
    fn until(&self, ask: impl Fn() -> String, fits: impl Fn(&str) -> bool) -> String {
        let start = Instant::now();
        loop {
            let answer = ask();
            if fits(&answer) {
                return answer;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{answer}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.folder.path().join("readers/runs")).unwrap().lines().count()
    }

    fn slow(&self, is_slow: bool) {
        let file = self.folder.path().join("readers/slow");
        if is_slow { std::fs::write(file, "").unwrap() } else { std::fs::remove_file(file).unwrap() }
    }
}

fn nobody_waits_for_the_first_reading(tree: &Tree) {
    tree.slow(true);
    let start = Instant::now();
    let answer = tree.grep("int ring", "host.cpp");
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(answer.contains("\nindexing uses by name in host.cpp has not completed\n"), "{answer}");
    tree.slow(false);
    tree.until(|| tree.grep("int ring", "host.cpp"), |answer| answer.contains("by name, Lua"));
}

fn a_function_is_told_with_who_uses_it_by_name(tree: &Tree) {
    let answer = tree.grep("int ring", "host.cpp");
    let told = "by name, Lua bell.ring: used in 1 file:\n day.lua:1\n \
                not settled: ring on a value nobody knows, at day.lua:3\n";
    assert!(answer.ends_with(told), "{answer}");
    let answer = tree.grep("int hum", "host.cpp");
    assert!(answer.ends_with("by name, C hum: used in 1 file:\n night.lua:1\n"), "an export: {answer}");
    assert!(!tree.grep("bell.ring", "day.lua").contains("by name, "), "nobody knows its caller by name");
}

fn a_function_is_told_with_what_it_uses_by_name(tree: &Tree) {
    let answer = tree.grep("void start", "host.cpp");
    let told = "uses by name:\n SQL bells (rung), written; made at bells.sql:1; also read at night.lua:1\n";
    assert!(answer.ends_with(told), "{answer}");
}

fn a_table_is_told_with_its_users(tree: &Tree) {
    let answer = tree.grep("CREATE TABLE", "bells.sql");
    let told = "by name, SQL bells: used in 2 files:\n host.cpp:7-10 start @9\n night.lua:1\n";
    assert!(answer.ends_with(told), "{answer}");
}

fn a_change_names_who_depends_on_it_by_name(tree: &Tree) {
    let check = || tree.ask("check_change", json!({ "path": tree.root }));
    let edit = |from: &str, to: &str| {
        let host = HOST.replace(from, to);
        assert_ne!(host, HOST);
        std::fs::write(tree.root.join("host.cpp"), &host).unwrap();
        host
    };
    // The reading is still that of before the edit, and nobody waits for the next.
    tree.slow(true);
    edit("return 1", "return 3");
    let answer = check();
    assert!(answer.contains("Lua bell.ring is used by name in 1 file unchanged:\n day.lua:1\n"), "{answer}");
    assert!(!answer.contains("SQL"), "{answer}");
    edit("SET rung = 1", "SET rung = 2");
    let answer = check();
    let told = "SQL bells.rung is used by name in 2 files unchanged:\n bells.sql:2\n night.lua:1\n";
    assert!(answer.contains(told) && !answer.contains("Lua"), "{answer}");
    edit("return 2", "return 5");
    assert!(check().contains("C hum is used by name in 1 file unchanged:\n night.lua:1\n"));
    // What was taken away is told by the reading that comes after it.
    tree.tells(&tree.root, &edit("\"ring\"", "\"chime\""), "chime");
    tree.slow(false);
    let gone = "Lua bell.ring is used and nothing offers it any more: day.lua:1\n";
    tree.until(check, |answer| answer.contains(gone));
}

fn another_tree_begins_with_the_reading_of_the_first(tree: &Tree) {
    std::fs::write(tree.root.join("host.cpp"), HOST).unwrap();
    tree.tells(&tree.root, HOST, "ring");
    let ask = |root: &Path| tree.ask("grep", json!({ "pattern": "int ring", "path": root.join("host.cpp") }));
    tree.until(|| ask(&tree.root), |answer| answer.contains("by name, Lua bell.ring: used in 1 file"));
    let other = tree.root.with_file_name("other");
    tree.git(&["worktree", "add", "-q", "--detach", other.to_str().unwrap()]);
    let runs = tree.runs();
    let answer = tree.until(|| ask(&other), |answer| !answer.contains("has not completed"));
    assert!(answer.contains("by name, Lua bell.ring: used in 1 file:\n day.lua:1\n"), "{answer}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(tree.runs(), runs, "nothing is other there, so nothing is read");
}

fn a_reading_that_failed_is_told_and_not_tried_again(tree: &Tree) {
    std::fs::write(tree.folder.path().join("readers/broken"), "").unwrap();
    std::fs::write(tree.root.join("host.cpp"), HOST.replace("return 1", "return 4")).unwrap();
    let ask = || tree.grep("int ring", "host.cpp");
    let said = "\nindexing uses by name in host.cpp failed: names.json is broken\n";
    tree.until(ask, |answer| answer.contains(said));
    let runs = tree.runs();
    ask();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(tree.runs(), runs, "it is not tried again on the same files");
    // On others it is, and until that has ended nothing has failed.
    tree.slow(true);
    std::fs::write(tree.root.join("host.cpp"), HOST.replace("return 1", "return 5")).unwrap();
    let answer = ask();
    assert!(answer.contains("\nindexing uses by name in host.cpp has not completed\n"), "{answer}");
    tree.slow(false);
    tree.until(ask, |answer| answer.contains(said));
}
