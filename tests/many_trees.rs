//! Many agents in as many working trees: how many readers run at once and for which tree first, how often one content is
//! read, and what is left of them when the server is killed. This program is its own reader and its own server, so it runs on every system.

use forma::calls::TREES as TREES_KEPT;
use forma::facts::{Base, Facts, Language, Places, Projects, Reader, Trees, store::state};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

const TREES: usize = 6;
const UNITS: usize = 10;
const AT_ONCE: usize = 4;

fn main() {
    let words: Vec<String> = std::env::args().collect();
    if words.get(4).is_some_and(|word| word == "these") {
        return read(&words);
    }
    if words.get(1).is_some_and(|word| word == "beat") {
        return beat(Path::new(&words[2]), 400);
    }
    if words.get(1).is_some_and(|word| word == "update") {
        return update_alone(Path::new(&words[2]));
    }
    if words.get(1).is_some_and(|word| word == "serve") {
        return serve(Path::new(&words[2]));
    }
    for (name, test) in [
        ("readers_are_counted_for_all_trees_together", counted as fn()),
        ("sources_with_shared_includes_are_read_together", together),
        ("one_common_include_does_not_serialize_the_tree", divided),
        ("a_question_takes_a_source_out_of_a_running_batch", interrupt),
        ("a_small_change_goes_before_whole_trees", small),
        ("a_tree_that_is_asked_about_goes_first", asked),
        ("trees_are_read_one_after_the_other_the_smallest_first", ordered),
        ("only_a_reader_somebody_waits_for_has_normal_priority", priority),
        ("only_what_can_change_an_answer_is_named", behind),
        ("one_content_is_read_once", once),
        ("readers_end_with_a_server_that_is_killed", ended),
        ("what_one_tree_has_read_serves_all_others_later", later),
        ("all_trees_can_be_opened_at_the_same_time", all_opened),
        ("what_a_build_changes_is_read_while_the_server_runs", built),
        ("no_answer_waits_for_a_reading", patient),
        ("one_update_runs_for_a_tree_and_all_wishes_join_it", updated),
    ] {
        // As cargo's own tests are told and chosen.
        let chosen = words.get(1).filter(|word| !word.starts_with('-'));
        if chosen.is_none_or(|word| name.contains(word.as_str())) {
            test();
            println!("test {name} ... ok");
        }
    }
}

/// The reader: tells of each unit that it calls the function in the header. While it runs it stands in the folder
/// `running`, and what it read goes into the folder `done`.
fn read(words: &[String]) {
    let (root, out) = (Path::new(&words[2]), Path::new(&words[3]));
    let world = root.parent().unwrap();
    let own = format!("{}", std::process::id());
    let running = world.join("running");
    let stem = Path::new(&words[5]).file_stem().unwrap().to_str().unwrap();
    let (_, turn) = stem.split_once('.').unwrap();
    let list = std::fs::read_to_string(&words[5]).unwrap();
    let slow = world.join("slow").exists();
    // As cargo starts the compiler.
    let more = slow
        .then(|| Command::new(std::env::current_exe().unwrap()).arg("beat").arg(&running).spawn().unwrap());
    let mut told = String::new();
    for unit in list.lines() {
        let order = std::fs::OpenOptions::new().append(true).create(true).open(world.join("order"));
        let tree = root.file_name().unwrap().to_string_lossy();
        // In one piece, so that programs that begin together do not mix their lines.
        order.unwrap().write_all(format!("{turn} {tree}\n").as_bytes()).unwrap();
        beat(&running, if slow { 400 } else { 5 });
        // Each is read once: it can change at any time, and the mark counts readings of what is told here.
        let [header, source] = ["a.h", unit].map(|file| state(std::fs::read(root.join(file)).unwrap()));
        told += &format!("H\ta.h\t{header}\nH\t{unit}\t{source}\n");
        std::fs::write(world.join("done").join(format!("{}.{unit}.{own}", &header[..8])), "").unwrap();
        told += "F\tcpp|base\ta.h\t1\t2\td\tbase\tint ()\n";
        told += &format!("F\tcpp|{unit}\t{unit}\t1\t2\td\t{unit}\tint ()\n");
        told += &format!("E\tcpp|{unit}\tcpp|base\tcall\t{unit}\t2\t-\nZ\t{unit}\twhole\n");
        if !Path::new(&words[5]).exists() {
            break;
        }
    }
    if let Some(mut more) = more {
        more.wait().unwrap();
    }
    std::fs::write(out, told).unwrap();
    std::fs::remove_file(running.join(own)).unwrap();
}

