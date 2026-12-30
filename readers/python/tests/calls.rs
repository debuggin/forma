//! Holds what the reader tells against what Python does: the made-up program runs, and each call of one of its functions by
//! another must be told; and nothing may be told of a function that ran that it did not do.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

type Lines = Vec<Vec<String>>;
/// The first and last line of a function, and its id.
type Extent<'a> = (usize, usize, &'a str);

/// Writes down who calls whom while the program runs: file, name and first line of both.
const WATCH: &str = r#"
import os, runpy, sys
root = os.path.realpath(sys.argv[1]).replace("\\", "/") + "/"
seen = set()
def name(frame):
    code = frame.f_code
    file = code.co_filename.replace("\\", "/")
    if not file.startswith(root):
        return None
    # A lambda and a generator count for the function around them, and the body of a class and of a file for the file.
    parts = [part for part in code.co_qualname.split(".") if part != "<locals>"]
    while parts and parts[-1].startswith("<"):
        parts.pop()
    function = ".".join(parts)
    if not function or not code.co_flags & 2:
        return "outside:" + file[len(root):]
    return "py|" + file[len(root):] + "|" + function + "|" + str(code.co_firstlineno)
def watch(frame, event, _):
    if event == "call" and frame.f_back is not None:
        pair = name(frame.f_back), name(frame)
        if all(pair) and not pair[1].startswith("outside:"):
            seen.add(pair)
sys.path.insert(0, root)
sys.setprofile(watch)
runpy.run_module("shop.use", run_name="__main__")
sys.setprofile(None)
for pair in sorted(seen):
    print("\t".join(pair))
"#;

fn cases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("cases")
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten().filter(|entry| entry.file_name() != "__pycache__")
    {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target)
        } else {
            drop(std::fs::copy(entry.path(), target))
        }
    }
}

fn read(root: &Path, folder: &Path, units: &[&str]) -> Result<Lines, String> {
    let (list, out) = (folder.join("units"), folder.join("told"));
    std::fs::write(&list, units.join("\n")).unwrap();
    let mut run = Command::new(env!("CARGO_BIN_EXE_forma-python"));
    run.arg("--root").arg(root).arg("--units").arg(list).arg("--out").arg(&out);
    let pyrefly = std::env::var("FORMA_PYREFLY").expect("FORMA_PYREFLY names Pyrefly");
    let run = run.args(["--pyrefly", &pyrefly]).output().unwrap();
    if !run.status.success() {
        return Err(String::from_utf8_lossy(&run.stderr).into_owned());
    }
    let told = std::fs::read_to_string(out).unwrap();
    Ok(told.lines().map(|line| line.split('\t').map(String::from).collect()).collect())
}

const ALL: [&str; 5] = ["shop/__init__.py", "shop/stock.py", "shop/tools.py", "shop/more.py", "shop/use.py"];

#[test]
#[ignore = "needs Python and Pyrefly, named by FORMA_PYREFLY"]
fn every_call_is_one_that_python_makes() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("tree");
    copy(&cases(), &root);
    let told = read(&root, folder.path(), &ALL).unwrap();
    let of = |sort: &'static str| told.iter().filter(move |line| line[0] == sort);
    assert_eq!(of("Z").filter(|line| line[2] == "whole").count(), ALL.len());
    let declared: BTreeSet<&str> = of("F").chain(of("N")).map(|line| line[1].as_str()).collect();
    for line in of("E").chain(of("R")) {
        assert!(declared.contains(line[2].as_str()), "named and nowhere declared: {line:?}");
    }

    let program = if cfg!(windows) { "python" } else { "python3" };
    // Give Python a second name for the folder even where the temporary path is already its real name.
    let run = Command::new(program).args(["-B", "-c", WATCH]).arg(root.join("shop/..")).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    // Python knows a function by the line of its first decorator, and several of one name by nothing else.
    let mut by_place: BTreeMap<(String, String), Vec<Extent>> = BTreeMap::new();
    for line in of("F") {
        let name = line[1].split('|').nth(2).unwrap().split("@@").next().unwrap();
        let place = (line[2].clone(), name.to_string());
        by_place.entry(place).or_default().push((
            line[3].parse().unwrap(),
            line[4].parse().unwrap(),
            &line[1],
        ));
    }
    let id = |text: &str| -> String {
        let parts: Vec<&str> = text.split('|').collect();
        let [_, file, name, first] = parts[..] else { return text.to_string() };
        let first: usize = first.parse().unwrap();
        let mut found = by_place[&(file.to_string(), name.to_string())].clone();
        found.sort();
        found.into_iter().find(|(_, last, _)| *last >= first).unwrap().2.to_string()
    };
    let did: BTreeSet<(String, String)> = String::from_utf8_lossy(&run.stdout)
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(from, to)| (id(from), id(to)))
        .filter(|(from, to)| from != to)
        .collect();
    assert!(did.len() > 50, "{did:#?}");

    let has = |sort: &str, fields: &[&str]| {
        told.iter()
            .any(|line| line[0] == sort && fields.iter().zip(&line[1..]).all(|(a, b)| *a == "*" || a == b))
    };
    let own_name = |id: &str| id.split("@@").next().unwrap().rsplit(['.', '|']).next().unwrap().to_string();
    let mut overridden: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for line in of("O") {
        overridden.entry(&line[1]).or_default().insert(&line[2]);
    }
    let stands_for = |to: &str, asked: &str| {
        let (mut open, mut seen) = (vec![to], BTreeSet::new());
        while let Some(one) = open.pop() {
            if one == asked {
                return true;
            }
            if seen.insert(one) {
                open.extend(overridden.get(one).into_iter().flatten());
            }
        }
        false
    };
    let mut missing = vec![];
    for (from, to) in &did {
        let name = own_name(to);
        let is_told = of("E").any(|line| {
            line[1] == *from && (line[2] == *to || line[3] == "virtual" && stands_for(to, &line[2]))
        }) || has("P", &[from, "*", "*", "a value"]) && has("I", &[to, "a value"])
            || has("U", &[from, "*", "*", &name])
            || has("I", &[to, &name]);
        if !is_told {
            missing.push(format!("{from} -> {to}"));
        }
    }
    let ran: BTreeSet<&String> = did.iter().flat_map(|(from, to)| [from, to]).collect();
    let mut wrong = vec![];
    for line in of("E")
        .filter(|line| ["call", "virtual", "builds"].contains(&line[3].as_str()) && ran.contains(&line[1]))
    {
        let does = |from: &str, to: &str| did.iter().any(|(one, other)| one == from && stands_for(other, to));
        // By way of what its decorator has made of it.
        let by_another = || {
            did.iter()
                .any(|(one, other)| *one == line[1] && other.contains("around") && does(other, &line[2]))
        };
        // What a Protocol only describes never runs, and asyncio runs what is handed to it.
        let is_known = line[2].ends_with("|Sized.size") || line[2].ends_with("|waits");
        if !does(&line[1], &line[2]) && !by_another() && !is_known {
            wrong.push(line.join(" "));
        }
    }
    assert!(
        missing.is_empty() && wrong.is_empty(),
        "done and not told: {missing:#?}\ntold and not done: {wrong:#?}"
    );
}
