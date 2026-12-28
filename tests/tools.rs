//! The tools as an agent calls them, on a small tree of files.

use forma::tools::{call, tools};
use serde_json::{Value, json};
use std::fs;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

fn tree(files: &[(&str, &str)]) -> TempDir {
    let tree = TempDir::new().unwrap();
    // What git ignores counts only in a repository.
    fs::create_dir(tree.path().join(".git")).unwrap();
    for (path, text) in files {
        let path = tree.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    tree
}

fn ask(tree: &TempDir, tool: &str, mut args: Value) -> Result<String, String> {
    if args.get("path").is_none() {
        args["path"] = json!(tree.path());
    }
    let answer = call(tool, args.as_object().unwrap(), &AtomicBool::new(false));
    let root = tree.path().to_string_lossy().replace('\\', "/");
    answer.map(|text| text.replace(&root, "ROOT")).map_err(|e| format!("{e:#}"))
}

/// A function of so many lines that has the word in its first and says `x` in the others.
fn long(name: &str, lines: usize) -> String {
    format!("void {name}() {{ // word\n{}}}\n", "    x();\n".repeat(lines - 2))
}

#[test]
fn a_short_function_comes_whole_and_other_hits_as_lines() {
    let tree = tree(&[
        ("src/a.cpp", "// Says it.\nvoid f() {\n    word();\n}\nint word = 1;\n"),
        ("data/a.txt", "select word\nfrom x\n"),
    ]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    let want = "\
3 hits in 2 files, from ROOT
data/a.txt
1:select word
src/a.cpp
 in f 2-4
1-// Says it.
2-void f() {
3:    word();
4-}
 outside
5:int word = 1;
";
    assert_eq!(answer, want);
}

#[test]
fn a_hit_in_settings_stands_under_its_keys() {
    let mut text = String::from("{\n  \"tools\": [\n    {\n      \"name\": \"word\"");
    text.push_str(&",\n      \"x\": 1".repeat(200));
    text.push_str("\n    }\n  ]\n}\n");
    let tree = tree(&[("a.json", &text)]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    assert_eq!(
        answer,
        "1 hit in 1 file, from ROOT\na.json\n in tools[0] 3-205\n4:      \"name\": \"word\",\n"
    );
}

#[test]
fn only_code_comes_whole() {
    let tree = tree(&[
        ("a.sql", "CREATE TABLE a (\n    word int,\n    b int\n);\n"),
        ("b.md", "# Box\n\nA word.\n\nMore.\n"),
        ("c.go", "package c\n\nfunc word() {\n\ta()\n}\n"),
    ]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    let want = "\
3 hits in 3 files, from ROOT
a.sql
 in CREATE TABLE a 1-4
2:    word int,
b.md
 in Box 1-5
3:A word.
c.go
 in word 3-5
3:func word() {
4-\ta()
5-}
";
    assert_eq!(answer, want);
}

#[test]
fn long_or_many_functions_come_as_lines() {
    let one = long("one", 200);
    let short: String = (0..5).map(|i| long(&format!("f{i}"), 3)).collect();
    let tree = tree(&[("a.cpp", &one), ("b/b.cpp", &short)]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "glob": "a.cpp" })).unwrap();
    assert_eq!(answer, "1 hit in 1 file, from ROOT\na.cpp\n in one 1-200\n1:void one() { // word\n");
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "glob": "b/*.cpp" })).unwrap();
    assert_eq!(answer.lines().filter(|line| line.contains("word")).count(), 5);
    assert!(!answer.contains("x();"), "{answer}");
}

#[test]
fn what_finds_no_room_is_counted() {
    let many = "word word word word word word word word word word\n".repeat(1000);
    let tree = tree(&[("a.txt", &many), ("b.txt", "word\nword\n")]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    let shown = answer.lines().filter(|line| line.contains(":word")).count();
    assert!(answer.len() < 32_000 && shown > 400, "{} {shown}", answer.len());
    let left = 1000 - shown;
    let end = format!("Not shown: {} hits in 2 files\na.txt:{left}\nb.txt:2\n", left + 2);
    assert!(answer.ends_with(&end), "{}", &answer[answer.len() - 200..]);

    let answer =
        ask(&tree, "grep", json!({ "pattern": "word", "head_limit": 2, "path": tree.path().join("b.txt") }));
    assert_eq!(answer.unwrap(), "2 hits in 1 file, from ROOT\nb.txt\n1:word\n2:word\n");
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "head_limit": 1, "glob": "b.txt" })).unwrap();
    assert!(answer.ends_with("1:word\nNot shown: 1 hit in 1 file\nb.txt:1\n"), "{answer}");
}

