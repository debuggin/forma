//! What is tied by a registered name and by no call that a compiler sees: a script to a function of its host, a statement
//! to a table, a reader to a setting, a list to a file. One program reads it for a whole tree (readers/names).
//!
//! A reading is kept as the file that program wrote and is always replaced as a whole. It stays apart from the facts of
//! the compilers: that somebody has looked at a file for names doesn't mean that its calls are known. No answer waits for
//! a reading; the last one is used, and what has changed since is said.

use super::Facts;
use super::answer::Lines;
use super::answer::{is_test, named, number, places, some};
use super::diff::Change;
use super::files::Seen;
use super::graph::Graph;
use super::language::Reader;
use super::places::{self, Places};
use super::store::state;
use super::texts::shared;
use crate::holders::{Holder, at, holders, language};
use anyhow::{Context, Result, bail};
use forma_lines::has_names;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Space {
    // In the order in which a function's names are told: first what others share with it.
    Sql,
    Setting,
    File,
    C,
    Lua,
}

impl Space {
    fn of(text: &str) -> Option<Self> {
        Some(match text {
            "lua" => Self::Lua,
            "c" => Self::C,
            "setting" => Self::Setting,
            "sql" => Self::Sql,
            "file" => Self::File,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Lua => "Lua",
            Self::C => "C",
            Self::Setting => "setting",
            Self::Sql => "SQL",
            Self::File => "file",
        }
    }
}

type Name = (Space, Arc<str>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    /// It gives the name its meaning: registers the function, creates the table, declares the setting.
    Offers,
    Writes,
    Uses,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    name: u32,
    way: Way,
    file: u32,
    line: u32,
    /// Where the function begins that the name stands for.
    function: Option<(u32, u32)>,
}

/// A use of which not all is known, or of a name that nothing offers.
#[derive(Debug)]
struct Open {
    space: Space,
    /// Its name as far as it is known, with `...` for the rest.
    name: String,
    file: u32,
    line: u32,
    is_absent: bool,
}

/// One reading of a tree.
#[derive(Default)]
pub(super) struct Names {
    files: Vec<Arc<str>>,
    names: Vec<Name>,
    entries: Vec<Entry>,
    of_name: HashMap<Name, Vec<u32>>,
    in_file: HashMap<Arc<str>, Vec<u32>>,
    /// Those that stand for a function in this file, wherever the name is given.
    begin_in: HashMap<Arc<str>, Vec<u32>>,
    open: Vec<Open>,
    /// Each file that was read, with the hash of its bytes.
    read: HashMap<Arc<str>, Arc<str>>,
}

/// Numbers for texts, in the order in which they come.
#[derive(Default)]
struct Numbers(HashMap<Arc<str>, u32>, Vec<Arc<str>>);

impl Numbers {
    fn of(&mut self, text: &str) -> u32 {
        if let Some(known) = self.0.get(text) {
            return *known;
        }
        let text = shared(text);
        self.1.push(text.clone());
        self.0.insert(text, self.1.len() as u32 - 1);
        self.1.len() as u32 - 1
    }
}

impl Names {
    /// Takes in what the reader wrote (readers/FORMAT.md).
    fn parse(told: &str) -> Result<Self> {
        let (mut files, mut names) = (Numbers::default(), Names::default());
        let mut known: HashMap<Name, u32> = HashMap::new();
        let mut is_whole = false;
        for line in told.lines() {
            let bad = || format!("a line that cannot be read: {line}");
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[..] {
                ["G", space, name, kind, id, file, at, ..] => {
                    let Some(space) = Space::of(space) else { continue };
                    let name = (space, shared(name));
                    let number = *known.entry(name.clone()).or_insert_with(|| {
                        names.names.push(name);
                        names.names.len() as u32 - 1
                    });
                    let way = match (kind, fields.get(7)) {
                        ("offers", _) => Way::Offers,
                        (_, Some(&"writes")) => Way::Writes,
                        _ => Way::Uses,
                    };
                    let place = id.strip_prefix("at:").and_then(|place| place.rsplit_once(':'));
                    let function = match place.filter(|_| way == Way::Offers) {
                        Some((file, at)) => Some((files.of(file), at.parse().with_context(bad)?)),
                        None => None,
                    };
                    let (file, line) = (files.of(file), at.parse().with_context(bad)?);
                    names.entries.push(Entry { name: number, way, file, line, function });
                }
                ["U", _, file, at, what] => {
                    let (space, name) = what.split_once(' ').unwrap_or((what, ""));
                    let Some(space) = Space::of(space) else { continue };
                    let (is_absent, name) = match name.strip_prefix("absent ") {
                        Some(name) => (true, name),
                        None => (false, name),
                    };
                    // What is said with several words is no name.
                    if name.contains(' ') || name.trim_matches('.').is_empty() {
                        continue;
                    }
                    let (file, line) = (files.of(file), at.parse().with_context(bad)?);
                    names.open.push(Open { space, name: name.to_string(), file, line, is_absent });
                }
                ["H", file, sha256] => {
                    names.read.insert(shared(file), shared(sha256));
                }
                ["Z", _, state] => is_whole = state == "whole",
                _ => {}
            }
        }
        if !is_whole {
            bail!("the names were not read to their end");
        }
        names.files = files.1;
        for (id, entry) in (0u32..).zip(&names.entries) {
            names.of_name.entry(names.names[entry.name as usize].clone()).or_default().push(id);
            names.in_file.entry(names.files[entry.file as usize].clone()).or_default().push(id);
            if let Some((file, _)) = entry.function {
                names.begin_in.entry(names.files[file as usize].clone()).or_default().push(id);
            }
        }
        Ok(names)
    }

