//! Holds what the C++ reader tells against what clang's own code generator calls for the same source: every call it
//! writes between two functions must be told, and nothing may be told that it does not write.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

type Pairs = BTreeSet<(String, String)>;

/// Told but not generated, generated but not told, and how many pairs the generated code has.
fn differences(told: &str) -> (Pairs, Pairs, usize) {
    let lines: Vec<Vec<&str>> = told.lines().map(|line| line.split('\t').collect()).collect();
    let of = |sort: &'static str| lines.iter().filter(move |line| line[0] == sort);
    // The code of a lambda counts for the function around it; one in a field's default is in each constructor.
    let mut within: HashMap<&str, Vec<&str>> = HashMap::new();
    for line in of("E").filter(|line| line[3] == "lambda") {
        within.entry(line[2]).or_default().push(line[1]);
    }
    let outer = |id: &str| {
        let (mut found, mut open) = (Vec::new(), vec![id.to_string()]);
        while let Some(id) = open.pop() {
            match within.get(id.as_str()) {
                Some(around) => open.extend(around.iter().map(|id| (*id).to_string())),
                None => found.push(id),
            }
        }
        found
    };
    let mut names: HashMap<&str, HashSet<&str>> = HashMap::new();
    for line in of("M") {
        // On macOS the linker's name has an underscore before that of the code generator.
        let name = if line[1].starts_with("__Z") { &line[1][1..] } else { line[1] };
        names.entry(name).or_default().insert(line[2]);
    }
    // The two makers of linker names number lambdas differently, so a lambda is known by its place.
    for line in of("D").filter(|line| ["<lambda", "UlvE", "$_"].iter().any(|mark| line[1].contains(mark))) {
        let place = format!("lambda@{}:{}:", line[2], line[3]);
        let here: HashSet<&str> = within.keys().filter(|id| id.contains(&place)).copied().collect();
        if !here.is_empty() {
            names.insert(line[1], here);
        }
    }
    let ids = |name: &str| -> Vec<String> {
        // A coroutine calls await_suspend in a function made for it alone.
        let name = name.split(".__await_suspend_wrapper").next().unwrap_or_default();
        names.get(name).into_iter().flatten().map(|id| (*id).to_string()).collect()
    };
    let mut generated = Pairs::new();
    let mut only_passing = Pairs::new();
    for line in of("C") {
        for from in ids(line[1]) {
            for to in ids(line[2]) {
                // A constructor may have two linker names, of which one calls the other.
                if from == to && line[1] != line[2] {
                    continue;
                }
                for from in outer(&from) {
                    let pairs = if line[5] == "passing" { &mut only_passing } else { &mut generated };
                    pairs.insert((from, to.clone()));
                }
            }
        }
    }
    let bodies = of("D").flat_map(|line| ids(line[1])).flat_map(|id| outer(&id));
    let bodies: HashSet<String> = bodies.filter(|id| !id.starts_with("outside:")).collect();
    let pairs = |all: bool| -> Pairs {
        of("E")
            .filter(|e| all || ["call", "builds", "ends"].contains(&e[3]))
            .map(|e| (e[1].to_string(), e[2].to_string()))
            .collect()
    };
    let told = pairs(true);
    let missing =
        generated.difference(&told).filter(|(_, to)| !within.contains_key(to.as_str())).cloned().collect();
    let extra = pairs(false)
        .into_iter()
        .filter(|pair| bodies.contains(&pair.0) && !generated.contains(pair) && !only_passing.contains(pair))
        .collect();
    (extra, missing, generated.len())
}

/// The reader on one file in a folder, told of all it holds against the generated code.
fn reader(folder: &Path, root: &Path, file: &str, target: &str) -> Command {
    let program = std::env::var("FORMA_CPP").expect("FORMA_CPP names the C++ reader, built from readers/cpp");
    let root = root.to_string_lossy().replace('\\', "/");
    // Keep debug file names absolute even when the source and temporary folder share a parent.
    let command = serde_json::json!([{
        "directory": folder,
        "file": format!("{root}/{file}"),
        "command": format!("clang++ --target={target} -fdebug-compilation-dir=/ -std=c++23 -fno-exceptions -fconstexpr-steps=100000000 -c \"{root}/{file}\""),
    }]);
    std::fs::write(folder.join("compile_commands.json"), command.to_string()).unwrap();
    let mut run = Command::new(program);
    run.arg(folder).arg(root + "/").arg(folder.join("told.tsv")).args(["0", "1", "", "against"]);
    run
}