#[test]
fn many_files_are_counted_by_folder() {
    let files: Vec<(String, &str)> = (0..100).map(|i| (format!("d{}/e/{i}.txt", i % 3), "word\n")).collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (path.as_str(), *text)).collect();
    let tree = tree(&files);
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "output_mode": "count" })).unwrap();
    let want = "d0/e/ 34 hits in 34 files\nd1/e/ 33 hits in 33 files\nd2/e/ 33 hits in 33 files\n";
    assert_eq!(answer, format!("100 hits in 100 files, from ROOT\n{want}"));
}

#[test]
fn files_are_chosen_as_ripgrep_does() {
    let tree = tree(&[
        (".gitignore", "out/\n"),
        ("out/a.txt", "word\n"),
        (".hidden/a.txt", "word\n"),
        ("a.txt", "word\n"),
        ("b.bin", "word\n\0\n"),
        ("c.lua", "-- WORD\n"),
    ]);
    let count = |args: Value| {
        let mut args = args;
        args["output_mode"] = json!("count");
        ask(&tree, "grep", args).unwrap()
    };
    assert_eq!(count(json!({ "pattern": "word" })), "1 hit in 1 file, from ROOT\na.txt:1\n");
    // A folder that is named is searched, whatever stands around it.
    let out = count(json!({ "pattern": "word", "path": tree.path().join("out") }));
    assert_eq!(out, "1 hit in 1 file, from ROOT/out\na.txt:1\n");
    assert!(count(json!({ "pattern": "word", "-i": true, "type": "lua" })).ends_with("c.lua:1\n"));
    assert!(count(json!({ "pattern": "word", "-i": true, "glob": "!*.txt" })).ends_with("c.lua:1\n"));
    let binary = ask(&tree, "grep", json!({ "pattern": "word", "path": tree.path().join("b.bin") })).unwrap();
    assert!(binary.contains("b.bin\n"), "{binary}");
}

#[test]
fn a_path_with_steps_back_is_the_same_file() {
    let tree = tree(&[("a/a.txt", "word\n"), ("b/b.txt", "word\n")]);
    let paths = json!([tree.path().join("a"), tree.path().join("b").join("..")]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "path": paths, "output_mode": "count" }));
    assert!(answer.unwrap().ends_with("\na/a.txt:1\nb/b.txt:1\n"));
}

#[test]
fn context_and_patterns_over_lines_and_looking_ahead() {
    let tree = tree(&[("a.txt", "1\n2\nword one\n4\n5\n6\n7\nword two\n9\n")]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "-B": 1, "-A": 1 })).unwrap();
    assert!(answer.ends_with("a.txt\n2-2\n3:word one\n4-4\n--\n7-7\n8:word two\n9-9\n"), "{answer}");
    // Agents give it from habit.
    let answer = ask(&tree, "grep", json!({ "pattern": "one", "-n": true })).unwrap();
    assert!(answer.ends_with("a.txt\n3:word one\n"), "{answer}");
    let answer = ask(&tree, "grep", json!({ "pattern": "one\\n4", "multiline": true })).unwrap();
    assert!(answer.ends_with("a.txt\n3:word one\n4:4\n"), "{answer}");
    let answer = ask(&tree, "grep", json!({ "pattern": "word (?!one)" })).unwrap();
    assert!(answer.ends_with("a.txt\n8:word two\n"), "{answer}");
}

#[test]
fn syntax_is_found_over_lines_and_in_headers() {
    let text = "void f() {\n    call(1,\n         2);\n    // call(1, 2)\n}\n";
    let tree = tree(&[("a.h", text), ("b.cpp", text), ("c.lua", "call(1, 2)\n")]);
    let answer = typed(&tree, &["ast-grep -p 'call($A, $B)' -l cpp"]);
    assert!(answer.starts_with("$ ast-grep -p 'call($A, $B)' -l cpp\n2 hits in 2 files"), "{answer}");
    assert!(
        answer.contains("a.h\n in f 1-5\n1-void f() {\n2:    call(1,\n3:         2);\n4-    // call(1, 2)\n")
    );
    let page = "<script>\ncall(1, 2)\n</script>\n";
    fs::write(tree.path().join("d.html"), page).unwrap();
    let answer = typed(&tree, &["ast-grep -p 'call($$$)' -l js"]);
    assert!(answer.ends_with("d.html\n2:call(1, 2)\n"), "{answer}");
}