/// Whether this program gives way to others.
#[cfg(windows)]
#[allow(unsafe_code)]
fn is_low() -> bool {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass,
    };
    // SAFETY: it reads a number of this program.
    unsafe { GetPriorityClass(GetCurrentProcess()) == BELOW_NORMAL_PRIORITY_CLASS }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn is_low() -> bool {
    // SAFETY: it reads a number of this program.
    unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) > 0 }
}

/// Whoever looks sees by its mark that this program is alive, and at what priority.
fn beat(running: &Path, times: usize) {
    for _ in 0..times {
        let priority = if is_low() { "low" } else { "normal" };
        std::fs::write(running.join(std::process::id().to_string()), priority).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A repository with some working trees, and the folders in which the readers leave their marks.
struct World {
    folder: PathBuf,
    _kept: Option<tempfile::TempDir>,
}

impl World {
    fn new() -> Self {
        Self::of(UNITS)
    }

    fn of(units: usize) -> Self {
        let kept = tempfile::tempdir().unwrap();
        // Without the mark Windows puts before a full path.
        let folder = kept.path().canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\").into();
        let world = Self { folder, _kept: Some(kept) };
        for name in ["running", "done", "stores", "tree0"] {
            std::fs::create_dir(world.folder.join(name)).unwrap();
        }
        let base = world.tree(0);
        std::fs::write(base.join("a.h"), "int base() {\n}\n").unwrap();
        let mut commands = Vec::new();
        for unit in 0..units {
            let file = base.join(format!("{unit}.cpp"));
            std::fs::write(&file, "int one() {\n}\n").unwrap();
            let file = file.to_string_lossy().replace('\\', "/");
            commands
                .push(serde_json::json!({ "directory": ".", "file": file, "command": format!("cc {file}") }));
        }
        let git = |words: &[&str]| {
            let mut run = Command::new("git");
            run.arg("-C").arg(&base).args(["-c", "user.name=a", "-c", "user.email=a@example.org"]);
            run.args(["-c", "core.autocrlf=false"]).args(words);
            let run = run.output().unwrap();
            assert!(run.status.success(), "git {words:?}: {}", String::from_utf8_lossy(&run.stderr));
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        for tree in 1..TREES {
            git(&["worktree", "add", "-q", "--detach", &format!("../tree{tree}")]);
        }
        std::fs::write(
            world.folder.join("stores/compile_commands.json"),
            serde_json::json!(commands).to_string(),
        )
        .unwrap();
        world
    }

    fn tree(&self, number: usize) -> PathBuf {
        self.folder.join(format!("tree{number}"))
    }

    fn trees(&self) -> Trees {
        Trees::new(Base {
            root: self.tree(0),
            folder: self.folder.join("stores"),
            readers: vec![Reader {
                language: Language::Cpp,
                program: std::env::current_exe().unwrap(),
                database: Some(self.folder.join("stores")),
                arguments: Vec::new(),
                environment: Vec::new(),
            }],
            names: None,
            places: Places::new(AT_ONCE),
            folders: Vec::new(),
        })
        .unwrap()
    }

    /// Every tree with its facts read.
    fn all_read(&self, trees: &Trees) -> Vec<Arc<Facts>> {
        let all = (0..TREES).map(|tree| {
            let file = self.tree(tree).join("a.h");
            let facts = trees.of(&file).unwrap().unwrap();
            until(|| {
                facts
                    .answer(&file, 1, 2, Instant::now())
                    .is_some_and(|told| told.starts_with(&format!("called by {UNITS}:")))
            });
            facts
        });
        all.collect()
    }

    /// Changes the header in every tree and asks in all of them at the same time. Returns the most readers seen.
    fn change_all(&self, facts: &[Arc<Facts>], text: &dyn Fn(usize) -> String) -> usize {
        for tree in 0..TREES {
            std::fs::write(self.tree(tree).join("a.h"), text(tree)).unwrap();
        }
        let start = Barrier::new(TREES);
        let mut most = 0;
        std::thread::scope(|scope| {
            let asked: Vec<_> = facts
                .iter()
                .enumerate()
                .map(|(tree, facts)| {
                    let (file, start) = (self.tree(tree).join("a.h"), &start);
                    scope.spawn(move || {
                        start.wait();
                        until(|| {
                            facts
                                .answer(&file, 1, 2, Instant::now())
                                .is_some_and(|told| !told.contains("indexing has not completed"))
                        });
                    })
                })
                .collect();
            while asked.iter().any(|one| !one.is_finished()) {
                most = most.max(self.folder.join("running").read_dir().unwrap().count());
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        most
    }

    /// How often a unit was read while the header had this text.
    fn read(&self, text: &str) -> usize {
        let state = state(text);
        let done = self.folder.join("done").read_dir().unwrap().flatten();
        done.filter(|one| one.file_name().to_string_lossy().starts_with(&state[..8])).count()
    }
}

fn until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "it did not come about in a minute");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn counted() {
    let world = World::new();
    let trees = world.trees();
    let facts = world.all_read(&trees);
    let most = world.change_all(&facts, &|tree| format!("int base() {{ // {tree}\n}}\n"));
    assert!(most <= AT_ONCE, "{most} readers ran at once, {AT_ONCE} may");
    assert_eq!(world.read("int base() { // 3\n}\n"), UNITS);
}

fn together() {
    let world = World::of(4);
    let root = world.tree(0);
    // What they include from outside counts, also through a header of the project.
    std::fs::write(root.join("b.h"), "#include <vector>").unwrap();
    for (unit, includes) in [
        (0, "#include \"b.h\""),
        (1, "#include <vector>"),
        (2, "#include \"a.h\"\n#include <vector>"),
        (3, "#include <string>"),
    ] {
        std::fs::write(root.join(format!("{unit}.cpp")), includes).unwrap();
    }
    world.trees().of(&root.join("a.h")).unwrap().unwrap().update();
    let mut done: Vec<_> =
        world.folder.join("done").read_dir().unwrap().map(|p| p.unwrap().file_name()).collect();
    done.sort();
    assert_eq!(done.len(), 4);
    let reader = |i: usize| Path::new(&done[i]).extension().unwrap();
    assert_eq!(reader(0), reader(1));
    assert_eq!(reader(1), reader(2));
    assert_ne!(reader(2), reader(3));
}

fn divided() {
    let world = World::of(MANY);
    let root = world.tree(0);
    for unit in 0..MANY {
        std::fs::write(root.join(format!("{unit}.cpp")), "#include \"a.h\"").unwrap();
    }
    let trees = world.trees();
    let facts = trees.of(&root.join("a.h")).unwrap().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| facts.update());
        until(|| world.folder.join("running").read_dir().unwrap().count() == AT_ONCE - 1);
    });
    assert_eq!(world.order().len(), MANY);
}

fn interrupt() {
    let world = World::new();
    let root = world.tree(0);
    for unit in 0..UNITS {
        std::fs::write(root.join(format!("{unit}.cpp")), "#include \"a.h\"").unwrap();
    }
    let trees = world.trees();
    let file = root.join("9.cpp");
    let facts = trees.of(&file).unwrap().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| facts.update());
        until(|| !world.order().is_empty());
        std::fs::write(&file, "#include \"a.h\"\n// changed").unwrap();
        let told = facts.answer(&file, 1, 2, Instant::now()).unwrap();
        assert!(told.contains("indexing has not completed"), "{told}");
        until(|| facts.answer(&file, 1, 2, Instant::now()).is_some_and(|text| text.contains("base")));
        assert!(world.order().len() < UNITS, "waited for the whole batch");
    });
    assert_eq!(world.order().len(), UNITS);
}

