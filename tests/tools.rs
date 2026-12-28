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
fn a_hit_in_settings_is_a_plain_numbered_line() {
    let mut text = String::from("{\n  \"tools\": [\n    {\n      \"name\": \"word\"");
    text.push_str(&",\n      \"x\": 1".repeat(200));
    text.push_str("\n    }\n  ]\n}\n");
    let tree = tree(&[("a.json", &text)]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    assert_eq!(answer, "1 hit in 1 file, from ROOT\na.json\n4:      \"name\": \"word\",\n");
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
2:    word int,
b.md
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
fn long_and_many_functions_come_whole_when_they_fit() {
    let one = long("one", 200);
    let short: String = (0..5).map(|i| long(&format!("f{i}"), 3)).collect();
    let tree = tree(&[("a.cpp", &one), ("b/b.cpp", &short)]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "glob": "a.cpp" })).unwrap();
    assert!(answer.contains(" in one 1-200\n") && answer.contains("200-}\n"), "{answer}");
    let answer = ask(&tree, "grep", json!({ "pattern": "word", "glob": "b/*.cpp" })).unwrap();
    assert_eq!(answer.lines().filter(|line| line.contains("word")).count(), 5);
    assert_eq!(answer.matches("x();").count(), 5);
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
    let search = "ast-grep -p 'call($$$)' -l lua";
    let answer = typed(&tree, &[search]);
    assert!(answer.starts_with(&format!("$ {search}\n3 hits in 1 file, from ROOT\na.lua\n")), "{answer}");
    assert!(answer.ends_with("7:call(1,\n8:     2,\n9:     3);\n"), "{answer}");

    // A pipe counts the lines of those matches.
    let head = |n: usize| typed(&tree, &[&format!("{search} | head -{n}")]);
    assert_eq!(head(1), format!("$ {search} | head -1\n1 line, from ROOT\na.lua\n1:call(1,\n"));
    assert!(head(3).ends_with("1:call(1,\n2:     2,\n3:     3);\n"));
}