#[test]
fn a_piece_of_syntax_over_several_lines_counts_once() {
    let text = "call(1,\n     2,\n     3);\n".repeat(3);
    let tree = tree(&[("a.lua", &text)]);
    let ask = |limit: usize| typed(&tree, &[&format!("ast-grep -p 'call($$$)' -l lua | head -{limit}")]);
    let answer = ask(1);
    let want = "$ ast-grep -p 'call($$$)' -l lua | head -1\n3 hits in 1 file, from ROOT\na.lua\n1:call(1,\n2:     2,\n3:     3);\nNot shown: 2 hits in 1 file\na.lua:2\n";
    assert_eq!(answer, want);
    assert!(!ask(3).contains("Not shown"));
}

#[test]
fn a_long_line_is_cut_around_its_hit() {
    let line = format!("{}word{}", "ä".repeat(5000), "b".repeat(5000));
    let tree = tree(&[("a.json", &line)]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    assert!(
        answer.len() < 600 && answer.contains("word") && answer.contains("of 15004 characters]"),
        "{answer}"
    );
}

#[test]
fn a_wrong_call_is_told_what_would_be_right() {
    let tree = tree(&[("a.txt", "a|b\n")]);
    let refused = |tool, args| ask(&tree, tool, args).unwrap_err();
    let answer = refused("grep", json!({ "patern": "x", "-i": 1 }));
    for part in [
        "no argument 'patern'",
        "-i is of the type \"boolean\"",
        "pattern is missing",
        "It has pattern, path",
    ] {
        assert!(answer.contains(part), "{answer}");
    }
    assert!(refused("grep", json!({ "pattern": "x", "path": "src" })).contains("no whole path"));
    let gone = tree.path().join("gone");
    assert!(refused("grep", json!({ "pattern": "x", "path": gone })).contains("There is no file or folder"));
    assert!(refused("grep", json!({ "pattern": "f(" })).contains("unclosed group"));
    assert!(refused("grep", json!({ "pattern": "x", "type": "nothing" })).contains("nothing"));
    assert!(typed(&tree, &["ast-grep -p 'f()' -l klingon"]).contains("There are "));
    assert_eq!(refused("unknown", json!({})), "There is no tool 'unknown'. There are grep, searches");
    let none = ask(&tree, "grep", json!({ "pattern": "x\\|y" })).unwrap();
    assert_eq!(
        none,
        "No hits in 1 file\n\\| stands for the sign | itself. Either-or is a|b, without the backslash\n"
    );
}

#[test]
fn the_tools_only_read_and_are_shown_at_once() {
    let all = tools();
    let names: Vec<&str> = all.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(names, ["grep", "searches"]);
    for tool in all {
        assert_eq!(tool.annotations.as_ref().and_then(|a| a.read_only_hint), Some(true));
        assert!(tool.meta.as_ref().is_some_and(|meta| meta.0.contains_key("anthropic/alwaysLoad")));
        assert!(tool.description.as_ref().is_some_and(|text| text.len() < 600), "{}", tool.name);
    }
}

fn typed(tree: &TempDir, commands: &[&str]) -> String {
    ask(tree, "searches", json!({ "commands": commands })).unwrap()
}

#[test]
fn several_commands_have_the_answers_they_have_alone() {
    let tree = tree(&[
        ("src/a.cpp", "void f() {\n    word(1);\n}\n"),
        ("src/b.h", "int Word = 1;\n"),
        ("c.txt", "a word\nb\n"),
    ]);
    let alone = |tool: &str, args: Value| ask(&tree, tool, args).unwrap();
    let src = tree.path().join("src");
    let told = typed(
        &tree,
        &[
            "rg -n word src -g '*.cpp'",
            "grep -rnz x src",
            "grep -rin 'word' src --include=*.h",
            "sg -p 'word($A)' -l cpp src",
        ],
    );
    let cpp = alone("grep", json!({ "pattern": "word", "path": src, "glob": "*.cpp" }));
    let want = format!(
        "$ rg -n word src -g '*.cpp'\n{cpp}\n$ grep -rnz x src\nNot searched: the flag -z is not read here, and could change \
         what is found\n\n$ grep -rin 'word' src --include=*.h\n{}\n$ sg -p 'word($A)' -l cpp src\n{cpp}",
        alone("grep", json!({ "pattern": "word", "path": src, "glob": "*.h", "-i": true })),
    );
    assert_eq!(told, want);
}

#[test]
fn one_with_many_hits_takes_no_room_from_the_others() {
    let many = "word word word word word word word word word word\n".repeat(2000);
    let few = "name name name name name name name name name name\n".repeat(20);
    let tree = tree(&[("a.txt", &many), ("b.txt", &few), ("c.txt", "one\n")]);
    let told = typed(&tree, &["rg word", "rg one", "rg name", "rg word a.txt"]);
    let answers: Vec<&str> = told.split("$ rg ").collect();
    assert_eq!(answers[2], "one\n1 hit in 1 file, from ROOT\nc.txt\n1:one\n\n");
    assert_eq!(answers[3].matches(":name").count(), 20, "{}", answers[3]);
    let shown = [answers[1], answers[4]].map(|one| one.matches(":word").count());
    assert!(shown[0] > 200 && shown[0].abs_diff(shown[1]) < 5, "{shown:?}");
    assert!(
        answers[1].contains(&format!("Not shown: {} hits in 1 file\n", 2000 - shown[0])),
        "{}",
        answers[1]
    );
    assert!(told.len() < 32_000, "{}", told.len());
}

#[test]
fn flags_mean_what_they_mean_to_their_programs() {
    let tree = tree(&[
        ("src/a.txt", "one two\ntwo\nthree\ntwo.five\n"),
        ("src/b.md", "two\n"),
        ("src/.c.txt", "two\n"),
        ("src/old/d.txt", "two\n"),
        ("src/e.bin", "two\0\n"),
        ("f.log", "two\n"),
        (".gitignore", "*.log\n"),
    ]);
    let hits = |command: &str| -> Vec<String> {
        let told = typed(&tree, &[command]);
        let is_hit =
            |line: &&str| line.split_once(':').is_some_and(|(number, _)| number.parse::<usize>().is_ok());
        told.lines().skip(1).filter(is_hit).map(String::from).collect()
    };
    assert_eq!(hits("grep -n two src/a.txt"), ["1:one two", "2:two", "4:two.five"]);
    assert_eq!(hits("grep -nv two src/a.txt"), ["3:three"]);
    assert_eq!(hits("grep -no 't[a-z]*' src/a.txt"), ["1:two", "2:two", "3:three", "4:two"]);
    assert_eq!(hits("grep -nx two src/a.txt"), ["2:two"]);
    assert_eq!(hits("grep -nF two. src/a.txt"), ["4:two.five"]);
    assert_eq!(hits("grep -nw -e one -e five src/a.txt"), ["1:one two", "4:two.five"]);
    assert_eq!(hits("grep -n -m1 two src/a.txt"), ["1:one two"]);
    assert_eq!(hits("grep -n two src/a.txt | head -2 | cut -c1-80"), ["1:one two", "2:two"]);
    assert_eq!(hits("grep -rn '^two$' src --exclude-dir=old --exclude='*.md'"), ["1:two", "2:two"]);
    assert_eq!(
        hits("grep -n '^two$' src/*"),
        ["2:two", "1:two"],
        "{}",
        typed(&tree, &["grep -n '^two$' src/*"])
    );
    assert_eq!(hits("rg -n '^two$' src -T md"), ["2:two", "1:two"]);
    assert_eq!(hits("rg -n '^two$' . -uu -g '*.{txt,log}'"), ["1:two", "1:two", "2:two", "1:two"]);
    assert_eq!(hits("rg -nS 'TWO'").len(), 0);
    assert_eq!(hits("rg -na 'two' src/e.bin").len(), 1);
    assert!(typed(&tree, &["grep -rn two src"]).contains("\ne.bin\n no text, but it has a hit\n"));
    assert!(
        typed(&tree, &["grep -n two nowhere src/a.txt"])
            .contains("There is no file or folder nowhere\n3 hits")
    );
    assert!(typed(&tree, &["grep -n two src"]).contains("Not searched: "));
}

#[test]
fn git_grep_searches_what_git_keeps() {
    let folder = TempDir::new().unwrap();
    let git = |words: &[&str]| {
        let mut git = std::process::Command::new("git");
        assert!(git.arg("-C").arg(folder.path()).args(words).output().unwrap().status.success());
    };
    git(&["init", "-q"]);
    fs::create_dir(folder.path().join("src")).unwrap();
    for file in ["src/a.go", "src/b.lua", "new.go"] {
        fs::write(folder.path().join(file), "word|x\n").unwrap();
    }
    git(&["add", "src"]);
    let told = typed(
        &folder,
        &["git grep -n 'word|x'", "git grep -nE 'word\\|' -- '*.go'", "git -C src grep -l word"],
    );
    let want = [
        "$ git grep -n 'word|x'\n2 hits in 2 files, from ROOT/src\na.go\n1:word|x\n",
        "a.go\n1:word|x\n\n$ git -C src grep -l word\n2 hits in 2 files, from ROOT/src\na.go:1\nb.lua:1\n",
    ];
    assert!(want.iter().all(|want| told.contains(want)) && !told.contains("new.go"), "{told}");
    let told = typed(&folder, &["git grep -n word HEAD -- src", "git log -n 1"]);
    assert!(told.contains("'HEAD' is no path here") && told.contains("'git log' is not read here"), "{told}");
}
