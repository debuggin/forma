//! The state of the files as they are now, against the state in which the units have read them.

use super::graph::Graph;
use super::language::Language;
use super::made::Made;
use super::store;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// All files of the languages that are read, by their path from the root.
#[derive(Default)]
pub(super) struct Files {
    pub seen: Seen,
    /// The folders git doesn't ignore, each with what is in it. To list them is ten times faster than to walk the tree by
    /// git's rules, so that is done only when a file or folder is there that was not there before.
    folders: Vec<(PathBuf, Inside)>,
    made: Made,
}

/// What the last look has seen. Whoever has it goes by it while others look again.
#[derive(Clone, Default)]
pub(super) struct Seen {
    now: Arc<HashMap<String, Stamp>>,
    /// Files that came in since the first look.
    new: Arc<HashSet<String>>,
}

/// What is in a folder: folders, and files that count, each with whether git takes it in.
#[derive(Default)]
struct Inside {
    folders: BTreeSet<OsString>,
    files: BTreeMap<OsString, bool>,
}

/// A file with its size and time.
type Found = (String, u64, Option<SystemTime>);

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    size: u64,
    changed: Option<SystemTime>,
    sha256: String,
    /// Git ignores it; it counts because a unit has read it.
    ignored: bool,
    /// Another program holds it. The state is the last that is known, and empty when none is.
    held: bool,
}

/// A unit that has to be read: a file it depends on, or its reader, is another than when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stale {
    pub language: Language,
    pub unit: String,
    /// The files that are others now, or the unit itself when there is no reading of it.
    pub changed: Vec<String>,
    /// There is no reading of it by this reader and with these commands, and nobody has just added it.
    pub is_unread: bool,
    /// One text for the states of all that has changed, of the files that belong to it and of its reader. While that is the
    /// same, what could not be read is not tried again.
    pub state: String,
    pub is_gone: bool,
    /// It is read before the others.
    pub first: bool,
    /// Which reader is to read it, by its identity.
    pub reader: String,
    /// One text for the reader and the state of all files it depends on, the unchanged ones too: where that is the same in
    /// two trees, one reading serves both. None when it was never read.
    pub content: Option<String>,
}

/// A language that has a reader, with the units there are now and the identity of the reader, if it is there.
pub(super) struct Readable {
    pub language: Language,
    pub units: Vec<String>,
    pub reader: Option<String>,
    /// For a language whose units a build names: each of them with the identity of the reader and of its commands.
    pub commands: Option<Arc<HashMap<String, String>>>,
}

impl Readable {
    /// What has to have read a unit for it to be known. None when the reader is not there.
    fn by(&self, unit: &str) -> Option<&str> {
        let reader = self.reader.as_deref()?;
        Some(self.commands.as_ref().and_then(|all| all.get(unit)).map_or(reader, String::as_str))
    }
}

/// What has changed for a unit: files with their states now.
#[derive(Default)]
struct Changed<'a> {
    files: BTreeMap<&'a str, &'a str>,
    is_unread: bool,
    first: bool,
    /// The files of its folder, for a unit that is a folder.
    beside: Vec<(&'a str, &'a str)>,
}

