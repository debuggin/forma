//! Who calls a function, what it calls and how far a change of it reaches, as the compilers know it. The readers of the
//! languages write lines (see `store`); the store keeps each fact once; answers come from a graph in memory.
//!
//! Before an answer the files are looked at. What was read in another state than it has now is read anew: the answer
//! waits for one unit of each changed file, the others are read behind it and named until they are done.

mod answer;
mod diff;
mod files;
mod graph;
mod language;
mod made;
mod names;
mod places;
mod reader;
pub mod store;
mod trees;

pub use graph::Graph;
pub use language::{LANGUAGES, Language, Reader};
pub use places::Places;
pub use reader::Readers;
pub use trees::{Base, Trees};

use anyhow::Result;
use files::Files;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Instant;
use store::Store;

/// Gives the bytes of files as they were before a change, of those that were there.
pub type Old<'a> = dyn Fn(&[&String]) -> HashMap<String, Vec<u8>> + 'a;

pub struct Facts {
    shared: Arc<Shared>,
    files: Mutex<Files>,
    /// The tree whose build made the files that are not in git.
    built: PathBuf,
    /// The readers there are, each with the units its compile database names, when it goes by one.
    readers: Vec<(Reader, Option<Vec<String>>)>,
    reader: Option<Sender<reader::Order>>,
    names: Option<names::Watch>,
}

/// What the answers and the reading both know.
struct Shared {
    root: PathBuf,
    graph: RwLock<Arc<Graph>>,
    unread: Mutex<Unread>,
    read: Condvar,
}

#[derive(Default)]
struct Unread {
    /// Units that are being read or wait for it.
    waiting: BTreeSet<String>,
    failed: Vec<Failed>,
}

/// A unit that could not be read in the state it has.
struct Failed {
    unit: String,
    state: String,
    why: String,
}

impl Facts {
    /// The facts on the tree at `root`, kept in the file `store`. Without readers a changed file is only named.
    pub fn open(store: &Path, root: &Path, readers: Option<Readers>) -> Result<Self> {
        let store = Store::open(store)?;
        let root = &Self::real(root);
        let shared = Arc::new(Shared {
            root: root.to_path_buf(),
            graph: RwLock::new(Arc::new(Graph::load(&store, root)?)),
            unread: Mutex::default(),
            read: Condvar::new(),
        });
        let built = readers.as_ref().map_or(root.clone(), |readers| Self::real(&readers.built));
        let all = readers.iter().flat_map(|readers| &readers.all);
        let all = all.map(|one| Ok((one.clone(), one.listed(root)?))).collect::<Result<_>>()?;
        let names = readers.as_ref().and_then(|readers| {
            let (before, places) = (readers.before.as_deref(), readers.places.clone());
            Some(names::Watch::new(readers.names.clone()?, (root, &built), &readers.folder, before, places))
        });
        let reader = readers.map(|readers| {
            let (order, orders) = channel();
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("facts".into())
                .spawn(move || readers.serve(store, &shared, &orders))
                .map(|_| order)
        });
        Ok(Self { shared, files: Mutex::default(), built, readers: all, reader: reader.transpose()?, names })
    }

    /// Of the function written in these lines of a file: who calls it, what it calls, how far a change reaches and what
    /// of that is not known. Of a type: who builds and names it, and where its fields are written and read. Nothing
    /// when no compiler has told of either there, but for why it could not. After that what is tied to it by name.
    /// What has changed is waited for `until` then at most, which is one time for the whole of a question, however many
    /// functions it is about.
    pub fn answer(&self, file: &Path, first: usize, last: usize, until: Instant) -> Option<String> {
        let file = Self::real(file);
        let mut out = self.by_calls(&file, first, last, until).unwrap_or_default();
        if let (Some(names), Some(path)) = (self.known(), self.path(&file)) {
            out += &names.answer(&self.graph(), &path, first, last);
        }
        (!out.is_empty()).then_some(out)
    }

    /// Who uses what is made in these lines and known by a name, as a table or a setting.
    pub fn answer_lines(&self, file: &Path, lines: &[usize], until: Instant) -> Option<String> {
        self.renew(&|_| false, until);
        let out = self.known()?.answer_lines(&self.graph(), &self.path(&Self::real(file))?, lines);
        (!out.is_empty()).then_some(out)
    }

    fn known(&self) -> Option<names::Known> {
        self.names.as_ref().map(names::Watch::known)
    }

    /// The path of a file from the root.
    fn path(&self, file: &Path) -> Option<String> {
        Some(file.strip_prefix(&self.shared.root).ok()?.to_string_lossy().replace('\\', "/"))
    }

    /// The file as the disk names it, for on Windows and macOS any case will do. The root is named so too.
    fn real(file: &Path) -> PathBuf {
        file.canonicalize().map_or_else(|_| file.to_path_buf(), |real| trees::plain(&real))
    }

    fn by_calls(&self, file: &Path, first: usize, last: usize, until: Instant) -> Option<String> {
        let changed = self.renew(&|one| Some(one) == Language::of(file), until);
        let language = Language::of(file)?;
        if self.reader.is_some() && !self.readers.iter().any(|(known, _)| known.language == language) {
            return Some(format!(
                "callers and callees are not known: no reader for {} is set up\n",
                language.name()
            ));
        }
        let graph = self.graph();
        let function = graph.function_at(file, first, last).map(|function| graph.answer(function));
        let answer =
            function.or_else(|| graph.type_at(file, first, last).map(|id| graph.answer_type(id, last)));
        match (answer, changed) {
            (Some(answer), Some(changed)) => Some(answer + &changed),
            (None, None) => {
                let why = graph.why_unknown(file, first, last)?;
                Some(format!("callers and callees are not known: {why}\n"))
            }
            (answer, changed) => answer.or(changed),
        }
    }

