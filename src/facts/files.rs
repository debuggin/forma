//! The state of the files as they are now, against the state in which the units have read them.

use super::graph::Graph;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

/// All files of the languages that are read, by their path from the root.
#[derive(Default)]
pub(super) struct Files {
    now: HashMap<String, Stamp>,
}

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
        let found = Mutex::new(Vec::new());
        ignore::WalkBuilder::new(root).hidden(false).threads(8).build_parallel().run(|| {
            Box::new(|entry| {
                if let Ok(entry) = entry
                    && super::graph::is_source(entry.path())
                    && let Ok(meta) = entry.metadata()
                    && let Ok(path) = entry.path().strip_prefix(root)
                {
                    let path = path.to_string_lossy().replace('\\', "/");
                    if let Ok(mut found) = found.lock() {
                        found.push((path, meta.len(), meta.modified().ok()));
                    }
                }
                ignore::WalkState::Continue
            })
        });
        let mut found = found.into_inner().unwrap_or_default();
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

    /// The units that have to be read anew. One unit of each changed file goes first: the file itself when it is one, or
    /// else the one that reads the fewest files.
    pub fn stale(&self, graph: &Graph, units: &[String]) -> Vec<Stale> {
        let mut stale: HashMap<&str, Stale> = HashMap::new();
        let known: HashSet<&str> = graph.units.iter().map(|unit| unit.path.as_str()).collect();
        for unit in units.iter().filter(|unit| !known.contains(unit.as_str())) {
            // Never read. No answer waits for these: there can be thousands of them.
            if let Some(stamp) = self.now.get(unit) {
                let (because, state) = (unit.clone(), stamp.sha256.clone());
                stale.insert(unit, Stale { unit: unit.clone(), because, state, first: false });
            }
        }
        for (file, reads) in &graph.reads {
            let Some(file) = graph.files.get(*file as usize) else { continue };
            let state = self.now.get(file).map_or("", |stamp| stamp.sha256.as_str());
            let old = reads.iter().filter(|(_, sha256)| sha256 != state).map(|(unit, _)| unit);
            let old: Vec<&super::graph::Unit> = old.map(|unit| &graph.units[*unit as usize]).collect();
            let first = old
                .iter()
                .find(|unit| unit.path == *file)
                .or_else(|| old.iter().min_by_key(|unit| unit.reads));
            for unit in &old {
                let goes_first = first.is_some_and(|first| first.path == unit.path);
                let known = stale.entry(&unit.path).or_insert_with(|| Stale {
                    unit: unit.path.clone(),
                    because: file.clone(),
                    state: state.to_string(),
                    first: false,
                });
                known.first |= goes_first;
                if unit.path == *file {
                    // Its own state says whether it is still there.
                    (known.because, known.state) = (file.clone(), state.to_string());
                }
            }
        }
        let mut stale: Vec<Stale> = stale.into_values().collect();
        stale.sort_by(|a, b| a.unit.cmp(&b.unit));
        stale
    }
}