fn once() {
    let world = World::new();
    let trees = world.trees();
    let facts = world.all_read(&trees);
    let same = "int base() { // the same everywhere\n}\n";
    world.change_all(&facts, &|_| same.to_string());
    let read = world.read(same);
    assert_eq!(read, UNITS, "{UNITS} units in {TREES} trees with the same content were read {read} times");
}

const MANY: usize = 40;

/// A world with many sources, in which each of these trees has so many of them changed, and what was read in it so far
/// is forgotten.
fn changed(trees: &[(usize, usize)]) -> (World, Trees) {
    let world = World::of(MANY);
    let kept = world.trees();
    kept.of(&world.tree(0).join("a.h")).unwrap().unwrap().update();
    for (tree, count) in trees {
        // Known already, so that only the changes wait.
        kept.of(&world.tree(*tree).join("a.h")).unwrap().unwrap().update();
        for unit in 0..*count {
            std::fs::write(
                world.tree(*tree).join(format!("{unit}.cpp")),
                format!("int one() {{ // {tree}\n}}\n"),
            )
            .unwrap();
        }
    }
    std::fs::remove_file(world.folder.join("order")).unwrap();
    (world, kept)
}

impl World {
    /// A child can write after one started later. The server numbers their lists
    /// when it grants each place, before either child can run.
    fn order(&self) -> Vec<usize> {
        let order = std::fs::read_to_string(self.folder.join("order")).unwrap_or_default();
        let mut starts: Vec<_> = order
            .lines()
            .map(|line| {
                let (turn, tree) = line.split_once(" tree").unwrap();
                (turn.parse::<usize>().unwrap(), tree.parse().unwrap())
            })
            .collect();
        starts.sort_unstable();
        starts.into_iter().map(|(_, tree)| tree).collect()
    }