    /// Which functions, types and fields a diff in git's form has changed that are used where it has changed nothing. The
    /// diff has to lead to the files as they are now; `old` gives files as they were before.
    pub fn untouched(&self, diff: &str, old: &Old, until: Instant) -> String {
        let changed = self.renew(&|_| true, until);
        let graph = self.graph();
        let mut out = graph.untouched(diff);
        if let Some(names) = self.known() {
            out += &names.untouched(&graph, &diff::changes(diff), &graph.exports_in(diff), old);
        }
        out + &changed.unwrap_or_default()
    }

    /// For each line of a file the name of the innermost function it stands in.
    pub fn functions_at(&self, file: &Path, lines: &[usize], until: Instant) -> Vec<Option<String>> {
        let file = Self::real(file);
        self.renew(&|language| Some(language) == Language::of(&file), until);
        let graph = self.graph();
        graph
            .functions_at(&file, lines)
            .into_iter()
            .map(|function| function.map(|id| graph.short(id)))
            .collect()
    }

    /// The tree these facts are on.
    pub fn root(&self) -> &Path {
        &self.shared.root
    }

    pub fn graph(&self) -> Arc<Graph> {
        self.shared.graph.read().unwrap_or_else(|broken| broken.into_inner()).clone()
    }

    /// Has read anew what has changed, and says what of it is not read yet in the languages that are asked for. Only for
    /// these an answer waits.
    fn renew(&self, asked: &dyn Fn(Language) -> bool, until: Instant) -> Option<String> {
        let shared = &self.shared;
        let (stale, held, mut unread) = loop {
            let graph = self.graph();
            let (stale, held) = {
                let mut files = self.files.lock().unwrap_or_else(|broken| broken.into_inner());
                let last = self.names.as_ref().map(names::Watch::last).unwrap_or_default();
                files.look(&shared.root, &self.built, &graph, last.files());
                if let Some(names) = &self.names {
                    names.renew(&files);
                }
                let readable = |(reader, listed): &(Reader, Option<Vec<String>>)| {
                    let language = reader.language;
                    let units = listed.clone().unwrap_or_else(|| language.units(files.names()));
                    files::Readable { language, units, reader: reader.identity() }
                };
                let languages: Vec<files::Readable> = self.readers.iter().map(readable).collect();
                let mut held = files.held();
                held.retain(|file| Language::of_unit(file).is_some_and(asked));
                held.sort_unstable();
                let more =
                    if held.len() > 4 { format!(" and {} more", held.len() - 4) } else { String::new() };
                let held = held[..held.len().min(4)].join(", ") + &more;
                (files.stale(&graph, &languages), held)
            };
            let held =
                (!held.is_empty()).then(|| format!("not looked at, for another program holds it: {held}\n"));
            if stale.is_empty() {
                return held;
            }
            let unread = shared.unread.lock().unwrap_or_else(|broken| broken.into_inner());
            // A new graph comes first and then its units leave those that wait. With another graph than this one they may
            // have left already, and would be read once more.
            if Arc::ptr_eq(&graph, &self.graph()) {
                break (stale, held, unread);
            }
        };
        if let Some(reader) = &self.reader {
            let new = |unit: &&files::Stale| {
                !unread.waiting.contains(&unit.unit)
                    && !unread.failed.iter().any(|one| one.unit == unit.unit && one.state == unit.state)
            };
            let mut order: Vec<files::Stale> = stale.iter().filter(new).cloned().collect();
            if !order.is_empty() {
                order.sort_by_key(|unit| !unit.first);
                unread.waiting.extend(order.iter().map(|unit| unit.unit.clone()));
                // The thread ends only with this value.
                let _ = reader.send(order);
            }
            let first = |unread: &Unread| {
                let mut wanted = stale.iter().filter(|unit| unit.first && asked(unit.language));
                wanted.any(|unit| unread.waiting.contains(&unit.unit))
            };
            while first(&unread) && Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now());
                unread =
                    shared.read.wait_timeout(unread, left).unwrap_or_else(|broken| broken.into_inner()).0;
            }
        }
        let of = stale.iter().filter(|unit| asked(unit.language));
        let why = |unit: &files::Stale| unread.failed.iter().find(|one| one.unit == unit.unit);
        let (failed, open): (Vec<&files::Stale>, Vec<&files::Stale>) = of
            .filter(|unit| {
                self.reader.is_none() || unread.waiting.contains(&unit.unit) || why(unit).is_some()
            })
            .partition(|unit| !unread.waiting.contains(&unit.unit) && why(unit).is_some());
        let mut out = held.unwrap_or_default();
        if !open.is_empty() {
            let because: BTreeSet<&str> = open.iter().map(|unit| unit.because.as_str()).collect();
            let because: Vec<&str> = because.into_iter().take(4).collect();
            out += &format!(
                "not read yet: {} whose files or reader have changed ({})\n",
                answer::number(open.len(), "source"),
                because.join(", ")
            );
        }
        // Most often many have one reason.
        let mut reasons: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for unit in failed {
            reasons.entry(&why(unit).expect("it failed").why).or_default().push(&unit.unit);
        }
        for (why, units) in reasons {
            let more = if units.len() > 2 { format!(" and {} more", units.len() - 2) } else { String::new() };
            out +=
                &format!("not read as it is now: {}{more}: {why}\n", units[..units.len().min(2)].join(", "));
        }
        (!out.is_empty()).then_some(out)
    }
}
