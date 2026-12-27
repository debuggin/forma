//! What the reader tells of each line against what is written behind the line.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

type Told = BTreeMap<(String, usize), (BTreeSet<String>, BTreeSet<String>)>;

fn read(root: &Path, units: &[&str]) -> String {
    let folder = tempfile::tempdir().unwrap();
    let (list, out) = (folder.path().join("units"), folder.path().join("told"));
    std::fs::write(&list, units.join("\n")).unwrap();
    let mut run = Command::new(env!("CARGO_BIN_EXE_forma-lua"));
    run.arg("--root").arg(root).arg("--units").arg(list).arg("--out").arg(&out);
    let run = run.args(["lib:.", "other:."]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    std::fs::read_to_string(out).unwrap()
}

/// What stands behind `mark` in a line, up to the next mark.
fn after(line: &str, mark: &str) -> BTreeSet<String> {
    let rest = line.split_once(mark).map_or("", |(_, rest)| rest);
    let rest = rest.split("--").next().unwrap_or_default();
    rest.split(',').map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).collect()
}

#[test]
fn every_call_is_told_as_it_is() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("cases");
    let units = ["calls.lua", "lib/shapes.lua", "lib/filled.lua", "lib/numbered.lua"];
    let told = read(&root, &units);
    let lines: Vec<Vec<&str>> = told.lines().map(|line| line.split('\t').collect()).collect();
    let names: BTreeMap<&str, &str> =
        lines.iter().filter(|line| line[0] == "F").map(|line| (line[1], line[6])).collect();
    // A function of another unit is told of by that unit; here all are asked for.
    let mut found = Told::new();
    for line in &lines {
        match line[0] {
            "E" if line[3] == "call" => {
                let at = found.entry((line[4].to_string(), line[5].parse().unwrap())).or_default();
                at.0.insert(names[line[2]].to_string());
            }
            "U" => {
                let at = found.entry((line[2].to_string(), line[3].parse().unwrap())).or_default();
                at.1.insert(line[4].to_string());
            }
            "Z" => assert_eq!(line[2], "whole", "{}", line[1]),
            _ => {}
        }
    }
    let mut wanted = Told::new();
    for unit in units {
        let text = std::fs::read_to_string(root.join(unit)).unwrap();
        for (at, line) in text.lines().enumerate().filter(|(_, line)| !line.starts_with("--")) {
            let calls = (after(line, "-->"), after(line, "--?"));
            if calls != Default::default() {
                wanted.insert((unit.to_string(), at + 1), calls);
            }
        }
    }
    assert!(wanted.len() > 25, "the cases are there");
    assert_eq!(found, wanted);
}

#[test]
fn a_file_is_read_with_what_it_requires_and_looked_for() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("cases");
    let told = read(&root, &["calls.lua"]);
    let read: BTreeMap<&str, &str> =
        told.lines().filter_map(|line| line.strip_prefix("H\t")?.split_once('\t')).collect();
    for file in ["calls.lua", "lib/shapes.lua", "lib/same.lua", "other/same.lua"] {
        assert!(read.get(file).is_some_and(|sha256| sha256.len() == 64), "{file}: {read:?}");
    }
    assert_eq!(read.get("lib/nowhere.lua"), Some(&""), "when it comes, calls.lua is out of date");
}