fn read(target: &str) -> String {
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("readers/cpp/cases");
    let folder = tempfile::tempdir().unwrap();
    let run = reader(folder.path(), &cases, "calls.cpp", target).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let told = std::fs::read_to_string(folder.path().join("told.tsv")).unwrap();
    assert!(told.contains("Z\tcalls.cpp\twhole\n"), "{}", String::from_utf8_lossy(&run.stderr));
    told
}

fn check(target: &str) {
    let told = read(target);
    let (extra, missing, matched) = differences(&told);
    assert!(matched > 40, "only {matched} pairs of the generated code were recognised");
    assert!(
        extra.is_empty() && missing.is_empty(),
        "told but not generated: {extra:#?}\nnot told: {missing:#?}"
    );
}

#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn windows() {
    check("x86_64-pc-windows-msvc");
}

#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn linux() {
    check("x86_64-unknown-linux-gnu");
}

#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn macos() {
    check("arm64-apple-macosx14.0.0");
}

#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn the_database_and_the_source_can_have_unicode_paths() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("café Δ");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("fare.cpp"), "int fare() { return 4; }\nint sell() { return fare(); }\n")
        .unwrap();
    let run = reader(&folder, &folder, "fare.cpp", "x86_64-pc-windows-msvc").output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let told = std::fs::read_to_string(folder.join("told.tsv")).unwrap();
    assert!(told.contains("Z\tfare.cpp\twhole\n"), "{told}");
}

/// Clang keeps no place for the block it puts around the `try` of a coroutine.
#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn a_coroutine_goes_to_the_end_of_its_last_handler() {
    let folder = tempfile::tempdir().unwrap();
    let source = r#"namespace std {
template <typename R, typename...> struct coroutine_traits { using promise_type = typename R::promise_type; };
template <typename P = void> struct coroutine_handle { static coroutine_handle from_address(void*) noexcept; };
template <> struct coroutine_handle<void> { template <typename P> coroutine_handle(coroutine_handle<P>) noexcept; };
struct suspend_never { bool await_ready() noexcept; void await_suspend(coroutine_handle<>) noexcept; void await_resume() noexcept; };
}
struct Work {
    struct promise_type {
        Work get_return_object();
        std::suspend_never initial_suspend() noexcept;
        std::suspend_never final_suspend() noexcept;
        void return_void();
        void unhandled_exception();
    };
};
Work guarded() try {
    co_return;
} catch (int) {
    co_return;
} catch (...) {
    co_return;
}
Work simple() {
    co_return;
}
int plain() try {
    return 1;
} catch (...) {
    return 2;
}
"#;
    std::fs::write(folder.path().join("a.cpp"), source).unwrap();
    for target in ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"] {
        let mut run = reader(folder.path(), folder.path(), "a.cpp", target);
        let database = folder.path().join("compile_commands.json");
        let command = std::fs::read_to_string(&database).unwrap();
        std::fs::write(&database, command.replace("-fno-exceptions", "-fcxx-exceptions -fexceptions"))
            .unwrap();
        let run = run.output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let told = std::fs::read_to_string(folder.path().join("told.tsv")).unwrap();
        assert!(told.contains("Z\ta.cpp\twhole\n"), "{told}");
        let lines = |name: &str| -> Vec<&str> {
            let own = told.lines().filter(|line| line.starts_with("F\t"));
            let own = own.map(|line| line.split('\t').collect::<Vec<_>>()).find(|one| one[6] == name);
            own.expect(name)[3..5].to_vec()
        };
        assert_eq!(lines("guarded"), ["16", "22"], "{target}");
        assert_eq!(lines("simple"), ["23", "25"], "{target}");
        assert_eq!(lines("plain"), ["26", "30"], "{target}");
    }
}

