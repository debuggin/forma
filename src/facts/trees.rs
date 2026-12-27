//! Each working tree of a repository has facts of its own. A new one begins with those of the base tree: whatever is
//! the same there needs no reading, and the rest is read as any changed file is.

use super::reader::DATABASE;
use super::store::Store;
use super::{Facts, Places, Reader};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The tree that was built, by whose compile database all others are read, and the folder the facts are kept in.
pub struct Base {
    pub root: PathBuf,
    pub folder: PathBuf,
    pub program: PathBuf,
    pub database: PathBuf,
    /// So many readers at once, for all trees together.
    pub at_once: usize,
}

pub struct Trees {
    base: Base,
    repository: PathBuf,
    places: Places,
    open: Mutex<HashMap<PathBuf, Arc<Facts>>>,
}

impl Trees {
    pub fn new(mut base: Base) -> Result<Self> {
        base.root = plain(&base.root.canonicalize()?);
        std::fs::create_dir_all(&base.folder)?;
        let repository =
            repository(&base.root).with_context(|| format!("{} is no git tree", base.root.display()))?;
        let places = Places::new(base.at_once);
        Ok(Self { base, repository, places, open: Mutex::default() })
    }

    /// The facts on the tree a file is in. None when it is in no tree of this repository.
    pub fn of(&self, file: &Path) -> Result<Option<Arc<Facts>>> {
        let Some(root) = file.ancestors().find(|folder| folder.join(".git").exists()) else {
            return Ok(None);
        };
        let root = plain(&root.canonicalize()?);
        let mut open = self.open.lock().unwrap_or_else(|broken| broken.into_inner());
        if let Some(facts) = open.get(&root) {
            return Ok(Some(facts.clone()));
        }
        if repository(&root).as_ref() != Some(&self.repository) {
            return Ok(None);
        }
        let facts = Arc::new(self.begin(&root)?);
        // A tree that is gone takes its facts with it.
        let gone: Vec<PathBuf> = open.keys().filter(|root| !root.join(".git").exists()).cloned().collect();
        for root in gone {
            open.remove(&root);
        }
        open.insert(root, facts.clone());
        Ok(Some(facts))
    }

    fn begin(&self, root: &Path) -> Result<Facts> {
        let base = self.base.folder.join("base.db");
        let is_base = root == self.base.root;
        let name = root.to_string_lossy().replace(|c: char| !c.is_alphanumeric(), "_");
        let folder = if is_base { self.base.folder.join("base") } else { self.base.folder.join(name) };
        std::fs::create_dir_all(&folder)?;
        let store = if is_base { base } else { folder.join("facts.db") };
        if !is_base {
            if !store.exists() {
                Store::open(&self.base.folder.join("base.db"))?.copy(&store)?;
            }
            let text = std::fs::read_to_string(self.base.database.join(DATABASE))
                .with_context(|| format!("reading {} in {}", DATABASE, self.base.database.display()))?;
            std::fs::write(folder.join(DATABASE), moved(&text, &self.base.root, root)?)?;
        }
        let database = if is_base { self.base.database.clone() } else { folder.clone() };
        let reader =
            Reader { program: self.base.program.clone(), database, folder, places: self.places.clone() };
        Facts::open(&store, root, &self.base.root, Some(reader))
    }
}

/// The compile database of one tree for another. What a build makes is ignored by git and stays where it was made.
fn moved(database: &str, from: &Path, to: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for entry in ignore::WalkBuilder::new(from).hidden(false).max_depth(Some(1)).build().flatten().skip(1) {
        parts.push(entry.file_name().to_string_lossy().into_owned());
    }
    let mut commands: Vec<serde_json::Value> = serde_json::from_str(database)?;
    let (from, to) = (slashes(from), slashes(to));
    let move_one = |text: &str| {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        // Paths come with either slash and, on Windows, in any case.
        while let Some(at) = find(rest, &from) {
            let after = &rest[at + from.len()..];
            let part = parts.iter().any(|part| {
                after.get(1..=part.len()).is_some_and(|name| name.eq_ignore_ascii_case(part))
                    && !after[1 + part.len()..]
                        .starts_with(|c: char| c.is_alphanumeric() || "_-.".contains(c))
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

/// Without the mark Windows puts before a full path.
fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// The folder all working trees of a repository share.
fn repository(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    let shared = if git.is_dir() {
        git
    } else {
        let text = std::fs::read_to_string(git).ok()?;
        let own = root.join(text.strip_prefix("gitdir:")?.trim());
        let common = std::fs::read_to_string(own.join("commondir")).ok()?;
        own.join(common.trim())
    };
    shared.canonicalize().ok()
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
        let moved: serde_json::Value =
            serde_json::from_str(&moved(&text.to_string(), &from, Path::new("/two")).unwrap()).unwrap();
        assert_eq!(moved[0].as_object().unwrap().len(), 3, "nothing is added");
        assert_eq!(moved[0]["directory"], format!("{one}/build"));
        assert_eq!(moved[0]["file"], "/two/src/a.cpp");
        assert_eq!(
            moved[0]["command"],
            format!("cc -I{one}/build/made -I/two\\src\\x -I{one}/src2 /two/src/a.cpp")
        );
    }
}
