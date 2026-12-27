//! What the reader tells of a made-up project against `cases/kiosk.tsv`, which was compared with the code line by line.

use std::path::{Path, PathBuf};
use std::process::Command;

fn cases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("cases")
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for one in std::fs::read_dir(from).unwrap() {
        let one = one.unwrap();
        let to = to.join(one.file_name());
        if one.file_type().unwrap().is_dir() {
            copy(&one.path(), &to);
        } else {
            std::fs::copy(one.path(), to).unwrap();
        }
    }
}

/// The project in a repository of its own, as git has to name its files.
fn project() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    copy(&cases().join("kiosk"), folder.path());
    let made = Command::new("git").args(["init", "-q"]).current_dir(folder.path()).status().unwrap();
    assert!(made.success());
    folder
}

fn read(root: &Path) -> Result<String, String> {
    read_beside(root, root)
}

fn read_beside(root: &Path, built: &Path) -> Result<String, String> {
    let folder = tempfile::tempdir().unwrap();
    let (list, out) = (folder.path().join("units"), folder.path().join("told"));
    std::fs::write(&list, "names.json\n").unwrap();
    let mut run = Command::new(env!("CARGO_BIN_EXE_forma-names"));
    let run = run.arg("--root").arg(root).arg("--built").arg(built);
    let run = run.arg("--units").arg(list).arg("--out").arg(&out).output().unwrap();
    if !run.status.success() {
        assert!(!out.exists(), "nothing is handed over");
        return Err(String::from_utf8(run.stderr).unwrap());
    }
    Ok(std::fs::read_to_string(out).unwrap())
}

fn told(root: &Path) -> Vec<String> {
    read(root).unwrap().lines().filter(|line| !line.starts_with("H\t")).map(String::from).collect()
}

#[test]
fn every_name_is_told_as_it_is() {
    let wanted = std::fs::read_to_string(cases().join("kiosk.tsv")).unwrap();
    let wanted: Vec<&str> = wanted.lines().collect();
    let told = told(project().path());
    let missing: Vec<_> = wanted.iter().filter(|line| !told.iter().any(|one| one == *line)).collect();
    let more: Vec<_> = told.iter().filter(|line| !wanted.contains(&line.as_str())).collect();
    assert!(missing.is_empty() && more.is_empty(), "missing: {missing:#?}\nmore: {more:#?}");
}

#[test]
fn a_file_that_is_read_is_told_with_its_hash() {
    let project = project();
    let told = read(project.path()).unwrap();
    let read: Vec<&str> =
        told.lines().filter_map(|line| Some(line.strip_prefix("H\t")?.split('\t').next().unwrap())).collect();
    for file in ["names.json", "scripts/day.lua", "host/table.h", "settings/schema.jsonc", "Dockerfile"] {
        assert!(read.contains(&file), "{file}");
    }
    assert!(read.contains(&"old/gone.lua") && told.contains("S\told/gone.lua\t1\t1\n"), "it is left out");
    let hash = forma_lines::sha256(&std::fs::read(project.path().join("open.bat")).unwrap());
    assert!(told.contains(&format!("H\topen.bat\t{hash}\n")));
}

#[test]
fn a_name_that_is_changed_on_one_side_only_is_seen() {
    let project = project();
    let host = project.path().join("host/host.cpp");
    let text = std::fs::read_to_string(&host).unwrap();
    std::fs::write(&host, text.replace("{\"ring\",", "{\"chime\",")).unwrap();
    let told = told(project.path());
    assert!(told.iter().any(|line| line.starts_with("G\tlua\tkiosk.bell.chime\toffers\t")));
    assert!(told.iter().any(|line| line.ends_with("day.lua\t6\tlua absent kiosk.bell.ring")), "{told:#?}");
    assert!(!told.iter().any(|line| line.starts_with("G\tlua\tkiosk.bell.ring\t")));
}

#[test]
fn an_empty_names_file_is_enough_for_what_needs_no_word_of_the_project() {
    let project = project();
    std::fs::write(project.path().join("names.json"), "{}").unwrap();
    let told = told(project.path());
    for start in ["G\tlua\tpost.seal\tuses", "G\tc\ttill_total\tuses", "G\tsql\torders.paid\tuses"] {
        assert!(told.iter().any(|line| line.starts_with(start)), "{start}");
    }
}

#[test]
fn a_schema_that_is_named_and_not_there_is_an_error() {
    let project = project();
    std::fs::remove_file(project.path().join("settings/schema.jsonc")).unwrap();
    let said = read(project.path()).unwrap_err();
    assert_eq!(said, "names.json: there is no settings/schema.jsonc\n");
}

#[test]
fn a_names_file_that_is_missing_is_taken_from_the_built_tree_only_when_git_leaves_it_out() {
    let (built, project) = (project(), project());
    std::fs::remove_file(project.path().join("names.json")).unwrap();
    assert!(read_beside(project.path(), built.path()).is_err(), "it has been deleted here");
    std::fs::write(built.path().join(".gitignore"), "names.json\n").unwrap();
    assert!(read_beside(project.path(), built.path()).unwrap().contains("\tkiosk.bell.ring\t"));
}