/// Some sources are compiled into two programs, each time in another way.
#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn a_source_with_two_commands_is_one_unit_with_what_both_compile() {
    let folder = tempfile::tempdir().unwrap();
    let source = "void one();\nvoid two();\nvoid all() {\n#ifdef ONE\n    one();\n#else\n    two();\n#endif\n#ifdef NEVER\n    one();\n#endif\n}\n";
    std::fs::write(folder.path().join("a.cpp"), source).unwrap();
    let mut run = reader(folder.path(), folder.path(), "a.cpp", "x86_64-pc-windows-msvc");
    let database = folder.path().join("compile_commands.json");
    let mut commands: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(&database).unwrap()).unwrap();
    commands.push(commands[0].clone());
    commands[1]["command"] = commands[1]["command"].as_str().unwrap().replace(" -c ", " -DONE -c ").into();
    std::fs::write(&database, serde_json::json!(commands).to_string()).unwrap();
    std::fs::write(folder.path().join("list"), "a.cpp\n").unwrap();
    run = {
        let mut words: Vec<std::ffi::OsString> = run.get_args().take(3).map(Into::into).collect();
        words.extend(["these".into(), folder.path().join("list").into()]);
        let mut again = Command::new(run.get_program());
        again.args(words);
        again
    };
    assert!(run.output().unwrap().status.success());
    let told = std::fs::read_to_string(folder.path().join("told.tsv")).unwrap();
    let calls: Vec<&str> = told.lines().filter(|line| line.starts_with("E\t")).collect();
    assert_eq!(calls.len(), 2, "{told}");
    let left_out: Vec<&str> = told.lines().filter(|line| line.starts_with("S\t")).collect();
    assert_eq!(left_out, ["S\ta.cpp\t9\t11"], "what neither compiles");
    assert_eq!(told.lines().filter(|line| line.starts_with("Z\t")).count(), 1);
}

/// Windows refuses to write a file that a program has mapped into its memory.
#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn a_file_can_be_saved_while_it_is_read() {
    let folder = tempfile::tempdir().unwrap();
    let header = folder.path().join("a.h");
    let text = |functions: usize| -> String {
        (0..functions).map(|i| format!("inline int f{i}(int v) {{ return v + {i}; }}\n")).collect()
    };
    std::fs::write(&header, text(3000)).unwrap();
    // Worked out while it is read, so that this takes a while.
    let source = "#include \"a.h\"\nconstexpr int slow() { int s = 0; for (int i = 0; i < 1000000; ++i) s += i % 7; return s; }\n\
                  static_assert(slow() > 0);\nint main() { return f1(1); }\n";
    std::fs::write(folder.path().join("a.cpp"), source).unwrap();
    let mut run = reader(folder.path(), folder.path(), "a.cpp", "x86_64-pc-windows-msvc").spawn().unwrap();
    let (mut saved, mut refused) = (0, Vec::new());
    let ended = loop {
        if let Some(ended) = run.try_wait().unwrap() {
            break ended;
        }
        match std::fs::write(&header, text(if saved % 2 == 0 { 1000 } else { 3000 })) {
            Ok(()) => saved += 1,
            Err(error) => refused.push(error),
        }
    };
    assert!(refused.is_empty(), "{} of {} saves: {}", refused.len(), refused.len() + saved, refused[0]);
    assert!(saved > 10, "the reader was done after {saved} saves");
    assert!(ended.code().is_some_and(|code| (0..=1).contains(&code)), "the reader ended with {ended}");
}

/// What a build has made is only in the tree that was built. Another one is told of it in the same words, and what it has
/// itself goes before.
#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn what_a_build_has_made_is_read_from_the_tree_that_was_built() {
    let folder = tempfile::tempdir().unwrap();
    let source = "#include \"made/m.h\"\nint all() { return made(); }\n";
    for tree in ["built", "other"] {
        std::fs::create_dir_all(folder.path().join(tree).join("made")).unwrap();
        std::fs::write(folder.path().join(tree).join("a.cpp"), source).unwrap();
    }
    let made = |tree: &str| folder.path().join(tree).join("made/m.h");
    std::fs::write(made("built"), "inline int made() { return 1; }\n").unwrap();
    std::fs::write(folder.path().join("kept"), "a.cpp").unwrap();
    std::fs::write(folder.path().join("list"), "a.cpp\n").unwrap();
    let told = |tree: &str| {
        let run = reader(folder.path(), &folder.path().join(tree), "a.cpp", "x86_64-pc-windows-msvc");
        let slashes = |path: &Path| path.to_string_lossy().replace('\\', "/");
        let run = Command::new(run.get_program())
            .args(run.get_args().take(3))
            .args([
                "these",
                &slashes(&folder.path().join("list")),
                &(slashes(&folder.path().join("built")) + "/"),
            ])
            .arg(folder.path().join("kept"))
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let told = std::fs::read_to_string(folder.path().join("told.tsv")).unwrap();
        let mut told: Vec<String> =
            told.lines().filter(|line| !line.starts_with("T\t")).map(String::from).collect();
        told.sort();
        told
    };
    let built = told("built");
    assert!(built.iter().any(|line| line.starts_with("E\t") && line.contains("made/m.h")), "{built:#?}");
    assert_eq!(told("other"), built);
    std::fs::write(made("other"), "\ninline int made() { return 2; }\n").unwrap();
    assert_ne!(told("other"), built, "its own goes before");
}

