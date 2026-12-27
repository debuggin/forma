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
    let answer = ask(&tree, "ast_grep", json!({ "pattern": "call($A, $B)", "lang": "cpp" })).unwrap();
    assert!(answer.starts_with("2 hits in 2 files"), "{answer}");
    assert!(
        answer.contains("a.h\n in f 1-5\n1-void f() {\n2:    call(1,\n3:         2);\n4-    // call(1, 2)\n")
    );
    let page = "<script>\ncall(1, 2)\n</script>\n";
    fs::write(tree.path().join("d.html"), page).unwrap();
    let answer = ask(&tree, "ast_grep", json!({ "pattern": "call($$$)", "lang": "js" })).unwrap();
    assert!(answer.ends_with("d.html\n2:call(1, 2)\n"), "{answer}");
}

#[test]
fn a_piece_of_syntax_over_several_lines_counts_once() {
    let text = "call(1,\n     2,\n     3);\n".repeat(3);
    let tree = tree(&[("a.lua", &text)]);
    let ask = |limit: usize| {
        ask(&tree, "ast_grep", json!({ "pattern": "call($$$)", "lang": "lua", "head_limit": limit })).unwrap()
    };
    let answer = ask(1);
    let want = "3 hits in 1 file, from ROOT\na.lua\n1:call(1,\n2:     2,\n3:     3);\nNot shown: 2 hits in 1 file\na.lua:2\n";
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
    assert!(refused("ast_grep", json!({ "pattern": "f()", "lang": "klingon" })).contains("There are "));
    let none = ask(&tree, "grep", json!({ "pattern": "x\\|y" })).unwrap();
    assert_eq!(
        none,
        "No hits in 1 file\n\\| stands for the sign | itself. Either-or is a|b, without the backslash\n"
    );
}

#[test]
fn the_tools_only_read_and_are_shown_at_once() {
    for tool in tools() {
        assert_eq!(tool.annotations.as_ref().and_then(|a| a.read_only_hint), Some(true));
        assert!(tool.meta.as_ref().is_some_and(|meta| meta.0.contains_key("anthropic/alwaysLoad")));
        assert!(tool.description.as_ref().is_some_and(|text| text.len() < 600), "{}", tool.name);
    }
}
