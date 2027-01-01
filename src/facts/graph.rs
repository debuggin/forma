//! All functions and their calls in memory, made from the store. It never changes: after a reading a new one is made.
//!
//! What is told of its files it shares with all trees of which the same is told (`common`). Its own is only what follows
//! from the whole tree: which functions are one, which calls have lost their target, and where something is told of a
//! function. Numbers in the shared facts are those of the store. Whoever asks here gives and gets the number
//! of the one a function is (`is`).

use super::answer::Words;
use super::common::{
    Bare, Block, Common, Facts, Flags, FunctionRow, Loose, Numbered, OTHER, OpenRow, Paths, Places, ThingRow,
    choose, chosen, of, of_file, want,
};
use super::language::Language;
use super::states::{Reads, States, Told};
use super::store::{Held, Store};
use super::texts::shared;
use super::words::Status;
use anyhow::Result;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) const NONE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Kind {
    Call,
    Virtual,
    Builds,
    Ends,
    Names,
    Lambda,
}

impl Kind {
    pub fn of(text: &str) -> Self {
        match text {
            "virtual" => Self::Virtual,
            "builds" => Self::Builds,
            "ends" => Self::Ends,
            "names" => Self::Names,
            "lambda" => Self::Lambda,
            _ => Self::Call,
        }
    }
}

/// One place where `source` calls `target`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Edge {
    pub source: u32,
    pub target: u32,
    pub file: u32,
    pub line: u32,
    pub kind: Kind,
    pub told: Told,
}

/// A call whose target the code does not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Open<'a> {
    pub source: u32,
    pub file: u32,
    pub line: u32,
    /// Through a pointer or a callable, `what` is its type; else a call in a template, `what` is its name.
    pub pointer: bool,
    pub what: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Function<'a> {
    /// Empty for code of others and for code outside any function.
    pub name: &'a str,
    pub file: u32,
    pub first: u32,
    pub last: u32,
    pub flags: Flags,
    pub told: Told,
}

/// A function that is not written any more, as it was.
struct Gone {
    key: Arc<str>,
    name: Arc<str>,
    file: u32,
    first: u32,
    last: u32,
    flags: Flags,
    told: Told,
}

/// Lines in which a function is written, or only declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Lines {
    pub function: u32,
    pub first: u32,
    pub last: u32,
    pub told: Told,
}

/// A type, field, constant or global value.
#[derive(Debug, Clone, Copy)]
pub(super) struct Thing<'a> {
    pub name: &'a str,
    pub file: u32,
    pub line: u32,
    pub is_type: bool,
    /// Else it is only named there.
    pub whole: bool,
    pub told: Told,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Way {
    Builds,
    Writes,
    Reads,
    Names,
}

impl Way {
    pub fn of(text: &str) -> Self {
        match text {
            "builds" => Self::Builds,
            "writes" => Self::Writes,
            "reads" => Self::Reads,
            _ => Self::Names,
        }
    }
}

/// One place where `source` uses `thing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Use {
    pub thing: u32,
    pub way: Way,
    pub source: u32,
    pub file: u32,
    pub line: u32,
    pub told: Told,
}

#[derive(Clone, Default)]
pub(super) struct Unit {
    pub path: Arc<str>,
    /// Which reader has read it, by its identity.
    pub reader: Arc<str>,
    /// It has compiled without an error.
    pub whole: bool,
    /// How many files it reads.
    pub reads: usize,
}

/// Which of several numbers mean one function or thing.
#[derive(Default)]
struct Same {
    /// Each number that stands for another one with that, and the other way round. Both are sorted.
    is: Vec<(u32, u32)>,
    others: Vec<(u32, u32)>,
}

impl Same {
    fn new(mut is: Vec<(u32, u32)>) -> Self {
        is.sort_unstable();
        is.shrink_to_fit();
        let mut others: Vec<(u32, u32)> = is.iter().map(|(other, one)| (*one, *other)).collect();
        others.sort_unstable();
        Self { is, others }
    }

    /// The one it is.
    fn is(&self, id: u32) -> u32 {
        of(&self.is, id, |pair| pair.0).first().map_or(id, |pair| pair.1)
    }

    /// All numbers that mean this one. None when it stands for another one itself.
    fn all(&self, one: u32) -> impl Iterator<Item = u32> {
        let own = (self.is(one) == one).then_some(one);
        let others = own.map_or(&[][..], |one| of(&self.others, one, |pair| pair.0));
        own.into_iter().chain(others.iter().map(|pair| pair.1))
    }
}

/// Blocks sorted by their files. Which of them say what a function or thing is stands apart from which use it: one can be
/// called in thousands.
#[derive(Default)]
struct Blocks {
    all: Vec<Arc<Block>>,
    numbered: Numbered,
    told: Places,
    used: Places,
}

impl Blocks {
    fn new(all: Vec<Arc<Block>>, common: &Common) -> Self {
        let told = common.places(&all, Facts::told, Facts::rank);
        let used = common.places(&all, Facts::used, |_, _| ());
        Self { numbered: Numbered::new(&all), told, used, all }
    }

