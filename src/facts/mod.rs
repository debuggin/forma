//! Who calls a function, what it calls and how far a change of it reaches, as the compilers know it. The readers of the
//! languages write lines (see `store`); the store keeps each fact once; answers come from a graph in memory.
//!
//! Before an answer the files are looked at. What was read in another state than it has now is read anew behind the
//! answers. None waits for it: they come from what was read last, and say what of it is behind.

mod answer;
mod commands;
mod diff;
mod files;
mod graph;
mod language;
mod made;
mod names;
mod places;
mod reader;
mod states;
pub mod store;
mod trees;
mod words;

pub use answer::Lines;
pub use diff::Both;
pub use graph::Graph;
pub use language::{LANGUAGES, Language, Reader};
pub use places::{Places, start as start_reader};
pub use reader::Readers;
pub use trees::{Base, Known, Projects, Trees, working_tree};
pub use words::Now;

use crate::holders;
use anyhow::Result;
use commands::Commands;
use files::{Files, Seen};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, RwLock, RwLockReadGuard, Weak};
use std::time::Instant;
use store::Store;
use words::{Code, Names};

/// Gives the bytes of files as they were before a change, of those that were there.
pub type Old<'a> = dyn Fn(&[&String]) -> HashMap<String, Vec<u8>> + 'a;

/// Stands before an answer that rests on less than there is.
const SO_FAR: &str = "without that, ";

/// What a question is about.
#[derive(Default)]
struct About {
    languages: BTreeSet<Language>,
    /// The files it shows, by their paths from the root.
    files: BTreeSet<String>,
    /// The bare names of the functions and types it tells of.
    names: BTreeSet<String>,
}

impl About {
    fn one(file: &Path, path: Option<String>, name: Option<&str>) -> Self {
        let language = Language::of(file);
        let names = name.map(|name| answer::word(language, name).to_string());
        Self {
            languages: language.into_iter().collect(),
            files: path.into_iter().collect(),
            names: names.into_iter().collect(),
        }
    }

    /// Whether one of these names stands in a file as it is now.
    fn stands_in(&self, file: &Path) -> bool {
        let Ok(bytes) = std::fs::read(file) else { return false };
        let text = String::from_utf8_lossy(&bytes);
        let is_sign = |sign: char| sign.is_alphanumeric() || sign == '_';
        text.split(|sign| !is_sign(sign)).any(|word| self.names.contains(word))
            // Those of the shell can have other signs.
            || self.names.iter().any(|name| !name.chars().all(is_sign) && text.contains(name.as_str()))
    }
}

/// What of a tree is not read as it is now, in the languages a question is about.
#[derive(Default)]
struct Behind {
    /// Files another program holds.
    held: Vec<String>,
    open: Vec<files::Stale>,
    /// Those that could not be read, by the reason: most often many have one.
    failed: BTreeMap<String, Vec<files::Stale>>,
}

impl Behind {
    fn is_empty(&self) -> bool {
        self.held.is_empty() && self.open.is_empty() && self.failed.is_empty()
    }
}

/// A function as it is written in a file.
pub struct Written<'a> {
    pub file: &'a Path,
    pub first: usize,
    pub last: usize,
    pub name: &'a str,
}

/// What the graph has in some lines of a file.
enum Found {
    Function(u32),
    Type(u32),
    Value(u32),
    /// No compiler has told of anything there.
    Nothing,
}

/// Where the names of these functions stand in a tree of which nothing is known yet. One line for each.
pub fn by_name(root: &Path, asked: &[Written]) -> Vec<String> {
    let root = Facts::real(root);
    let named = |one: &Written| {
        let (file, code) = (Facts::real(one.file), Code::of(one.file)?);
        let path = file.strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/");
        Some((code, answer::word(Language::of(one.file), one.name).to_string(), path))
    };
    let named: Vec<_> = asked.iter().map(named).collect();
    let mut names = Names::default();
    named.iter().flatten().for_each(|(code, name, _)| names.add(*code, name, false));
    let now = Now::of_unread(&root, &names);
    let line = |(one, named): (&Written, &Option<(Code, String, String)>)| {
        let Some((code, name, path)) = named else { return String::new() };
        let own = (path.as_str(), one.first as u32, one.last as u32);
        answer::untold("", &now.places(*code, name, own, &HashSet::new()))
    };
    asked.iter().zip(&named).map(line).collect()
}