impl Files {
    /// Looks at every file; only one whose size or time is another is read. `known` are the files the units have read, and
    /// `more` others that count, each with its state when it was read. What a build has made stands only in the tree that
    /// was built. A file that cannot be read, since another program holds it, keeps the state in which it was last known.
    pub fn look(&mut self, root: &Path, built: &Path, known: &Graph, more: &HashMap<String, String>) {
        let mut found = self.list(root).unwrap_or_else(|| self.walk(root));
        let there: HashSet<String> = found.iter().map(|(path, ..)| path.clone()).collect();
        let mut then: HashMap<&str, &str> =
            more.iter().map(|(path, state)| (path.as_str(), state.as_str())).collect();
        for (file, reads) in &known.reads {
            if let (Some(path), Some((state, _))) = (known.files.get(*file as usize), reads.first()) {
                then.insert(path, state);
            }
        }
        let hidden: Vec<&str> = then.keys().copied().filter(|path| !there.contains(*path)).collect();
        let metas: Vec<_> = hidden.par_iter().map(|path| std::fs::metadata(root.join(path))).collect();
        for (path, meta) in hidden.into_iter().zip(metas) {
            let meta = match meta {
                Err(_) if built != root && self.made.is(built, path) => std::fs::metadata(built.join(path)),
                meta => meta,
            };
            if let Ok(meta) = meta {
                found.push((path.to_string(), meta.len(), meta.modified().ok()));
            }
        }
        let look = |(path, size, changed): Found| {
            let ignored = !there.contains(&path);
            let before = self.seen.now.get(&path);
            let same = before.filter(|one| !one.held && one.size == size && one.changed == changed);
            if let Some(stamp) = same {
                let stamp = Stamp { ignored, ..stamp.clone() };
                return Some((path, stamp));
            }
            let read = match std::fs::read(root.join(&path)) {
                Err(error) if error.kind() == ErrorKind::NotFound && ignored => {
                    std::fs::read(built.join(&path))
                }
                read => read,
            };
            let (sha256, held) = match read {
                Ok(bytes) => (store::state(bytes), false),
                Err(error) if error.kind() == ErrorKind::NotFound => return None,
                Err(_) => {
                    let last =
                        before.map(|one| one.sha256.as_str()).or_else(|| then.get(path.as_str()).copied());
                    (last.unwrap_or_default().to_string(), true)
                }
            };
            Some((path, Stamp { size, changed, sha256, ignored, held }))
        };
        let now: HashMap<String, Stamp> = found.into_par_iter().filter_map(look).collect();
        if !self.seen.now.is_empty() {
            let new = now.iter().filter(|(path, stamp)| !stamp.ignored && !self.seen.now.contains_key(*path));
            let new: Vec<String> = new.map(|(path, _)| path.clone()).collect();
            if !new.is_empty() {
                Arc::make_mut(&mut self.seen.new).extend(new);
            }
        }
        self.seen.now = Arc::new(now);
    }

    /// The files in the known folders. None when there is anything new.
    fn list(&self, root: &Path) -> Option<Vec<Found>> {
        if self.folders.is_empty() {
            return None;
        }
        let of_one = |(folder, inside): &(PathBuf, Inside)| -> Option<Vec<Found>> {
            let mut found = Vec::new();
            // A folder that is gone has no files any more.
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    inside.folders.contains(&entry.file_name()).then_some(())?;
                } else if Language::counts(&entry.path()) && *inside.files.get(&entry.file_name())? {
                    found.push(seen(&entry.path(), root, entry.metadata())?);
                }
            }
            Some(found)
        };
        let found: Option<Vec<Vec<Found>>> = self.folders.par_iter().map(of_one).collect();
        Some(found?.concat())
    }

    /// The files git doesn't ignore.
    fn walk(&mut self, root: &Path) -> Vec<Found> {
        self.made = Made::default();
        let (files, folders) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        ignore::WalkBuilder::new(root).hidden(false).threads(8).build_parallel().run(|| {
            Box::new(|entry| {
                let Ok(entry) = entry else { return ignore::WalkState::Continue };
                if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                    folders.lock().unwrap_or_else(|broken| broken.into_inner()).push(entry.into_path());
                } else if Language::counts(entry.path())
                    && let Some(seen) = seen(entry.path(), root, entry.metadata())
                {
                    files.lock().unwrap_or_else(|broken| broken.into_inner()).push(seen);
                }
                ignore::WalkState::Continue
            })
        });
        let folders = folders.into_inner().unwrap_or_else(|broken| broken.into_inner());
        let files = files.into_inner().unwrap_or_else(|broken| broken.into_inner());
        let ours: HashSet<&str> = files.iter().map(|(path, ..)| path.as_str()).collect();
        let with_inside = |folder: PathBuf| {
            let mut inside = Inside::default();
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    inside.folders.insert(entry.file_name());
                } else if Language::counts(&path) {
                    let is_ours = below(&path, root).is_some_and(|path| ours.contains(path.as_str()));
                    inside.files.insert(entry.file_name(), is_ours);
                }
            }
            (folder, inside)
        };
        self.folders = folders.into_par_iter().map(with_inside).collect();
        // One that came in behind the walk is neither: it stays unknown, so that the next look walks again.
        for (folder, inside) in &mut self.folders {
            inside.files.retain(|name, is_ours| {
                let path = below(&folder.join(name), root);
                *is_ours || path.is_some_and(|path| self.made.is(root, &path))
            });
        }
        files
    }
}

