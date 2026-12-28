//! Holds what the reader tells against the calls the compiler writes into its MIR for the same source: each of them must be
//! told, and nothing may be told that is not among them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn cases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("cases")
}

/// A name without what stands in <> and without the closures in it, and of its parts the last.
fn bare(name: &str) -> String {
    let (mut depth, mut out) = (0, String::new());
    for c in name.replace("->", "").chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let parts = out.split("::").filter(|part| !part.is_empty() && !part.starts_with('{'));
    parts.last().unwrap_or_default().split('#').next().unwrap_or_default().to_string()
}

/// Which function calls which, by the MIR; and all functions that have a body there.
fn generated(folder: &Path) -> (BTreeSet<(String, String)>, BTreeSet<String>) {
    let out = folder.join("calls.mir");
    let mut run = Command::new(std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into()));
    run.args(["--edition", "2024", "--crate-type", "lib", "--emit", "mir", "-Copt-level=0", "-o"]).arg(&out);
    let run = run.arg(cases().join("src/calls.rs")).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let (mut calls, mut bodies, mut around) = (BTreeSet::new(), BTreeSet::new(), String::new());
    for line in std::fs::read_to_string(out).unwrap().lines() {
        if let Some(head) = line.strip_prefix("fn ") {
            around = bare(head.split("(_1").next().unwrap().split("() ->").next().unwrap());
            bodies.insert(around.clone());
        } else if let Some((call, _)) = line.split_once(" -> [return")
            && let Some((_, call)) = call.split_once(" = ")
        {
            // The arguments stand in the last brackets.
            let (mut depth, mut begin) = (0, 0);
            for (at, c) in call.char_indices().rev() {
                depth += i32::from(c == ')') - i32::from(c == '(');
                if depth == 0 {
                    begin = at;
                    break;
                }
            }
            calls.insert((around.clone(), bare(&call[..begin])));
        }
    }
    (calls, bodies)
}

fn read(root: &Path, folder: &Path) -> Result<Vec<Vec<String>>, String> {
    read_with(root, root, folder)
}

fn read_with(root: &Path, built: &Path, folder: &Path) -> Result<Vec<Vec<String>>, String> {
    let (list, out) = (folder.join("units"), folder.join("told"));
    std::fs::write(&list, "Cargo.toml\n").unwrap();
    let mut run = Command::new(env!("CARGO_BIN_EXE_forma-rust"));
    run.env_remove("CARGO_TARGET_DIR")
        .arg("--root")
        .arg(root)
        .arg("--built")
        .arg(built)
        .arg("--units")
        .arg(list)
        .arg("--out")
        .arg(&out);
    let run = run.output().unwrap();
    if !run.status.success() {
        return Err(String::from_utf8_lossy(&run.stderr).into_owned());
    }
    let told = std::fs::read_to_string(out).unwrap();
    Ok(told.lines().map(|line| line.split('\t').map(String::from).collect()).collect())
}

#[test]
fn every_call_is_one_the_compiler_makes() {
    let folder = tempfile::tempdir().unwrap();
    let told = read(&cases(), folder.path()).unwrap();
    assert_eq!(told.last().unwrap()[1..], ["Cargo.toml", "whole"]);
    let of = |sort: &'static str| told.iter().filter(move |line| line[0] == sort);
    let names: BTreeMap<&str, String> = of("F").map(|line| (line[1].as_str(), bare(&line[6]))).collect();
    let ours: BTreeSet<&String> = names.values().collect();
    let (mut generated, bodies) = generated(folder.path());
    generated.retain(|(_, to)| ours.contains(to));
    let mut found: BTreeSet<(String, String)> = BTreeSet::new();
    for line in of("E").filter(|line| ["call", "virtual"].contains(&line[3].as_str())) {
        if line[4] == "src/calls.rs" && !line[1].starts_with("outside:") {
            found.insert((names[line[1].as_str()].clone(), names[line[2].as_str()].clone()));
        }
    }
    // A call through a trait of the standard library names the trait's function, and that ours stands for it.
    for line in of("P").filter(|line| line[2] == "src/calls.rs" && line[4].contains("::")) {
        found.insert((names[line[1].as_str()].clone(), bare(&line[4])));
    }
    found.retain(|(from, to)| bodies.contains(from) && ours.contains(to));
    assert!(generated.len() > 20, "{generated:?}");
    assert_eq!(found, generated, "told on the left, made by the compiler on the right");
}

