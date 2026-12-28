//! The commands a build compiles its sources with, as its compile database has them. They change while the server runs: a
//! source comes in, another flag is set. Each tree has a copy, so that a build can write its own while readers have this one
//! open, and in the copy of another tree the paths lead there.
//!
//! What a build makes is ignored by git and most often lies only in the tree that was built. The reader of C++ looks for it
//! in the tree it reads and then there, so that it tells the same in every tree; for the others the paths go on leading there.

use super::store::state;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// The file a compile database is in.
pub(super) const DATABASE: &str = "compile_commands.json";
/// Beside the copy, what git keeps in the root of the tree that was built.
pub(super) const KEPT: &str = "kept.txt";

/// Each unit with what tells its commands from all others. It is the same in every tree.
type States = BTreeMap<String, String>;

pub(super) struct Commands {
    /// The database of the build, by its folder, and the tree that was built.
    from: PathBuf,
    built: PathBuf,
    /// The tree the copy is for, and its folder.
    root: PathBuf,
    copy: PathBuf,
    /// All paths lead into the tree of the copy, also those to what a build has made.
    is_all: bool,
    seen: Option<(u64, Option<SystemTime>)>,
    states: States,
    /// The identity of a reader, and with it that of each unit: who reads it, and by which commands.
    by: (String, Arc<HashMap<String, String>>),
}

impl Commands {
    pub fn new(from: &Path, built: &Path, root: &Path, copy: PathBuf, is_all: bool) -> Result<Self> {
        let (from, built, root) = (from.to_path_buf(), built.to_path_buf(), root.to_path_buf());
        let mut commands = Self {
            from,
            built,
            root,
            copy,
            is_all,
            seen: None,
            states: States::new(),
            by: Default::default(),
        };
        commands.read()?;
        Ok(commands)
    }

    fn read(&mut self) -> Result<()> {
        let path = self.from.join(DATABASE);
        let meta = std::fs::metadata(&path).with_context(|| format!("reading {}", path.display()))?;
        let seen = Some((meta.len(), meta.modified().ok()));
        if seen == self.seen {
            return Ok(());
        }
        let text = text(&self.from)?;
        let states = by_unit(&text, &self.built)?;
        std::fs::create_dir_all(&self.copy)?;
        let part = self.copy.join(format!("{DATABASE}.part"));
        let parts = kept(&self.built);
        std::fs::write(self.copy.join(KEPT), parts.join("\n"))?;
        std::fs::write(&part, moved(&text, &self.built, &self.root, (!self.is_all).then_some(&parts))?)?;
        std::fs::rename(part, self.copy.join(DATABASE))?;
        (self.seen, self.states, self.by) = (seen, states, Default::default());
        Ok(())
    }

    /// The units there are now, each with its identity for this reader. While a build writes its database the last one
    /// counts.
    pub fn units(&mut self, reader: &str) -> Arc<HashMap<String, String>> {
        if let Err(error) = self.read() {
            tracing::warn!("the last compile database is used: {error:#}");
        }
        if self.by.0 != reader || self.by.1.len() != self.states.len() {
            let all = self.states.iter().map(|(unit, one)| (unit.clone(), with(reader, one)));
            self.by = (reader.to_string(), Arc::new(all.collect()));
        }
        self.by.1.clone()
    }
}

/// The identity of a reader that goes by these commands.
fn with(reader: &str, commands: &str) -> String {
    state(format!("{reader}\n{commands}"))
}

fn text(from: &Path) -> Result<String> {
    let path = from.join(DATABASE);
    std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
}

fn by_unit(text: &str, built: &Path) -> Result<States> {
    let commands: Vec<serde_json::Value> = serde_json::from_str(text)?;
    let root = slashes(built).trim_end_matches('/').to_string() + "/";
    // A source can have several.
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for command in &commands {
        let file = command["file"].as_str().unwrap_or_default().replace('\\', "/");
        if file.get(..root.len()).is_some_and(|start| start.eq_ignore_ascii_case(&root)) {
            all.entry(file[root.len()..].to_string()).or_default().push(command.to_string());
        }
    }
    Ok(all.into_iter().map(|(unit, commands)| (unit, state(commands.join("\n")))).collect())
}

