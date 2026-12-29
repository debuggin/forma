//! All functions and their calls in memory, made from the store. It never changes: after a reading a new one is made.

use super::language::Language;
use super::states::{States, Told, newest};
use super::store::{Held, Store};
use anyhow::Result;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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
    fn of(text: &str) -> Self {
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Open {
    pub source: u32,
    pub file: u32,
    pub line: u32,
    /// Through a pointer or a callable, `what` is its type; else a call in a template, `what` is its name.
    pub pointer: bool,
    pub what: String,
}

#[derive(Debug, Clone)]
pub(super) struct Function {
    /// Empty for code of others and for code outside any function.
    pub name: String,
    pub file: u32,
    pub first: u32,
    pub last: u32,
    pub flags: String,
    pub told: Told,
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
#[derive(Debug, Clone)]
pub(super) struct Thing {
    pub name: String,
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

/// A file with text that no reader has understood: all of it, or the lines this build leaves out.
pub(super) struct Unseen {
    pub file: u32,
    pub why: Why,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Why {
    NoReader,
    Errors,
    LeftOut,
    /// A script of the shell with code of Python in it.
    InScript,
}

#[derive(Clone, Default)]
pub(super) struct Unit {
    pub path: String,
    /// Which reader has read it, by its identity.
    pub reader: String,
    /// How many files it reads.
    pub reads: usize,
}

pub struct Graph {
    pub(super) units: Vec<Unit>,
    /// The states in which a file was read, each with the units that did; most often there is one.
    pub(super) reads: HashMap<u32, Vec<(String, Vec<u32>)>>,
    pub(super) root: PathBuf,
    pub(super) files: Vec<String>,
    pub(super) functions: Vec<Function>,
    pub(super) keys: Vec<String>,
    /// Sorted by target; `from` holds the same sorted by source.
    pub(super) to: Vec<Edge>,
    pub(super) from: Vec<Edge>,
    pub(super) open: Vec<Open>,
    /// Which functions a virtual one overrides, and by which it is overridden.
    pub(super) bases: HashMap<u32, Vec<u32>>,
    pub(super) overriders: HashMap<u32, Vec<u32>>,
    /// The types by which a function whose address is taken can be called, and the functions of such a type.
    pub(super) types: HashMap<u32, Vec<String>>,
    pub(super) of_type: HashMap<String, Vec<u32>>,
    /// Several programs have a function of one name: a declaration that may mean each of them.
    pub(super) perhaps: HashMap<u32, Vec<u32>>,
    /// Functions of the same name and file that are not there any more, but are still called by what was not read since, or
    /// does not compile now: most often it is the same one before its signature was changed.
    pub(super) before: HashMap<u32, Vec<u32>>,
    pub(super) states: States,
    pub(super) things: HashMap<u32, Thing>,
    /// By file, sorted by line.
    pub(super) things_in: HashMap<u32, Vec<u32>>,
    /// Sorted by thing.
    pub(super) uses: Vec<Use>,
    pub(super) unseen: Vec<Unseen>,
    pub(super) in_file: HashMap<u32, Vec<u32>>,
    /// By file, the lines in which functions are declared that are written elsewhere, or were written once.
    pub(super) declared: HashMap<u32, Vec<Lines>>,
    pub(super) skipped: HashMap<u32, Vec<(u32, u32)>>,
}

impl Graph {
    /// The facts of a store on the tree at `root`; `built` is the one whose build made what is not in git.
    pub fn load(store: &Store, root: &Path, built: &Path) -> Result<Self> {
        // All of it from one moment, while others write.
        let conn = &*store.conn.unchecked_transaction()?;
        let mut files: Vec<String> = Vec::new();
        let mut find = conn.prepare("SELECT id, path FROM files")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            put(&mut files, row.get::<_, u32>(0)?, row.get(1)?, String::new());
        }
        let tree = store.tree()?;
        let held = store.held(tree)?;
        // The store has what other trees hold as well, most often much more. Of that nothing is read.
        let readings = || held.iter().flat_map(|one| std::iter::once(&one.reading).chain(&one.kept));
        let of = |ids: &mut dyn Iterator<Item = u32>| {
            let mut wanted = Vec::new();
            ids.for_each(|id| want(&mut wanted, id));
            wanted
        };
        choose(conn, "wanted_pieces", &of(&mut readings().flat_map(|one| &one.pieces).copied()))?;
        choose(conn, "wanted_states", &of(&mut readings().flat_map(|one| &one.states).copied()))?;
        let mut state_of: Vec<(u32, String)> = Vec::new();
        let mut find = conn.prepare(&chosen("id, file, sha256", "states", "wanted_states", "id"))?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            put(&mut state_of, row.get::<_, u32>(0)?, (row.get(1)?, row.get(2)?), (NONE, String::new()));
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut reads: HashMap<u32, Vec<(String, Vec<u32>)>> = HashMap::new();
        for one in &held {
            let id = one.reading.unit;
            let unit = Unit {
                path: one.path.clone(),
                reader: one.reading.reader.clone(),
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
        let mut file_of: Vec<u32> = Vec::new();
        let mut find = conn.prepare(&chosen("id, file", "pieces", "wanted_pieces", "id"))?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            put(&mut file_of, row.get::<_, u32>(0)?, row.get::<_, Option<u32>>(1)?.unwrap_or(NONE), NONE);
        }
        let state = |id: u32| {
            let (file, sha256) = &state_of[id as usize];
            (*file, sha256.as_str())
        };
        let mut states = States::load(&held, &files, &reads, state, &file_of, [root, built]);
        // The functions a unit without errors tells of in the newest state of their file, each with the file.
        let mut whole: HashSet<(u32, u32)> = HashSet::new();
        // Which functions and things all this names. Their keys are read when that is known.
        let mut named_here: Vec<bool> = Vec::new();
        let most: usize =
            conn.query_row("SELECT coalesce(max(id) + 1, 0) FROM functions", [], |row| row.get(0))?;
        let none = Function {
            name: String::new(),
            file: NONE,
            first: 0,
            last: 0,
            flags: String::new(),
            told: Told::default(),
        };
        let mut functions = vec![none; most];
        let mut named: HashSet<(u32, Lines)> = HashSet::new();
        let of_pieces =
            |columns: &str, table: &str| conn.prepare(&chosen(columns, table, "wanted_pieces", "piece"));
        let mut find = of_pieces("function, file, first, last, flags, name, piece", "definitions")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let (id, piece) = (row.get::<_, usize>(0)?, row.get(6)?);
            want(&mut named_here, id as u32);
            let at = &mut functions[id];
            let (flags, told) = (row.get_ref(4)?.as_str()?, states.told(piece));
            if states.is_whole(piece) {
                whole.insert((id as u32, row.get(1)?));
            }
            if !flags.contains(['d', 'l', 'i']) {
                let (first, last) = (row.get(2)?, row.get(3)?);
                named.insert((row.get(1)?, Lines { function: id as u32, first, last, told }));
            }
            // Where it is written counts more than where it is named, and then how it is now.
            let rank = |flags: &str, told: Told| (!flags.contains('d'), told);
            if at.name.is_empty() || rank(flags, told) < rank(&at.flags, at.told) {
                *at = Function {
                    name: row.get(5)?,
                    file: row.get(1)?,
                    first: row.get(2)?,
                    last: row.get(3)?,
                    flags: flags.to_string(),
                    told,
                };
            }
        }
        // What was written once and is not any more.
        let mut was_written: Vec<(u32, Lines)> = Vec::new();
        let mut find = conn
            .prepare("SELECT function, file, first, last, flags, name, sha256 FROM gone WHERE tree = ?1")?;
        let mut rows = find.query([tree])?;
        while let Some(row) = rows.next()? {
            let (function, file): (u32, u32) = (row.get(0)?, row.get(1)?);
            let (first, last) = (row.get(2)?, row.get(3)?);
            let told = Told { state: states.number(file, row.get_ref(6)?.as_str()?), kept: true };
            want(&mut named_here, function);
            let at = &mut functions[function as usize];
            // It is written elsewhere now, or its text has come back.
            if at.flags.contains('d') && at.told.state == 0 || told.state == 0 {
                continue;
            }
            if at.name.is_empty() {
                *at = Function { name: row.get(5)?, file, first, last, flags: row.get(4)?, told };
            }
            was_written.push((file, Lines { function, first, last, told }));
        }
        // The calls and uses come as they are written; which functions are one is known only with their keys.
        let mut to = Vec::new();
        let mut find = of_pieces("source, target, kind, file, line, piece", "edges")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let (source, target, kind) = (row.get(0)?, row.get(1)?, Kind::of(row.get_ref(2)?.as_str()?));
            let (file, line, told) = (row.get(3)?, row.get(4)?, states.told(row.get(5)?));
            want(&mut named_here, source);
            want(&mut named_here, target);
            to.push((Edge { source, target, file, line, kind, told }, told));
        }
        let mut lost = Vec::new();
        let mut find =
            conn.prepare("SELECT source, target, kind, file, line, sha256 FROM lost WHERE tree = ?1")?;
        let mut rows = find.query([tree])?;
        while let Some(row) = rows.next()? {
            let (source, target, kind) = (row.get(0)?, row.get(1)?, Kind::of(row.get_ref(2)?.as_str()?));
            let (file, line) = (row.get(3)?, row.get(4)?);
            let told = Told { state: states.number(file, row.get_ref(5)?.as_str()?), kept: true };
            want(&mut named_here, source);
            want(&mut named_here, target);
            lost.push((Edge { source, target, file, line, kind, told }, told));
        }
        let (mut things, mut uses) = things(conn, &states, &mut named_here)?;
        choose(conn, "wanted_functions", &named_here)?;
        let mut keys: Vec<String> = vec![String::new(); most];
        let mut find = conn.prepare(&chosen("id, key", "functions", "wanted_functions", "id"))?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            keys[row.get::<_, usize>(0)?] = row.get(1)?;
        }
        let (one, perhaps) = same(&keys, &functions);
        let is = |id: u32| one[id as usize];
        let whole: HashSet<(u32, u32)> = whole.into_iter().map(|(id, file)| (is(id), file)).collect();

        let mut declared: HashMap<u32, Vec<Lines>> = HashMap::new();
        for (file, lines) in was_written {
            // One that has moved is still there.
            if is(lines.function) == lines.function {
                add(&mut declared, file, lines);
            }
        }
        for (file, lines) in named {
            let function = is(lines.function);
            if functions[function as usize].flags.contains('d') {
                add(&mut declared, file, Lines { function, ..lines });
            }
        }

        for (edge, _) in to.iter_mut().chain(&mut lost) {
            (edge.source, edge.target) = (is(edge.source), is(edge.target));
        }
        newest(
            &mut to,
            &whole,
            &states,
            |edge| (edge.source, edge.file),
            |edge| (edge.source, edge.target, edge.file),
        );
        // Calls that have lost their target, unless there is another of the name for the same place now.
        let called: HashSet<(u32, u32, u32, &str)> = to
            .iter()
            .map(|(edge, _)| {
                (edge.source, edge.file, edge.line, functions[edge.target as usize].name.as_str())
            })
            .collect();
        lost.retain(|(edge, _)| {
            let name = functions[edge.target as usize].name.as_str();
            !name.is_empty() && !called.contains(&(edge.source, edge.file, edge.line, name))
        });
        to.extend(lost);
        let mut from: Vec<Edge> = to.into_iter().map(|(edge, _)| edge).collect();
        from.sort_unstable();
        // The newest of the same comes first.
        from.dedup_by_key(|edge| Edge { told: Told::default(), ..*edge });
        let mut to = from.clone();
        to.sort_unstable_by_key(|edge| (edge.target, *edge));

        let mut open = Vec::new();
        let settled: HashSet<(u32, u32, u32)> =
            from.iter().map(|edge| (edge.source, edge.file, edge.line)).collect();
        let mut find = of_pieces("source, file, line, pointer, what, piece", "unsettled")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let piece = row.get(5)?;
            let call = Open {
                source: is(row.get(0)?),
                file: row.get(1)?,
                line: row.get(2)?,
                pointer: row.get(3)?,
                what: row.get(4)?,
            };
            // What a template leaves open, one of its instances may have settled.
            if call.pointer
                || !settled.contains(&(call.source, call.file, call.line))
                || Language::of(Path::new(&files[call.file as usize])) == Some(Language::TypeScript)
            {
                open.push((call, states.told(piece)));
            }
        }
        newest(
            &mut open,
            &whole,
            &states,
            |call| (call.source, call.file),
            |call| (call.source, call.file, call.what.clone()),
        );
        let mut open: Vec<Open> = open.into_iter().map(|(call, _)| call).collect();
        open.sort_unstable();
        open.dedup();

        let (mut bases, mut overriders) = (HashMap::new(), HashMap::new());
        let mut find = of_pieces("function, base", "overrides")?;
        let mut rows = find.query([])?;
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            let (function, base): (u32, u32) = (row.get(0)?, row.get(1)?);
            if seen.insert((function, base)) {
                add(&mut bases, is(function), is(base));
                add(&mut overriders, is(base), is(function));
            }
        }
        let (mut types, mut of_type) = (HashMap::new(), HashMap::new());
        let mut find = of_pieces("function, type", "addresses")?;
        let mut rows = find.query([])?;
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            let (function, kind): (u32, String) = (row.get(0)?, row.get(1)?);
            if seen.insert((function, kind.clone())) {
                add(&mut types, is(function), kind.clone());
                add(&mut of_type, kind, is(function));
            }
        }
        let mut in_file: HashMap<u32, Vec<u32>> = HashMap::new();
        for (id, function) in functions.iter().enumerate() {
            if !function.name.is_empty() && one[id] == id as u32 {
                in_file.entry(function.file).or_default().push(id as u32);
            }
        }
        // A line is left out when every unit that reads its file leaves it out.
        let mut left_out: HashMap<u32, Vec<(u32, u32, u32)>> = HashMap::new();
        let mut find = of_pieces("piece, file, first, last", "skipped")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let piece = row.get(0)?;
            if states.told(piece).state == 0 {
                add(&mut left_out, piece, (row.get(1)?, row.get(2)?, row.get(3)?));
            }
        }
        // A unit tells all of one file in one piece.
        let mut by: HashMap<(u32, u32, u32), usize> = HashMap::new();
        let mut may = vec![false; file_of.len()];
        left_out.keys().for_each(|piece| may[*piece as usize] = true);
        for piece in held.iter().flat_map(|one| &one.reading.pieces).filter(|piece| may[**piece as usize]) {
            left_out[piece].iter().for_each(|lines| *by.entry(*lines).or_default() += 1);
        }
        let mut skipped: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for ((file, first, last), units) in by {
            if reads
                .get(&file)
                .is_some_and(|all| all.iter().map(|(_, units)| units.len()).sum::<usize>() == units)
            {
                add(&mut skipped, file, (first, last));
            }
        }
        skipped.values_mut().for_each(|lines| lines.sort_unstable());
        join_things(&mut things, &mut uses, &keys, &one, &states, &whole);
        let uses: Vec<Use> = uses.into_iter().map(|(one, _)| one).collect();
        // By the file they are first declared in; that of a function of C++ can be a header.
        let home = |id: usize| match keys[id].rsplit_once("@@").and_then(|(_, place)| place.rsplit_once(':'))
        {
            Some((file, _)) => file,
            None => files.get(functions[id].file as usize).map_or("", String::as_str),
        };
        let gone = |(id, function): &(usize, &Function)| one[*id] == *id as u32 && function.told.state > 0;
        let names: HashSet<&str> =
            functions.iter().enumerate().filter(gone).map(|(_, function)| function.name.as_str()).collect();
        let mut now: HashMap<(&str, &str), Vec<u32>> = HashMap::new();
        for (id, function) in functions.iter().enumerate().filter(|(id, _)| one[*id] == *id as u32) {
            if function.told.state == 0 && names.contains(function.name.as_str()) {
                add(&mut now, (home(id), function.name.as_str()), id as u32);
            }
        }
        let mut before = HashMap::new();
        for (id, function) in functions.iter().enumerate().filter(gone) {
            if !function.name.is_empty() {
                for is in now.get(&(home(id), function.name.as_str())).into_iter().flatten() {
                    add(&mut before, *is, id as u32);
                }
            }
        }
        let mut things_in: HashMap<u32, Vec<u32>> = HashMap::new();
        for (id, thing) in &things {
            add(&mut things_in, thing.file, *id);
        }
        things_in.values_mut().for_each(|all| all.sort_unstable_by_key(|id| (things[id].line, *id)));
        let mut graph = Self {
            things,
            things_in,
            uses,
            units,
            reads,
            root: root.to_path_buf(),
            files,
            functions,
            keys,
            to,
            from,
            open,
            bases,
            overriders,
            types,
            of_type,
            perhaps,
            before,
            states,
            unseen: Vec::new(),
            in_file,
            declared,
            skipped,
        };
        graph.look_at_unseen(&held, &state_of);
        Ok(graph)
    }

    /// Keeps all text no reader has understood, so that a name that stands there is told and not passed over.
    fn look_at_unseen(&mut self, held: &[Held], state_of: &[(u32, String)]) {
        let mut whole: HashMap<String, bool> = HashMap::new();
        for one in held {
            for (file, _) in one.reading.states.iter().map(|state| &state_of[*state as usize]) {
                *whole.entry(self.files[*file as usize].clone()).or_default() |= one.reading.whole;
            }
        }
        let mut known: HashMap<String, u32> =
            (0..).zip(&self.files).map(|(id, path)| (path.clone(), id)).collect();
        let mut unseen = Vec::new();
        let paths = Mutex::new(Vec::new());
        ignore::WalkBuilder::new(&self.root).hidden(false).threads(8).build_parallel().run(|| {
            Box::new(|entry| {
                if let Ok(entry) = entry
                    && (Language::is_script(entry.path()) || Language::of(entry.path()).is_some())
                {
                    paths.lock().unwrap_or_else(|broken| broken.into_inner()).push(entry.into_path());
                }
                ignore::WalkState::Continue
            })
        });
        let mut paths = paths.into_inner().unwrap_or_else(|broken| broken.into_inner());
        paths.sort_unstable();
        for path in &paths {
            let is_script = Language::is_script(path);
            let Ok(relative) = path.strip_prefix(&self.root) else { continue };
            let relative = relative.to_string_lossy().replace('\\', "/");
            let language = Language::of(path).map(|_| match whole.get(&relative) {
                None => Some(Why::NoReader),
                Some(false) => Some(Why::Errors),
                Some(true) if known.get(&relative).is_some_and(|file| self.skipped.contains_key(file)) => {
                    Some(Why::LeftOut)
                }
                Some(true) => None,
            });
            // Of a script it is told what is not known of itself, and what is of the Python in it.
            let whys: Vec<Why> =
                language.flatten().into_iter().chain(is_script.then_some(Why::InScript)).collect();
            if whys.is_empty() {
                continue;
            }
            let next = self.files.len() as u32;
            let file = *known.entry(relative.clone()).or_insert_with(|| {
                self.files.push(relative);
                next
            });
            unseen.extend(whys.into_iter().map(|why| (file, why, path)));
        }
        let read = unseen.into_par_iter().filter_map(|(file, why, path)| {
            let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
            (why != Why::InScript || text.contains("python")).then_some(Unseen { file, why, text })
        });
        self.unseen = read.collect();
    }

    /// Says why nothing is known of these lines: no reader has understood them. To be asked when none is left to read.
    pub fn why_unknown(&self, file: &Path, first: usize, last: usize) -> Option<&'static str> {
        let file = self.number(file)?;
        let mut here = self.unseen.iter().filter(|unseen| unseen.file == file);
        let why = here.find(|unseen| unseen.why != Why::InScript)?.why;
        let meets = |(from, to): &(u32, u32)| *from as usize <= last && first <= *to as usize;
        Some(match why {
            Why::NoReader => "callers and callees can't be indexed: nothing in this build compiles this file",
            Why::Errors => {
                "indexing callers and callees failed: the compiler found errors here and did not come to an end"
            }
            Why::LeftOut if self.skipped.get(&file)?.iter().any(meets) => {
                "callers and callees can't be indexed: this build leaves these lines out"
            }
            Why::LeftOut | Why::InScript => return None,
        })
    }

    /// Whose code a file has.
    pub(super) fn language(&self, file: u32) -> Option<Language> {
        Language::of(Path::new(self.files.get(file as usize)?))
    }

    /// The lines of unseen text of one language where this word stands outside of a comment.
    pub(super) fn unseen_places(&self, language: Language, word: &str) -> Vec<(Why, u32, u32)> {
        let part = |c: char| c.is_alphanumeric() || c == '_' || c == '-' && language.is_shell();
        let in_file = |unseen: &Unseen| {
            let (text, mut places) = (&unseen.text, Vec::new());
            let (mut line, mut counted) = (1, 0);
            for (at, _) in text.match_indices(word) {
                if text[..at].ends_with(part) || text[at + word.len()..].starts_with(part) {
                    continue;
                }
                line += text[counted..at].matches('\n').count() as u32;
                counted = at;
                let begins = text[..at].rfind('\n').map_or(0, |end| end + 1);
                let left_out = || {
                    let mut parts = self.skipped.get(&unseen.file).into_iter().flatten();
                    parts.any(|(first, last)| (*first..=*last).contains(&line))
                };
                if !text[begins..at].contains(language.comment())
                    && (unseen.why != Why::LeftOut || left_out())
                {
                    places.push((unseen.why, unseen.file, line));
                }
            }
            places
        };
        if word.is_empty() {
            return Vec::new();
        }
        let ours = |unseen: &&Unseen| match unseen.why {
            Why::InScript => language == Language::Python,
            _ => self.language(unseen.file) == Some(language),
        };
        self.unseen.par_iter().filter(ours).flat_map_iter(in_file).collect()
    }

    pub(super) fn callers(&self, function: u32) -> &[Edge] {
        let from = self.to.partition_point(|edge| edge.target < function);
        let to = self.to.partition_point(|edge| edge.target <= function);
        &self.to[from..to]
    }

    pub(super) fn callees(&self, function: u32) -> &[Edge] {
        let from = self.from.partition_point(|edge| edge.source < function);
        let to = self.from.partition_point(|edge| edge.source <= function);
        &self.from[from..to]
    }

    pub(super) fn uses_of(&self, thing: u32) -> &[Use] {
        let from = self.uses.partition_point(|one| one.thing < thing);
        let to = self.uses.partition_point(|one| one.thing <= thing);
        &self.uses[from..to]
    }

    /// How many functions and places the graph has.
    pub fn size(&self) -> (usize, usize) {
        (self.in_file.values().map(Vec::len).sum(), self.to.len())
    }
}