pub struct Facts {
    shared: Arc<Shared>,
    /// The tree whose build made the files that are not in git.
    built: PathBuf,
    reader: Option<Sender<reader::Order>>,
    names: Option<names::Watch>,
}

/// A reader with the commands of the build, when it goes by them.
type Configured = (Reader, Option<Mutex<Commands>>);

/// What the answers and the reading both know.
struct Shared {
    root: PathBuf,
    readers: RwLock<Vec<Configured>>,
    /// Only one looks at the files at a time. Whoever wants to know what was seen last reads `seen` and waits for no disk.
    files: Mutex<Files>,
    seen: RwLock<Seen>,
    graph: RwLock<Arc<Graph>>,
    unread: Mutex<Unread>,
    /// When the files were last looked at, by the beginning of it, and for which graph: another one can name more files.
    looked: Mutex<Option<(Instant, Weak<Graph>)>>,
    /// Told whenever fewer units wait.
    read: Condvar,
}

impl Shared {
    fn readers(&self) -> RwLockReadGuard<'_, Vec<Configured>> {
        self.readers.read().unwrap_or_else(|broken| broken.into_inner())
    }

    /// The new languages are prepared before the lock is taken. The same thread keeps reading this tree.
    fn add_readers(&self, readers: impl Iterator<Item = Reader>, built: &Path, folder: &Path) -> Result<()> {
        let more = configured(readers, &self.root, built, folder)?;
        self.readers.write().unwrap_or_else(|broken| broken.into_inner()).extend(more);
        Ok(())
    }

    fn seen(&self) -> Seen {
        self.seen.read().unwrap_or_else(|broken| broken.into_inner()).clone()
    }
}

/// Reads the commands of the build for the readers that go by them.
fn configured(
    readers: impl Iterator<Item = Reader>,
    root: &Path,
    built: &Path,
    folder: &Path,
) -> Result<Vec<Configured>> {
    let one = |mut reader: Reader| {
        let Some(from) = &reader.database else { return Ok((reader, None)) };
        let copy = folder.join(reader.language.key());
        let commands = Commands::new(from, built, root, copy.clone(), reader.language == Language::Cpp)?;
        reader.database = Some(copy);
        Ok((reader, Some(Mutex::new(commands))))
    };
    readers.map(one).collect()
}

#[derive(Default)]
struct Unread {
    /// Units that are being read or wait for it.
    waiting: BTreeSet<String>,
    /// Sources named in a question, including those already given to a reader.
    wanted: BTreeSet<String>,
    failed: Vec<Failed>,
    /// Somebody has asked about one of those that wait.
    is_asked: bool,
}

impl Unread {
    /// This unit waits no more.
    fn is_done(&mut self, unit: &str) {
        self.waiting.remove(unit);
        self.wanted.remove(unit);
        self.is_asked &= !self.waiting.is_empty();
    }
}

/// A unit that could not be read in the state it has.
struct Failed {
    unit: String,
    state: String,
    why: String,
}

impl Facts {
    /// The facts on the tree at `root`, kept in this store. Without readers a changed file is only named.
    pub fn open(store: Store, root: &Path, mut readers: Option<Readers>) -> Result<Self> {
        let root = &Self::real(root);
        let built = readers.as_ref().map_or(root.clone(), |readers| Self::real(&readers.built));
        // Without the commands of the build nothing else is worth reading.
        let known = match &mut readers {
            Some(readers) => configured(readers.all.drain(..), root, &built, &readers.folder)?,
            None => Vec::new(),
        };
        let shared = Arc::new(Shared {
            root: root.to_path_buf(),
            readers: RwLock::new(known),
            files: Mutex::default(),
            seen: RwLock::default(),
            graph: RwLock::new(Arc::new(Graph::load(&store, root, &built)?)),
            unread: Mutex::default(),
            looked: Mutex::default(),
            read: Condvar::new(),
        });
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
        Ok(Self { shared, built, reader: reader.transpose()?, names })
    }

