//! Who calls a function, what it calls and how far a change of it reaches, as the compilers know it. The readers of the
//! languages write lines (see `store`); the store keeps each fact once; answers come from a graph in memory.
//!
//! Before an answer the files are looked at. What was read in another state than it has now is read anew: the answer
//! waits for one unit of each changed file, the others are read behind it and named until they are done.

mod answer;
mod diff;
mod files;
mod graph;
mod places;
mod reader;
pub mod store;
mod trees;

pub use graph::Graph;
pub use places::Places;
pub use reader::Reader;
pub use trees::{Base, Trees};

use anyhow::Result;
use files::Files;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};
use store::Store;

/// An agent waits this long at most for what has changed.
const PATIENCE: Duration = Duration::from_secs(20);

pub struct Facts {
    shared: Arc<Shared>,
    files: Mutex<Files>,
    /// The tree whose build made the headers that are not in git.
    built: PathBuf,
    /// The sources the compile database names.
    units: Vec<String>,
    reader: Option<Sender<reader::Order>>,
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
    /// Units the reader could not read in the state they have, with that state.
    failed: Vec<(String, String)>,
}

impl Facts {
    /// The facts on the tree at `root`, kept in the file `store`; `built` is the tree that has the headers a build
    /// makes, most often the same. Without a reader a changed file is only named.
    pub fn open(store: &Path, root: &Path, built: &Path, reader: Option<Reader>) -> Result<Self> {
        let store = Store::open(store)?;
        let shared = Arc::new(Shared {
            root: root.to_path_buf(),
            graph: RwLock::new(Arc::new(Graph::load(&store, root)?)),
            unread: Mutex::default(),
            read: Condvar::new(),
        });
        let units = reader.as_ref().map(|reader| reader.units(root)).transpose()?.unwrap_or_default();
        let reader = reader.map(|reader| {
            let (order, orders) = channel();
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("facts".into())
                .spawn(move || reader.serve(store, &shared, &orders))
                .map(|_| order)
        });
        Ok(Self {
            shared,
            files: Mutex::default(),
            built: built.to_path_buf(),
            units,
            reader: reader.transpose()?,
        })
    }

    /// Of the function written in these lines of a file: who calls it, what it calls, how far a change reaches and what
    /// of that is not known. Of a type: who builds and names it, and where its fields are written and read. Nothing
    /// when no compiler has told of either there.
    pub fn answer(&self, file: &Path, first: usize, last: usize) -> Option<String> {
        let changed = self.renew();
        let graph = self.graph();
        let function = graph.function_at(file, first, last).map(|function| graph.answer(function));
        let answer =
            function.or_else(|| graph.type_at(file, first, last).map(|id| graph.answer_type(id, last)));
        match (answer, changed) {
            (Some(answer), Some(changed)) => Some(answer + &changed),
            (answer, changed) => answer.or(changed),
        }
    }

    /// Which functions, types and fields a diff in git's form has changed that are used where it has changed nothing. The
    /// diff has to lead to the files as they are now.
    pub fn untouched(&self, diff: &str) -> String {
        let changed = self.renew();
        self.graph().untouched(diff) + &changed.unwrap_or_default()
    }

    /// For each line of a file the name of the innermost function it stands in.
    pub fn functions_at(&self, file: &Path, lines: &[usize]) -> Vec<Option<String>> {
        self.renew();
        let graph = self.graph();
        graph
            .functions_at(file, lines)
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

    /// Has read anew what has changed, and says what of it is not read yet.
    fn renew(&self) -> Option<String> {
        let shared = &self.shared;
        let (stale, mut unread) = loop {
            let graph = self.graph();
            let stale = {
                let mut files = self.files.lock().unwrap_or_else(|broken| broken.into_inner());
                files.look(&shared.root, &self.built, &graph);
                files.stale(&graph, &self.units)
            };
            if stale.is_empty() {
                return None;
            }
            let unread = shared.unread.lock().unwrap_or_else(|broken| broken.into_inner());
            // A new graph comes first and then its units leave those that wait. With another graph than this one they may
            // have left already, and would be read once more.
            if Arc::ptr_eq(&graph, &self.graph()) {
                break (stale, unread);
            }
        };
        if let Some(reader) = &self.reader {
            let new = |unit: &&files::Stale| {
                !unread.waiting.contains(&unit.unit)
                    && !unread.failed.contains(&(unit.unit.clone(), unit.state.clone()))
            };
            let mut order: Vec<files::Stale> = stale.iter().filter(new).cloned().collect();
            if !order.is_empty() {
                order.sort_by_key(|unit| !unit.first);
                unread.waiting.extend(order.iter().map(|unit| unit.unit.clone()));
                // The thread ends only with this value.
                let _ = reader.send(order);
            }
            let until = Instant::now() + PATIENCE;
            let first =
                |unread: &Unread| stale.iter().any(|unit| unit.first && unread.waiting.contains(&unit.unit));
            while first(&unread) && Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now());
                unread =
                    shared.read.wait_timeout(unread, left).unwrap_or_else(|broken| broken.into_inner()).0;
            }
        }
        let open: Vec<&files::Stale> = stale
            .iter()
            .filter(|unit| {
                self.reader.is_none()
                    || unread.waiting.contains(&unit.unit)
                    || unread.failed.iter().any(|(name, _)| *name == unit.unit)
            })
            .collect();
        if open.is_empty() {
            return None;
        }
        let because: BTreeSet<&str> = open.iter().map(|unit| unit.because.as_str()).collect();
        let because: Vec<&str> = because.into_iter().take(4).collect();
        Some(format!(
            "not read yet: {} whose files have changed ({})\n",
            answer::number(open.len(), "source"),
            because.join(", ")
        ))
    }
}