/// All types, fields and values, and their uses as they are written.
type Things = (HashMap<u32, Thing>, Vec<(Use, Told)>);

fn things(conn: &rusqlite::Connection, states: &States, named: &mut Vec<bool>) -> Result<Things> {
    let mut things: HashMap<u32, Thing> = HashMap::new();
    let columns = "thing, name, file, line, kind, whole, piece";
    let mut find = conn.prepare(&chosen(columns, "things", "wanted_pieces", "piece"))?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let (id, told) = (row.get(0)?, states.told(row.get(6)?));
        want(named, id);
        if things.get(&id).is_none_or(|known| told < known.told) {
            let is_type = row.get_ref(4)?.as_str()? == "type";
            let (name, file, line, whole) = (row.get(1)?, row.get(2)?, row.get(3)?, row.get(5)?);
            things.insert(id, Thing { name, file, line, is_type, whole, told });
        }
    }
    let mut uses = Vec::new();
    let columns = "thing, source, kind, file, line, piece";
    let mut find = conn.prepare(&chosen(columns, "uses", "wanted_pieces", "piece"))?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let way = match row.get_ref(2)?.as_str()? {
            "builds" => Way::Builds,
            "writes" => Way::Writes,
            "reads" => Way::Reads,
            _ => Way::Names,
        };
        let (thing, source, told) = (row.get(0)?, row.get(1)?, states.told(row.get(5)?));
        want(named, thing);
        want(named, source);
        uses.push((Use { thing, way, source, file: row.get(3)?, line: row.get(4)?, told }, told));
    }
    Ok((things, uses))
}

