//! The tool that looks at a change, on a small repository whose facts a store already holds.

use forma::calls::TREES;
use forma::facts::{
    Base, Language, Reader, Trees,
    store::{Store, state},
};
use forma::tools::{call, tools};
use serde_json::json;
use std::process::Command;
use std::sync::atomic::AtomicBool;

#[test]
fn a_change_names_the_caller_it_did_not_touch() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("tree");
    std::fs::create_dir(&root).unwrap();
    let git = |words: &[&str]| {
        let mut run = Command::new("git");
        run.arg("-C").arg(&root).args(["-c", "user.name=a", "-c", "user.email=a@example.org"]).args(words);
        assert!(run.output().unwrap().status.success(), "git {words:?}");
    };
    let sources = [
        ("a.cpp", "int work() {\n    return 1;\n}\n"),
        ("b.cpp", "int work();\nint far() { return work(); }\n"),
    ];
    for (name, text) in sources {
        std::fs::write(root.join(name), text).unwrap();
    }
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);

    let edited = "int work() {\n    return 2;\n}\n";
    let told = format!(
        "H\ta.cpp\t{}\nF\tcpp|work\ta.cpp\t1\t3\td\twork\tint ()\nZ\ta.cpp\twhole\n\
         H\tb.cpp\t{}\nF\tcpp|far\tb.cpp\t2\t2\td\tfar\tint ()\nE\tcpp|far\tcpp|work\tcall\tb.cpp\t2\t-\nZ\tb.cpp\twhole\n",
        state(edited),
        state(sources[1].1),
    );
    let stores = folder.path().join("stores");
    std::fs::create_dir(&stores).unwrap();
    Store::open(&stores.join("base.db")).unwrap().take(told.as_bytes()).unwrap();
    std::fs::write(stores.join("compile_commands.json"), "[]").unwrap();
    let base = Base {
        root: root.clone(),
        folder: stores.clone(),
        readers: vec![Reader {
            language: Language::Cpp,
            program: "none".into(),
            database: Some(stores),
            arguments: Vec::new(),
            environment: Vec::new(),
        }],
        names: None,
        at_once: 1,
        folders: Vec::new(),
    };
    assert!(!tools().iter().any(|tool| tool.name == "check_change"), "without facts there is no such tool");
    assert!(TREES.set(Trees::new(base).unwrap()).is_ok());

    let ask = |args: serde_json::Value| {
        call("check_change", args.as_object().unwrap(), &AtomicBool::new(false))
            .map_err(|error| format!("{error:#}"))
    };
    // The facts are of the edited file, so before the edit it is one that has changed; the reader that would read it is not there.
    let before = ask(json!({ "path": root })).unwrap();
    assert!(before.starts_with("changed: 0 functions, types and fields; 0 of them"), "{before}");
    assert!(before.contains("\nnot read as it is now: a.cpp: starting none: "), "{before}");
    std::fs::write(root.join("a.cpp"), edited).unwrap();
    assert_eq!(
        ask(json!({ "path": root.join("a.cpp") })).unwrap(),
        "changed: 1 functions, types and fields; 1 of them are used where nothing is changed\n\
         work is called by 1 function unchanged:\n b.cpp:2 far\n"
    );
    assert!(ask(json!({ "path": root, "since": "no-such-commit" })).unwrap_err().starts_with("git: "));
    assert!(ask(json!({ "path": root, "since": "--output=x" })).unwrap_err().contains("is no commit"));
    assert!(ask(json!({ "path": folder.path() })).unwrap_err().contains("in no tree"));
    assert!(tools().iter().any(|tool| tool.name == "check_change"));
}
