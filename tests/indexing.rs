//! What an answer says while the facts on a tree are being loaded, and when they cannot be.

use forma::calls::{Connections, TREES, calls, tied};
use forma::facts::{
    Base, Language, Places, Projects, Reader, Trees, Written,
    store::{Store, state},
};
use forma::tools::call;
use rusqlite::Connection;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const TEXT: &str = "int work() {\n    return 1;\n}\n";

/// A tree with one source, which its store knows as it is, and a reader that goes by the commands of this build.
fn tree(folder: &Path, name: &str, build: &str) -> (PathBuf, PathBuf, Trees) {
    let root = folder.join(name);
    let stores = folder.join(format!("{name}-stores"));
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir(&stores).unwrap();
    let file = root.join("a.cpp");
    std::fs::write(&file, TEXT).unwrap();
    std::fs::write(root.join("b.cpp"), "// work\nint x = work();\n").unwrap();
    let store = stores.join("base.db");
    let told =
        format!("H\ta.cpp\t{}\nF\tcpp|work\ta.cpp\t1\t3\td\twork\tint ()\nZ\ta.cpp\twhole\n", state(TEXT));
    Store::open(&store).unwrap().take(told.as_bytes()).unwrap();
    let readers = vec![Reader {
        language: Language::Cpp,
        program: "none".into(),
        database: Some(folder.join(build)),
        arguments: Vec::new(),
        environment: Vec::new(),
    }];
    let (places, folders) = (Places::new(1), Vec::new());
    let trees = Trees::new(Base { root, folder: stores, readers, names: None, places, folders }).unwrap();
    (file, store, trees)
}

/// What is said in short of `work`, that ends with this line.
fn callers(file: &Path, last: usize) -> (String, Vec<Option<String>>) {
    let work = Written {
        file: file.to_path_buf(),
        first: 1,
        last,
        name: "work".into(),
        is_function: true,
        is_in_type: false,
    };
    Connections::new(vec![work], Instant::now()).callers()
}

/// All that is said of its function: in full, in short, and of what is known by a name.
fn told(file: &Path) -> [String; 3] {
    let (behind, short) = callers(file, 3);
    [
        calls(file, 1, 3, Instant::now()).unwrap_or_default(),
        behind + short[0].as_deref().unwrap_or_default(),
        tied(file, &[1], Instant::now()).unwrap_or_default(),
    ]
}

/// Where the name stands is told also when nothing else is known.
const NAMES: &str = "name also at, by the text alone: called at b.cpp:2\n";

fn said(how: &str) -> [String; 3] {
    let said = [("callers and callees", NAMES), ("callers", NAMES), ("uses by name", "")];
    said.map(|(what, names)| format!("indexing {what} {how}\n{names}"))
}

#[test]
fn loading_is_told_from_what_failed() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("build")).unwrap();
    std::fs::write(folder.path().join("build/compile_commands.json"), "[]").unwrap();
    let (good, good_store, good_trees) = tree(folder.path(), "good", "build");
    let (bad, bad_store, bad_trees) = tree(folder.path(), "bad", "no-build");
    let broken = "the project in lost.json could not be opened: it has no built".to_string();
    let open = vec![good_trees, bad_trees].into();
    assert!(TREES.set(Projects { open, broken: vec![broken.clone()], ..Projects::default() }).is_ok());
    // Whoever loads a tree from a store without tables waits while another makes them.
    let hold = |store: &Path| {
        let conn = Connection::open(store).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        conn.execute_batch("PRAGMA user_version = 0; BEGIN IMMEDIATE").unwrap();
        (conn, format!("PRAGMA user_version = {version}; COMMIT"))
    };
    let let_go = |(conn, ends): (Connection, String)| conn.execute_batch(&ends).unwrap();

    let held = hold(&good_store);
    assert_eq!(told(&good), said("has not completed"));
    let args = json!({ "pattern": "return", "path": good });
    let answer = call("grep", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap();
    assert!(answer.contains("\nindexing callers has not completed\n"), "{answer}");
    let args = json!({ "path": good });
    let answer = call("check_change", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap();
    assert_eq!(answer, "indexing has not completed\n");
    let_go(held);
    let end = Instant::now() + Duration::from_secs(20);
    let known = format!("called by nothing a compiler has read\n{NAMES}");
    while told(&good)[0] != known {
        assert!(Instant::now() < end, "{:?}", told(&good));
        std::thread::sleep(Duration::from_millis(20));
    }

    let why = TREES.get().unwrap().of(&bad).err().map(|error| format!("{error:#}")).unwrap();
    assert!(why.starts_with("reading ") && why.contains("compile_commands.json"), "{why}");
    let failed = said(&format!("failed: {why}"));
    assert_eq!(told(&bad), failed);
    let args = json!({ "path": bad });
    let error = call("check_change", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap_err();
    assert_eq!(error.to_string(), format!("indexing failed: {why}"));

    // It is tried again when what it depends on has changed. While that goes on, the last try is what is known.
    let held = hold(&bad_store);
    let build = folder.path().join("no-build");
    std::fs::create_dir(&build).unwrap();
    std::fs::write(build.join("compile_commands.json"), "[]").unwrap();
    assert_eq!(told(&bad), failed);
    let_go(held);
    let end = Instant::now() + Duration::from_secs(20);
    while told(&bad)[0] != known {
        assert!(Instant::now() < end, "{:?}", told(&bad));
        std::thread::sleep(Duration::from_millis(20));
    }

    let elsewhere = folder.path().join("b.cpp");
    std::fs::write(&elsewhere, TEXT).unwrap();
    let all = format!("indexing callers and callees failed: {broken}\n");
    let short = format!("indexing callers failed: {broken}\n");
    assert_eq!(told(&elsewhere), [all, short, String::new()]);

    // A tree that nobody keeps facts of, and in which nobody will.
    let alone = folder.path().join("alone");
    std::fs::create_dir_all(alone.join(".git")).unwrap();
    std::fs::write(alone.join("a.kt"), "fun work() = 1\n").unwrap();
    let (behind, short) = callers(&alone.join("a.kt"), 1);
    assert_eq!(behind, format!("indexing callers failed: {broken}\n"));
    assert_eq!(short[0].as_deref(), Some("its name stands nowhere else in code\n"));
}
