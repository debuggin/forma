//! What an answer says of files as they are now: gone, held by another program, or named in another case.

use forma::facts::{
    Facts, Language, Places, Reader, Readers,
    store::{Store, state},
};
use std::fs::{create_dir_all, remove_file, write};
use std::path::{Path, PathBuf};

const KEPT: &str = "function kept()\nend\n";
const USER: &str = "function user()\n  kept()\nend\n";

/// Two trees, of which the first was built, with the facts of the first. The reader is not there: what is asked for is told
/// from the facts, and what has changed is named.
struct Trees {
    folder: tempfile::TempDir,
}

impl Trees {
    fn new(told: &str) -> Self {
        let trees = Self { folder: tempfile::tempdir().unwrap() };
        for tree in ["built", "tree"] {
            trees.put(tree, ".gitignore", "made/\n");
            trees.put(tree, "kept.lua", KEPT);
            create_dir_all(trees.root(tree).join(".git")).unwrap();
        }
        let told = format!("{}{told}", unit("kept", KEPT, ""));
        Store::open(&trees.folder.path().join("facts.db")).unwrap().take(told.as_bytes()).unwrap();
        trees
    }

    fn root(&self, tree: &str) -> PathBuf {
        self.folder.path().join(tree)
    }

    fn put(&self, tree: &str, file: &str, text: &str) {
        let file = self.root(tree).join(file);
        create_dir_all(file.parent().unwrap()).unwrap();
        write(file, text).unwrap();
    }

    fn facts(&self, tree: &str) -> Facts {
        let reader = Reader {
            language: Language::Lua,
            program: self.folder.path().join("none"),
            database: None,
            arguments: Vec::new(),
            environment: Vec::new(),
        };
        let readers = Readers {
            all: vec![reader],
            names: None,
            before: None,
            folder: self.folder.path().to_path_buf(),
            built: self.root("built"),
            places: Places::new(1),
        };
        let store = Store::open(&self.folder.path().join("facts.db")).unwrap();
        Facts::open(store, &self.root(tree), Some(readers)).unwrap()
    }
}

/// What a reader tells of a file with one function.
fn unit(name: &str, text: &str, more: &str) -> String {
    let (file, last) = (format!("{name}.lua"), text.lines().count());
    let own = name.rsplit('/').next().unwrap();
    format!(
        "F\tlua|{name}\t{file}\t1\t{last}\td\t{own}\tfunction\n{more}H\t{file}\t{}\nZ\t{file}\twhole\n",
        state(text)
    )
}

fn asked(facts: &Facts, file: &Path) -> String {
    // What is gone is forgotten by a thread of its own.
    let mut last = String::new();
    for _ in 0..40 {
        last = facts
            .answer(file, 1, 2, std::time::Instant::now() + std::time::Duration::from_secs(20))
            .unwrap_or_default();
        if !last.contains("not read yet") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    last
}

#[test]
fn a_caller_whose_file_is_gone_calls_no_more() {
    let trees = Trees::new(&unit("user", USER, "E\tlua|user\tlua|kept\tcall\tuser.lua\t2\t-\n"));
    trees.put("built", "user.lua", USER);
    let kept = |tree: &str| asked(&trees.facts(tree), &trees.root(tree).join("kept.lua"));
    assert!(kept("built").starts_with("called by 1:\n user.lua:2 user\n"), "{}", kept("built"));
    assert!(!trees.root("tree").join("user.lua").exists());
    assert!(kept("tree").starts_with("called by nothing"), "deleted in this tree: {}", kept("tree"));
}

#[test]
fn what_a_build_has_made_is_taken_from_the_tree_that_was_built() {
    let more = "E\tlua|made/user\tlua|kept\tcall\tmade/user.lua\t2\t-\n";
    let trees = Trees::new(&unit("made/user", USER, more));
    trees.put("built", "made/user.lua", USER);
    let kept = asked(&trees.facts("tree"), &trees.root("tree").join("kept.lua"));
    assert!(kept.starts_with("called by 1:\n made/user.lua:2 user\n"), "{kept}");
    remove_file(trees.root("built").join("made/user.lua")).unwrap();
    let kept = asked(&trees.facts("tree"), &trees.root("tree").join("kept.lua"));
    assert!(kept.starts_with("called by nothing"), "in neither: {kept}");
}

#[test]
#[cfg(windows)]
fn a_path_in_another_case_is_the_same_file() {
    let trees = Trees::new("");
    let facts = trees.facts("tree");
    let file = trees.root("tree").join("kept.lua").to_string_lossy().to_uppercase();
    assert!(Path::new(&file).exists());
    assert!(
        asked(&facts, Path::new(&file)).starts_with("called by nothing"),
        "{}",
        asked(&facts, Path::new(&file))
    );
}

#[test]
#[cfg(windows)]
fn a_file_another_program_holds_is_named_and_not_forgotten() {
    use std::os::windows::fs::OpenOptionsExt;
    let more = "E\tlua|user\tlua|kept\tcall\tuser.lua\t2\t-\n";
    let trees = Trees::new(&unit("user", USER, more));
    trees.put("built", "user.lua", "another text\n");
    trees.put("tree", "user.lua", USER);
    let hold = |file: PathBuf| std::fs::OpenOptions::new().read(true).share_mode(0).open(file).unwrap();
    let kept = trees.root("tree").join("kept.lua");
    let known = "called by 1:\n user.lua:2 user\n";
    // Before anything else was ever looked at, and after.
    let facts = trees.facts("tree");
    for _ in 0..2 {
        let held = hold(trees.root("tree").join("user.lua"));
        let answer = asked(&facts, &kept);
        let first = "not looked at, for another program holds it: user.lua\nwithout that, ";
        assert!(answer.starts_with(&format!("{first}{known}")), "{answer}");
        drop(held);
        let answer = asked(&facts, &kept);
        assert!(answer.starts_with(known) && !answer.contains("not "), "{answer}");
        // It is read as another one from now on, and the next one who holds it holds a file that has changed.
        std::fs::File::options().append(true).open(trees.root("tree").join("user.lua")).unwrap();
        let time = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        let file = std::fs::File::options().write(true).open(trees.root("tree").join("user.lua")).unwrap();
        file.set_modified(time).unwrap();
    }
}