    /// Has the changes of this tree read in the background.
    fn wish(&self, trees: &Trees, tree: usize) -> std::thread::JoinHandle<()> {
        let facts = trees.of(&self.tree(tree).join("a.h")).unwrap().unwrap();
        std::thread::spawn(move || facts.update())
    }
}

fn small() {
    let (world, trees) = changed(&[(1, MANY), (2, MANY), (3, 10)]);
    let mut wishes = vec![world.wish(&trees, 1), world.wish(&trees, 2)];
    until(|| world.order().len() >= 6);
    let before = world.order().len();
    wishes.push(world.wish(&trees, 3));
    until(|| world.order().iter().filter(|tree| **tree == 3).count() == 10);
    let order = world.order();
    let first = order.iter().position(|tree| *tree == 3).unwrap();
    // What was begun while the wish was on its way, and then nothing of the others until the ten are begun.
    assert!(first <= before + 2 * AT_ONCE, "{before}: {order:?}");
    assert!(order[first..first + 10].iter().all(|tree| *tree == 3), "{order:?}");
    wishes.into_iter().for_each(|wish| wish.join().unwrap());
    assert_eq!(world.order().len(), 2 * MANY + 10);
}

fn asked() {
    let (world, trees) = changed(&[(1, 20), (2, MANY)]);
    let first = world.wish(&trees, 1);
    until(|| world.order().len() >= 4);
    let file = world.tree(2).join("a.h");
    let facts = trees.of(&file).unwrap().unwrap();
    let told = facts.answer(&file, 1, 2, Instant::now()).unwrap();
    assert!(told.contains("indexing has not completed: 40 sources left"), "{told}");
    let asked = world.order().len();
    first.join().unwrap();
    facts.update();
    let order = world.order();
    let at = order.iter().position(|tree| *tree == 2).unwrap();
    assert!(at <= asked + 2 * AT_ONCE && at < 20, "{asked}: {order:?}");
    assert!(order[at..at + MANY].iter().all(|tree| *tree == 2), "{order:?}");
}