    fn of_file(&self, file: u32) -> impl Iterator<Item = &Block> {
        of_file(&self.all, file).iter().map(|one| &**one)
    }

    fn told_in(&self, id: u32) -> impl Iterator<Item = &Block> {
        self.numbered.of(&self.all, &self.told, id)
    }

    /// The one that counts.
    fn home(&self, id: u32) -> Option<&Block> {
        self.told_in(id).next()
    }

    fn used_in(&self, id: u32) -> impl Iterator<Item = &Block> {
        self.numbered.of(&self.all, &self.used, id)
    }

    fn used_there(&self, file: u32, id: u32) -> impl Iterator<Item = &Block> {
        self.used_in(id).filter(move |one| one.file == file)
    }
}

pub struct Graph {
    pub(super) units: Vec<Unit>,
    /// The states in which a file was read, each with the units that did; most often there is one.
    pub(super) reads: Reads,
    pub(super) root: PathBuf,
    paths: Arc<Paths>,
    /// What all trees share that have the files in these states, and what this tree alone still tells of older states, or
    /// keeps from before its units had errors.
    shared: Blocks,
    own: Blocks,
    loose: Arc<Loose>,
    functions: Same,
    things: Same,
    /// What is known only from before of functions that nobody tells of now.
    gone: HashMap<u32, Gone>,
    /// Calls that have lost their target, sorted by who calls, and once more by the target.
    lost: Vec<Edge>,
    lost_to: Vec<Edge>,
    /// Who of these is not ours.
    others: HashMap<u32, String>,
    /// Several programs have a function of one name: a declaration that may mean each of them.
    pub(super) perhaps: Others,
    /// Functions of the same name and file that are not there any more, but are still called by what was not read since, or
    /// does not compile now: most often it is the same one before its signature was changed.
    pub(super) before: Others,
    pub(super) states: States,
    /// By file, the lines in which functions were written that are not there any more.
    was_written: HashMap<u32, Vec<Lines>>,
    pub(super) skipped: HashMap<u32, Vec<(u32, u32)>>,
    pub(super) words: Words,
    /// The last field, since they go in this order.
    _tidied: Tidied,
}

/// When a graph goes, what nobody else has of it goes too.
struct Tidied(Arc<Common>);

impl Drop for Tidied {
    fn drop(&mut self) {
        self.0.tidy();
    }
}