    /// Of the function written in these lines of a file: who calls it, what it calls, how far a change reaches and what
    /// of that is not known. Of a type: who builds and names it, and where its fields are written and read. Nothing
    /// when no compiler has told of either there, but for why it could not. After that what is tied to it by name.
    pub fn answer(&self, file: &Path, first: usize, last: usize, since: Instant) -> Option<String> {
        let file = Self::real(file);
        let (behind, about, by_calls) = self.by_calls(&file, first, last, since);
        let by_name = match (self.known(), self.path(&file)) {
            (Some(names), Some(path)) => names.answer(&self.graph(), &path, first, last),
            _ => String::new(),
        };
        let mut told = by_calls.unwrap_or_default();
        let late = self.say(&behind, &about, &(told.clone() + &by_name));
        if let Some(late) = late {
            let so_far = if told.is_empty() { "" } else { SO_FAR };
            told = late + so_far + &told;
        }
        told += &by_name;
        (!told.is_empty()).then_some(told)
    }

    /// Of each function written in these lines of these files who calls it, in one line;
    /// and before that what of all this is behind. The lines come with the name the text itself gives the function.
    pub fn callers(&self, asked: &[Written], since: Instant) -> (Option<String>, Vec<Option<String>>) {
        let files: Vec<PathBuf> = asked.iter().map(|one| Self::real(one.file)).collect();
        let mut about = About::default();
        for (file, one) in files.iter().zip(asked) {
            let of = About::one(file, self.path(file), Some(one.name));
            about.languages.extend(of.languages);
            about.files.extend(of.files);
            about.names.extend(of.names);
        }
        let behind = self.renew(&about, since);
        let asked: Vec<Written> =
            files.iter().zip(asked).map(|(file, one)| Written { file, ..*one }).collect();
        let (graph, found, now) = self.look_up(&asked);
        let told = asked.iter().zip(&found).map(|(one, found)| match found {
            Found::Function(id) => {
                about.files.extend(graph.used_before(*id, &now).into_iter().map(String::from));
                Some(graph.callers_in_short(*id, &now))
            }
            Found::Value(id) => Some(graph.answer_value(*id, &now)),
            Found::Type(_) => None,
            Found::Nothing => self.untold(&graph, one, &now, &behind),
        });
        let told: Vec<Option<String>> = told.collect();
        let shown: String = told.iter().flatten().map(String::as_str).collect();
        (self.say(&behind, &about, &shown), told)
    }

    /// What there is of these functions and types, and where their names stand in code that is not read.
    fn look_up(&self, asked: &[Written]) -> (Arc<Graph>, Vec<Found>, Now) {
        let graph = self.graph();
        let mut names = Names::default();
        let mut found = Vec::new();
        for one in asked {
            let state = self.path(one.file).and_then(|path| self.state(&path));
            let name = Some(one.name.to_string()).filter(|name| !name.is_empty());
            let lines = answer::Lines { first: one.first, last: one.last, state, name };
            let here = graph
                .function_at(one.file, &lines)
                .map(Found::Function)
                .or_else(|| graph.type_at(one.file, &lines).map(Found::Type))
                .or_else(|| graph.value_at(one.file, &lines).map(Found::Value))
                .unwrap_or(Found::Nothing);
            let name = match here {
                Found::Function(id) => graph.word_of_function(id),
                Found::Type(id) | Found::Value(id) => graph.word_of_thing(id),
                Found::Nothing => answer::word(Language::of(one.file), one.name),
            };
            if let Some(code) = Code::of(one.file).filter(|_| !name.is_empty()) {
                names.add(code, name, !matches!(here, Found::Nothing));
            }
            found.push(here);
        }
        let now = Now::new(&graph, self.shared.seen(), &self.built, &names);
        (graph, found, now)
    }