fn priority() {
    let (world, trees) = changed(&[(1, MANY)]);
    std::fs::write(world.folder.join("slow"), "").unwrap();
    let marks = || -> Vec<String> {
        let running = world.folder.join("running").read_dir().unwrap().flatten();
        running
            .filter_map(|one| std::fs::read_to_string(one.path()).ok())
            .filter(|mark| !mark.is_empty())
            .collect()
    };
    let _wish = world.wish(&trees, 1);
    until(|| marks().len() >= 6 && marks().iter().all(|mark| mark == "low"));
    std::fs::remove_file(world.folder.join("slow")).unwrap();
    let before = marks().len();
    let file = world.tree(1).join("a.h");
    let told = trees.of(&file).unwrap().unwrap().answer(&file, 1, 2, Instant::now()).unwrap();
    assert!(told.contains("indexing has not completed"), "{told}");
    // Of a reader that runs already only Windows lets the server raise it, and not what it has started itself.
    let raised = if cfg!(windows) { before / 2 } else { 0 };
    until(|| marks().iter().filter(|mark| *mark == "normal").count() >= raised);
}

/// Of all that waits only that is named which can make this answer wrong.
fn behind() {
    let (world, trees) = changed(&[(1, 10)]);
    std::fs::write(world.tree(1).join("b.h"), "int other() {\n}\n").unwrap();
    let ask = |tree: usize, file: &str| {
        let file = world.tree(tree).join(file);
        trees.of(&file).unwrap().unwrap().answer(&file, 1, 2, Instant::now()).unwrap_or_default()
    };
    // They stand in the answer as callers.
    let told = ask(1, "a.h");
    let named = (0..10).map(|unit| format!("{unit}.cpp")).collect::<Vec<_>>().join(", ");
    let line = format!("indexing has not completed: 10 sources left; {named} can change this answer\n");
    assert!(told.starts_with(&line), "{told}");
    // Nothing that waits has to do with this one.
    let told = ask(1, "b.h");
    assert!(
        told.lines()
            .any(|line| line.starts_with("indexing has not completed: ") && line.ends_with(" sources left")),
        "{told}"
    );
    // What was never read has not changed.
    let world = World::of(MANY);
    std::fs::write(world.folder.join("slow"), "").unwrap();
    let trees = world.trees();
    let file = world.tree(0).join("a.h");
    let told = trees.of(&file).unwrap().unwrap().answer(&file, 1, 2, Instant::now()).unwrap_or_default();
    assert!(told.starts_with("indexing has not completed: 40 sources left, 40 of them new\n"), "{told}");
    std::fs::remove_file(world.folder.join("slow")).unwrap();
}

fn ordered() {
    let (world, trees) = changed(&[(1, 5), (2, 30), (3, 20), (4, 10)]);
    // While the first is read, the others come.
    let mut wishes = vec![world.wish(&trees, 1)];
    until(|| !world.order().is_empty());
    wishes.extend((2..5).map(|tree| world.wish(&trees, tree)));
    wishes.into_iter().for_each(|wish| wish.join().unwrap());
    let mut order = world.order();
    assert_eq!(order.len(), 65);
    // Those that came while places were free have begun.
    let last = |of: usize| order.iter().rposition(|tree| *tree == of).unwrap();
    assert!(last(4) < last(3) && last(3) < last(2), "{order:?}");
    order.drain(..15 + 2 * AT_ONCE);
    order.dedup();
    assert!(order == [3, 2] || order == [2, 3, 2], "{order:?}");
}

