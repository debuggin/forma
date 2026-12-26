//! Holds what the C++ reader tells against what clang's own code generator calls for the same source: every call it
//! writes between two functions must be told, and nothing may be told that it does not write.

use std::collections::{BTreeSet, HashMap, HashSet};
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

fn read(target: &str) -> String {
    let reader = std::env::var("FORMA_CPP").expect("FORMA_CPP names the C++ reader, built from readers/cpp");
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("readers/cpp/cases");
    let folder = tempfile::tempdir().unwrap();
    let file = cases.join("calls.cpp").to_string_lossy().replace('\\', "/");
    let command = serde_json::json!([{
        "directory": folder.path(),
        "file": file,
        "command": format!("clang++ --target={target} -std=c++23 -fno-exceptions -c \"{file}\""),
    }]);
    std::fs::write(folder.path().join("compile_commands.json"), command.to_string()).unwrap();
    let out = folder.path().join("told.tsv");
    let root = cases.to_string_lossy().replace('\\', "/") + "/";
    let run = Command::new(reader)
        .arg(folder.path())
        .arg(root)
        .arg(&out)
        .args(["0", "1", "", "against"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let told = std::fs::read_to_string(out).unwrap();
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