    fn file(&self, number: u32) -> &str {
        &self.files[number as usize]
    }

    fn entries_of(&self, name: &Name) -> impl Iterator<Item = &Entry> {
        self.of_name.get(name).into_iter().flatten().map(|id| &self.entries[*id as usize])
    }

    fn entries_in(&self, file: &str) -> impl Iterator<Item = &Entry> {
        self.in_file.get(file).into_iter().flatten().map(|id| &self.entries[*id as usize])
    }

    fn beginning_in(&self, file: &str) -> impl Iterator<Item = &Entry> {
        self.begin_in.get(file).into_iter().flatten().map(|id| &self.entries[*id as usize])
    }

    /// What of a file others depend on.
    fn made_in(&self, file: &str) -> Vec<Made> {
        let own = self.entries_in(file).filter(|entry| entry.way != Way::Uses);
        let own =
            own.map(|entry| Made { name: self.name(entry).clone(), line: entry.line, is_function: false });
        let functions = self.beginning_in(file).filter_map(|entry| {
            Some(Made { name: self.name(entry).clone(), line: entry.function?.1, is_function: true })
        });
        own.chain(functions).filter(|made| made.name.0 != Space::File).collect()
    }

    /// The files it depends on, with their states then.
    pub fn files(&self) -> &HashMap<Arc<str>, Arc<str>> {
        &self.read
    }

    fn name(&self, entry: &Entry) -> &Name {
        &self.names[entry.name as usize]
    }