/// What the reader tells of each of these sources, and what it says itself. One program reads all of them, or one each.
fn told_of(folder: &Path, sources: &[&str], together: bool) -> (BTreeMap<String, BTreeSet<String>>, String) {
    let root = folder.join("tree").to_string_lossy().replace('\\', "/");
    let library = folder.join("library").to_string_lossy().replace('\\', "/");
    let command = |file: &&str| {
        let command = format!(
            "clang++ --target=x86_64-unknown-linux-gnu -nostdinc -std=c++23 -I\"{root}/{file}.own\" -isystem \"{library}\" -c \"{root}/{file}\""
        );
        serde_json::json!({ "directory": root, "file": format!("{root}/{file}"), "command": command })
    };
    let commands: Vec<serde_json::Value> = sources.iter().map(command).collect();
    std::fs::write(folder.join("compile_commands.json"), serde_json::json!(commands).to_string()).unwrap();
    let program = std::env::var("FORMA_CPP").expect("FORMA_CPP names the C++ reader, built from readers/cpp");
    let (mut told, mut said) = (BTreeMap::new(), String::new());
    for sources in sources.chunks(if together { sources.len() } else { 1 }) {
        let (list, out) = (folder.join("list"), folder.join("told.tsv"));
        std::fs::write(&list, sources.join("\n") + "\n").unwrap();
        let run = Command::new(&program)
            .args([folder, Path::new(&(root.clone() + "/")), &out, Path::new("these"), &list])
            .output()
            .unwrap();
        said += &String::from_utf8_lossy(&run.stderr);
        // A piece that was told before is only named the next time.
        let mut pieces: HashMap<String, Vec<String>> = HashMap::new();
        let (mut one, mut piece) = (BTreeSet::new(), None);
        for line in std::fs::read_to_string(&out).unwrap().lines() {
            match line.split('\t').next().unwrap() {
                "=" if pieces.contains_key(line) => one.extend(pieces[line].iter().cloned()),
                "=" => piece = Some(line.to_string()),
                "H" => _ = one.insert(line.to_string()),
                "Z" => {
                    one.insert(line.to_string());
                    told.insert(line.split('\t').nth(1).unwrap().to_string(), std::mem::take(&mut one));
                }
                "T" => {}
                _ => {
                    let of = piece.clone().expect("a fact stands in a piece");
                    pieces.entry(of).or_default().push(line.to_string());
                    one.insert(line.to_string());
                }
            }
        }
    }
    (told, said)
}

