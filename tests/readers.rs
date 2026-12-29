//! What is read again when a reader, or what it could not read, has changed. A copy of this program plays the reader: it
//! tells what stands in the file beside it, and fails while the source says that it is broken.

use forma::facts::{
    Base, Facts, Language, Places, Projects, Reader, Readers, Trees, store::Store, store::state,
};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SOURCE: &str = "package a\nfunc work() {}\nfunc user() { work() }\n";

fn main() {
    let words: Vec<String> = std::env::args().collect();
    if let Some(at) = words.iter().position(|word| word == "--out") {
        let own = std::env::current_exe().unwrap();
        let root = Path::new(&words[words.iter().position(|word| word == "--root").unwrap() + 1]);
        let mut runs = File::options().create(true).append(true).open(own.with_file_name("runs")).unwrap();
        writeln!(runs, "{}", root.file_name().unwrap().display()).unwrap();
        wait(|| !own.with_file_name("wait").exists());
        if std::fs::read_to_string(root.join("a.go")).is_ok_and(|text| text.contains("broken")) {
            eprintln!("a.go is broken");
            std::process::exit(3);
        }
        std::fs::copy(own.with_extension("told"), &words[at + 1]).unwrap();
        if let Ok(why) = std::fs::read_to_string(own.with_extension("why")) {
            eprintln!("{why}");
            std::process::exit(3);
        }
        return;
    }
    a_replaced_reader_reads_again();
    what_could_not_be_read_is_tried_again_when_its_source_changes();
    one_that_cannot_be_read_keeps_no_other_from_being_read();
    after_a_replacement_only_the_base_is_read();
    named_folders_have_facts_of_their_own();
    each_project_answers_for_itself();
    adding_a_language_keeps_the_reading_under_way();
    println!("test result: ok. 7 passed; 0 failed; 0 ignored");
}

fn wait(done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "the reader did not make progress");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Tree {
    _folder: tempfile::TempDir,
    root: PathBuf,
    program: PathBuf,
    store: PathBuf,
}

