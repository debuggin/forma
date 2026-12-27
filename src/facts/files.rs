//! The state of the files as they are now, against the state in which the units have read them.

use super::graph::Graph;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// All files of the languages that are read, by their path from the root.
#[derive(Default)]
pub(super) struct Files {
    now: HashMap<String, Stamp>,
    /// The folders git doesn't ignore, each with the folders in it. To list them is ten times faster than to walk the
    /// tree by git's rules, so that is done only when a file or folder is there that was not there before.
    folders: Vec<(PathBuf, BTreeSet<OsString>)>,
}

/// A file with its size and time.
type Seen = (String, u64, Option<SystemTime>);

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    size: u64,
    changed: Option<SystemTime>,
    sha256: String,
}

/// A unit that read a file in another state than it has now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stale {
    pub unit: String,
    pub because: String,
    /// The state of that file now; empty when it is gone.
    pub state: String,
    /// The answer waits for this one.
    pub first: bool,
    /// One text for the state of all files it has read, the unchanged ones too: where that is the same in two trees, one
    /// reading serves both. None when it was never read.
    pub content: Option<String>,
}

impl Stale {
    pub fn is_gone(&self) -> bool {
        self.state.is_empty() && self.unit == self.because
    }
}

impl Files {
    /// Looks at every file; only one whose size or time is another is read. `known` are the files the units have read:
    /// what a build made is hidden from git, and stands in the tree that was built.
    pub fn look(&mut self, root: &Path, built: &Path, known: &Graph) {
        let mut found = self.list(root).unwrap_or_else(|| self.walk(root));
        let there: HashSet<String> = found.iter().map(|(path, ..)| path.clone()).collect();
        let read = known.reads.keys().filter_map(|file| known.files.get(*file as usize));
        found.extend(read.filter(|path| !there.contains(*path)).filter_map(|path| {
            let meta =
                std::fs::metadata(root.join(path)).or_else(|_| std::fs::metadata(built.join(path))).ok()?;
            Some((path.clone(), meta.len(), meta.modified().ok()))
        }));
        self.now = found
            .into_par_iter()
            .map(|(path, size, changed)| {
                let known =
                    self.now.get(&path).filter(|stamp| stamp.size == size && stamp.changed == changed);
                let sha256 = match known {
                    Some(stamp) => stamp.sha256.clone(),
                    None => std::fs::read(root.join(&path))
                        .or_else(|_| std::fs::read(built.join(&path)))
                        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
                        .unwrap_or_default(),
                };
                (path, Stamp { size, changed, sha256 })
            })
            .collect();
    }

    /// The states of a unit's files as one number each, added up, so that their order makes no difference: the numbers of
    /// the files are others in every store.
    fn add_contents(&self, graph: &Graph, stale: &mut HashMap<&str, Stale>) {
        let mut sums: Vec<Option<u128>> = graph.units.iter().map(|_| None).collect();
        for (id, unit) in graph.units.iter().enumerate() {
            sums[id] = stale.contains_key(unit.path.as_str()).then_some(0);
        }
        for (file, reads) in &graph.reads {
            let Some(path) = graph.files.get(*file as usize) else { continue };
            let state = self.now.get(path).map_or("", |stamp| stamp.sha256.as_str());
            let one = Sha256::digest(format!("{path}\n{state}"));
            let one = u128::from_le_bytes(std::array::from_fn(|at| one[at]));
            for unit in reads.iter().flat_map(|(_, units)| units) {
                if let Some(sum) = &mut sums[*unit as usize] {
                    *sum = sum.wrapping_add(one);
                }
            }
        }
        for (unit, sum) in graph.units.iter().zip(sums) {
            if let (Some(one), Some(sum)) = (stale.get_mut(unit.path.as_str()), sum) {
                one.content = Some(format!("{sum:032x}"));
            }
        }
    }