impl Graph {
    /// The facts of a store on the tree at `root`; `built` is the one whose build made what is not in git.
    pub fn load(store: &Store, root: &Path, built: &Path) -> Result<Self> {
        // All of it from one moment, while others write.
        let conn = &*store.conn.unchecked_transaction()?;
        let common = Common::now(&store.common, conn)?;
        let turn = common.turn();
        let paths = common.paths(conn)?;
        let tree = store.tree()?;
        let held = store.held(tree)?;
        // The store has what other trees hold as well, most often much more. Of that nothing is read.
        let readings = || held.iter().flat_map(|one| std::iter::once(&one.reading).chain(&one.kept));
        let wanted = |ids: &mut dyn Iterator<Item = u32>| {
            let mut wanted = Vec::new();
            ids.for_each(|id| want(&mut wanted, id));
            wanted
        };
        choose(conn, "wanted_states", &wanted(&mut readings().flat_map(|one| &one.states).copied()))?;
        let mut state_of: Vec<(u32, Arc<str>)> = Vec::new();
        let mut find = conn.prepare(&chosen("id, file, sha256", "states", "wanted_states", "id"))?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            put(
                &mut state_of,
                row.get::<_, u32>(0)?,
                (row.get(1)?, shared(row.get_ref(2)?.as_str()?)),
                (NONE, shared("")),
            );
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut reads = Reads::new();
        for one in &held {
            let id = one.reading.unit;
            let unit = Unit {
                path: shared(&one.path),
                reader: shared(&one.reading.reader),
                whole: one.reading.whole,
                reads: one.reading.states.len(),
            };
            put(&mut units, id, unit, Unit::default());
            for (file, sha256) in one.reading.states.iter().map(|state| &state_of[*state as usize]) {
                let states = reads.entry(*file).or_default();
                match states.iter_mut().find(|(state, _)| state == sha256) {
                    Some((_, units)) => units.push(id),
                    None => states.push((sha256.clone(), vec![id])),
                }
            }
        }
        let pieces = wanted(&mut readings().flat_map(|one| &one.pieces).copied());
        let file_of = common.file_of(conn, &pieces)?;
        let state = |id: u32| {
            let (file, sha256) = &state_of[id as usize];
            (*file, sha256)
        };
        let mut states = States::load(&held, &paths.names, &reads, state, &file_of, [root, built]);

        let (mut of_now, mut own, mut of_none) = (Vec::new(), Vec::new(), Vec::new());
        for piece in (0..).zip(&pieces).filter_map(|(piece, is_wanted)| is_wanted.then_some(piece)) {
            match file_of[piece as usize] {
                NONE => of_none.push(piece),
                file if states.told(piece) != Told::default() => own.push((file, piece)),
                file => of_now.push((file, piece)),
            }
        }
        let taken = common.take(conn, of_now, own, &of_none, &states)?;
        drop(turn);
        let (now, own) = (Blocks::new(taken.shared, &common), Blocks::new(taken.own, &common));

        // What was written once and is not any more.
        let mut gone: HashMap<u32, Gone> = HashMap::new();
        let mut was_written: HashMap<u32, Vec<Lines>> = HashMap::new();
        let mut find = conn.prepare(
            "SELECT g.function, g.file, g.first, g.last, g.flags, g.name, g.sha256, f.key FROM gone g
             JOIN functions f ON f.id = g.function WHERE g.tree = ?1",
        )?;
        let mut rows = find.query([tree])?;
        while let Some(row) = rows.next()? {
            let (function, file): (u32, u32) = (row.get(0)?, row.get(1)?);
            let (first, last) = (row.get(2)?, row.get(3)?);
            let told = Told { state: states.number(file, row.get_ref(6)?.as_str()?), kept: true };
            let now = function_of(function, [now.home(function), own.home(function)]);
            // It is written elsewhere now, or its text has come back.
            if now.is_some_and(|(_, row)| row.flags.has("d") && row.told.state == 0) || told.state == 0 {
                continue;
            }
            if now.is_none() {
                let (key, name) = (shared(row.get_ref(7)?.as_str()?), shared(row.get_ref(5)?.as_str()?));
                let flags = Flags::of(row.get_ref(4)?.as_str()?);
                gone.insert(function, Gone { key, name, file, first, last, flags, told });
            }
            add(&mut was_written, file, Lines { function, first, last, told });
        }
        let mut lost: Vec<Edge> = Vec::new();
        let mut others = HashMap::new();
        let mut find = conn.prepare(
            "SELECT l.source, l.target, l.kind, l.file, l.line, l.sha256, f.key FROM lost l
             JOIN functions f ON f.id = l.source WHERE l.tree = ?1",
        )?;
        let mut rows = find.query([tree])?;
        while let Some(row) = rows.next()? {
            let (source, target, kind) = (row.get(0)?, row.get(1)?, Kind::of(row.get_ref(2)?.as_str()?));
            let (file, line) = (row.get(3)?, row.get(4)?);
            let told = Told { state: states.number(file, row.get_ref(5)?.as_str()?), kept: true };
            let key = row.get_ref(6)?.as_str()?;
            if key.starts_with(OTHER) {
                others.insert(source, key.to_string());
            }
            lost.push(Edge { source, target, file, line, kind, told });
        }

        let skipped = skipped(&held, &reads, &now, &own, &states, file_of.len());
        let mut graph = Self {
            units,
            reads,
            root: root.to_path_buf(),
            paths,
            shared: now,
            own,
            loose: taken.loose,
            functions: Same::default(),
            things: Same::default(),
            gone,
            lost: Vec::new(),
            lost_to: Vec::new(),
            others,
            perhaps: HashMap::new(),
            before: HashMap::new(),
            states,
            was_written,
            skipped,
            words: Words::default(),
            _tidied: Tidied(common.clone()),
        };
        graph.join();
        graph.keep_newest();
        graph.lose(lost);
        graph.keep_newest_open();
        let mut own = std::mem::take(&mut graph.own);
        common.same(&mut own.all);
        graph.own = Blocks::new(own.all, &common);
        graph.words = Words::of(&graph);
        Ok(graph)
    }

    /// Finds out which functions and things are one, now that all are known.
    fn join(&mut self) {
        let mut all: Vec<(u32, &FunctionRow, u32)> = Vec::new();
        for Block { file, facts, .. } in self.all() {
            all.extend(facts.functions.iter().map(|row| (row.id, row, *file)));
        }
        all.par_sort_unstable_by_key(|(id, row, ..)| (*id, row.rank()));
        all.dedup_by_key(|(id, ..)| *id);
        let known = all.iter().map(|(id, row, file)| Known {
            id: *id,
            key: &row.key,
            bare: Bare::with(&row.key, row.bare),
            function: function_from(row, *file),
        });
        let gone = self.gone.iter().map(|(id, one)| Known {
            id: *id,
            key: &one.key,
            bare: Bare::of(&one.key),
            function: one.function(),
        });
        let mut functions: Vec<Known> = known.chain(gone).collect();
        functions.sort_unstable_by_key(|one| one.id);
        let (is, perhaps) = same(&functions);
        let is = Same::new(is);
        let before = self.before(&functions, &is);
        let things = Same::new(self.same_things());
        self.was_written.values_mut().for_each(|all| all.retain(|one| is.is(one.function) == one.function));
        (self.functions, self.things, self.perhaps, self.before) = (is, things, perhaps, before);
    }