impl Tree {
    fn new(source: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (root, readers) = (folder.path().join("tree"), folder.path().join("readers"));
        for new in [&root, &root.join(".git"), &readers, &folder.path().join("out")] {
            std::fs::create_dir(new).unwrap();
        }
        std::fs::write(root.join("go.mod"), "module a\n").unwrap();
        std::fs::write(root.join("a.go"), source).unwrap();
        let program = readers.join(format!("played{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        Self { store: folder.path().join("facts.db"), root, program, _folder: folder }
    }

    /// What the reader tells from now on, after the states of the files.
    fn tells(&self, facts: &str) {
        let read =
            |file: &str| format!("H\t{file}\t{}\n", state(std::fs::read(self.root.join(file)).unwrap()));
        let told = read("a.go") + &read("go.mod") + facts + "Z\tgo.mod\twhole\n";
        std::fs::write(self.program.with_extension("told"), told).unwrap();
    }

    fn reader(&self) -> Reader {
        Reader {
            language: Language::Go,
            program: self.program.clone(),
            database: None,
            arguments: Vec::new(),
            environment: Vec::new(),
        }
    }

    /// Makes it a repository with other working trees beside it.
    fn others(&self, names: &[&str]) -> Vec<PathBuf> {
        std::fs::remove_dir(self.root.join(".git")).unwrap();
        let git = |words: &[&str]| {
            let mut run = std::process::Command::new("git");
            run.arg("-C").arg(&self.root).args(["-c", "user.name=a", "-c", "user.email=a@example.org"]);
            let run = run.args(["-c", "core.autocrlf=false"]).args(words).output().unwrap();
            assert!(run.status.success(), "{words:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        let add = |name: &&str| {
            let other = self.root.with_file_name(name);
            git(&["worktree", "add", "-q", other.to_str().unwrap()]);
            other
        };
        names.iter().map(add).collect()
    }

    fn open(&self) -> Facts {
        self.open_with(self.reader())
    }

    fn open_with(&self, reader: Reader) -> Facts {
        let folder = self.store.with_file_name("out");
        let readers = Readers {
            all: vec![reader],
            names: None,
            before: None,
            folder,
            built: self.root.clone(),
            places: Places::new(1),
        };
        Facts::open(Store::open(&self.store).unwrap(), &self.root, Some(readers)).unwrap()
    }
}

/// Asks for `work` until the answer has this text.
fn until(facts: &Facts, root: &Path, text: &str) -> String {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let answer = facts.answer(&root.join("a.go"), 2, 2, Instant::now()).unwrap_or_default();
        if answer.contains(text) {
            return answer;
        }
        assert!(Instant::now() < end, "no {text:?} in: {answer}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

const WORK: &str = "F\tgo|a.work\ta.go\t2\t2\td\ta.work\tfunc()\n";
const USER: &str = "F\tgo|a.user\ta.go\t3\t3\td\ta.user\tfunc()\nE\tgo|a.user\tgo|a.work\tcall\ta.go\t3\t-\n";

fn a_replaced_reader_reads_again() {
    let tree = Tree::new(SOURCE);
    tree.tells(WORK);
    let facts = tree.open();
    until(&facts, &tree.root, "called by nothing");
    std::thread::sleep(Duration::from_secs(1)); // whatever was asked for has been read
    // While the server runs, and before it starts.
    tree.tells(&(WORK.to_string() + USER));
    until(&facts, &tree.root, "a.go:3-3 a.user @3");
    std::thread::sleep(Duration::from_secs(1));
    drop(facts);
    tree.tells(WORK);
    let facts = tree.open();
    until(&facts, &tree.root, "called by nothing");
    std::thread::sleep(Duration::from_secs(1));
    drop(facts);
    // One that is the same reads nothing again.
    let facts = tree.open();
    let answer = facts.answer(&tree.root.join("a.go"), 2, 2, Instant::now()).unwrap();
    assert!(answer.contains("called by nothing") && !answer.contains("indexing"), "{answer}");
}

fn what_could_not_be_read_is_tried_again_when_its_source_changes() {
    let tree = Tree::new("package a // broken\n");
    tree.tells(WORK);
    let facts = tree.open();
    until(&facts, &tree.root, "a.go is broken");
    std::fs::write(tree.root.join("a.go"), SOURCE).unwrap();
    tree.tells(WORK);
    until(&facts, &tree.root, "called by nothing");
}

fn one_that_cannot_be_read_keeps_no_other_from_being_read() {
    let tree = Tree::new(SOURCE);
    let (good, bad) = ("function good()\nend\n", "function bad(\n");
    for (name, text) in [("good.lua", good), ("bad.lua", bad)] {
        std::fs::write(tree.root.join(name), text).unwrap();
    }
    let told = format!(
        "F\tlua|good\tgood.lua\t1\t2\td\tgood\tfunction\nH\tgood.lua\t{}\nZ\tgood.lua\twhole\n",
        state(good)
    );
    std::fs::write(tree.program.with_extension("told"), told).unwrap();
    std::fs::write(tree.program.with_extension("why"), "a word before\nbad.lua: it has no end").unwrap();
    let facts = tree.open_with(Reader { language: Language::Lua, ..tree.reader() });
    let end = Instant::now() + Duration::from_secs(10);
    let answer = loop {
        let answer = facts.answer(&tree.root.join("good.lua"), 1, 2, Instant::now()).unwrap_or_default();
        if answer.contains("called by") && !answer.contains("indexing has not completed") {
            break answer;
        }
        assert!(Instant::now() < end, "{answer}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(answer.contains("without that, called by nothing"), "{answer}");
    assert!(answer.contains("indexing bad.lua failed: the reader of Lua says: it has no end\n"), "{answer}");
    assert!(!answer.contains("good.lua failed"), "{answer}");
}

fn after_a_replacement_only_the_base_is_read() {
    let tree = Tree::new(SOURCE);
    let other = tree.others(&["other"]).remove(0);
    let folder = tree.store.with_file_name("stores");
    let runs = || std::fs::read_to_string(tree.program.with_file_name("runs")).unwrap();
    for (facts, says) in
        [(WORK.to_string(), "called by nothing"), (WORK.to_string() + USER, "a.go:3-3 a.user @3")]
    {
        tree.tells(&facts);
        let base = Base {
            root: tree.root.clone(),
            folder: folder.clone(),
            readers: vec![tree.reader()],
            names: None,
            places: Places::new(1),
            folders: Vec::new(),
        };
        let trees = Trees::new(base).unwrap();
        for root in [&tree.root, &other] {
            until(&trees.of(&root.join("a.go")).unwrap().unwrap(), root, says);
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    assert!(!runs().contains("other"), "the other tree has the same files: {}", runs());
}

fn named_folders_have_facts_of_their_own() {
    let tree = Tree::new(SOURCE);
    std::fs::write(tree.root.join(".gitignore"), "hidden/\nother/\n").unwrap();
    let (hidden, far) = (tree.root.join("hidden"), tree.root.with_file_name("far"));
    let source = "local function work() end\n";
    for folder in [&hidden, &far] {
        std::fs::create_dir_all(folder.join("deep")).unwrap();
        std::fs::write(folder.join("deep/a.lua"), source).unwrap();
    }
    // Another working tree that stands in the folder of the first.
    let nested = tree.others(&["tree/other"]).remove(0);
    let told = format!("H\tdeep/a.lua\t{}\n", state(source))
        + "F\tlua|work\tdeep/a.lua\t1\t1\td\twork\tfunction work()\nZ\tdeep/a.lua\twhole\n";
    std::fs::write(tree.program.with_extension("told"), told).unwrap();
    let reader = Reader { language: Language::Lua, ..tree.reader() };
    let folder = tree.store.with_file_name("stores");
    let folders = vec![hidden.clone(), far.clone()];
    let (root, readers) = (tree.root.clone(), vec![reader]);
    let base = Base { root, folder, readers, names: None, places: Places::new(1), folders };
    let trees = Trees::new(base).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    for folder in [&hidden, &far] {
        let facts = trees.of(&folder.join("deep/a.lua")).unwrap().unwrap();
        while !facts
            .answer(&folder.join("deep/a.lua"), 1, 1, Instant::now())
            .is_some_and(|text| text.contains("called by nothing"))
        {
            assert!(
                Instant::now() < end,
                "{:?}",
                facts.answer(&folder.join("deep/a.lua"), 1, 1, Instant::now())
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let same = |a: &Path, b: &Path| a.canonicalize().unwrap() == b.canonicalize().unwrap();
    assert!(same(trees.of(&tree.root.join("a.go")).unwrap().unwrap().root(), &tree.root));
    assert!(same(trees.of(&nested.join("a.go")).unwrap().unwrap().root(), &nested));
    assert!(same(trees.of(&hidden.join("deep")).unwrap().unwrap().root(), &hidden));
    assert!(trees.of(tree.program.parent().unwrap()).unwrap().is_none(), "nobody has named it");
}

/// Two projects with the same file, each told of other callers, and one that lies in the folder of the first.
fn each_project_answers_for_itself() {
    let (one, two) = (Tree::new(SOURCE), Tree::new(SOURCE));
    one.tells(&(WORK.to_string() + USER));
    two.tells(WORK);
    let places = Places::new(1);
    let inside = Tree::new(SOURCE);
    inside.tells(WORK);
    let within = one.root.join("within");
    std::fs::rename(&inside.root, &within).unwrap();
    let open = |tree: &Tree, root: &Path| {
        Trees::new(Base {
            root: root.to_path_buf(),
            folder: tree.store.with_file_name("stores"),
            readers: vec![tree.reader()],
            names: None,
            places: places.clone(),
            folders: Vec::new(),
        })
        .unwrap()
    };
    let open = vec![open(&one, &one.root), open(&two, &two.root), open(&inside, &within)];
    let projects = Projects { open: open.into(), ..Projects::default() };
    let asked =
        [(&one.root, "called by 1"), (&two.root, "called by nothing"), (&within, "called by nothing")];
    for (root, says) in asked {
        until(&projects.of(&root.join("a.go")).unwrap().unwrap(), root, says);
    }
    // What the last one has read changes nothing for the first.
    for (root, says) in asked {
        let facts = projects.of(&root.join("a.go")).unwrap().unwrap();
        let answer = facts.answer(&root.join("a.go"), 2, 2, Instant::now()).unwrap();
        assert!(answer.contains(says), "{answer}");
    }
    assert!(projects.of(two.root.parent().unwrap()).unwrap().is_none(), "it is in no project");
}

fn adding_a_language_keeps_the_reading_under_way() {
    let (go, lua) = (Tree::new(SOURCE), Tree::new(""));
    go.tells(&(WORK.to_string() + USER));
    let places = Places::new(3);
    let projects = Projects::default();
    let put = |readers| {
        let root = go.root.clone();
        let folder = go.store.with_file_name("stores");
        let base = Base { root, folder, readers, names: None, places: places.clone(), folders: vec![] };
        projects.put(Trees::new(base).unwrap());
    };
    put(vec![go.reader()]);
    let hold = go.program.with_file_name("wait");
    let runs = go.program.with_file_name("runs");
    std::fs::write(&hold, "").unwrap();
    let first = projects.of(&go.root).unwrap().unwrap();
    let reading = std::thread::spawn(move || first.update());
    wait(|| runs.exists());

    // A search can order a reading itself while the update still has Go open.
    let file = go.root.join("a.lua");
    let source = "local function other() end\n";
    std::fs::write(&file, source).unwrap();
    let told = format!(
        "H\ta.lua\t{}\nF\tlua|other\ta.lua\t1\t1\td\tother\tfunction\nZ\ta.lua\twhole\n",
        state(source)
    );
    std::fs::write(lua.program.with_extension("told"), told).unwrap();
    put(vec![go.reader(), Reader { language: Language::Lua, ..lua.reader() }]);
    let now = projects.of(&file).unwrap().unwrap();
    now.answer(&file, 1, 1, Instant::now());
    wait(|| lua.program.with_file_name("runs").exists());
    std::fs::remove_file(hold).unwrap();
    wait(|| reading.is_finished());
    reading.join().unwrap();
    now.update();
    assert_eq!(std::fs::read_to_string(runs).unwrap().lines().count(), 1, "Go ran twice");
    assert!(now.answer(&file, 1, 1, Instant::now()).unwrap().starts_with("called by nothing"));
    assert!(now.answer(&go.root.join("a.go"), 2, 2, Instant::now()).unwrap().starts_with("called by 1"));
}