#[test]
fn what_no_target_has_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let told = read(&cases(), folder.path()).unwrap();
    let has = |fields: &[&str]| told.iter().any(|line| line[..fields.len().min(line.len())] == *fields);
    let here = if cfg!(windows) { ["7", "8"] } else { ["9", "10"] };
    assert!(has(&["S", "src/lib.rs", here[0], here[1]]), "the function of another system: {told:?}");
    assert!(
        !told.iter().any(|line| line[0] == "S" && line[1] == "src/lib.rs" && line[2] == "12"),
        "a test is there"
    );
    assert!(has(&["S", "src/orphan.rs", "1", "1"]) && has(&["H", "src/orphan.rs"]));
    assert!(
        has(&["E", "rust|cases::over_there", "rust|member::far", "call", "src/lib.rs", "4"]),
        "in another crate"
    );
    assert!(has(&["H", "Cargo.toml"]) && has(&["H", "Cargo.lock"]) && has(&["H", "member/src/lib.rs"]));
}

#[test]
fn code_that_does_not_compile_is_told_with_errors_and_a_missing_crate_is_a_failure() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("tree");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let manifest = "[workspace]\n[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(
        root.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), "#![deny(warnings)]\nfn a() { b() }\nfn b() {}\n").unwrap();
    let told = read(&root, folder.path()).unwrap();
    assert_eq!(told.last().unwrap()[1..], ["Cargo.toml", "whole"], "a warning is no error for the reader");
    std::fs::write(root.join("src/lib.rs"), "fn a() { b() }\n").unwrap();
    let told = read(&root, folder.path()).unwrap();
    assert_eq!(told.last().unwrap()[1..], ["Cargo.toml", "errors"]);

    // The source is right, and a program that is no part of it fails. What the reading before said is no answer to that.
    std::fs::write(root.join("build.rs"), "fn main() {}\n").unwrap();
    std::fs::create_dir(root.join(".cargo")).unwrap();
    std::fs::write(root.join(".cargo/config.toml"), "[build]\nrustflags = [\"-Clinker=nowhere\"]\n").unwrap();
    let error = read(&root, folder.path()).unwrap_err();
    assert!(error.starts_with("error: ") && error.contains("nowhere"), "{error}");
    std::fs::remove_file(root.join("build.rs")).unwrap();
    std::fs::remove_file(root.join(".cargo/config.toml")).unwrap();
    std::fs::write(root.join("Cargo.toml"), manifest.to_string() + "[dependencies]\nnowhere = \"1\"\n")
        .unwrap();
    let error = read(&root, folder.path()).unwrap_err();
    assert!(error.starts_with("error: "), "{error}");
}

#[test]
fn a_crate_a_build_has_fetched_is_taken_from_the_tree_that_was_built() {
    let folder = tempfile::tempdir().unwrap();
    let (built, other) = (folder.path().join("the built"), folder.path().join("the other"));
    let krate =
        |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    let locked = "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\ndependencies = [\n \"fetched\",\n]\n\n\
                  [[package]]\nname = \"fetched\"\nversion = \"0.1.0\"\n";
    for root in [&built, &other] {
        std::fs::create_dir_all(root.join("src")).unwrap();
        let manifest = krate("a")
            + "[dependencies]\nfetched = { path = \"made/fetched\" }\n[workspace]\nexclude = [\"made\"]\n";
        std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(root.join("Cargo.lock"), locked).unwrap();
        std::fs::write(root.join(".gitignore"), "/made/\n").unwrap();
        std::fs::write(
            root.join("src/lib.rs"),
            "pub fn a() -> u32 { b() }\nfn b() -> u32 { fetched::c() }\n",
        )
        .unwrap();
        assert!(Command::new("git").arg("-C").arg(root).args(["init", "-q"]).status().unwrap().success());
    }
    let error = read_with(&other, &built, folder.path()).unwrap_err();
    assert!(error.contains("fetched"), "it stands in neither: {error}");
    std::fs::create_dir_all(built.join("made/fetched/src")).unwrap();
    std::fs::write(built.join("made/fetched/Cargo.toml"), krate("fetched")).unwrap();
    std::fs::write(built.join("made/fetched/src/lib.rs"), "pub fn c() -> u32 { 1 }\n").unwrap();
    let fetched = built.join("made/fetched");
    assert!(Command::new("git").arg("-C").arg(fetched).args(["init", "-q"]).status().unwrap().success());
    let told = read_with(&built, &built, folder.path()).unwrap();
    assert_eq!(told.last().unwrap()[1..], ["Cargo.toml", "whole"]);
    assert!(told.iter().any(|line| line[0] == "X" && line[4] == "c"), "code of others: {told:?}");
    assert_eq!(read_with(&other, &built, folder.path()).unwrap(), told);
    assert_eq!(std::fs::read_to_string(other.join("Cargo.lock")).unwrap(), locked);
}