    /// The files in the known folders. None when there is anything new.
    fn list(&self, root: &Path) -> Option<Vec<Seen>> {
        if self.folders.is_empty() {
            return None;
        }
        let of_one = |(folder, inside): &(PathBuf, BTreeSet<OsString>)| -> Option<Vec<Seen>> {
            let mut found = Vec::new();
            // A folder that is gone has no files any more.
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    inside.contains(&entry.file_name()).then_some(())?;
                } else if super::graph::is_source(&entry.path()) {
                    let seen = seen(&entry.path(), root, entry.metadata())?;
                    self.now.contains_key(&seen.0).then_some(())?;
                    found.push(seen);
                }
            }
            Some(found)
        };
        let found: Option<Vec<Vec<Seen>>> = self.folders.par_iter().map(of_one).collect();
        Some(found?.concat())
    }

    /// The files git doesn't ignore.
    fn walk(&mut self, root: &Path) -> Vec<Seen> {
        let (files, folders) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        ignore::WalkBuilder::new(root).hidden(false).threads(8).build_parallel().run(|| {
            Box::new(|entry| {
                let Ok(entry) = entry else { return ignore::WalkState::Continue };
                if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                    folders.lock().unwrap_or_else(|broken| broken.into_inner()).push(entry.into_path());
                } else if super::graph::is_source(entry.path())
                    && let Some(seen) = seen(entry.path(), root, entry.metadata())
                {
                    files.lock().unwrap_or_else(|broken| broken.into_inner()).push(seen);
                }
                ignore::WalkState::Continue
            })
        });
        let folders = folders.into_inner().unwrap_or_else(|broken| broken.into_inner());
        let with_inside = |folder: PathBuf| {
            let entries = std::fs::read_dir(&folder).into_iter().flatten().flatten();
            let inside = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
            let inside = inside.map(|entry| entry.file_name()).collect();
            (folder, inside)
        };
        self.folders = folders.into_par_iter().map(with_inside).collect();
        files.into_inner().unwrap_or_else(|broken| broken.into_inner())
    }

    /// The units that have to be read anew. One unit of each changed file goes first: the file itself when it is one, or
    /// else the one that reads the fewest files.
    pub fn stale(&self, graph: &Graph, units: &[String]) -> Vec<Stale> {
        let mut stale: HashMap<&str, Stale> = HashMap::new();
        let known: HashSet<&str> = graph.units.iter().map(|unit| unit.path.as_str()).collect();
        for unit in units.iter().filter(|unit| !known.contains(unit.as_str())) {
            // Never read. No answer waits for these: there can be thousands of them.
            if let Some(stamp) = self.now.get(unit) {
                let (because, state) = (unit.clone(), stamp.sha256.clone());
                stale.insert(unit, Stale { unit: unit.clone(), because, state, first: false, content: None });
            }
        }
        for (file, reads) in &graph.reads {
            let Some(file) = graph.files.get(*file as usize) else { continue };
            let state = self.now.get(file).map_or("", |stamp| stamp.sha256.as_str());
            let other = reads.iter().filter(|(sha256, _)| sha256 != state).flat_map(|(_, units)| units);
            let old: Vec<&super::graph::Unit> = other.map(|unit| &graph.units[*unit as usize]).collect();
            if old.is_empty() {
                continue;
            }
            // Once anyone has read the file as it is now, its own functions are known and nobody waits any more.
            let known = reads.iter().any(|(sha256, _)| sha256 == state);
            let own = old.iter().find(|unit| unit.path == *file);
            let first = own.or_else(|| old.iter().min_by_key(|unit| unit.reads)).filter(|_| !known);
            for unit in &old {
                let goes_first = first.is_some_and(|first| first.path == unit.path);
                let one = stale.entry(&unit.path).or_insert_with(|| Stale {
                    unit: unit.path.clone(),
                    because: file.clone(),
                    state: state.to_string(),
                    first: false,
                    content: None,
                });
                one.first |= goes_first;
                if unit.path == *file {
                    // Its own state says whether it is still there.
                    (one.because, one.state) = (file.clone(), state.to_string());
                }
            }
        }
        if !stale.is_empty() {
            self.add_contents(graph, &mut stale);
        }
        let mut stale: Vec<Stale> = stale.into_values().collect();
        stale.sort_by(|a, b| a.unit.cmp(&b.unit));
        stale
    }
}

fn seen<E>(path: &Path, root: &Path, meta: Result<std::fs::Metadata, E>) -> Option<Seen> {
    let (path, meta) = (path.strip_prefix(root).ok()?, meta.ok()?);
    Some((path.to_string_lossy().replace('\\', "/"), meta.len(), meta.modified().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_goes_and_changes_is_seen_and_what_git_ignores_is_not() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let put = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        for new in [".git", "src", "out"] {
            std::fs::create_dir(root.join(new)).unwrap();
        }
        put(".gitignore", "out/\nsrc/made.h\n");
        put("src/a.cpp", "one");
        put("out/b.cpp", "");
        let mut files = Files::default();
        let mut names = || {
            let found = files.list(root).unwrap_or_else(|| files.walk(root));
            files.now = found
                .iter()
                .map(|(path, size, changed)| {
                    (path.clone(), Stamp { size: *size, changed: *changed, sha256: String::new() })
                })
                .collect();
            let mut names: Vec<(String, u64)> =
                found.into_iter().map(|(path, size, _)| (path, size)).collect();
            names.sort();
            names
        };
        let one = |path: &str, size: u64| (path.to_string(), size);
        assert_eq!(names(), [one("src/a.cpp", 3)]);
        put("src/a.cpp", "three");
        assert_eq!(names(), [one("src/a.cpp", 5)]);
        put("src/made.h", "");
        assert_eq!(names(), [one("src/a.cpp", 5)], "git ignores it");
        std::fs::create_dir_all(root.join("src/deep/er")).unwrap();
        put("src/deep/er/c.h", "1");
        assert_eq!(names(), [one("src/a.cpp", 5), one("src/deep/er/c.h", 1)]);
        std::fs::remove_file(root.join("src/a.cpp")).unwrap();
        assert_eq!(names(), [one("src/deep/er/c.h", 1)]);
    }

    #[test]
    fn an_answer_waits_until_one_unit_has_read_what_changed_and_no_longer() {
        let folder = tempfile::tempdir().unwrap();
        let mut store = crate::facts::store::Store::open(&folder.path().join("facts.db")).unwrap();
        let unit = |name: &str, state: &str| format!("H\ta.h\t{state}\nH\t{name}\tsame\nZ\t{name}\twhole\n");
        let stamp = |state: &str| Stamp { size: 0, changed: None, sha256: state.to_string() };
        let mut files = Files::default();
        files.now.insert("a.h".into(), stamp("new"));
        for name in ["a.cpp", "b.cpp", "c.cpp"] {
            files.now.insert(name.into(), stamp("same"));
            store.take(unit(name, "old").as_bytes()).unwrap();
        }
        let mut waits = || {
            let stale = files.stale(&Graph::load(&store, folder.path()).unwrap(), &[]);
            let answer = (stale.len(), stale.iter().filter(|unit| unit.first).count());
            store.take(unit(["c.cpp", "b.cpp", "a.cpp"][3 - stale.len()], "new").as_bytes()).unwrap();
            answer
        };
        assert_eq!([waits(), waits(), waits()], [(3, 1), (2, 0), (1, 0)]);
    }
}