#[test]
fn a_long_line_comes_whole_when_it_fits() {
    let line = format!("{}word{}", "ä".repeat(5000), "b".repeat(5000));
    let tree = tree(&[("a.json", &line)]);
    let answer = ask(&tree, "grep", json!({ "pattern": "word" })).unwrap();
    assert!(answer.ends_with(&format!("1:{line}\n")), "{}", answer.len());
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

#[test]
fn use_the_offered_read_in_the_same_call_as_another_search() {
    let tree = tree(&[("a b's.cpp", &long("long_one", 3000)), ("b.cpp", &long("other", 4))]);
    let args = json!({"path":tree.path(), "pattern":"word", "head_limit":2});
    let answer = call("grep", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap();
    assert!(answer.contains(" in long_one 1-3000\n") && answer.contains("4-}\n"), "{answer}");
    let read = answer.lines().find_map(|s| s.strip_prefix(" searches: ")).unwrap();
    let both = typed(&tree, &[&format!("{read}; rg other b.cpp")]);
    assert!(both.contains("2:    x();") && both.contains(" in other 1-4\n"), "{both}");
    assert!(both.len() <= forma::show::LONGEST);
}

#[test]
fn a_limit_selects_hits_and_keeps_the_definition() {
    let tree = tree(&[("a.cpp", &(long("one", 8) + &long("two", 12)))]);
    let answer = ask(&tree, "grep", json!({"pattern":"word", "head_limit":1})).unwrap();
    assert!(
        answer.contains("8-}\n") && !answer.contains("two") && answer.contains("Not shown: 1 hit"),
        "{answer}"
    );
}

#[test]
fn pipes_see_the_requested_text_in_order_before_any_annotation() {
    let tree =
        tree(&[("f.cpp", "void test() {\n    one();\n    two();\n}\n"), ("f.log", "a\nb\nc\nd\ne\nf")]);
    let result = typed(
        &tree,
        &[
            "sed -n '2,3p' f.cpp | grep -v one | cut -c5-7",
            "grep -n -C1 two f.cpp | grep '^2-' | cut -c1-9",
            "cat f.log | tail -n +2 | head -3 | sed -n 2p",
            "tail -3 f.log | wc -l",
            "Get-Content f.cpp | Select-Object -Skip 1 -First 1",
            "head -0 f.cpp",
        ],
    );
    assert!(result.contains(" in test 1-4\n") && result.contains("\n3:two\n"), "{result}");
    assert!(result.contains("\n2:    one\n"), "{result}");
    assert!(result.contains("\n3:c\n") && result.contains("wc -l\n2\n"), "{result}");
    assert!(result.contains("\n2:    one();\n") && !result.contains("void test"), "{result}");
    assert!(!result.contains("Not searched") && !result.contains("4:}"), "{result}");
}

#[test]
fn lists_run_no_shell_and_distinguish_no_match_from_an_empty_success() {
    let tree = tree(&[("src/f.txt", "alpha\nbeta\n")]);
    let result = typed(
        &tree,
        &[
            "cd src && grep none f.txt && cat f.txt; head -1 f.txt",
            "cat src/f.txt | grep -Ev 'alpha|beta' | head && tail -1 src/f.txt",
            "cat src/f.txt | sort; cat src/f.txt > bad",
            "cat $(touch bad)",
            "sed -n 2p src/f.txt; no_such_thing",
        ],
    );
    assert!(result.contains("Skipped after &&") && result.contains("1:alpha\n"), "{result}");
    assert_eq!(result.matches("2:beta\n").count(), 2, "{result}");
    assert!(
        result.contains("redirection")
            && result.contains("within the command")
            && result.contains("no_such_thing"),
        "{result}"
    );
    assert!(!tree.path().join("bad").exists());
}
#[test]
fn a_suggestion_never_displaces_a_hit() {
    let many: String = (0..200).map(|i| long(&format!("function_{i}"), 30)).collect();
    let tree = tree(&[("many.cpp", &many)]);
    let answer = ask(&tree, "grep", json!({"pattern":"word"})).unwrap();
    assert_eq!(answer.matches("// word").count(), 200);
    assert!(answer.len() <= forma::show::LONGEST);
    assert!(!answer.contains("Not shown:"));
}

#[test]
fn count_and_filter_the_stream_with_its_original_prefixes() {
    let tree = tree(&[("a.txt", "aba\nb\naba"), ("b.txt", "b\n")]);
    let out = typed(
        &tree,
        &[
            "grep -nc a a.txt b.txt | tail -1",
            "grep -q missing a.txt && cat a.txt; cat a.txt | grep -c a",
            "wc -l a.txt b.txt | tail -1",
            "grep -n a b.txt a.txt a.txt | cut -d: -f2 | wc -l",
            "sed -n '2p;2p' a.txt | wc -l",
            "nl -ba a.txt | sed -n '2p' | cut -f2",
            "head -c 4 a.txt | wc -l",
        ],
    );
    assert!(out.contains("tail -1\nb.txt:0\n") && out.contains("Skipped after &&"), "{out}");
    assert!(out.contains("grep -c a\n2\n") && out.contains("tail -1\n3 total\n"), "{out}");
    assert!(out.contains("wc -l\n4\n") && out.contains("wc -l\n2\n"), "{out}");
    assert!(out.contains("\n2:b\n") && out.ends_with("wc -l\n1\n"), "{out}");
}

#[test]
fn a_flag_that_changes_the_input_to_a_pipe_cannot_be_ignored() {
    let tree = tree(&[("a.txt", "    word\n")]);
    for command in ["rg --trim word a.txt", "rg --sort path word a.txt", "grep --color word a.txt"] {
        let out = typed(&tree, &[&format!("{command} | grep '^word'")]);
        assert!(out.contains("Not searched:") && out.contains(command.split_whitespace().nth(1).unwrap()));
    }
    let out = typed(&tree, &["rg --color never word a.txt | grep '    word'"]);
    assert!(out.contains("\n1:    word\n"), "{out}");
}

#[test]
fn a_read_carries_only_the_lines_left_after_the_last_stage() {
    let tree = tree(&[("a.txt", "aa\nβeta\nbb\ncd\n")]);
    let out = typed(
        &tree,
        &[
            "cat a.txt | tail -n +2 | head -n -1 | cut -c1,3- | grep -F β",
            "grep -n b a.txt | cut -c3- | grep '^bb$'",
            "cat a.txt | sed -n '2,$p' | grep -v b | tail -1",
        ],
    );
    assert!(out.contains("\n2:βta\n") && out.contains("\n3:bb\n") && out.ends_with("4:cd\n"), "{out}");
    assert!(!out.contains("\n1:"), "{out}");
}