    /// For each function that is there now those that are not any more and have its name and place.
    fn before(&self, functions: &[Known], is: &Same) -> HashMap<u32, Vec<u32>> {
        let ones = || functions.iter().filter(|one| is.is(one.id) == one.id);
        let gone: Vec<&Known> = ones().filter(|one| one.function.told.state > 0).collect();
        let mut before = HashMap::new();
        if gone.is_empty() {
            return before;
        }
        // By the file they are first declared in; that of a function of C++ can be a header.
        let place = |one: &Known<'_>| -> String {
            let declared = one.key.rsplit_once("@@").and_then(|(_, place)| place.rsplit_once(':'));
            declared.map_or_else(|| self.path(one.function.file), |(file, _)| file).to_string()
        };
        let names: HashSet<&str> = gone.iter().map(|one| one.function.name).collect();
        let mut now: HashMap<(String, &str), Vec<u32>> = HashMap::new();
        for one in ones().filter(|one| one.function.told.state == 0 && names.contains(one.function.name)) {
            add(&mut now, (place(one), one.function.name), one.id);
        }
        for one in gone {
            for is in now.get(&(place(one), one.function.name)).into_iter().flatten() {
                add(&mut before, *is, one.id);
            }
        }
        before
    }

    /// A thing that is only named in a file is the one that is written elsewhere.
    fn same_things(&self) -> Vec<(u32, u32)> {
        let mut all: Vec<(u32, &ThingRow, u32)> = Vec::new();
        for Block { file, facts, .. } in self.all() {
            all.extend(facts.things.iter().map(|row| (row.id, row, *file)));
        }
        all.par_sort_unstable_by_key(|(id, row, ..)| (*id, row.told, row.piece));
        all.dedup_by_key(|(id, ..)| *id);
        let is_now = |row: &ThingRow| row.whole && row.told.state == 0;
        let open: Vec<_> = all.iter().filter(|(_, row, _)| !is_now(row)).collect();
        let names: HashSet<Bare> = open.iter().map(|(_, row, _)| Bare::with(&row.key, row.bare)).collect();
        let mut written: HashMap<Bare, Vec<(u32, u32)>> = HashMap::new();
        for (id, row, file) in all.iter().filter(|(_, row, _)| is_now(row)) {
            let name = Bare::with(&row.key, row.bare);
            if names.contains(&name) {
                add(&mut written, name, (*id, *file));
            }
        }
        // One that is written is another only when it has moved in its file.
        let one = |(id, row, file): &&(u32, &ThingRow, u32)| {
            let of_name = written.get(&Bare::with(&row.key, row.bare))?.iter();
            let mut found = of_name.filter(|(_, there)| !row.whole || there == file);
            found.next().filter(|_| found.next().is_none()).map(|(is, _)| (*id, *is))
        };
        open.iter().filter_map(one).collect()
    }

    /// Whether a unit without errors tells of a function in this file as it is now.
    fn is_told_whole(&self, file: u32, function: u32) -> bool {
        self.functions.all(function).any(|id| {
            let here = self.shared.told_in(id).filter(|one| one.file == file);
            let mut tellers = here.flat_map(|one| of(&one.facts.tellers, id, |one| one.0));
            tellers.any(|(_, piece)| self.states.is_whole(*piece))
        })
    }

    /// Of what this tree alone tells only that stays for which nothing newer has come.
    fn keep_newest(&mut self) {
        let mut own = std::mem::take(&mut self.own.all);
        own.par_iter_mut().for_each(|block| {
            let Block { file, facts, .. } = Arc::get_mut(block).expect("no other tree has it yet");
            let (is, thing) = (|id| self.functions.is(id), |id| self.things.is(id));
            let mut edges = std::mem::take(&mut facts.edges).into_vec();
            edges.retain(|old| {
                let (source, target) = (is(old.source), is(old.target));
                let is_now = || {
                    self.functions.all(source).any(|id| {
                        let mut now =
                            self.shared.used_there(*file, id).flat_map(|now| now.facts.edges_from(id));
                        now.any(|edge| is(edge.target) == target)
                    })
                };
                !self.is_told_whole(*file, source) && (old.told.state == 0 || !is_now())
            });
            let mut uses = std::mem::take(&mut facts.uses).into_vec();
            uses.retain(|old| {
                let (source, what) = (is(old.source), thing(old.thing));
                let is_now = || {
                    self.things.all(what).any(|id| {
                        let now = self.shared.used_there(*file, id);
                        let mut now = now.flat_map(|now| of(&now.facts.uses, id, |one| one.thing));
                        now.any(|one| (is(one.source), one.way) == (source, old.way))
                    })
                };
                !self.is_told_whole(*file, source) && (old.told.state == 0 || !is_now())
            });
            let open = std::mem::take(&mut facts.open).into_vec();
            facts.put(edges, uses, open);
        });
        self.own.all = own;
    }

    /// The same for the calls the code does not settle, once all others are known.
    fn keep_newest_open(&mut self) {
        let newest = |block: &Arc<Block>| {
            let Block { file, facts, .. } = &**block;
            let mut open = facts.open.to_vec();
            open.retain(|old| {
                let source = self.functions.is(old.source);
                let is_now = || {
                    let what = facts.text(old.what);
                    self.functions.all(source).any(|id| {
                        self.shared.used_there(*file, id).any(|now| {
                            let mut same = of(&now.facts.open, id, |row| row.source).iter();
                            same.any(|row| now.facts.text(row.what) == what && self.is_open(*file, row))
                        })
                    })
                };
                self.is_open(*file, old)
                    && !self.is_told_whole(*file, source)
                    && (old.told.state == 0 || !is_now())
            });
            open
        };
        let open: Vec<Vec<OpenRow>> = self.own.all.par_iter().map(newest).collect();
        for (block, open) in self.own.all.iter_mut().zip(open) {
            Arc::get_mut(block).expect("no other tree has it yet").facts.open = open.into();
        }
    }

    /// Calls that have lost their target, unless there is another of the name for the same place now.
    fn lose(&mut self, mut lost: Vec<Edge>) {
        for edge in &mut lost {
            (edge.source, edge.target) = (self.functions.is(edge.source), self.functions.is(edge.target));
        }
        lost.retain(|edge| {
            let name = self.function(edge.target).name;
            let now = self.callees(edge.source);
            let mut there = now.iter().filter(|now| (now.file, now.line) == (edge.file, edge.line));
            !name.is_empty() && !there.any(|now| self.function(now.target).name == name)
        });
        lost.sort_unstable();
        self.lost_to = lost.clone();
        self.lost_to.sort_unstable_by_key(|edge| (edge.target, *edge));
        self.lost = lost;
    }

    pub(super) fn path(&self, file: u32) -> &str {
        self.paths.names.get(file as usize).map_or("", |path| path)
    }

    pub(super) fn number_of(&self, path: &str) -> Option<u32> {
        self.paths.numbers.get(path).copied()
    }

    /// What is told of a file.
    fn facts(&self, file: u32) -> impl Iterator<Item = &Facts> {
        self.shared.of_file(file).chain(self.own.of_file(file)).map(|one| &one.facts)
    }

    #[cfg(test)]
    pub(super) fn shared_of(&self, path: &str) -> Vec<Arc<Block>> {
        of_file(&self.shared.all, self.number_of(path).unwrap()).to_vec()
    }

    fn all(&self) -> impl Iterator<Item = &Block> {
        self.shared.all.iter().chain(&self.own.all).map(|one| &**one)
    }

    /// Where it is told what a function or thing is: now, and in what this tree alone has.
    fn homes(&self, id: u32) -> [Option<&Block>; 2] {
        [self.shared.home(id), self.own.home(id)]
    }

    /// Where it uses something or is used.
    fn used_in(&self, id: u32) -> impl Iterator<Item = &Block> {
        self.shared.used_in(id).chain(self.own.used_in(id))
    }

    /// All files of which something is told, also those that are not there any more.
    pub(super) fn told_files(&self) -> impl Iterator<Item = u32> {
        let mut all: Vec<u32> =
            self.all().map(|one| one.file).chain(self.was_written.keys().copied()).collect();
        all.sort_unstable();
        all.dedup();
        all.into_iter()
    }

    pub(super) fn function(&self, id: u32) -> Function<'_> {
        if let Some(gone) = self.gone.get(&id) {
            return gone.function();
        }
        let nobody = Function {
            name: "",
            file: NONE,
            first: 0,
            last: 0,
            flags: Flags::default(),
            told: Told::default(),
        };
        function_of(id, self.homes(id)).map_or(nobody, |(one, row)| function_from(row, one.file))
    }

    pub(super) fn thing(&self, id: u32) -> Thing<'_> {
        let rows = self.homes(id).into_iter().flatten().filter_map(|one| Some((one, one.facts.thing(id)?)));
        let best = rows.min_by_key(|(_, row)| row.rank());
        let (Block { file, .. }, row) = best.expect("only what is told of has a number here");
        let ThingRow { line, is_type, whole, told, .. } = *row;
        Thing { name: &row.name, file: *file, line, is_type, whole, told }
    }

    /// What the compiler calls a function.
    pub(super) fn key(&self, id: u32) -> &str {
        let own =
            self.gone.get(&id).map(|gone| &*gone.key).or_else(|| self.others.get(&id).map(|key| &**key));
        let told = || {
            self.homes(id).into_iter().flatten().find_map(|Block { facts, .. }| {
                let other = || of(&facts.others, id, |one| one.0).first().map(|one| &*one.1);
                facts.function(id).map(|row| &*row.key).or_else(other)
            })
        };
        own.or_else(told).unwrap_or_default()
    }

    /// The functions with a name that stand in a file, in rising order.
    pub(super) fn functions_in(&self, file: u32) -> Vec<u32> {
        let is_here = |id: &u32| self.functions.is(*id) == *id && self.function(*id).file == file;
        let told = self.facts(file).flat_map(|facts| &facts.functions).map(|row| row.id);
        // A header that many units read tells of each in many blocks.
        let mut all: Vec<u32> = told.collect();
        all.sort_unstable();
        all.dedup();
        all.retain(is_here);
        let gone = self.was_written.get(&file).into_iter().flatten().map(|lines| lines.function);
        all.extend(gone.filter(|id| self.gone.contains_key(id)));
        all.sort_unstable();
        all.dedup();
        all
    }

    /// All functions with a name and all types, in rising order.
    pub(super) fn all_named(&self) -> [Vec<u32>; 2] {
        let all: Vec<&Block> = self.all().collect();
        let functions = all.par_iter().flat_map_iter(|one| one.facts.functions.iter().map(|row| row.id));
        let functions = functions.chain(self.gone.par_iter().map(|(id, _)| *id));
        let types = all.par_iter().flat_map_iter(|one| one.facts.things.iter().filter(|row| row.is_type));
        let mut functions: Vec<u32> = functions.filter(|id| self.functions.is(*id) == *id).collect();
        let mut types: Vec<u32> = types.map(|row| row.id).filter(|id| self.things.is(*id) == *id).collect();
        for all in [&mut functions, &mut types] {
            all.par_sort_unstable();
            all.dedup();
        }
        let types = types.into_par_iter().filter(|id| self.thing(*id).is_type).collect();
        [functions, types]
    }

    /// The types, fields and values of a file, in the order of their lines.
    pub(super) fn things_in(&self, file: u32) -> Vec<u32> {
        let rows = self.facts(file).flat_map(|facts| &facts.things);
        let is_here = |id: &u32| self.things.is(*id) == *id && self.thing(*id).file == file;
        let mut all: Vec<u32> = rows.map(|row| row.id).collect();
        all.sort_unstable();
        all.dedup();
        let mut all: Vec<(u32, u32)> =
            all.into_iter().filter(is_here).map(|id| (self.thing(id).line, id)).collect();
        all.sort_unstable();
        all.into_iter().map(|(_, id)| id).collect()
    }

    /// The lines of a file in which functions are declared that are written elsewhere, or were written once.
    pub(super) fn declared(&self, file: u32) -> impl Iterator<Item = Lines> {
        let was = self.was_written.get(&file).into_iter().flatten().copied();
        let mut named: Vec<&Lines> = self.facts(file).flat_map(|facts| &facts.lines).collect();
        named.sort_unstable();
        named.dedup();
        let named =
            named.into_iter().map(|lines| Lines { function: self.functions.is(lines.function), ..*lines });
        was.chain(named.filter(|lines| self.function(lines.function).flags.has("d")))
    }

    /// The functions that this one overrides at once, and those that override it.
    pub(super) fn bases(&self, function: u32) -> impl Iterator<Item = u32> {
        self.pairs(&self.loose.bases, function)
    }

    pub(super) fn overriders(&self, function: u32) -> impl Iterator<Item = u32> {
        self.pairs(&self.loose.overriders, function)
    }

    fn pairs<'a>(&'a self, all: &'a [(u32, u32)], function: u32) -> impl Iterator<Item = u32> {
        let own = self.functions.all(function).flat_map(|id| of(all, id, |pair| pair.0));
        own.map(|pair| self.functions.is(pair.1))
    }

    /// The types by which a function whose address is taken can be called, and the functions of such a type.
    pub(super) fn types(&self, function: u32) -> Vec<&str> {
        let own = self.functions.all(function).flat_map(|id| of(&self.loose.types, id, |one| one.0));
        own.map(|one| &*one.1).collect()
    }

    pub(super) fn of_type(&self, kind: &str) -> impl Iterator<Item = u32> {
        let all = &self.loose.of_type;
        let from = all.partition_point(|one| *one.0 < *kind);
        let count = all[from..].partition_point(|one| *one.0 == *kind);
        all[from..from + count].iter().map(|one| self.functions.is(one.1))
    }

    /// Whether a call is still open. What a template leaves open, one of its instances may have settled.
    fn is_open(&self, file: u32, row: &OpenRow) -> bool {
        let source = self.functions.is(row.source);
        let is_settled = || {
            let there = |id| self.shared.used_there(file, id).chain(self.own.used_there(file, id));
            let mut own = self
                .functions
                .all(source)
                .flat_map(|id| there(id).flat_map(move |one| one.facts.edges_from(id)));
            let mut lost = of(&self.lost, source, |edge| edge.source).iter();
            own.any(|edge| edge.line == row.line)
                || lost.any(|edge| (edge.file, edge.line) == (file, row.line))
        };
        row.pointer || self.language(file) == Some(Language::TypeScript) || !is_settled()
    }

    /// The calls the code does not settle, of those that are wanted by whether they go through a pointer and by what they
    /// call.
    pub(super) fn open(&self, is_wanted: impl Fn(bool, &str) -> bool) -> Vec<Open<'_>> {
        let mut found = Vec::new();
        for one in self.all() {
            let is_wanted = |row: &&OpenRow| is_wanted(row.pointer, one.facts.text(row.what));
            found.extend(one.facts.open.iter().filter(is_wanted).filter_map(|row| self.open_in(one, row)));
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The same for all of one function, in the order of their lines.
    pub(super) fn open_of(&self, function: u32) -> Vec<Open<'_>> {
        let of_file = |id: u32| {
            self.used_in(id).flat_map(move |one| {
                let rows = of(&one.facts.open, id, |row| row.source);
                rows.iter().filter_map(move |row| self.open_in(one, row))
            })
        };
        let mut all: Vec<Open> = self.functions.all(function).flat_map(of_file).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    fn open_in<'a>(&self, one: &'a Block, row: &OpenRow) -> Option<Open<'a>> {
        let (source, line, pointer) = (self.functions.is(row.source), row.line, row.pointer);
        let open = Open { source, file: one.file, line, pointer, what: one.facts.text(row.what) };
        self.is_open(one.file, row).then_some(open)
    }

    /// What the units have told of a file in this state; when none is given, in any.
    pub(super) fn status(&self, file: &str, state: Option<&str>) -> Status {
        let file = self.number_of(file);
        let reads = file.and_then(|file| self.reads.get(&file)).into_iter().flatten();
        let here = reads.filter(|(read, _)| state.is_none_or(|state| *state == **read));
        let units = here.flat_map(|(_, units)| units).map(|unit| self.units[*unit as usize].whole);
        match units.max() {
            None => Status::Unread,
            Some(false) => Status::Errors,
            Some(true) => {
                Status::Read(file.and_then(|file| self.skipped.get(&file)).cloned().unwrap_or_default())
            }
        }
    }

    /// Says why nothing is known of these lines: no reader has understood them. To be asked when none is left to read.
    pub fn why_unknown(&self, file: &Path, first: usize, last: usize) -> Option<&'static str> {
        let file = file.strip_prefix(&self.root).unwrap_or(file).to_string_lossy().replace('\\', "/");
        let meets = |(from, to): &(u32, u32)| *from as usize <= last && first <= *to as usize;
        match self.status(&file, None) {
            Status::Unread => {
                Some("callers and callees can't be indexed: nothing in this build compiles this file")
            }
            Status::Errors => Some(
                "indexing callers and callees failed: the compiler found errors here and did not come to an end",
            ),
            Status::Read(left_out) if left_out.iter().any(meets) => {
                Some("callers and callees can't be indexed: this build leaves these lines out")
            }
            Status::Read(_) => None,
        }
    }

    /// Whose code a file has.
    pub(super) fn language(&self, file: u32) -> Option<Language> {
        Language::of(Path::new(self.path(file)))
    }

    /// Goes through the calls of a function as they are told, one perhaps several times.
    pub(super) fn each_call_of(&self, function: u32, mut each: impl FnMut(Edge)) {
        for id in self.functions.all(function) {
            for edge in self.used_in(id).flat_map(|one| one.facts.edges_to(id)) {
                each(Edge { source: self.functions.is(edge.source), target: function, ..*edge });
            }
        }
        of(&self.lost_to, function, |edge| edge.target).iter().for_each(|edge| each(*edge));
    }

    pub(super) fn callers(&self, function: u32) -> Vec<Edge> {
        let mut all = Vec::new();
        self.each_call_of(function, |edge| all.push(edge));
        once(all)
    }

    pub(super) fn callees(&self, function: u32) -> Vec<Edge> {
        let mut all = of(&self.lost, function, |edge| edge.source).to_vec();
        for id in self.functions.all(function) {
            let edges = self.used_in(id).flat_map(|one| one.facts.edges_from(id));
            all.extend(edges.map(|edge| Edge {
                source: function,
                target: self.functions.is(edge.target),
                ..*edge
            }));
        }
        once(all)
    }

    pub(super) fn uses_of(&self, thing: u32) -> Vec<Use> {
        let mut all = Vec::new();
        for id in self.things.all(thing) {
            let uses = self.used_in(id).flat_map(|one| of(&one.facts.uses, id, |one| one.thing));
            all.extend(uses.map(|one| Use { thing, source: self.functions.is(one.source), ..*one }));
        }
        all.sort_unstable();
        // The newest of the same comes first.
        all.dedup_by_key(|one| Use { told: Told::default(), ..*one });
        all
    }

    /// How many functions and places the graph has.
    pub fn size(&self) -> (usize, usize) {
        {
            let functions = self.told_files().map(|file| self.functions_in(file).len()).sum();
            let edges = self.all().flat_map(|one| &one.facts.edges);
            let is = |id| self.functions.is(id);
            let edges = edges.map(|edge| Edge { source: is(edge.source), target: is(edge.target), ..*edge });
            (functions, once(edges.chain(self.lost.iter().copied()).collect()).len())
        }
    }
}