/// One that is only named in a file is the one that is written elsewhere.
fn join_things(
    things: &mut HashMap<u32, Thing>,
    uses: &mut Vec<(Use, Told)>,
    keys: &[String],
    one: &[u32],
    states: &States,
    told_whole: &HashSet<(u32, u32)>,
) {
    let bare = |id: u32| keys[id as usize].split("@@").next().unwrap_or_default();
    let mut written: HashMap<&str, Vec<u32>> = HashMap::new();
    for (id, _) in things.iter().filter(|(_, thing)| thing.whole && thing.told.state == 0) {
        add(&mut written, bare(*id), *id);
    }
    // One that is written is another only when it has moved in its file.
    let same = |thing: &Thing, is: &u32| !thing.whole || things[is].file == thing.file;
    let named: HashMap<u32, u32> = things
        .iter()
        .filter(|(_, thing)| !thing.whole || thing.told.state > 0)
        .filter_map(|(id, thing)| {
            let mut found = written.get(bare(*id))?.iter().filter(|is| same(thing, is));
            found.next().filter(|_| found.next().is_none()).map(|is| (*id, *is))
        })
        .collect();
    for (one_use, _) in uses.iter_mut() {
        one_use.source = one[one_use.source as usize];
        one_use.thing = named.get(&one_use.thing).copied().unwrap_or(one_use.thing);
    }
    newest(
        uses,
        told_whole,
        states,
        |one| (one.source, one.file),
        |one| (one.source, one.thing, one.file, one.way),
    );
    uses.par_sort_unstable();
    uses.dedup_by_key(|(one, _)| Use { told: Told::default(), ..*one });
    things.retain(|id, _| !named.contains_key(id));
}

