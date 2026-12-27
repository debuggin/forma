//! What the reader tells of each line against what is written behind the line. The cases run: what is marked as called was
//! called when a shell ran them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// By file and line: what is called, what is named, and what is not settled.
type Told = BTreeMap<(String, usize), [BTreeSet<String>; 3]>;

fn cases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("cases")
}

fn read(root: &Path, units: &[&str]) -> Vec<Vec<String>> {
    let folder = tempfile::tempdir().unwrap();
    let (list, out) = (folder.path().join("units"), folder.path().join("told"));
    std::fs::write(&list, units.join("\n")).unwrap();
    let mut run = Command::new(env!("CARGO_BIN_EXE_forma-shell"));
    let run = run.arg("--root").arg(root).arg("--units").arg(list).arg("--out").arg(&out).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let told = std::fs::read_to_string(out).unwrap();
    told.lines().map(|line| line.split('\t').map(String::from).collect()).collect()
}

fn found(lines: &[Vec<String>]) -> Told {
    let name = |id: &str| {
        let function = lines.iter().find(|line| line[0] == "F" && line[1] == id);
        function.unwrap_or_else(|| panic!("{id} is nowhere declared"))[6].clone()
    };
    let mut found = Told::new();
    for line in lines {
        let (file, at, which, name) = match line[0].as_str() {
            "E" => (&line[4], &line[5], (line[3] == "names") as usize, name(&line[2])),
            "U" => (&line[2], &line[3], 2, line[4].clone()),
            _ => continue,
        };
        found.entry((file.clone(), at.parse().unwrap())).or_default()[which].insert(name);
    }
    found
}

fn wanted(files: &[&str], marks: [&str; 3]) -> Told {
    let mut wanted = Told::new();
    for file in files {
        let text = std::fs::read_to_string(cases().join(file)).unwrap();
        for (at, line) in text.lines().enumerate().filter(|(_, line)| !line.contains("Behind `")) {
            let after = |mark: &str| -> BTreeSet<String> {
                let Some((_, rest)) = line.split_once(mark) else { return BTreeSet::new() };
                let end = marks.iter().filter_map(|mark| rest.find(mark)).min().unwrap_or(rest.len());
                let names = rest[..end].split(',').map(|name| name.trim().to_string());
                names.filter(|name| !name.is_empty()).collect()
            };
            let told = marks.map(after);
            if told != <[BTreeSet<String>; 3]>::default() {
                wanted.insert((file.to_string(), at + 1), told);
            }
        }
    }
    wanted
}

/// Of the files that only another one reads, its own unit is told of too.
fn check(units: &[&str], files: &[&str], marks: [&str; 3]) {
    let lines = read(&cases(), units);
    assert!(lines.iter().filter(|line| line[0] == "Z").all(|line| line[2] == "whole"), "all is understood");
    assert_eq!(found(&lines), wanted(files, marks));
}

const SIGNS: [&str; 3] = ["#->", "#~", "#?"];

#[test]
fn the_shell() {
    check(&["run.sh"], &["run.sh", "lib/more.sh"], SIGNS);
    check(&["tools/start.sh", "unclear.sh"], &["tools/start.sh", "unclear.sh"], SIGNS);
}

#[test]
fn powershell() {
    let files = ["run.ps1", "lib/more.ps1", "lib/tools.psm1", "lib/kit/inner.psm1"];
    check(&["run.ps1"], &files, SIGNS);
}

#[test]
fn batch() {
    check(&["run.bat"], &["run.bat"], ["&rem -)", "&rem ~", "&rem ?"]);
}

#[test]
fn a_script_is_read_with_what_it_takes_in_and_looks_for() {
    let lines = read(&cases(), &["tools/start.sh"]);
    let sums: BTreeMap<&str, &str> =
        lines.iter().filter(|line| line[0] == "H").map(|line| (line[1].as_str(), line[2].as_str())).collect();
    assert_eq!(sums.keys().copied().collect::<Vec<_>>(), ["lib/say.sh", "tools/start.sh"]);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.sh"), ". ./b.sh\nb\n").unwrap();
    let lines = read(root.path(), &["a.sh"]);
    assert!(
        lines.contains(&vec!["H".into(), "b.sh".into(), String::new()]),
        "when it comes, a.sh is out of date"
    );
    assert!(lines.iter().any(|line| line[0] == "U" && line[4] == "b"), "it may define what is called");
}

#[test]
fn two_functions_of_one_name_have_ids_of_their_own() {
    let lines = read(&cases(), &["run.sh"]);
    let picks: Vec<&str> = lines
        .iter()
        .filter(|line| line[0] == "F" && line[6] == "pick")
        .map(|line| line[1].as_str())
        .collect();
    assert_eq!(picks, ["sh|run.sh|pick@@run.sh:30:26", "sh|run.sh|pick@@run.sh:30:46"]);
}