impl Gone {
    fn function(&self) -> Function<'_> {
        let Self { file, first, last, flags, told, .. } = *self;
        Function { name: &self.name, file, first, last, flags, told }
    }
}

fn function_from(row: &FunctionRow, file: u32) -> Function<'_> {
    let FunctionRow { first, last, flags, told, .. } = *row;
    Function { name: &row.name, file, first, last, flags, told }
}

/// What is told of a function where it counts most.
fn function_of(id: u32, homes: [Option<&Block>; 2]) -> Option<(&Block, &FunctionRow)> {
    let rows = homes.into_iter().flatten().filter_map(|one| Some((one, one.facts.function(id)?)));
    rows.min_by_key(|(_, row)| row.rank())
}

/// Each of these calls once, in order; of the same ones the newest stays.
fn once(mut all: Vec<Edge>) -> Vec<Edge> {
    all.sort_unstable();
    all.dedup_by_key(|edge| Edge { told: Told::default(), ..*edge });
    all
}

/// By file, the lines that every unit leaves out that reads it.
fn skipped(
    held: &[Held],
    reads: &Reads,
    now: &Blocks,
    own: &Blocks,
    states: &States,
    pieces: usize,
) -> HashMap<u32, Vec<(u32, u32)>> {
    // A unit tells all of one file in one piece.
    let mut units = vec![0_u32; pieces];
    held.iter().flat_map(|one| &one.reading.pieces).for_each(|piece| units[*piece as usize] += 1);
    let mut by: HashMap<u32, HashMap<(u32, u32), usize>> = HashMap::new();
    for block in now.all.iter().chain(&own.all) {
        for (piece, first, last) in &block.facts.skipped {
            if states.told(*piece).state == 0 {
                let of_file = by.entry(block.file).or_default();
                *of_file.entry((*first, *last)).or_default() += units[*piece as usize] as usize;
            }
        }
    }
    let mut skipped = HashMap::new();
    for (file, by) in by {
        let reads: usize = reads.get(&file).into_iter().flatten().map(|(_, units)| units.len()).sum();
        let mut lines: Vec<(u32, u32)> =
            by.into_iter().filter(|(_, units)| *units == reads).map(|(lines, _)| lines).collect();
        if !lines.is_empty() {
            lines.sort_unstable();
            skipped.insert(file, lines);
        }
    }
    skipped
}