/// The folders and files in the root of a tree that git doesn't ignore.
fn kept(root: &Path) -> Vec<String> {
    let walk = ignore::WalkBuilder::new(root).hidden(false).max_depth(Some(1)).build();
    walk.flatten().skip(1).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

/// The compile database of one tree for another. Given the parts of the tree that move, all others stay.
fn moved(database: &str, from: &Path, to: &Path, parts: Option<&Vec<String>>) -> Result<String> {
    let mut commands: Vec<serde_json::Value> = serde_json::from_str(database)?;
    let (from, to) = (slashes(from), slashes(to));
    let move_one = |text: &str| {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        // Paths come with either slash and, on Windows, in any case.
        while let Some(at) = find(rest, &from) {
            let after = &rest[at + from.len()..];
            let part = parts.is_none_or(|parts| {
                parts.iter().any(|part| {
                    after.get(1..=part.len()).is_some_and(|name| name.eq_ignore_ascii_case(part))
                        && !after[1 + part.len()..]
                            .starts_with(|c: char| c.is_alphanumeric() || "_-.".contains(c))
                })
            });
            out.push_str(&rest[..at]);
            out.push_str(if part { &to } else { &rest[at..at + from.len()] });
            rest = after;
        }
        out + rest
    };
    for command in &mut commands {
        for key in ["file", "command"] {
            if let Some(text) = command[key].as_str() {
                command[key] = move_one(text).into();
            }
        }
        if let Some(words) = command.get_mut("arguments").and_then(|words| words.as_array_mut()) {
            for word in words {
                *word = move_one(word.as_str().unwrap_or_default()).into();
            }
        }
    }
    Ok(serde_json::to_string(&commands)?)
}

/// Where a path that is written with forward slashes begins in a text.
fn find(text: &str, path: &str) -> Option<usize> {
    let same =
        |a: u8, b: u8| a == b || (a == b'\\' && b == b'/') || (cfg!(windows) && a.eq_ignore_ascii_case(&b));
    let (text, path) = (text.as_bytes(), path.as_bytes());
    let ends = |at: usize| text.get(at + path.len()).is_some_and(|c| matches!(c, b'/' | b'\\'));
    (0..text.len().saturating_sub(path.len()))
        .find(|at| ends(*at) && text[*at..*at + path.len()].iter().zip(path).all(|(a, b)| same(*a, *b)))
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_moves_with_what_git_keeps() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("one");
        std::fs::create_dir_all(from.join("src")).unwrap();
        std::fs::create_dir_all(from.join("build")).unwrap();
        std::fs::create_dir_all(from.join(".git")).unwrap();
        std::fs::write(from.join(".gitignore"), "build/\n").unwrap();
        let one = slashes(&from);
        let text = serde_json::json!([{
            "directory": format!("{one}/build"),
            "file": format!("{one}/src/a.cpp"),
            "command": format!("cc -I{one}/build/made -I{}\\src\\x -I{one}/src2 {one}/src/a.cpp", one.replace('/', "\\")),
        }]);
        let move_it = |parts: Option<&Vec<String>>| -> serde_json::Value {
            serde_json::from_str(&moved(&text.to_string(), &from, Path::new("/two"), parts).unwrap()).unwrap()
        };
        let moved = move_it(Some(&kept(&from)));
        assert_eq!(moved[0].as_object().unwrap().len(), 3, "nothing is added");
        assert_eq!(moved[0]["directory"], format!("{one}/build"));
        assert_eq!(moved[0]["file"], "/two/src/a.cpp");
        assert_eq!(
            moved[0]["command"],
            format!("cc -I{one}/build/made -I/two\\src\\x -I{one}/src2 /two/src/a.cpp")
        );
        let all = move_it(None);
        assert_eq!(all[0]["command"], "cc -I/two/build/made -I/two\\src\\x -I/two/src2 /two/src/a.cpp");
    }
}