/// What one tree has read serves another that comes to the same content later, one that is made later, and itself when it
/// goes back.
fn later() {
    let world = World::new();
    let trees = world.trees();
    let facts = world.all_read(&trees);
    let was = std::fs::read_to_string(world.tree(0).join("a.h")).unwrap();
    let read_was = world.read(&was);
    let text = "int base() { // another branch\n}\n";
    let change = |tree: usize, text: &str| {
        let file = world.tree(tree).join("a.h");
        std::fs::write(&file, text).unwrap();
        until(|| {
            facts[tree]
                .answer(&file, 1, 2, Instant::now())
                .is_some_and(|told| !told.contains("indexing has not completed"))
        });
    };
    change(1, text);
    assert_eq!(world.read(text), UNITS);
    change(2, text);
    change(1, &was);
    change(1, text);
    assert_eq!((world.read(text), world.read(&was)), (UNITS, read_was), "it was read again");
    drop(facts);
    drop(trees);
    // Also after the server has started anew, in a tree nobody has asked about before.
    let new = world.folder.join("new");
    let mut git = Command::new("git");
    git.arg("-C").arg(world.tree(0)).args(["-c", "core.autocrlf=false"]);
    git.args(["worktree", "add", "-q", "--detach", "../new"]);
    assert!(git.status().unwrap().success());
    std::fs::write(new.join("a.h"), text).unwrap();
    let trees = world.trees();
    let facts = trees.of(&new).unwrap().unwrap();
    until(|| {
        let told = facts.answer(&new.join("a.h"), 1, 2, Instant::now()).unwrap_or_default();
        told.starts_with(&format!("called by {UNITS}:"))
    });
    assert_eq!((world.read(text), world.read(&was)), (UNITS, read_was), "it was read again");
}

fn all_opened() {
    for _ in 0..5 {
        let world = World::new();
        let trees = world.trees();
        let start = Barrier::new(TREES);
        std::thread::scope(|scope| {
            for tree in 0..TREES {
                let (file, start, trees) = (world.tree(tree).join("a.h"), &start, &trees);
                scope.spawn(move || {
                    start.wait();
                    trees.of(&file).map(|_| ()).unwrap();
                });
            }
        });
    }
}

