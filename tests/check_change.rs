//! The tool that looks at a change, on a small repository whose facts a store already holds.

use forma::calls::TREES;
use forma::facts::{
    Base, Language, Places, Projects, Reader, Trees,
    store::{Store, state},
};
use forma::tools::{call, tools};
use serde_json::json;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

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
    // Folders with scripts, named in the settings: one that git keeps, and one that it leaves out.
    let script = "function one()\nend\nfunction two()\n  one()\nend\n";
    for folder in ["tools", "own"] {
        std::fs::create_dir_all(root.join(folder).join("deep")).unwrap();
        std::fs::write(root.join(folder).join("deep/s.lua"), script).unwrap();
    }
    std::fs::write(root.join(".gitignore"), "own/\n").unwrap();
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
    let far = folder.path().join("far");
    std::fs::create_dir_all(far.join("deep")).unwrap();
    let folders = vec![root.join("tools"), root.join("own"), far];
    let changed = script.replace("one()\nend\nfunction", "one() -- now\nend\nfunction");
    for folder in &folders {
        let real = folder.canonicalize().unwrap().to_string_lossy().replace(r"\\?\", "");
        let own = stores.join(real.replace(|c: char| !c.is_alphanumeric(), "_"));
        std::fs::create_dir(&own).unwrap();
        let told = format!(
            "H\tdeep/s.lua\t{}\nF\tlua|one\tdeep/s.lua\t1\t2\td\tone\tfunction\nF\tlua|two\tdeep/s.lua\t3\t5\td\ttwo\t\
             function\nE\tlua|two\tlua|one\tcall\tdeep/s.lua\t4\t-\nZ\tdeep/s.lua\twhole\n",
            state(&changed)
        );
        Store::open(&own.join("base.db")).unwrap().take(told.as_bytes()).unwrap();
    }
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
        places: Places::new(1),
        folders: folders.clone(),
    };
    assert!(!tools().iter().any(|tool| tool.name == "check_change"), "without facts there is no such tool");
    assert!(
        TREES.set(Projects { open: vec![Trees::new(base).unwrap()].into(), ..Projects::default() }).is_ok()
    );

    // No question waits while what is known of a tree is loaded.
    let ask = |args: serde_json::Value| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let told = call("check_change", args.as_object().unwrap(), &AtomicBool::new(false));
            let told = told.map_err(|error| format!("{error:#}"));
            if told != Ok("indexing has not completed\n".to_string()) || Instant::now() > end {
                return told;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // The facts are of the edited file, so before the edit it is one that has changed; the reader that would read it is not there.
    let mut before = ask(json!({ "path": root })).unwrap();
    for _ in 0..100 {
        if before.starts_with("indexing a.cpp failed") {
            break;
        }
        assert!(before.starts_with("indexing has not completed: 1 source left"), "{before}");
        std::thread::sleep(std::time::Duration::from_millis(50));
        before = ask(json!({ "path": root })).unwrap();
    }
    assert!(before.starts_with("indexing a.cpp failed: starting none: "), "{before}");
    assert!(before.contains("\nwithout that, changed: 0 functions, types and fields; 0 of them"), "{before}");
    std::fs::write(root.join("a.cpp"), edited).unwrap();
    assert_eq!(
        ask(json!({ "path": root.join("a.cpp") })).unwrap(),
        "changed: 1 functions, types and fields; 1 of them are used where nothing is changed\n\
         a.cpp:1-3 work is called by 1 function unchanged:\n b.cpp:2-2 far @2\n"
    );
    assert!(ask(json!({ "path": root, "since": "no-such-commit" })).unwrap_err().starts_with("git: "));
    assert!(ask(json!({ "path": root, "since": "--output=x" })).unwrap_err().contains("is no commit"));
    assert!(ask(json!({ "path": folder.path() })).unwrap_err().contains("in no tree"));
    assert!(tools().iter().any(|tool| tool.name == "check_change"));

    // A hit limit leaves room for both definitions and the facts in both directions.
    let search = |more: serde_json::Value| {
        let mut args = json!({ "pattern": "return", "path": root });
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        call("grep", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap()
    };
    let told = search(json!({ "head_limit": 9 }));
    assert!(
        told.contains("called by 1:\n b.cpp:2-2 far @2\n") && told.contains("calls 1:\n a.cpp:1-3 work\n"),
        "{told}"
    );
    assert!(told.contains("\nb.cpp\n in far 2-2\n2:"), "{told}");
    let read = json!({"path":root, "commands":["sed -n 2p a.cpp; tail -1 b.cpp"]});
    let selected = call("searches", read.as_object().unwrap(), &AtomicBool::new(false)).unwrap();
    assert!(
        selected.contains("called by 1:\n b.cpp:2-2 far @2\n")
            && selected.contains("calls 1:\n a.cpp:1-3 work\n"),
        "{selected}"
    );
    assert!(!selected.contains("1:int work()") && selected.contains("2:    return 2;"), "{selected}");
    let whole = search(json!({}));
    assert!(
        whole.contains(" in work 1-3\n1-int work() {\n")
            && whole.contains("called by 1:\n b.cpp:2-2 far @2\n"),
        "{whole}"
    );

    // In a named folder the paths go from there, for git as for the facts.
    for folder in &folders {
        std::fs::write(folder.join("deep/s.lua"), &changed).unwrap();
    }
    let says = "changed: 1 functions, types and fields; 1 of them are used where nothing is changed\n\
                deep/s.lua:1-2 one is called by 1 function unchanged:\n deep/s.lua:3-5 two @4\n";
    assert_eq!(ask(json!({ "path": folders[0] })).unwrap(), says);
    // Of what it leaves out git knows no change, so there is no answer.
    let left_out = ask(json!({ "path": folders[1] })).unwrap_err();
    assert!(
        left_out.contains("own is left out by git, which keeps nothing to compare it with"),
        "{left_out}"
    );
    let nowhere = ask(json!({ "path": folders[2] })).unwrap_err();
    assert!(nowhere.starts_with("git: warning: Not a git repository"), "{nowhere}");
    // However a person likes their diffs.
    for (key, value) in
        [("diff.noprefix", "true"), ("diff.mnemonicPrefix", "true"), ("diff.relative", "true")]
    {
        git(&["config", key, value]);
        assert_eq!(ask(json!({ "path": folders[0] })).unwrap(), says, "{key}");
        git(&["config", "--unset", key]);
    }
}