fn put<T: Clone>(all: &mut Vec<T>, id: u32, value: T, empty: T) {
    let id = id as usize;
    if all.len() <= id {
        all.resize(id + 1, empty);
    }
    all[id] = value;
}

fn add<K: std::hash::Hash + Eq, V>(map: &mut HashMap<K, Vec<V>>, key: K, value: V) {
    map.entry(key).or_default().push(value);
}

/// For each function some others by their numbers.
type Others = HashMap<u32, Vec<u32>>;

/// A function with its number and key.
struct Known<'a> {
    id: u32,
    key: &'a str,
    bare: Bare<'a>,
    function: Function<'a>,
}

/// A function declared in two files, or only named here and written there, is one: the one that is written. Where several
/// programs each write one of that name, the declaration may mean any of them. One that is known only from an older state
/// of its file is the one of now that has the same name and type there: it has moved. Returns those that stand for another
/// one, and for each written one the declarations that may mean it.
fn same(functions: &[Known]) -> (Vec<(u32, u32)>, Others) {
    let bare = |at: usize| functions[at].bare;
    let is_now = |at: usize| functions[at].function.told.state == 0;
    let is_written = |at: usize| functions[at].function.flags.has("d");
    // Nothing is to be found out of one that is written and as it is now, and most are.
    let open: Vec<usize> = (0..functions.len()).filter(|at| !is_written(*at) || !is_now(*at)).collect();
    let names: HashSet<Bare> = open.iter().map(|at| bare(*at)).collect();
    let mut written: HashMap<Bare, Vec<usize>> = HashMap::new();
    let mut named: HashMap<Bare, Vec<usize>> = HashMap::new();
    for at in (0..functions.len()).filter(|at| names.contains(&bare(*at))) {
        // An older state counts for as long as there is no newer one.
        let of = if is_written(at) { &mut written } else { &mut named };
        let all = of.entry(bare(at)).or_default();
        match all.first().map(|first| is_now(*first)) {
            Some(true) if !is_now(at) => {}
            Some(false) if is_now(at) => *all = vec![at],
            _ => all.push(at),
        }
    }
    let mut one = Vec::new();
    let mut perhaps = HashMap::new();
    for at in open {
        let (id, file) = (functions[at].id, functions[at].function.file);
        let moved = |of: &HashMap<Bare, Vec<usize>>| {
            let all = of.get(&bare(at)).into_iter().flatten().copied();
            let mut here = all.filter(|is| is_now(*is) && functions[*is].function.file == file);
            here.next().filter(|_| !is_now(at) && here.next().is_none()).map(|is| functions[is].id)
        };
        if is_written(at) {
            one.extend(moved(&written).map(|is| (id, is)));
            continue;
        }
        match written.get(&bare(at)).map(Vec::as_slice) {
            Some([single]) => one.push((id, functions[*single].id)),
            Some(several) => {
                for is in several {
                    add(&mut perhaps, functions[*is].id, id);
                }
            }
            None => one.extend(moved(&named).map(|is| (id, is))),
        }
    }
    (one, perhaps)
}