impl Seen {
    /// The files that another program holds, so that nobody can say how they are now.
    pub fn held(&self) -> Vec<&str> {
        let held = self.now.iter().filter(|(_, stamp)| stamp.held);
        held.map(|(path, _)| path.as_str()).collect()
    }

    /// The states of a unit's files as one number each, added up, so that their order makes no difference: the numbers of
    /// the files are others in every store.
    fn contents<'a>(&self, graph: &'a Graph, wanted: impl Fn(&str) -> bool) -> HashMap<&'a str, u128> {
        let mut sums: Vec<Option<u128>> =
            graph.units.iter().map(|unit| wanted(&unit.path).then_some(0)).collect();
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
        graph.units.iter().zip(sums).filter_map(|(unit, sum)| Some((unit.path.as_str(), sum?))).collect()
    }

    /// The paths of the files there are now, without those that git ignores: what a build has made is read with the unit
    /// that needs it, and is none of its own.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.now.iter().filter(|(_, stamp)| !stamp.ignored).map(|(path, _)| path.as_str())
    }

    /// The paths of all files there are now.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.now.keys().map(String::as_str)
    }

    /// The hash of a file as it is now, if it is there.
    pub fn state(&self, file: &str) -> Option<&str> {
        self.now.get(file).map(|stamp| stamp.sha256.as_str())
    }

    /// The same for any file, also one that this tree has not read yet; empty when it is not there.
    pub fn state_now(&self, made: &mut Made, root: &Path, built: &Path, file: &str) -> String {
        if let Some(stamp) = self.now.get(file) {
            return stamp.sha256.clone();
        }
        let is_made = built != root && made.is(built, file);
        let read = std::fs::read(root.join(file));
        read.or_else(|error| if is_made { std::fs::read(built.join(file)) } else { Err(error) })
            .map_or_else(|_| String::new(), store::state)
    }

    /// The units that have to be read anew. One unit of each changed file goes first: the file itself when it is one, or
    /// else the one that reads the fewest files. Those that were never read, or by another reader, come after them: there
    /// can be thousands. Only one whose file came in just now goes first too.
    pub fn stale(&self, graph: &Graph, languages: &[Readable]) -> Vec<Stale> {
        let mut stale: HashMap<&str, Changed> = HashMap::new();
        let known: HashMap<&str, &str> =
            graph.units.iter().map(|unit| (unit.path.as_str(), unit.reader.as_str())).collect();
        for one in languages {
            for unit in &one.units {
                let is_read =
                    known.get(unit.as_str()).is_some_and(|by| one.by(unit).is_none_or(|now| now == *by));
                if let Some(stamp) = self.now.get(unit).filter(|stamp| !is_read && !stamp.held) {
                    let changed = stale.entry(unit).or_default();
                    changed.files.insert(unit, &stamp.sha256);
                    changed.is_unread = true;
                    // Somebody has just written it, and asks about it before all that the server has not come to yet.
                    changed.first = self.new.contains(unit);
                }
            }
            // What the build has given up is known no more. A database without a unit says nothing.
            if let Some(commands) = one.commands.as_ref().filter(|commands| !commands.is_empty()) {
                for unit in known.keys().filter(|unit| Language::of_unit(unit) == Some(one.language)) {
                    if !commands.contains_key(*unit) {
                        stale.entry(unit).or_default().files.insert(unit, "");
                    }
                }
            }
        }
        // A file that is new: the unit it belongs to has not looked at it.
        let looked_at: HashSet<&str> = graph
            .reads
            .keys()
            .filter_map(|file| graph.files.get(*file as usize))
            .map(String::as_str)
            .collect();
        let is_new = |(file, stamp): &(&String, &Stamp)| !stamp.held && !looked_at.contains(file.as_str());
        for (file, stamp) in self.now.iter().filter(is_new) {
            let of = Language::of(Path::new(file));
            let Some(one) = languages.iter().find(|one| Some(one.language) == of) else { continue };
            for unit in
                one.language.homes(file, &one.units).into_iter().filter(|unit| known.contains_key(unit))
            {
                let changed = stale.entry(unit).or_default();
                changed.files.insert(file, &stamp.sha256);
                changed.first = true;
            }
        }
        for (file, reads) in &graph.reads {
            let Some(file) = graph.files.get(*file as usize) else { continue };
            let state = self.now.get(file).map_or("", |stamp| stamp.sha256.as_str());
            let other = reads.iter().filter(|(sha256, _)| sha256 != state).flat_map(|(_, units)| units);
            let old: Vec<&super::graph::Unit> = other.map(|unit| &graph.units[*unit as usize]).collect();
            // Once anyone has read the file as it is now, its own functions are known and there is no hurry any more.
            let is_known = reads.iter().any(|(sha256, _)| sha256 == state);
            let own = old.iter().find(|unit| unit.path == *file);
            let first = own.or_else(|| old.iter().min_by_key(|unit| unit.reads)).filter(|_| !is_known);
            for unit in &old {
                let changed = stale.entry(&unit.path).or_default();
                changed.files.insert(file, state);
                changed.first |= first.is_some_and(|first| first.path == unit.path);
            }
        }
        // To what has changed come the files of the folder: one of them can be why a unit could not be read.
        for one in languages {
            if !one.units.iter().any(|unit| stale.contains_key(unit.as_str())) {
                continue;
            }
            for (file, stamp) in
                self.now.iter().filter(|(file, _)| Language::of_unit(file) == Some(one.language))
            {
                for unit in one.language.homes(file, &one.units) {
                    if let Some(changed) = stale.get_mut(unit) {
                        changed.files.insert(file, &stamp.sha256);
                        changed.beside.push((file, &stamp.sha256));
                    }
                }
            }
        }
        let contents = self.contents(graph, |unit| stale.contains_key(unit));
        let mut stale: Vec<Stale> = stale
            .into_iter()
            .filter_map(|(unit, changed)| {
                let language = Language::of_unit(unit)?;
                let reader =
                    languages.iter().find(|one| one.language == language).and_then(|one| one.by(unit));
                let mut all_changed = reader.unwrap_or_default().to_string();
                for (file, now) in &changed.files {
                    all_changed += &format!("\n{file}\t{now}");
                }
                let content = contents.get(unit).map(|sum| {
                    let mut beside = changed.beside;
                    beside.sort_unstable();
                    let mut all = format!("{}\n{sum:032x}", reader.unwrap_or_default());
                    for (file, now) in beside {
                        all += &format!("\n{file}\t{now}");
                    }
                    store::state(all)
                });
                Some(Stale {
                    language,
                    unit: unit.to_string(),
                    changed: changed.files.keys().map(|file| file.to_string()).collect(),
                    is_unread: changed.is_unread && !changed.first,
                    state: store::state(all_changed),
                    is_gone: changed.files.get(unit).is_some_and(|now| now.is_empty()),
                    first: changed.first,
                    reader: reader.unwrap_or_default().to_string(),
                    content,
                })
            })
            .collect();
        stale.sort_by(|a, b| a.unit.cmp(&b.unit));
        stale
    }
}