    /// The files that are other now than when they were read, are gone, or are new.
    fn changed(&self, files: &Seen) -> BTreeMap<String, String> {
        let state = |file: &str| files.state(file).unwrap_or_default().to_string();
        let other = self.read.iter().map(|(file, then)| (file, state(file), then));
        let mut changed: BTreeMap<String, String> = other
            .filter(|(_, now, then)| **now != ***then)
            .map(|(file, now, _)| (file.to_string(), now))
            .collect();
        for file in files.names().filter(|file| has_names(file) && !self.read.contains_key(*file)) {
            changed.insert(file.to_string(), state(file));
        }
        changed
    }
}

/// A name that is given or written in a line, or that stands for the function that begins there.
#[derive(Debug, Clone)]
struct Made {
    name: Name,
    line: u32,
    is_function: bool,
}

/// What earlier readings said of files as they were then. A change is held against it: what it has taken away, the last
/// reading doesn't know any more.
#[derive(Default)]
struct Past {
    /// By file and the hash of its bytes.
    made: HashMap<(Arc<str>, Arc<str>), Vec<Made>>,
    offered: HashSet<Name>,
}

impl Past {
    fn keep(&mut self, then: &Names, now: &Names) {
        for (file, sha256) in then.read.iter().filter(|(file, sha256)| now.read.get(*file) != Some(*sha256)) {
            self.made.insert((file.clone(), sha256.clone()), then.made_in(file));
        }
        let offers = then.entries.iter().filter(|entry| entry.way == Way::Offers);
        let is_there = |name: &&Name| now.entries_of(name).any(|entry| entry.way == Way::Offers);
        self.offered.extend(offers.map(|entry| then.name(entry)).filter(|name| !is_there(name)).cloned());
    }
}

/// The reading of one tree, and the program that makes a new one when files have changed.
pub(super) struct Watch {
    reader: Reader,
    /// The file that says what the project's own interfaces are called.
    unit: String,
    root: PathBuf,
    built: PathBuf,
    folder: PathBuf,
    places: Places,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    names: Arc<Names>,
    past: Arc<Mutex<Past>>,
    is_running: bool,
    /// Somebody has asked since it began to run.
    is_asked: bool,
    /// What had changed when the last reading failed, and why it did. It is not tried again on the same.
    failed: Option<(BTreeMap<String, String>, String)>,
    changed: Arc<BTreeMap<String, String>>,
}

/// What an answer goes by: a reading and what has changed since.
pub(super) struct Known {
    names: Arc<Names>,
    past: Arc<Mutex<Past>>,
    changed: Arc<BTreeMap<String, String>>,
    /// Why what has changed could not be read, when that was tried.
    failed: Option<String>,
}

impl Watch {
    /// `before` is the folder of the tree this one began as a copy of; its last reading is a good beginning.
    pub fn new(
        (reader, unit): (Reader, String),
        (root, built): (&Path, &Path),
        folder: &Path,
        before: Option<&Path>,
        places: Places,
    ) -> Self {
        let (root, built, folder) = (root.to_path_buf(), built.to_path_buf(), folder.to_path_buf());
        let watch = Self { reader, unit, root, built, folder, places, state: Arc::default() };
        let own = watch.kept(&watch.folder);
        let from = std::iter::once(own).chain(before.map(|before| watch.kept(before)));
        // One that cannot be read is made anew, as one that isn't there.
        let mut last = from.filter_map(|file| Names::parse(&std::fs::read_to_string(file).ok()?).ok());
        if let Some(names) = last.next() {
            let mut state = lock(&watch.state);
            if let Some(before) = last.next() {
                state.past.lock().unwrap_or_else(|broken| broken.into_inner()).keep(&before, &names);
            }
            state.names = Arc::new(names);
        }
        watch
    }

    /// A reading belongs to the program that made it: another one begins without it.
    fn kept(&self, folder: &Path) -> PathBuf {
        let identity = self.reader.identity().unwrap_or_default();
        let short: String = state(identity).chars().take(16).collect();
        folder.join(format!("names.{short}.tsv"))
    }

    /// The last reading.
    pub fn last(&self) -> Arc<Names> {
        lock(&self.state).names.clone()
    }

    /// Somebody waits for the reading that runs, if one does.
    pub fn ask(&self) {
        lock(&self.state).is_asked = true;
    }

    /// Has the names read again when files have changed. No answer waits for it. The facts it is done for stay until then.
    pub fn renew(&self, files: &Seen, facts: Option<Arc<Facts>>) {
        let mut state = lock(&self.state);
        let changed = state.names.changed(files);
        state.changed = Arc::new(changed);
        let is_tried = state.failed.as_ref().is_some_and(|(on, _)| *on == *state.changed);
        let is_new = state.names.read.is_empty();
        if state.is_running || is_tried || (state.changed.is_empty() && !is_new) {
            return;
        }
        (state.is_running, state.is_asked) = (true, false);
        let on = state.changed.clone();
        let (reader, unit, places) = (self.reader.clone(), self.unit.clone(), self.places.clone());
        let (root, built, folder) = (self.root.clone(), self.built.clone(), self.folder.clone());
        let (kept, shared) = (self.kept(&self.folder), self.state.clone());
        std::thread::spawn(move || {
            let is_asked = || lock(&shared).is_asked;
            let read = read(&reader, &unit, (&root, &built), &folder, &kept, (&places, &is_asked));
            let mut state = lock(&shared);
            state.is_running = false;
            match read {
                Ok(names) => {
                    state.past.lock().unwrap_or_else(|broken| broken.into_inner()).keep(&state.names, &names);
                    (state.names, state.failed) = (Arc::new(names), None);
                }
                Err(error) => {
                    tracing::error!("names not read: {error:#}");
                    let why = format!("{error:#}").lines().next().unwrap_or_default().to_string();
                    state.failed = Some(((*on).clone(), why));
                }
            }
            drop((state, facts));
        });
    }