/// A source comes in, another gets a flag, and one is given up, each as a build writes it into its database.
fn built() {
    let world = World::new();
    let trees = world.trees();
    let facts = world.all_read(&trees);
    let database = world.folder.join("stores/compile_commands.json");
    let change = |edit: &dyn Fn(&mut Vec<serde_json::Value>)| {
        let mut commands = serde_json::from_slice(&std::fs::read(&database).unwrap()).unwrap();
        edit(&mut commands);
        std::fs::write(&database, serde_json::json!(commands).to_string()).unwrap();
    };
    let calls = |tree: usize, callers: usize| {
        let (file, end) = (world.tree(tree).join("a.h"), Instant::now() + Duration::from_secs(15));
        loop {
            let told = facts[tree].answer(&file, 1, 2, Instant::now()).unwrap_or_default();
            if told.starts_with(&format!("called by {callers}:")) {
                return;
            }
            assert!(Instant::now() < end, "not {callers} callers in tree {tree}: {told}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let new = world.tree(0).join("new.cpp");
    std::fs::write(&new, "int one() {\n}\n").unwrap();
    change(&|all| {
        let file = new.to_string_lossy().replace('\\', "/");
        all.push(serde_json::json!({ "directory": ".", "file": file, "command": "cc new.cpp" }));
    });
    calls(0, UNITS + 1);

    let read = |unit: &str| {
        let done = world.folder.join("done").read_dir().unwrap().flatten();
        done.filter(|one| one.file_name().to_string_lossy().contains(&format!(".{unit}."))).count()
    };
    let before = (read("3.cpp"), read("4.cpp"));
    change(&|all| all[3]["command"] = "cc -DMORE 3.cpp".into());
    until(|| {
        facts[0].answer(&world.tree(0).join("a.h"), 1, 2, Instant::now());
        read("3.cpp") > before.0
    });
    assert_eq!((read("3.cpp"), read("4.cpp")), (before.0 + 1, before.1), "only the one with another command");

    change(&|all| {
        all.remove(5);
    });
    calls(0, UNITS);
    calls(1, UNITS - 1);
    // While the build writes it, the last one counts.
    std::fs::write(&database, "[{").unwrap();
    calls(0, UNITS);
}

fn patient() {
    let world = World::new();
    assert!(TREES_KEPT.set(Projects { open: vec![world.trees()].into(), ..Projects::default() }).is_ok());
    // They are in memory as long as somebody has them.
    let _facts = world.all_read(&TREES_KEPT.get().unwrap().open()[0]);
    // Whatever is read from now on takes twenty seconds.
    std::fs::write(world.folder.join("slow"), "").unwrap();
    std::fs::write(world.tree(0).join("a.h"), "int base() { // changed\n}\n").unwrap();
    let args = serde_json::json!({ "pattern": "changed", "path": [world.tree(0).join("a.h")] });
    let start = Instant::now();
    let told = forma::tools::call("grep", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(5), "it took {took:.1?}");
    assert!(told.contains("1:int base() { // changed\n"), "the hits are those of the disk: {told}");
    let behind = format!("indexing has not completed: {UNITS} sources left; a.h can change this answer\n");
    assert!(told.contains(&format!("{behind}without that, called by {UNITS}:")), "{told}");
}

/// The server is told of a folder and nobody asks anything. What changes while it reads is read right after.
fn updated() {
    let world = World::new();
    let mut run = Command::new(std::env::current_exe().unwrap());
    let mut run = run.arg("update").arg(&world.folder).spawn().unwrap();
    assert!(run.wait().unwrap().success());
}

/// In a program of its own, for the projects of a program are set once.
fn update_alone(folder: &Path) {
    let world = World { folder: folder.to_path_buf(), _kept: None };
    assert!(TREES_KEPT.set(Projects { open: vec![world.trees()].into(), ..Projects::default() }).is_ok());
    let was = std::fs::read_to_string(world.tree(1).join("a.h")).unwrap();
    let wish = || forma::calls::update(vec![world.tree(1).join("a.h"), world.tree(1)], None, None);
    for _ in 0..10 {
        wish();
    }
    until(|| world.read(&was) == UNITS);
    // While these are read a file changes, and everybody wishes again.
    let (first, second) = ("int base() { // one\n}\n", "int base() { // two\n}\n");
    std::fs::write(world.tree(1).join("a.h"), first).unwrap();
    wish();
    until(|| world.read(first) > 0);
    std::fs::write(world.tree(1).join("a.h"), second).unwrap();
    for _ in 0..10 {
        wish();
    }
    until(|| world.read(second) == UNITS);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((world.read(&was), world.read(second)), (UNITS, UNITS), "each content is read once");
    // One of no project is passed over.
    forma::calls::update(vec![std::env::temp_dir()], None, None);
}

fn serve(folder: &Path) {
    let world = World { folder: folder.to_path_buf(), _kept: None };
    let trees = world.trees();
    let file = world.tree(0).join("a.h");
    trees.of(&file).unwrap().unwrap().answer(&file, 1, 2, Instant::now());
    std::thread::sleep(Duration::from_secs(60));
}

fn ended() {
    let world = World::new();
    std::fs::write(world.folder.join("slow"), "").unwrap();
    let running = || world.folder.join("running").read_dir().unwrap().flatten();
    let mut server =
        Command::new(std::env::current_exe().unwrap()).arg("serve").arg(&world.folder).spawn().unwrap();
    // The readers, and what each of them has started.
    until(|| running().count() >= 2);
    server.kill().unwrap();
    server.wait().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let beats =
        || -> Vec<String> { running().map(|mark| std::fs::read_to_string(mark.path()).unwrap()).collect() };
    let before = beats();
    std::thread::sleep(Duration::from_millis(500));
    let alive = beats().iter().zip(&before).filter(|(now, before)| now != before).count();
    assert_eq!(alive, 0, "{alive} programs go on without their server");
}