fn seen<E>(path: &Path, root: &Path, meta: Result<std::fs::Metadata, E>) -> Option<Found> {
    let (path, meta) = (below(path, root)?, meta.ok()?);
    Some((path, meta.len(), meta.modified().ok()))
}

/// The path from the root.
fn below(path: &Path, root: &Path) -> Option<String> {
    Some(path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/"))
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
            files.seen.now = found
                .iter()
                .map(|(path, size, changed)| {
                    let (size, changed, sha256) = (*size, *changed, String::new());
                    (path.clone(), Stamp { size, changed, sha256, ignored: false, held: false })
                })
                .collect::<HashMap<_, _>>()
                .into();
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
        put("src/b.cpp", "");
        assert_eq!(names(), [one("src/a.cpp", 5), one("src/b.cpp", 0)]);
        std::fs::remove_file(root.join("src/b.cpp")).unwrap();
        std::fs::create_dir_all(root.join("src/deep/er")).unwrap();
        put("src/deep/er/c.h", "1");
        assert_eq!(names(), [one("src/a.cpp", 5), one("src/deep/er/c.h", 1)]);
        std::fs::remove_file(root.join("src/a.cpp")).unwrap();
        assert_eq!(names(), [one("src/deep/er/c.h", 1)]);
    }

    #[test]
    fn one_unit_that_reads_what_changed_goes_first() {
        let folder = tempfile::tempdir().unwrap();
        let mut store = crate::facts::store::Store::open(&folder.path().join("facts.db")).unwrap();
        let unit = |name: &str, state: &str| format!("H\ta.h\t{state}\nH\t{name}\tsame\nZ\t{name}\twhole\n");
        let stamp = |state: &str| Stamp {
            size: 0,
            changed: None,
            sha256: state.to_string(),
            ignored: false,
            held: false,
        };
        let mut files = Files::default();
        Arc::make_mut(&mut files.seen.now).insert("a.h".into(), stamp("new"));
        for name in ["a.cpp", "b.cpp", "c.cpp"] {
            Arc::make_mut(&mut files.seen.now).insert(name.into(), stamp("same"));
            store.take(unit(name, "old").as_bytes()).unwrap();
        }
        let mut first = || {
            let stale = files.seen.stale(&Graph::load(&store, folder.path(), folder.path()).unwrap(), &[]);
            let answer = (stale.len(), stale.iter().filter(|unit| unit.first).count());
            store.take(unit(["c.cpp", "b.cpp", "a.cpp"][3 - stale.len()], "new").as_bytes()).unwrap();
            answer
        };
        assert_eq!([first(), first(), first()], [(3, 1), (2, 0), (1, 0)]);
    }

    #[test]
    fn what_a_build_has_made_is_looked_at_but_is_no_unit() {
        let folder = tempfile::tempdir().unwrap();
        for new in [".git", "made"] {
            std::fs::create_dir(folder.path().join(new)).unwrap();
        }
        for (path, text) in
            [(".gitignore", "made/\n"), ("go.mod", "module a\n"), ("made/go.mod", "module b\n")]
        {
            std::fs::write(folder.path().join(path), text).unwrap();
        }
        let mut store = super::super::store::Store::open(&folder.path().join(".git/facts.db")).unwrap();
        store.take("H\tgo.mod\t0\nH\tmade/go.mod\t0\nZ\tgo.mod\twhole\n".as_bytes()).unwrap();
        let read = Graph::load(&store, folder.path(), folder.path()).unwrap();
        let mut files = Files::default();
        files.look(folder.path(), folder.path(), &read, &HashMap::new());
        assert!(files.seen.now.contains_key("made/go.mod"));
        assert_eq!(Language::Go.units(files.seen.names()), ["go.mod"]);
    }

    #[test]
    fn what_git_ignores_is_no_news_the_next_time() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        for (file, text) in [(".gitignore", "made.h\n"), ("made.h", ""), ("a.cpp", "")] {
            std::fs::write(root.join(file), text).unwrap();
        }
        let mut files = Files::default();
        assert_eq!(files.walk(root).len(), 1);
        assert_eq!(files.list(root).map(|found| found.len()), Some(1), "nothing has come in");
        // As if it had been written behind the walk.
        files.folders[0].1.files.remove(std::ffi::OsStr::new("a.cpp"));
        assert!(files.list(root).is_none());
    }

    #[test]
    fn a_file_that_has_just_come_in_goes_before_those_nobody_has_read() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::write(root.join("old.lua"), "").unwrap();
        let store = crate::facts::store::Store::open(&root.join("facts.db")).unwrap();
        let graph = Graph::load(&store, root, root).unwrap();
        let mut files = Files::default();
        files.look(root, root, &graph, &HashMap::new());
        std::fs::write(root.join("new.lua"), "").unwrap();
        files.look(root, root, &graph, &HashMap::new());
        let units = Language::Lua.units(files.seen.names());
        let one = Readable { language: Language::Lua, units, reader: Some("one".into()), commands: None };
        let stale = files.seen.stale(&graph, &[one]);
        let first: Vec<(&str, bool)> = stale.iter().map(|one| (one.unit.as_str(), one.first)).collect();
        assert_eq!(first, [("new.lua", true), ("old.lua", false)]);
    }
}