    pub fn known(&self) -> Known {
        let state = lock(&self.state);
        // Since it failed on something else another reading has begun.
        let failed =
            state.failed.as_ref().filter(|(on, _)| *on == *state.changed).map(|(_, why)| why.clone());
        let (names, past, changed) = (state.names.clone(), state.past.clone(), state.changed.clone());
        Known { names, past, changed, failed }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Runs the reader when there is a place for it, in a thread that waits for nothing else.
fn read(
    reader: &Reader,
    unit: &str,
    (root, built): (&Path, &Path),
    folder: &Path,
    kept: &Path,
    (places, is_asked): (&Places, &dyn Fn() -> bool),
) -> Result<Names> {
    let _place = loop {
        // One run serves a whole tree, and takes seconds: it doesn't stand behind thousands of sources.
        if let Some(place) = places.take(true) {
            break place;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (list, said) = (folder.join("names.list"), folder.join("names.err"));
    std::fs::write(&list, format!("{unit}\n"))?;
    let mut command = reader.command(root, built, &list, kept);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(File::create(&said)?);
    let mut is_low = !is_asked();
    let child = places::start(&mut command, !is_low);
    let mut child = child.with_context(|| format!("starting {}", reader.program.display()))?;
    let ended = loop {
        if let Some(ended) = child.try_wait()? {
            break ended;
        }
        if is_low && is_asked() {
            places::raise(&child);
            is_low = false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !ended.success() {
        let why = std::fs::read_to_string(&said).unwrap_or_default();
        bail!("{}", if why.trim().is_empty() { format!("it ended with {ended}") } else { why.trim().into() });
    }
    let names = Names::parse(&std::fs::read_to_string(kept)?)?;
    // What another version of the reader has left is of no use any more.
    for entry in std::fs::read_dir(folder)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("names.") && name.ends_with(".tsv") && entry.path() != kept {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(names)
}

/// The lines in which a file has places, by file; those in tests last.
type Rows = BTreeMap<(bool, String), BTreeSet<u32>>;

impl Known {
    /// What ties the function in these lines of a file to others by name. Nothing when nothing does.
    pub fn answer(&self, graph: &Graph, file: &str, first: usize, last: usize) -> String {
        let mut out = String::new();
        let names = &self.names;
        let inside = |line: u32| (first..=last).contains(&(line as usize));
        // Its lines are those of the last reading only while the file is the same.
        if self.changed.contains_key(file) {
            if names.in_file.contains_key(file) || names.read.is_empty() {
                out += &self.behind(file);
            }
            return out;
        }
        let mut told = BTreeSet::new();
        for name in self.meant(graph, file, first, last) {
            self.used_as(&mut out, graph, &name, &mut told);
        }
        let mut groups: BTreeMap<Name, (BTreeSet<Way>, BTreeSet<&str>)> = BTreeMap::new();
        for entry in names.entries_in(file).filter(|entry| inside(entry.line) && entry.way != Way::Offers) {
            let (space, name) = names.name(entry);
            // The columns of a table are told in one row with it.
            let (whole, column) = match name.split_once('.').filter(|_| *space == Space::Sql) {
                Some((table, column)) => (table, Some(column)),
                None => (&**name, None),
            };
            let group = groups.entry((*space, shared(whole))).or_default();
            group.0.insert(entry.way);
            group.1.extend(column);
        }
        // Who reads a setting also names the groups it stands in.
        let inner: Vec<Arc<str>> =
            groups.keys().filter(|name| name.0 == Space::Setting).map(|name| name.1.clone()).collect();
        let holds = |name: &Name| {
            let within =
                |other: &Arc<str>| other.strip_prefix(&*name.1).is_some_and(|rest| rest.starts_with('.'));
            name.0 == Space::Setting && inner.iter().any(within)
        };
        groups.retain(|name, _| !holds(name));
        let mut rows: Vec<String> = Vec::new();
        for (name, (ways, columns)) in &groups {
            rows.extend(self.uses(graph, name, ways, columns, (file, &inside), &mut told));
        }
        if !rows.is_empty() {
            writeln!(out, "uses by name:").unwrap();
        }
        for row in rows {
            writeln!(out, " {row}").unwrap();
        }
        self.old(&mut out, &told);
        out
    }

    /// Who uses what is made in these lines, as a table, a setting or a function that is registered there.
    pub fn answer_lines(&self, graph: &Graph, file: &str, lines: &[usize]) -> String {
        let mut out = String::new();
        let mut here = self.names.entries_in(file).filter(|entry| entry.way == Way::Offers);
        if self.changed.contains_key(file) {
            if self.names.read.is_empty() || here.next().is_some() {
                out += &self.behind(file);
            }
            return out;
        }
        let here = here.filter(|entry| lines.contains(&(entry.line as usize)));
        let names: BTreeSet<Name> = here.map(|entry| self.names.name(entry).clone()).collect();
        let mut told = BTreeSet::new();
        for name in names.iter().filter(|name| name.0 != Space::File) {
            self.used_as(&mut out, graph, name, &mut told);
        }
        self.old(&mut out, &told);
        out
    }

    /// The names under which others know the function in these lines.
    fn meant(&self, graph: &Graph, file: &str, first: usize, last: usize) -> BTreeSet<Name> {
        let names = &self.names;
        let here = |entry: &&Entry| {
            entry.function.is_some_and(|(_, line)| (first..=last).contains(&(line as usize)))
        };
        let mut meant: BTreeSet<Name> = names
            .beginning_in(file)
            .filter(here)
            .map(|entry| names.name(entry).clone())
            .filter(|name| matches!(name.0, Space::Lua | Space::C))
            .collect();
        let export = graph
            .function_at(Path::new(file), &Lines { first, last, state: None, name: None })
            .and_then(|id| graph.exported(id));
        meant.extend(export.map(|name| (Space::C, name.into())));
        meant
    }

    /// Who uses a name that is offered in what was asked for.
    fn used_as(&self, out: &mut String, graph: &Graph, name: &Name, told: &mut BTreeSet<String>) {
        let rows = self.rows(name, |entry| entry.way != Way::Offers);
        let (space, text) = (name.0.name(), &name.1);
        let unclear = self.unclear(name);
        if rows.is_empty() && unclear.is_empty() && name.0 == Space::C {
            return;
        }
        let all = rows.len();
        let tests = rows.keys().filter(|(is_test, _)| *is_test).count();
        match all {
            0 => writeln!(out, "by name, {space} {text}: used nowhere").unwrap(),
            _ => writeln!(
                out,
                "by name, {space} {text}: used in {}{}:",
                number(all, "file"),
                some(tests, ", ", " of tests")
            )
            .unwrap(),
        }
        for ((_, file), lines) in &rows {
            writeln!(out, " {file}:{}", graph.around(file, lines)).unwrap();
            told.insert(file.clone());
        }
        if !unclear.is_empty() {
            let last = last(&name.1);
            writeln!(out, " not settled: {last} on a value nobody knows, at {}", in_files(&unclear)).unwrap();
        }
    }

    /// One name that the function uses: what stands behind it, and who else has to do with it.
    fn uses(
        &self,
        graph: &Graph,
        name: &Name,
        ways: &BTreeSet<Way>,
        columns: &BTreeSet<&str>,
        (own, inside): (&str, &dyn Fn(u32) -> bool),
        told: &mut BTreeSet<String>,
    ) -> Option<String> {
        let (space, text) = (name.0, &name.1);
        let how = if ways.contains(&Way::Writes) { "written" } else { "read" };
        let offered = self.places(name, |entry| entry.way == Way::Offers);
        match space {
            // A call of another language's function: what matters is which one it is.
            Space::Lua => {
                let to = self.names.entries_of(name).filter(|entry| entry.way == Way::Offers);
                let to: BTreeSet<String> = to
                    .filter_map(|entry| entry.function)
                    .map(|(file, line)| graph.place(self.names.file(file), line))
                    .collect();
                told.extend(offered.iter().map(|place| file_of(place)));
                Some(format!(
                    "Lua {text}{}",
                    if to.is_empty() { String::new() } else { format!(", {}", named(&to)) }
                ))
            }
            // Exports of systems and libraries are none of ours.
            Space::C => graph.export(text).map(|place| format!("C {place}")),
            Space::Setting | Space::Sql | Space::File => {
                let mine = |entry: &&Entry| self.names.file(entry.file) == own && inside(entry.line);
                let mut names = vec![name.clone()];
                names.extend(columns.iter().map(|column| (space, format!("{text}.{column}").into())));
                // Of a table only who has to do with the same columns; a row of its own for each would say little.
                let of = if columns.is_empty() { &names[..] } else { &names[1..] };
                let others = of.iter().flat_map(|name| self.names.entries_of(name));
                let others: Vec<&Entry> =
                    others.filter(|entry| !mine(entry) && entry.way != Way::Offers).collect();
                let by = |way: Way| {
                    let of = others.iter().filter(|entry| entry.way == way);
                    let all: Rows = rows(of.map(|entry| (self.names.file(entry.file), entry.line)));
                    list(&all)
                };
                let mut row = format!("{} {text}", space.name());
                if !columns.is_empty() {
                    let columns: Vec<&str> = columns.iter().copied().collect();
                    row += &format!(" ({})", columns.join(", "));
                }
                if space != Space::File {
                    row += &format!(", {how}");
                }
                let mut parts = Vec::new();
                if space != Space::File && !offered.is_empty() {
                    parts.push(format!(
                        "{} at {}",
                        if space == Space::Sql { "made" } else { "declared" },
                        in_files(&offered)
                    ));
                }
                for (word, all) in [("also written", by(Way::Writes)), ("also read", by(Way::Uses))] {
                    let word = if space == Space::File { "also named" } else { word };
                    parts.extend(all.map(|all| format!("{word} at {all}")));
                }
                told.extend(others.iter().map(|entry| self.names.file(entry.file).to_string()));
                Some(if parts.is_empty() { row } else { format!("{row}; {}", parts.join("; ")) })
            }
        }
    }

    fn rows(&self, name: &Name, is: impl Fn(&Entry) -> bool) -> Rows {
        let of = self.names.entries_of(name).filter(|entry| is(entry));
        rows(of.map(|entry| (self.names.file(entry.file), entry.line)))
    }

    fn places(&self, name: &Name, is: impl Fn(&Entry) -> bool) -> BTreeSet<String> {
        let rows = self.rows(name, is).into_iter();
        rows.flat_map(|((_, file), lines)| lines.into_iter().map(move |line| format!("{file}:{line}")))
            .collect()
    }

    /// Where something is used that could be this very name.
    fn unclear(&self, name: &Name) -> BTreeSet<String> {
        let is = |open: &&Open| {
            !open.is_absent
                && open.space == name.0
                && match name.0 {
                    Space::Lua => open.name == last(&name.1),
                    _ => fits(&open.name, &name.1),
                }
        };
        let open = self.names.open.iter().filter(is);
        open.map(|open| format!("{}:{}", self.names.file(open.file), open.line)).collect()
    }

    /// Half a line when a place that was named may be another by now.
    fn old(&self, out: &mut String, told: &BTreeSet<String>) {
        let changed: BTreeSet<String> =
            told.iter().filter(|file| self.changed.contains_key(*file)).cloned().collect();
        if !changed.is_empty() {
            let failed = self.failed.as_ref().map(|why| format!("; indexing failed: {why}"));
            let failed = failed.unwrap_or_default();
            writeln!(out, " (by name as it was before {} changed{failed})", named(&changed)).unwrap();
        }
    }

    /// Says that these files are not read as they are now, and whether that has failed.
    fn behind(&self, files: &str) -> String {
        match &self.failed {
            Some(why) => format!("indexing uses by name in {files} failed: {why}\n"),
            None => format!("indexing uses by name in {files} has not completed\n"),
        }
    }

    /// What a change has touched that others depend on by name, where it has touched nothing. `old` gives files as they were
    /// before the change.
    pub fn untouched(
        &self,
        graph: &Graph,
        changes: &BTreeMap<String, Change>,
        exports: &BTreeSet<&str>,
        old: &super::Old,
    ) -> String {
        let names = &self.names;
        let mut touched: BTreeSet<Name> = exports.iter().map(|name| (Space::C, (*name).into())).collect();
        // By file, the changed lines as the last reading counts them.
        let mut lines: HashMap<&str, BTreeSet<usize>> = HashMap::new();
        let mut unknown = BTreeSet::new();
        let past = self.past.lock().unwrap_or_else(|broken| broken.into_inner());
        let is_named = |file: &str| {
            names.read.contains_key(file)
                && (names.in_file.contains_key(file)
                    || names.begin_in.contains_key(file)
                    || past.made.keys().any(|(known, _)| **known == *file))
        };
        let with_names: Vec<&String> = changes.keys().filter(|file| is_named(file)).collect();
        let mut before = if with_names.is_empty() { HashMap::new() } else { old(&with_names) };
        for (file, change) in changes {
            // Of a file that others start, all of it counts for them; of any other only that it is gone.
            if change.is_gone || starts(file) {
                touched.insert((Space::File, file.as_str().into()));
            }
            // One that is not read for names, or that is new, has nothing that others could know yet.
            let Some(then) = names.read.get(file.as_str()) else { continue };
            if !is_named(file) {
                continue;
            }
            // What stood in its lines before the change, and what stands in them now, each by a reading of that text.
            let versions = [
                (std::fs::read(graph.root.join(file)).ok(), &change.new, &BTreeSet::new()),
                (before.remove(file), &change.old, &change.after),
            ];
            let mut is_known = false;
            for (bytes, here, near) in versions {
                let Some(bytes) = bytes else { continue };
                let hash = state(&bytes);
                let is_last = **then == *hash;
                let made = if is_last { Some(names.made_in(file)) } else { None };
                let Some(made) =
                    made.or_else(|| past.made.get(&(file.as_str().into(), hash.into())).cloned())
                else {
                    continue;
                };
                is_known = true;
                if is_last {
                    lines.insert(file, here.clone());
                }
                let blocks =
                    language(Path::new(file)).map_or_else(Vec::new, |language| holders(language, &bytes));
                let blocks: Vec<Holder> = blocks.into_iter().filter(|holder| holder.function).collect();
                // What is put in behind the last line of a function is outside of it.
                let inside =
                    near.iter().filter_map(|line| at(&blocks, *line).filter(|holder| *line < holder.last));
                let blocks: BTreeSet<(usize, usize)> = (here.iter().filter_map(|line| at(&blocks, *line)))
                    .chain(inside)
                    .map(|holder| (holder.first, holder.last))
                    .collect();
                let is_touched = |made: &Made| match (made.line as usize, made.is_function) {
                    (line, true) => blocks.iter().any(|(first, last)| (*first..=*last).contains(&line)),
                    (line, false) => here.contains(&line),
                };
                touched.extend(made.into_iter().filter(is_touched).map(|made| made.name));
            }
            if !is_known {
                unknown.insert(file.clone());
            }
        }
        let is_touched =
            |file: &str, line: u32| lines.get(file).is_some_and(|here| here.contains(&(line as usize)));
        let mut out = String::new();
        let mut told = BTreeSet::new();
        // A table is told with its columns.
        let whole = |name: &Name| name.0 == Space::Sql && !name.1.contains('.');
        let tables: BTreeSet<String> = touched
            .iter()
            .filter_map(|name| name.1.split_once('.').filter(|_| name.0 == Space::Sql))
            .map(|(table, _)| table.to_string())
            .collect();
        for name in touched.iter().filter(|name| !(whole(name) && tables.contains(&*name.1))) {
            let mut rows = self.rows(name, |entry| {
                (entry.way != Way::Offers || name.0 == Space::Sql)
                    && !is_touched(names.file(entry.file), entry.line)
            });
            if name.0 == Space::File {
                rows.retain(|(_, file), _| **file != *name.1);
            }
            if rows.is_empty() {
                continue;
            }
            writeln!(
                out,
                "{} {} is used by name in {} unchanged:",
                name.0.name(),
                name.1,
                number(rows.len(), "file")
            )
            .unwrap();
            for ((_, file), lines) in &rows {
                writeln!(out, " {file}:{}", graph.around(file, lines)).unwrap();
                told.insert(file.clone());
            }
        }
        self.gone(&mut out, changes, &past, &is_touched);
        if !unknown.is_empty() {
            out += &self.behind(&named(&unknown));
        }
        out
    }

    /// Names that are used where nothing was changed, that nothing offers, and that the change has taken away.
    fn gone(
        &self,
        out: &mut String,
        changes: &BTreeMap<String, Change>,
        past: &Past,
        is_touched: &dyn Fn(&str, u32) -> bool,
    ) {
        let part = |c: char| !(c.is_alphanumeric() || c == '_');
        let taken: BTreeSet<&str> = changes
            .values()
            .flat_map(|change| change.taken.iter().flat_map(|line| line.split(part)))
            .collect();
        let mut gone: BTreeMap<Name, BTreeSet<String>> = BTreeMap::new();
        for open in self.names.open.iter().filter(|open| open.is_absent && open.space != Space::File) {
            let file = self.names.file(open.file);
            let name = (open.space, open.name.as_str().into());
            if taken.contains(last(&open.name))
                && past.offered.contains(&name)
                && !is_touched(file, open.line)
            {
                let place = format!("{file}:{}", open.line);
                gone.entry(name).or_default().insert(place);
            }
        }
        for ((space, name), places) in gone {
            writeln!(
                out,
                "{} {name} is used and nothing offers it any more: {}",
                space.name(),
                in_files(&places)
            )
            .unwrap();
        }
    }
}

fn rows<'a>(places: impl Iterator<Item = (&'a str, u32)>) -> Rows {
    let mut rows = Rows::new();
    for (file, line) in places {
        rows.entry((is_test(file), file.to_string())).or_default().insert(line);
    }
    rows
}

/// The places in one row; the files stand once.
fn list(rows: &Rows) -> Option<String> {
    if rows.is_empty() {
        return None;
    }
    let named = rows.iter().map(|((_, file), lines)| format!("{file}:{}", places(lines)));
    Some(named.collect::<Vec<_>>().join(", "))
}

/// Places written as file:line.
fn in_files(all: &BTreeSet<String>) -> String {
    let split = |place: &'_ String| -> Option<(String, u32)> {
        let (file, line) = place.rsplit_once(':')?;
        Some((file.to_string(), line.parse().ok()?))
    };
    let places: Option<Vec<(String, u32)>> = all.iter().map(split).collect();
    let row =
        |places: Vec<(String, u32)>| list(&rows(places.iter().map(|(file, line)| (file.as_str(), *line))));
    places.and_then(row).unwrap_or_else(|| named(all))
}

fn file_of(place: &str) -> String {
    place.rsplit_once(':').map_or(place, |(file, _)| file).to_string()
}

/// Whether a file is a program that others start by its name.
fn starts(file: &str) -> bool {
    [".sh", ".bat", ".cmd", ".ps1"].iter().any(|end| file.ends_with(end))
}

/// The last part of a name.
fn last(name: &str) -> &str {
    name.rsplit(['.', ':', '/']).next().unwrap_or(name)
}

/// Whether a name of which only pieces are known, with `...` between them, can be this one. Too little of it says nothing.
fn fits(pieces: &str, name: &str) -> bool {
    let known: Vec<&str> = pieces.split("...").collect();
    if known.len() < 2 || known.iter().map(|piece| piece.len()).max().unwrap_or(0) < 4 {
        return false;
    }
    let Some(mut rest) = name.strip_prefix(known[0]) else { return false };
    for piece in &known[1..known.len() - 1] {
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    rest.ends_with(known[known.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_known_in_pieces_can_be_what_begins_and_ends_so() {
        assert!(fits("till_...", "till_open") && fits("till_..._now", "till_open_now"));
        assert!(!fits("till_...", "bell_ring") && !fits("till_..._now", "till_now"));
        assert!(!fits("a...", "all"), "that says too little");
        assert!(!fits("till_open", "till_open"), "all of it is known");
    }

    #[test]
    fn a_reading_that_broke_off_is_none() {
        assert!(Names::parse("G\tlua\ta.b\tuses\tat:x.lua:1\tx.lua\t1\n").is_err());
        assert!(Names::parse("G\tlua\ta.b\tuses\tat:x.lua:1\tx.lua\tone\nZ\tn\twhole\n").is_err());
        let names = Names::parse(
            "G\tlua\ta.b\tuses\tat:x.lua:1\tx.lua\t1\nU\tat:x.lua:2\tx.lua\t2\tlua b\nZ\tn\twhole\n",
        );
        let names = names.unwrap();
        assert_eq!((names.entries.len(), names.open.len()), (1, 1));
    }
}