/// The headers of the library that sources share are compiled once. What is told of a source is the same as when it is
/// read alone, also when it is not one that can go on from there.
#[test]
#[ignore = "needs the C++ reader, named by FORMA_CPP"]
fn what_sources_share_of_the_library_changes_nothing_that_is_told() {
    let home = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| {
        let file = home.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    // Only what is large is worth sharing.
    let long = format!("#pragma once\n/*{}*/\n", "long ".repeat(500_000));
    let vector = "namespace std { template <class T> struct vector { T* at; void push(T v) { at->taken(v); } ~vector() { at->gone(); } }; }\n\
                  #ifdef SMALL\nnamespace std { inline int room() { return 1; } }\n#else\nnamespace std { inline int room() { return 2; } }\n#endif\n";
    write("library/vector", &(long.clone() + vector));
    write(
        "library/map",
        &(long.clone()
            + "#include <vector>\nnamespace std { template <class K> struct map { vector<K> all; }; enum class way {}; }\nstd::way operator&(std::way, std::way);\n"),
    );
    write("library/ctime", &(long.clone() + "#include <time.h>\n"));
    write("library/time.h", "#pragma once\nextern \"C\" int time_of(int);\n");
    write("library/new", &(long + "inline void* taken() { return operator new(1); }\n"));
    let item = "struct Item { void taken(Item&) {} void gone() {} };\ninline int look(int v) { return v; }\n";
    write(
        "tree/item.h",
        &format!(
            "#pragma once\n{item}template <class T> bool same(T& one, T& other) {{ return &one == &other; }}\n"
        ),
    );
    let uses = "#include \"item.h\"\n#include <vector>\nint use(Item& i) { std::vector<Item> all{&i}; all.push(i); return look(std::room()); }\n";
    write("tree/a.cpp", uses);
    write(
        "tree/b.cpp",
        &format!(
            "{uses}#include <map>\nint more(Item& i) {{ std::map<Item> m; m.all.push(i); return same(i, i); }}\n"
        ),
    );
    write("tree/c.cpp", &format!("#include <map>\n{uses}int c(Item& i) {{ return same(i, i); }}\n"));
    write(
        "tree/declares_once_more.cpp",
        &format!(
            "{uses}namespace std {{ template <class T> struct vector; }}\nvoid d(std::vector<Item>& v, Item& i) {{ v.push(i); }}\n"
        ),
    );
    write("tree/changes_a_name.cpp", &format!("#define SMALL\n{uses}"));
    write("tree/leaves_it_out.cpp", &format!("#if __has_include(<vector>) && !defined(LOOK)\n#define LOOK\n#endif\n{}", uses.replace("#include <vector>", "#ifndef LOOK\n#include <vector>\n#endif\nnamespace std { template <class T> struct vector { T* at; void push(T); }; int room(); }")));
    write("tree/has_errors.cpp", &format!("{uses}int broken() {{ return nothing; }}\n"));
    write("tree/own_time.cpp", "#include <ctime>\nint own_time() { return time_of(1); }\n");
    write("tree/own_time.cpp.own/time.h", "#pragma once\ninline int time_of(int v) { return v; }\n");
    write("tree/their_time.cpp", "#include <ctime>\nint their_time() { return time_of(2); }\n");
    write("tree/takes.cpp", "#include <new>\nvoid* takes() { return taken(); }\n");
    write(
        "tree/gives.cpp",
        "#include <new>\nvoid* operator new(decltype(sizeof(0))) { return nullptr; }\nvoid* gives() { return taken(); }\n",
    );
    let sources = [
        "a.cpp",
        "b.cpp",
        "c.cpp",
        "declares_once_more.cpp",
        "changes_a_name.cpp",
        "leaves_it_out.cpp",
        "has_errors.cpp",
        "own_time.cpp",
        "their_time.cpp",
        "takes.cpp",
        "gives.cpp",
    ];
    // With each group those of it that cannot go on from what the others share.
    let groups: [(&[&str], &[&str]); 6] = [
        (&sources, &["changes_a_name.cpp", "has_errors.cpp"]),
        (&sources[..4], &[]),
        (&["a.cpp", "changes_a_name.cpp"], &["changes_a_name.cpp"]),
        (&["a.cpp", "leaves_it_out.cpp"], &[]),
        (&["own_time.cpp", "their_time.cpp"], &["their_time.cpp"]),
        (&["takes.cpp", "gives.cpp"], &["gives.cpp"]),
    ];
    for (sources, without) in groups {
        let (alone, _) = told_of(home.path(), sources, false);
        let (together, said) = told_of(home.path(), sources, true);
        for source in sources {
            let (alone, together) = (&alone[*source], &together[*source]);
            let lost: Vec<_> = alone.difference(together).collect();
            let more: Vec<_> = together.difference(alone).collect();
            assert!(lost.is_empty() && more.is_empty(), "{source}: lost {lost:#?}\nmore {more:#?}\n{said}");
        }
        let calls = |source: &str, name: &str| {
            alone.get(source).is_none_or(|told| {
                told.iter().any(|line| line.starts_with("E\tother:std::vector<Item>") && line.contains(name))
            })
        };
        assert!(calls("a.cpp", "@F@taken") && calls("declares_once_more.cpp", "@F@gone"), "{alone:#?}");
        let is_alone = |source: &&&str| {
            said.lines().any(|line| line.starts_with("read alone") && line.ends_with(&format!(": {source}")))
        };
        let read_alone: BTreeSet<&str> = sources.iter().filter(is_alone).copied().collect();
        assert!(without.iter().all(|one| read_alone.contains(one)), "{read_alone:?} of {sources:?}: {said}");
        assert!(
            sources.len() > 4 || read_alone.len() == without.len(),
            "{read_alone:?} of {sources:?}: {said}"
        );
    }
}
