//! All functions and their calls in memory, made from the store. It never changes: after a reading a new one is made.

use super::language::Language;
use super::store::Store;
use anyhow::Result;
use rayon::prelude::*;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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

/// One place where `source` calls `target`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Edge {
    pub source: u32,
    pub target: u32,
    pub file: u32,
    pub line: u32,
    pub kind: Kind,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    pub(super) things: HashMap<u32, Thing>,
    /// By file, sorted by line.
    pub(super) things_in: HashMap<u32, Vec<u32>>,
    /// Sorted by thing.
    pub(super) uses: Vec<Use>,
    pub(super) unseen: Vec<Unseen>,
    pub(super) in_file: HashMap<u32, Vec<u32>>,
    pub(super) skipped: HashMap<u32, Vec<(u32, u32)>>,
}

impl Graph {
    pub fn load(store: &Store, root: &Path) -> Result<Self> {
        let conn = &store.conn;
        let mut files: Vec<String> = Vec::new();
        let mut find = conn.prepare("SELECT id, path FROM files")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            put(&mut files, row.get::<_, u32>(0)?, row.get(1)?, String::new());
        }
        let mut keys: Vec<String> = Vec::new();
        let mut find = conn.prepare("SELECT id, key FROM functions")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            put(&mut keys, row.get::<_, u32>(0)?, row.get(1)?, String::new());
        }
        let none = Function { name: String::new(), file: NONE, first: 0, last: 0, flags: String::new() };
        let mut functions = vec![none; keys.len()];
        let mut find = conn.prepare("SELECT function, file, first, last, flags, name FROM definitions")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let at = &mut functions[row.get::<_, usize>(0)?];
            let flags = row.get_ref(4)?.as_str()?;
            if at.name.is_empty() || flags.contains('d') && !at.flags.contains('d') {
                *at = Function {
                    name: row.get(5)?,
                    file: row.get(1)?,
                    first: row.get(2)?,
                    last: row.get(3)?,
                    flags: flags.to_string(),
                };
            }
        }
        let (one, perhaps) = same(&keys, &functions);
        let is = |id: u32| one[id as usize];

        let mut to = Vec::new();
        let mut find = conn.prepare("SELECT source, target, kind, file, line FROM edges")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let kind = match row.get_ref(2)?.as_str()? {
                "virtual" => Kind::Virtual,
                "builds" => Kind::Builds,
                "ends" => Kind::Ends,
                "names" => Kind::Names,
                "lambda" => Kind::Lambda,
                _ => Kind::Call,
            };
            to.push(Edge {
                source: is(row.get(0)?),
                target: is(row.get(1)?),
                file: row.get(3)?,
                line: row.get(4)?,
                kind,
            });
        }
        let mut from = to.clone();
        from.sort_unstable();
        from.dedup();
        to = from.clone();
        to.sort_unstable_by_key(|edge| (edge.target, *edge));

        let mut open = Vec::new();
        let settled: HashSet<(u32, u32, u32)> =
            from.iter().map(|edge| (edge.source, edge.file, edge.line)).collect();
        let mut find = conn.prepare("SELECT source, file, line, pointer, what FROM unsettled")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let call = Open {
                source: is(row.get(0)?),
                file: row.get(1)?,
                line: row.get(2)?,
                pointer: row.get(3)?,
                what: row.get(4)?,
            };
            // What a template leaves open, one of its instances may have settled.
            if call.pointer || !settled.contains(&(call.source, call.file, call.line)) {
                open.push(call);
            }
        }
        open.sort_unstable();
        open.dedup();

        let (mut bases, mut overriders) = (HashMap::new(), HashMap::new());
        let mut find = conn.prepare("SELECT DISTINCT function, base FROM overrides")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let (function, base) = (is(row.get(0)?), is(row.get(1)?));
            add(&mut bases, function, base);
            add(&mut overriders, base, function);
        }
        let (mut types, mut of_type) = (HashMap::new(), HashMap::new());
        let mut find = conn.prepare("SELECT DISTINCT function, type FROM addresses")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let (function, kind): (u32, String) = (is(row.get(0)?), row.get(1)?);
            add(&mut types, function, kind.clone());
            add(&mut of_type, kind, function);
        }
        let mut in_file: HashMap<u32, Vec<u32>> = HashMap::new();
        for (id, function) in functions.iter().enumerate() {
            if !function.name.is_empty() && one[id] == id as u32 {
                in_file.entry(function.file).or_default().push(id as u32);
            }
        }
        // A line is left out when every unit that reads its file leaves it out.
        let mut skipped: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        let mut find = conn.prepare(
            "SELECT s.file, s.first, s.last FROM skipped s JOIN holds h ON h.piece = s.piece GROUP BY 1, 2, 3
             HAVING COUNT(DISTINCT h.unit) = (SELECT COUNT(*) FROM reads r WHERE r.file = s.file)",
        )?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            add(&mut skipped, row.get(0)?, (row.get(1)?, row.get(2)?));
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut find = conn.prepare("SELECT id, path, reader FROM units")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get::<_, usize>(0)?;
            units.resize_with(units.len().max(id + 1), || Unit {
                path: String::new(),
                reader: String::new(),
                reads: 0,
            });
            (units[id].path, units[id].reader) = (row.get(1)?, row.get(2)?);
        }
        let mut reads: HashMap<u32, Vec<(String, Vec<u32>)>> = HashMap::new();
        let mut find = conn.prepare("SELECT unit, file, sha256 FROM reads")?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            let unit: u32 = row.get(0)?;
            units[unit as usize].reads += 1;
            let sha256 = row.get_ref(2)?.as_str()?;
            let states = reads.entry(row.get(1)?).or_default();
            match states.iter_mut().find(|(state, _)| state == sha256) {
                Some((_, units)) => units.push(unit),
                None => states.push((sha256.to_string(), vec![unit])),
            }
        }
        let (things, uses) = things(conn, &keys, &one)?;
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
            unseen: Vec::new(),
            in_file,
            skipped,
        };
        graph.look_at_unseen(store)?;
        Ok(graph)
    }

    /// Keeps all text no reader has understood, so that a name that stands there is told and not passed over.
    fn look_at_unseen(&mut self, store: &Store) -> Result<()> {
        let mut whole: HashMap<String, bool> = HashMap::new();
        let mut find = store.conn.prepare(
            "SELECT f.path, MAX(u.whole) FROM reads r JOIN files f ON f.id = r.file JOIN units u ON u.id = r.unit GROUP BY r.file",
        )?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            whole.insert(row.get(0)?, row.get(1)?);
        }
        let mut known: HashMap<String, u32> =
            (0..).zip(&self.files).map(|(id, path)| (path.clone(), id)).collect();
        let mut unseen = Vec::new();
        for entry in ignore::WalkBuilder::new(&self.root).hidden(false).build().flatten() {
            let path = entry.path();
            let is_script = Language::is_script(path);
            let Some(relative) =
                path.strip_prefix(&self.root).ok().filter(|_| is_script || Language::of(path).is_some())
            else {
                continue;
            };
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
            unseen.extend(whys.into_iter().map(|why| (file, why, entry.path().to_path_buf())));
        }
        let read = unseen.into_par_iter().filter_map(|(file, why, path)| {
            let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
            (why != Why::InScript || text.contains("python")).then_some(Unseen { file, why, text })
        });
        self.unseen = read.collect();
        Ok(())
    }

    /// Why nothing is known of these lines: no reader has understood them.
    pub fn why_unknown(&self, file: &Path, first: usize, last: usize) -> Option<&'static str> {
        let file = self.number(file)?;
        let mut here = self.unseen.iter().filter(|unseen| unseen.file == file);
        let why = here.find(|unseen| unseen.why != Why::InScript)?.why;
        let meets = |(from, to): &(u32, u32)| *from as usize <= last && first <= *to as usize;
        Some(match why {
            Why::NoReader => "this file is not read by any unit of this build",
            Why::Errors => "the compiler found errors here and did not come to an end",
            Why::LeftOut if self.skipped.get(&file)?.iter().any(meets) => "this build leaves these lines out",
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

/// All types, fields and values with their uses. One that is only named in a file is the one that is written elsewhere.
fn things(
    conn: &rusqlite::Connection,
    keys: &[String],
    one: &[u32],
) -> Result<(HashMap<u32, Thing>, Vec<Use>)> {
    let mut things: HashMap<u32, Thing> = HashMap::new();
    let mut find = conn.prepare("SELECT thing, name, file, line, kind, whole FROM things")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        if let Entry::Vacant(free) = things.entry(row.get(0)?) {
            let is_type = row.get_ref(4)?.as_str()? == "type";
            free.insert(Thing {
                name: row.get(1)?,
                file: row.get(2)?,
                line: row.get(3)?,
                is_type,
                whole: row.get(5)?,
            });
        }
    }
    let bare = |id: u32| keys[id as usize].split("@@").next().unwrap_or_default();
    let mut written: HashMap<&str, Vec<u32>> = HashMap::new();
    for (id, _) in things.iter().filter(|(_, thing)| thing.whole) {
        add(&mut written, bare(*id), *id);
    }
    let named: HashMap<u32, u32> = things
        .iter()
        .filter(|(_, thing)| !thing.whole)
        .filter_map(|(id, _)| match written.get(bare(*id))?.as_slice() {
            [single] => Some((*id, *single)),
            _ => None,
        })
        .collect();
    let mut uses = Vec::new();
    let mut find = conn.prepare("SELECT thing, source, kind, file, line FROM uses")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let thing = row.get(0)?;
        let way = match row.get_ref(2)?.as_str()? {
            "builds" => Way::Builds,
            "writes" => Way::Writes,
            "reads" => Way::Reads,
            _ => Way::Names,
        };
        let source = one[row.get::<_, usize>(1)?];
        let thing = named.get(&thing).copied().unwrap_or(thing);
        uses.push(Use { thing, way, source, file: row.get(3)?, line: row.get(4)? });
    }
    uses.par_sort_unstable();
    uses.dedup();
    things.retain(|id, _| !named.contains_key(id));
    Ok((things, uses))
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
/// programs each write one of that name, the declaration may mean any of them.
fn same(keys: &[String], functions: &[Function]) -> (Vec<u32>, HashMap<u32, Vec<u32>>) {
    let bare = |id: usize| keys[id].split("@@").next().unwrap_or_default();
    let mut written: HashMap<&str, Vec<u32>> = HashMap::new();
    for (id, function) in functions.iter().enumerate() {
        if function.flags.contains('d') {
            add(&mut written, bare(id), id as u32);
        }
    }
    let mut one: Vec<u32> = (0..keys.len() as u32).collect();
    let mut perhaps = HashMap::new();
    for (id, function) in functions.iter().enumerate() {
        if function.name.is_empty() || function.flags.contains('d') {
            continue;
        }
        match written.get(bare(id)).map(Vec::as_slice) {
            Some([single]) => one[id] = *single,
            Some(several) => {
                for is in several {
                    add(&mut perhaps, *is, id as u32);
                }
            }
            None => {}
        }
    }
    (one, perhaps)
}