fn want(wanted: &mut Vec<bool>, id: u32) {
    let id = id as usize;
    if wanted.len() <= id {
        wanted.resize(id + 1 + id / 8, false);
    }
    wanted[id] = true;
}

/// Puts the numbers that are wanted into a table of this connection alone, as runs that lie together. Such a table is
/// written although others write into the store.
fn choose(conn: &rusqlite::Connection, name: &str, wanted: &[bool]) -> Result<()> {
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE IF NOT EXISTS {name}(first INTEGER PRIMARY KEY, last INTEGER NOT NULL) STRICT;
         DELETE FROM temp.{name};"
    ))?;
    let mut put = conn.prepare(&format!("INSERT INTO temp.{name} VALUES (?1, ?2)"))?;
    let mut at = 0;
    for run in wanted.chunk_by(|a, b| a == b) {
        if run[0] {
            put.execute([at, at + run.len() - 1])?;
        }
        at += run.len();
    }
    Ok(())
}

/// The question for the rows of a table that belong to what was chosen. The runs come first and each finds its rows by the
/// index, in rising order.
fn chosen(columns: &str, table: &str, name: &str, by: &str) -> String {
    let columns: Vec<String> = columns.split(", ").map(|column| format!("t.{column}")).collect();
    format!(
        "SELECT {} FROM temp.{name} w CROSS JOIN {table} t WHERE t.{by} BETWEEN w.first AND w.last",
        columns.join(", ")
    )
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

/// A function declared in two files, or only named here and written there, is one: the one that is written. Where several
/// programs each write one of that name, the declaration may mean any of them. One that is known only from an older state
/// of its file is the one of now that has the same name and type there: it has moved.
fn same(keys: &[String], functions: &[Function]) -> (Vec<u32>, HashMap<u32, Vec<u32>>) {
    let bare = |id: usize| keys[id].split("@@").next().unwrap_or_default();
    let mut written: HashMap<&str, Vec<u32>> = HashMap::new();
    let mut named: HashMap<&str, Vec<u32>> = HashMap::new();
    for (id, function) in functions.iter().enumerate().filter(|(_, function)| !function.name.is_empty()) {
        let (is_written, is_now) = (function.flags.contains('d'), function.told.state == 0);
        // An older state counts for as long as there is no newer one.
        let of = if is_written { &mut written } else { &mut named };
        let all = of.entry(bare(id)).or_default();
        let (first, known) = (all.first().copied(), id as u32);
        match first.map(|first| functions[first as usize].told.state == 0) {
            Some(true) if !is_now => {}
            Some(false) if is_now => *all = vec![known],
            _ => all.push(known),
        }
    }
    let mut one: Vec<u32> = (0..keys.len() as u32).collect();
    let mut perhaps = HashMap::new();
    for (id, function) in functions.iter().enumerate().filter(|(_, function)| !function.name.is_empty()) {
        let (is_written, is_old) = (function.flags.contains('d'), function.told.state > 0);
        let moved = |of: &HashMap<&str, Vec<u32>>| {
            let all = of.get(bare(id)).into_iter().flatten().copied();
            let mut here = all.filter(|is| {
                let is = &functions[*is as usize];
                is.told.state == 0 && is.file == function.file
            });
            here.next().filter(|_| is_old && here.next().is_none())
        };
        if is_written {
            one[id] = moved(&written).unwrap_or(id as u32);
            continue;
        }
        match written.get(bare(id)).map(Vec::as_slice) {
            Some([single]) => one[id] = *single,
            Some(several) => {
                for is in several {
                    add(&mut perhaps, *is, id as u32);
                }
            }
            None => one[id] = moved(&named).unwrap_or(id as u32),
        }
    }
    (one, perhaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store has the rows of many trees. Each table is asked by an index for those of one, and none is gone through.
    #[test]
    fn the_rows_of_other_trees_are_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("facts.db")).unwrap();
        let mut asked: Vec<(&str, &str, &str)> =
            vec![("states", "wanted_states", "id"), ("functions", "wanted_functions", "id")];
        asked.push(("pieces", "wanted_pieces", "id"));
        asked.extend(super::super::store::FACTS.map(|table| (table, "wanted_pieces", "piece")));
        for (table, name, by) in asked {
            choose(&store.conn, name, &[true, false, true, true]).unwrap();
            let question = format!("EXPLAIN QUERY PLAN {}", chosen(by, table, name, by));
            let mut plan = store.conn.prepare(&question).unwrap();
            let plan: Vec<String> = plan.query_map([], |row| row.get(3)).unwrap().flatten().collect();
            assert!(plan[0].starts_with("SCAN w"), "{table}: {plan:?}");
            assert!(plan[1].starts_with("SEARCH t USING"), "{table}: {plan:?}");
        }
        let mut runs = store.conn.prepare("SELECT first, last FROM temp.wanted_pieces").unwrap();
        let runs = runs.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        assert_eq!(runs.flatten().collect::<Vec<(u32, u32)>>(), [(0, 0), (2, 3)]);
    }
}