    /// What is said of lines of which no compiler has told: why, once all is read, and where the name stands.
    fn untold(&self, graph: &Graph, one: &Written, now: &Now, behind: &Behind) -> Option<String> {
        let (code, path) = (Code::of(one.file)?, self.path(one.file)?);
        let name = answer::word(Language::of(one.file), one.name);
        if name.is_empty() {
            return None;
        }
        let has_reader = Language::of(one.file).is_some_and(|language| self.reads(language));
        let why = (has_reader && behind.is_empty())
            .then(|| graph.why_unknown(one.file, one.first, one.last))
            .flatten()
            .unwrap_or("no compiler has told who calls it");
        let own = (path.as_str(), one.first as u32, one.last as u32);
        Some(answer::untold(why, &now.places(code, name, own, &HashSet::new())))
    }

    /// Whether there is a reader for a language. Without any the facts are taken as they are.
    fn reads(&self, language: Language) -> bool {
        self.reader.is_none() || self.shared.readers().iter().any(|(known, _)| known.language == language)
    }

    /// Who uses what is made in these lines and known by a name, as a table or a setting.
    pub fn answer_lines(&self, file: &Path, lines: &[usize], since: Instant) -> Option<String> {
        self.renew(&About::default(), since);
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

    /// What is behind, what the question is about, and what the compiler has told.
    fn by_calls(
        &self,
        file: &Path,
        first: usize,
        last: usize,
        since: Instant,
    ) -> (Behind, About, Option<String>) {
        let mut name = None;
        if let (Some(language), Ok(text)) = (holders::language(file), std::fs::read(file)) {
            let all = holders::known(language, &text);
            let here = all.iter().find(|one| one.first == first && one.last == last);
            name = here.map(|one| one.name.clone());
        }
        let mut about = About::one(file, self.path(file), name.as_deref());
        let mut behind = self.renew(&about, since);
        if Language::of(file).is_some_and(|language| !self.reads(language)) {
            // The search reports the missing tool once, even for hits outside a function.
            behind = Behind::default();
        }
        let one = Written { file, first, last, name: name.as_deref().unwrap_or_default() };
        let (graph, found, now) = self.look_up(std::slice::from_ref(&one));
        let answer = match found[0] {
            Found::Function(id) => {
                about.files.extend(graph.used_before(id, &now).into_iter().map(String::from));
                Some(graph.answer(id, &now))
            }
            Found::Type(id) => Some(graph.answer_type(id, last, &now)),
            Found::Value(id) => Some(graph.answer_value(id, &now)),
            Found::Nothing => self.untold(&graph, &one, &now, &behind),
        };
        (behind, about, answer)
    }

    /// Which functions, types and fields a diff in git's form has changed that are used where it has changed nothing. The
    /// diff has to lead to the files as they are now; `old` gives files as they were before.
    pub fn untouched(&self, diff: &str, old: &Old) -> String {
        let changes = diff::changes(diff);
        let mut about = About { languages: LANGUAGES.into(), ..About::default() };
        for (path, change) in &changes {
            let file = self.shared.root.join(path);
            if let (Some(language), Ok(text)) = (holders::language(&file), std::fs::read(&file)) {
                let all = holders::known(language, &text);
                let names = change.new.iter().filter_map(|line| holders::at(&all, *line));
                about.names.extend(names.map(|one| answer::word(Language::of(&file), &one.name).to_string()));
            }
            about.files.insert(path.clone());
        }
        let behind = self.renew(&about, Instant::now());
        let graph = self.graph();
        let before = old(&changes.keys().collect::<Vec<_>>());
        let now = changes.keys().filter_map(|path| Some((path.clone(), self.state(path)?)));
        let was = before.iter().map(|(path, text)| (path.clone(), store::state(text)));
        let mut both = Both { now: now.collect(), was: was.collect(), names: HashMap::new() };
        for path in graph.between(&changes, &both) {
            let Some(language) = holders::language(Path::new(&path)) else { continue };
            let text = std::fs::read(self.shared.root.join(&path)).ok();
            let sides = [(text.as_ref(), &changes[&path].new), (before.get(&path), &changes[&path].old)];
            let names = sides.into_iter().filter_map(|(text, lines)| Some((text?, lines)));
            let names = names.flat_map(|(text, lines)| {
                let all = holders::known(language, text);
                let named = |line: &usize| {
                    let one = holders::at(&all, *line)?;
                    Some(answer::word(Language::of(Path::new(&path)), &one.name).to_string())
                };
                lines.iter().filter_map(named).collect::<Vec<_>>()
            });
            both.names.insert(path.clone(), names.collect());
        }
        let changed = graph.changed(&changes, &both);
        let mut names = Names::default();
        for (file, name) in graph.names_of(&changed) {
            graph.code(file).into_iter().for_each(|code| names.add(code, name, true));
        }
        let now = Now::new(&graph, self.shared.seen(), &self.built, &names);
        let mut out = graph.untouched_by(&changes, &changed, &both, &now);
        if let Some(names) = self.known() {
            out += &names.untouched(&graph, &changes, &graph.exports_in(&changed), old);
        }
        // What is not read yet comes first, so that no number is taken for the last word.
        self.say(&behind, &about, &out).map_or(out.clone(), |late| late + SO_FAR + &out)
    }

    /// The SHA-256 of a file as it is now.
    fn state(&self, path: &str) -> Option<String> {
        self.shared.seen().state(path).filter(|state| !state.is_empty()).map(String::from)
    }

    /// For each line of a file the name of the innermost function it stands in.
    pub fn functions_at(&self, file: &Path, lines: &[usize]) -> Vec<Option<String>> {
        let file = Self::real(file);
        self.renew(&About::one(&file, self.path(&file), None), Instant::now());
        let graph = self.graph();
        graph
            .functions_at(&file, lines)
            .into_iter()
            .map(|function| function.map(|id| graph.short(id)))
            .collect()
    }

    /// Whether somebody has looked at the files since then and nothing is left to read.
    pub fn is_up_to_date(&self, since: Instant) -> bool {
        let looked = self.shared.looked.lock().unwrap_or_else(|broken| broken.into_inner()).clone();
        let unread = self.shared.unread.lock().unwrap_or_else(|broken| broken.into_inner());
        looked.is_some_and(|(at, _)| at >= since) && unread.waiting.is_empty()
    }

    /// Reads what has changed, and what changes meanwhile, and returns when all is read. No answer waits for this.
    pub fn update(&self) {
        let start = Instant::now();
        let mut ordered = BTreeSet::new();
        loop {
            let (_, new) = self.look(&About::default(), Instant::now());
            // What is behind again in the state in which it was just read would be read for ever.
            if !new.is_empty() && new.iter().all(|one| ordered.contains(one)) {
                tracing::error!("read twice in one state: {}", new[0].0);
                return;
            }
            ordered.extend(new);
            let unread = self.shared.unread.lock().unwrap_or_else(|broken| broken.into_inner());
            if unread.waiting.is_empty() || self.reader.is_none() {
                if !ordered.is_empty() {
                    let (count, took) =
                        (answer::number(ordered.len(), "source"), start.elapsed().as_secs_f32());
                    tracing::info!("{} is up to date: {count} in {took:.1} s", self.root().display());
                }
                return;
            }
            let is_waiting = |unread: &mut Unread| !unread.waiting.is_empty();
            drop(self.shared.read.wait_while(unread, is_waiting));
        }
    }

    /// The tree these facts are on.
    pub fn root(&self) -> &Path {
        &self.shared.root
    }

    pub fn graph(&self) -> Arc<Graph> {
        self.shared.graph.read().unwrap_or_else(|broken| broken.into_inner()).clone()
    }

    /// Has read anew what has changed, and gives what of it is not read yet in the languages that are asked for. It waits
    /// for nothing. A question that began at `since` looks at the files once, however often it comes here.
    fn renew(&self, about: &About, since: Instant) -> Behind {
        let (behind, _) = self.look(about, since);
        if let Some(names) = &self.names {
            names.ask();
        }
        behind
    }

    /// The same, with the units that are read from now on, each in its state.
    fn look(&self, about: &About, since: Instant) -> (Behind, Vec<(String, String)>) {
        let shared = &self.shared;
        let (stale, held, mut unread) = loop {
            let graph = self.graph();
            let (stale, held) = {
                let mut looking = shared.files.lock().unwrap_or_else(|broken| broken.into_inner());
                let looked = || shared.looked.lock().unwrap_or_else(|broken| broken.into_inner());
                let last = looked().clone();
                if last.is_none_or(|(at, of)| at < since || of.as_ptr() != Arc::as_ptr(&graph)) {
                    let last = self.names.as_ref().map(names::Watch::last).unwrap_or_default();
                    let start = Instant::now();
                    looking.look(&shared.root, &self.built, &graph, last.files());
                    *shared.seen.write().unwrap_or_else(|broken| broken.into_inner()) = looking.seen.clone();
                    *looked() = Some((start, Arc::downgrade(&graph)));
                    if let Some(names) = &self.names {
                        names.renew(&looking.seen);
                    }
                }
                let files = looking.seen.clone();
                drop(looking);
                let readable = |(reader, commands): &Configured| {
                    let (language, reader) = (reader.language, reader.identity());
                    let commands = commands.as_ref().map(|commands| {
                        let mut commands = commands.lock().unwrap_or_else(|broken| broken.into_inner());
                        commands.units(reader.as_deref().unwrap_or_default())
                    });
                    let units = match &commands {
                        Some(all) => {
                            let mut units: Vec<String> = all.keys().cloned().collect();
                            units.sort_unstable();
                            units
                        }
                        None => language.units(files.names()),
                    };
                    files::Readable { language, units, reader, commands }
                };
                let languages: Vec<files::Readable> = shared.readers().iter().map(readable).collect();
                let mut held = files.held();
                held.retain(|file| Language::of_unit(file).is_some_and(|of| about.languages.contains(&of)));
                held.sort_unstable();
                let held: Vec<String> = held.into_iter().map(String::from).collect();
                (files.stale(&graph, &languages), held)
            };
            if stale.is_empty() {
                return (Behind { held, ..Behind::default() }, Vec::new());
            }
            let unread = shared.unread.lock().unwrap_or_else(|broken| broken.into_inner());
            // A new graph comes first and then its units leave those that wait. With another graph than this one they may
            // have left already, and would be read once more.
            if Arc::ptr_eq(&graph, &self.graph()) {
                break (stale, held, unread);
            }
        };
        let mut ordered = Vec::new();
        if let Some(reader) = &self.reader {
            let new = |unit: &&files::Stale| {
                !unread.waiting.contains(&unit.unit)
                    && !unread.failed.iter().any(|one| one.unit == unit.unit && one.state == unit.state)
            };
            let mut order: Vec<files::Stale> = stale.iter().filter(new).cloned().collect();
            if !order.is_empty() {
                order.sort_by_key(|unit| !unit.first);
                unread.waiting.extend(order.iter().map(|unit| unit.unit.clone()));
                ordered.extend(order.iter().map(|unit| (unit.unit.clone(), unit.state.clone())));
                // The thread ends only with this value.
                let _ = reader.send(order);
            }
        }
        let mut behind = Behind { held, ..Behind::default() };
        for unit in stale.into_iter().filter(|unit| about.languages.contains(&unit.language)) {
            let why = unread.failed.iter().find(|one| one.unit == unit.unit);
            if self.reader.is_none() || unread.waiting.contains(&unit.unit) {
                if about.files.contains(&unit.unit)
                    || unit.first && unit.changed.iter().any(|file| about.files.contains(file))
                {
                    unread.wanted.insert(unit.unit.clone());
                }
                behind.open.push(unit);
            } else if let Some(why) = why {
                behind.failed.entry(why.why.clone()).or_default().push(unit);
            }
        }
        unread.is_asked |= !behind.open.is_empty();
        (behind, ordered)
    }

    /// Says before an answer what of it is behind, or nothing.
    fn say(&self, behind: &Behind, about: &About, answer: &str) -> Option<String> {
        let mut out = String::new();
        if !behind.held.is_empty() {
            // Nobody can say of these that they don't matter.
            out += &format!("not looked at, for another program holds it: {}\n", behind.held.join(", "));
        }
        if !behind.open.is_empty() {
            let left = answer::number(behind.open.len(), "source");
            out += &format!("indexing has not completed: {left} left");
            let unread = behind.open.iter().filter(|unit| unit.is_unread).count();
            out += &answer::some(unread, ", ", " of them new");
            let wrong = self.can_change(about, answer, &behind.open);
            if !wrong.is_empty() {
                out += &format!("; {} can change this answer", wrong.join(", "));
            }
            out.push('\n');
        }
        for (why, units) in &behind.failed {
            let wrong = self.can_change(about, answer, units);
            let is_named = |unit: &str| {
                let of = |one: &&files::Stale| one.unit == unit;
                units
                    .iter()
                    .filter(of)
                    .any(|one| one.changed.iter().any(|file| wrong.contains(&file.as_str())))
            };
            let names: Vec<&str> = units.iter().map(|one| one.unit.as_str()).collect();
            out += &format!("indexing {} failed: {why}\n", shortly(&names, "source", is_named));
        }
        (!out.is_empty()).then_some(out)
    }

    /// Of all that has changed for these units the files that can make an answer wrong: those it is about or shows, and
    /// those in which a name stands that it tells of. Of a unit that is a folder it is the unit when it is about a file
    /// in it.
    fn can_change<'a>(&self, about: &About, answer: &str, units: &'a [files::Stale]) -> Vec<&'a str> {
        // One that was never read is no change, and there can be thousands.
        let changed = || units.iter().filter(|unit| !unit.is_unread);
        let files: BTreeSet<&str> =
            changed().flat_map(|unit| unit.changed.iter().map(String::as_str)).collect();
        let folders: BTreeSet<&str> = changed()
            .filter(|unit| unit.changed.contains(&unit.unit) && !unit.language.is_read_by_file())
            .map(|unit| unit.unit.as_str())
            .collect();
        let holds = |unit: &str| {
            let folder = unit.rsplit_once('/').map_or("", |(folder, _)| folder);
            folders.contains(unit) && about.files.iter().any(|file| Path::new(file).starts_with(folder))
        };
        let can = |file: &&str| {
            about.files.contains(*file)
                || is_shown(answer, file)
                || holds(file)
                || about.stands_in(&self.shared.root.join(file))
        };
        let mut found: Vec<&str> = files.into_par_iter().filter(can).collect();
        found.sort_unstable();
        found
    }
}

/// Whether a file stands in an answer, where a line follows each. Another one can end with its path.
fn is_shown(answer: &str, file: &str) -> bool {
    let begins = |at: usize| answer[..at].chars().next_back().is_none_or(|sign| " \n,;(".contains(sign));
    answer.match_indices(file).any(|(at, _)| begins(at) && answer[at + file.len()..].starts_with(':'))
}

/// The names of those that matter to an answer, and of the others how many there are; a single one always by its name.
fn shortly(all: &[&str], what: &str, matters: impl Fn(&str) -> bool) -> String {
    let named: Vec<&str> = all.iter().copied().filter(|one| matters(one)).collect();
    match all.len() - named.len() {
        0 => named.join(", "),
        1 if named.is_empty() => all[0].to_string(),
        all if named.is_empty() => answer::number(all, what),
        others => format!("{} and {}", named.join(", "), answer::number(others, &format!("other {what}"))),
    }
}
