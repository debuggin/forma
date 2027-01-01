//! What the working trees of a repository have in common, in memory once.
//!
//! The store keeps a piece once, however many trees hold it. Here a few pieces of one file make a block: trees that have
//! these pieces point to the same block, and only the first of them reads it from the store. Nobody changes it. A tree
//! adds what follows from the whole of it, and the last tree to let go of a block frees it.

use super::graph::{Edge, Kind, Lines, NONE, Use, Way};
use super::states::{States, Told};
use super::texts;
use anyhow::Result;
use rayon::prelude::*;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// A text among those of a block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Text {
    at: u32,
    len: u32,
}

/// What a reader says of a function by single letters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Flags(u8);

impl Flags {
    const ALL: &str = "dli=tvc";

    pub fn of(text: &str) -> Self {
        Self(text.chars().filter_map(|letter| Self::ALL.find(letter)).fold(0, |all, at| all | 1 << at))
    }

    /// Whether it has one of these letters.
    pub fn has(self, letters: &str) -> bool {
        self.0 & Self::of(letters).0 != 0
    }
}

/// The name of a function or thing without the place of its declaration, which moves with every line above it. Hundreds of
/// thousands are compared for each graph, so their hash is made once.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Bare<'a> {
    hash: u64,
    name: &'a str,
}

impl<'a> Bare<'a> {
    /// When the hash is known.
    pub fn with(key: &'a str, hash: u64) -> Self {
        Self { hash, name: key.split("@@").next().unwrap_or_default() }
    }

    pub fn of(key: &'a str) -> Self {
        let name = key.split("@@").next().unwrap_or_default();
        Self { hash: BuildHasherDefault::<DefaultHasher>::default().hash_one(name), name }
    }
}

impl Hash for Bare<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

/// A name and a key are long in C++, and stand in many blocks: each text is in memory once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FunctionRow {
    pub id: u32,
    pub piece: u32,
    pub first: u32,
    pub last: u32,
    pub key: Arc<str>,
    pub bare: u64,
    pub name: Arc<str>,
    pub flags: Flags,
    pub told: Told,
}

/// Of several rows of one function or thing that with the smallest counts: where it is written more than where it is
/// named, then how it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Rank(Sort, Told, u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sort {
    Written,
    Named,
    /// Not ours: there is no more of it than its key.
    Other,
}

impl FunctionRow {
    pub fn rank(&self) -> Rank {
        Rank(if self.flags.has("d") { Sort::Written } else { Sort::Named }, self.told, self.piece)
    }
}

impl ThingRow {
    pub fn rank(&self) -> Rank {
        Rank(Sort::Written, self.told, self.piece)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ThingRow {
    pub id: u32,
    pub piece: u32,
    pub line: u32,
    pub key: Arc<str>,
    pub bare: u64,
    pub name: Arc<str>,
    pub is_type: bool,
    pub whole: bool,
    pub told: Told,
}

/// A call whose target the code does not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenRow {
    pub source: u32,
    pub line: u32,
    pub pointer: bool,
    pub what: Text,
    pub told: Told,
}

/// Whether a block ends with this piece. The pieces say it themselves: a header is read by many units, and where one of
/// them tells something else of it in another tree, the blocks before and after are still the same. About every sixteenth
/// ends one. Whole files are far too coarse for this: 24 trees of a repository then hold ten times the facts of one, and
/// with these blocks four and a half times; single pieces would come to three, and take the room of a block each.
fn ends(piece: u32) -> bool {
    piece.wrapping_mul(0x9E37_79B1).is_multiple_of(16)
}

/// Some pieces of a file with what they tell.
pub(super) struct Block {
    /// No other block of the store has this number while there is this one.
    number: u32,
    pub file: u32,
    pub facts: Facts,
}

/// What these pieces tell. Each list is sorted by the number it begins with.
#[derive(Default, PartialEq, Eq)]
pub(super) struct Facts {
    pieces: Box<[u32]>,
    text: Box<str>,
    /// Each function and each thing once.
    pub functions: Box<[FunctionRow]>,
    pub things: Box<[ThingRow]>,
    /// Where functions are declared that may be written elsewhere.
    pub lines: Box<[Lines]>,
    pub edges: Box<[Edge]>,
    /// The places of the same edges, sorted by target.
    pub by_target: Box<[u32]>,
    pub open: Box<[OpenRow]>,
    /// Sorted by the thing.
    pub uses: Box<[Use]>,
    /// The keys of callers that are not ours.
    pub others: Box<[(u32, Arc<str>)]>,
    /// The lines each piece leaves out.
    pub skipped: Box<[(u32, u32, u32)]>,
    /// The functions with the pieces that tell where they are.
    pub tellers: Box<[(u32, u32)]>,
}

/// Those of a sorted list that belong to one number.
pub(super) fn of<T>(all: &[T], id: u32, by: impl Fn(&T) -> u32) -> &[T] {
    let from = all.partition_point(|one| by(one) < id);
    let count = all[from..].partition_point(|one| by(one) == id);
    &all[from..from + count]
}

impl Facts {
    pub fn text(&self, text: Text) -> &str {
        &self.text[text.at as usize..(text.at + text.len) as usize]
    }

    pub fn function(&self, id: u32) -> Option<&FunctionRow> {
        of(&self.functions, id, |one| one.id).first()
    }

    pub fn thing(&self, id: u32) -> Option<&ThingRow> {
        of(&self.things, id, |one| one.id).first()
    }

    pub fn edges_from(&self, source: u32) -> &[Edge] {
        of(&self.edges, source, |one| one.source)
    }

    pub fn edges_to(&self, target: u32) -> impl Iterator<Item = &Edge> {
        let at = |place: &u32| self.edges[*place as usize].target;
        of(&self.by_target, target, at).iter().map(|place| &self.edges[*place as usize])
    }

    /// These instead of what it had; in order and each once, and of the same ones the newest stays.
    pub fn put(&mut self, mut edges: Vec<Edge>, mut uses: Vec<Use>, mut open: Vec<OpenRow>) {
        edges.sort_unstable();
        edges.dedup_by_key(|one| Edge { told: Told::default(), ..*one });
        let mut by_target: Vec<u32> = (0..edges.len() as u32).collect();
        by_target.sort_by_key(|place| edges[*place as usize].target);
        uses.sort_unstable();
        uses.dedup_by_key(|one| Use { told: Told::default(), ..*one });
        open.sort_unstable_by_key(|one| (one.source, one.line, one.pointer, self.text(one.what), one.told));
        open.dedup_by(|a, b| {
            (a.source, a.line, a.pointer, self.text(a.what))
                == (b.source, b.line, b.pointer, self.text(b.what))
        });
        (self.edges, self.by_target) = (edges.into(), by_target.into());
        (self.uses, self.open) = (uses.into(), open.into());
    }

    /// The numbers of the functions and things of which it says what they are, each once.
    pub fn told(&self) -> Vec<u32> {
        let functions = self.functions.iter().map(|one| one.id).chain(self.others.iter().map(|one| one.0));
        once(functions.chain(self.things.iter().map(|one| one.id)).collect())
    }

    /// How much counts what it says of one of these.
    pub fn rank(&self, id: u32) -> Rank {
        let function = self.function(id).map(FunctionRow::rank);
        function.or_else(|| self.thing(id).map(ThingRow::rank)).unwrap_or(Rank(
            Sort::Other,
            Told::default(),
            NONE,
        ))
    }

    /// Those that are used here or use something, each once.
    pub fn used(&self) -> Vec<u32> {
        let mut all = Vec::new();
        let mut add = |ids: &mut dyn Iterator<Item = u32>| {
            let mut last = NONE;
            all.extend(ids.filter(|id| std::mem::replace(&mut last, *id) != *id));
        };
        add(&mut self.edges.iter().map(|one| one.source));
        add(&mut self.by_target.iter().map(|place| self.edges[*place as usize].target));
        add(&mut self.uses.iter().map(|one| one.thing));
        add(&mut self.open.iter().map(|one| one.source));
        once(all)
    }
}

fn once(mut all: Vec<u32>) -> Vec<u32> {
    all.sort_unstable();
    all.dedup();
    all
}

/// Which functions override which, and the types by which functions can be called whose address is taken. This belongs to
/// no file.
#[derive(Default)]
pub(super) struct Loose {
    pieces: Box<[u32]>,
    /// The function and what it overrides, and the same the other way round.
    pub bases: Vec<(u32, u32)>,
    pub overriders: Vec<(u32, u32)>,
    pub types: Vec<(u32, Arc<str>)>,
    pub of_type: Vec<(Arc<str>, u32)>,
}

/// The blocks that say something of some functions and things, which have numbers next to each other.
#[derive(PartialEq, Eq, Hash)]
struct Part {
    ends: [u32; PART],
    blocks: Box<[u32]>,
}

/// So many numbers stand in one part. Where two trees differ in one of them, they share the others.
const PART: usize = 64;

/// Which blocks of a tree say something of each function and each thing, those first that count most.
#[derive(Default)]
pub(super) struct Places(Vec<Arc<Part>>);

impl Places {
    pub fn of(&self, id: u32) -> &[u32] {
        let (part, at) = (id as usize / PART, id as usize % PART);
        let Some(part) = self.0.get(part) else { return &[] };
        let from = if at == 0 { 0 } else { part.ends[at - 1] };
        &part.blocks[from as usize..part.ends[at] as usize]
    }
}

/// The paths of the files, by their numbers in the store.
#[derive(Default)]
pub(super) struct Paths {
    pub names: Vec<Arc<str>>,
    pub numbers: HashMap<Arc<str>, u32>,
}

/// What a tree takes from here, by file. Its own alone is what older states tell of a file, or what is only kept: which of
/// that counts is only known when the whole tree is.
pub(super) struct Taken {
    pub shared: Vec<Arc<Block>>,
    pub own: Vec<Arc<Block>>,
    pub loose: Arc<Loose>,
}

/// The blocks of a file, of all that are sorted by it.
pub(super) fn of_file(all: &[Arc<Block>], file: u32) -> &[Arc<Block>] {
    of(all, file, |one| one.file)
}

/// The blocks by their numbers.
#[derive(Default)]
pub(super) struct Numbered(HashMap<u32, u32>);

impl Numbered {
    pub fn new(all: &[Arc<Block>]) -> Self {
        Self((0..).zip(all).map(|(at, one)| (one.number, at)).collect())
    }

    /// Those of these blocks that say something of a function or thing.
    pub fn of<'a>(
        &'a self,
        all: &'a [Arc<Block>],
        places: &'a Places,
        id: u32,
    ) -> impl Iterator<Item = &'a Block> {
        places.of(id).iter().map(|number| &*all[self.0[number] as usize])
    }
}

/// One for each store.
#[derive(Default)]
pub(super) struct Common {
    known: Mutex<Known>,
    /// What the store has is read for one tree at a time: the next one finds it here.
    reading: Mutex<()>,
}

#[derive(Default)]
struct Known {
    /// How often rows had been deleted from the store when this was read. After that a number can mean something else.
    swept: i64,
    paths: Arc<Paths>,
    /// The file of each piece that was asked for so far.
    file_of: Arc<Vec<u32>>,
    /// By the first piece.
    blocks: HashMap<u32, Vec<Weak<Block>>>,
    own: HashMap<u32, Vec<Weak<Block>>>,
    next: u32,
    loose: Vec<Weak<Loose>>,
    parts: HashMap<u64, Vec<Weak<Part>>>,
}

/// The file of a piece that was not asked for yet.
const UNKNOWN: u32 = NONE - 1;

/// How often rows were deleted from a store. SQLite keeps a number for the program in the file, and it changes together
/// with the rows.
const SWEPT: &str = "application_id";

pub(super) fn swept(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, SWEPT, |row| row.get(0))
}

/// To be called by whoever deletes rows, in the same transaction.
pub(super) fn sweeps(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, SWEPT, (swept(conn)? + 1) & 0x7fff_ffff)
}

impl Common {
    /// What holds for the store as this transaction sees it. After a sweep nothing that was read before is given out.
    pub fn now(this: &Arc<Self>, conn: &Connection) -> Result<Arc<Self>> {
        let swept = swept(conn)?;
        let mut known = this.known();
        if known.swept < swept {
            *known = Known { swept, ..Known::default() };
        }
        // This one began to read before the sweep and shares nothing.
        Ok(if known.swept == swept { this.clone() } else { Arc::default() })
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        lock(&self.known)
    }

    /// Whoever has this may read.
    pub fn turn(&self) -> MutexGuard<'_, ()> {
        lock(&self.reading)
    }

    pub fn paths(&self, conn: &Connection) -> Result<Arc<Paths>> {
        let last = self.known().paths.clone();
        let count: u32 =
            conn.query_row("SELECT coalesce(max(id) + 1, 0) FROM files", [], |row| row.get(0))?;
        if last.names.len() == count as usize {
            return Ok(last);
        }
        let mut paths = Paths { names: last.names.clone(), numbers: last.numbers.clone() };
        let mut find = conn.prepare("SELECT id, path FROM files WHERE id >= ?1")?;
        let mut rows = find.query([last.names.len()])?;
        while let Some(row) = rows.next()? {
            let (id, path): (u32, Arc<str>) = (row.get(0)?, texts::shared(row.get_ref(1)?.as_str()?));
            paths.names.resize(id as usize, Arc::default());
            paths.names.push(path.clone());
            paths.numbers.insert(path, id);
        }
        let paths = Arc::new(paths);
        self.known().paths = paths.clone();
        Ok(paths)
    }

    /// The file of each of these pieces; NONE when it has none.
    pub fn file_of(&self, conn: &Connection, pieces: &[bool]) -> Result<Arc<Vec<u32>>> {
        let mut all = self.known().file_of.clone();
        let is_new = |(piece, is_wanted): (usize, &bool)| {
            *is_wanted && all.get(piece).is_none_or(|file| *file == UNKNOWN)
        };
        let new: Vec<bool> = pieces.iter().enumerate().map(is_new).collect();
        if !new.contains(&true) {
            return Ok(all);
        }
        choose(conn, "wanted_pieces", &new)?;
        let files = Arc::make_mut(&mut all);
        files.resize(files.len().max(pieces.len()), UNKNOWN);
        let mut find = conn.prepare(&chosen("id, file", "pieces", "wanted_pieces", "id"))?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            files[row.get::<_, usize>(0)?] = row.get::<_, Option<u32>>(1)?.unwrap_or(NONE);
        }
        self.known().file_of = all.clone();
        Ok(all)
    }

    /// The blocks of these pieces, given with their files and in rising order, and the pieces that belong to none. Only what
    /// no tree has now is read, and what is this tree's own.
    pub fn take(
        &self,
        conn: &Connection,
        pieces: Vec<(u32, u32)>,
        own: Vec<(u32, u32)>,
        loose: &[u32],
        states: &States,
    ) -> Result<Taken> {
        let mut unread = Unread::default();
        let mut shared = Vec::new();
        let known_loose = {
            let known = self.known();
            for (file, pieces) in cut(pieces) {
                let mut same = known.blocks.get(&pieces[0]).into_iter().flatten().filter_map(Weak::upgrade);
                match same.find(|one| *one.facts.pieces == *pieces) {
                    Some(known) => shared.push(known),
                    None => unread.add(file, pieces),
                }
            }
            known.loose.iter().filter_map(Weak::upgrade).find(|one| *one.pieces == *loose)
        };
        let new = unread.raws.len();
        cut(own).into_iter().for_each(|(file, pieces)| unread.add(file, pieces));
        if !unread.raws.is_empty() {
            choose(conn, "wanted_pieces", &unread.wanted)?;
            read(conn, &mut unread, states)?;
        }
        let loose = match known_loose {
            Some(known) => known,
            None => Arc::new(read_loose(conn, loose)?),
        };
        let mut wanted = Vec::new();
        unread.raws.iter().flat_map(|(_, raw)| raw.numbers()).for_each(|id| want(&mut wanted, id));
        let keys = keys(conn, &wanted)?;
        let own = unread.raws.split_off(new);
        let read: Vec<(u32, Facts)> =
            unread.raws.into_par_iter().map(|(file, raw)| (file, raw.finish(&keys))).collect();
        {
            let mut known = self.known();
            known.loose.retain(|one| one.strong_count() > 0);
            if !known.loose.iter().any(|one| one.as_ptr() == Arc::as_ptr(&loose)) {
                known.loose.push(Arc::downgrade(&loose));
            }
            for block in known.number(read) {
                known.blocks.entry(block.facts.pieces[0]).or_default().push(Arc::downgrade(&block));
                shared.push(block);
            }
        }
        shared.par_sort_unstable_by_key(|one| (one.file, one.facts.pieces[0]));
        let own = own.into_par_iter().map(|(file, mut raw)| {
            raw.leave_out(of_file(&shared, file));
            (file, raw.finish(&keys))
        });
        // Nobody waits for the pool with the lock in hand.
        let own = own.collect();
        let own = self.known().number(own);
        Ok(Taken { shared, own, loose })
    }

    /// Which of these blocks name each function and thing, sorted by their ranks.
    pub fn places<R: Ord>(
        &self,
        blocks: &[Arc<Block>],
        named: impl Fn(&Facts) -> Vec<u32> + Sync,
        rank: impl Fn(&Facts, u32) -> R + Sync,
    ) -> Places {
        let numbers: Vec<Vec<u32>> = blocks.par_iter().map(|one| named(&one.facts)).collect();
        let count = numbers.iter().filter_map(|all| all.last()).max().map_or(0, |last| *last as usize + 1);
        // Where the blocks of each number end, and first how many there are before it.
        let mut ends = vec![0_u32; count.next_multiple_of(PART) + 1];
        numbers.iter().flatten().for_each(|id| ends[*id as usize + 1] += 1);
        for at in 1..ends.len() {
            ends[at] += ends[at - 1];
        }
        let mut all = vec![0; ends.last().map_or(0, |end| *end as usize)];
        for (block, numbers) in (0..).zip(numbers) {
            for id in numbers {
                all[ends[id as usize] as usize] = block;
                ends[id as usize] += 1;
            }
        }
        let hasher = BuildHasherDefault::<DefaultHasher>::default();
        let part = |at: usize| {
            let start = if at == 0 { 0 } else { ends[at * PART - 1] };
            let ends: [u32; PART] = std::array::from_fn(|one| ends[at * PART + one] - start);
            let mut here: Box<[u32]> = all[start as usize..(start + ends[PART - 1]) as usize].into();
            let mut from = 0;
            for (id, end) in (at * PART..).zip(ends) {
                let of_one = &mut here[from..end as usize];
                if of_one.len() > 1 {
                    of_one.sort_by_cached_key(|block| rank(&blocks[*block as usize].facts, id as u32));
                }
                from = end as usize;
            }
            here.iter_mut().for_each(|block| *block = blocks[*block as usize].number);
            let part = Part { ends, blocks: here };
            (hasher.hash_one(&part), part)
        };
        let parts: Vec<(u64, Part)> = (0..ends.len() / PART).into_par_iter().map(part).collect();
        let mut known = self.known();
        let one = |(hash, part): (u64, Part)| {
            let same = known.parts.entry(hash).or_default();
            if let Some(known) = same.iter().filter_map(Weak::upgrade).find(|one| **one == part) {
                return known;
            }
            let part = Arc::new(part);
            same.retain(|one| one.strong_count() > 0);
            same.push(Arc::downgrade(&part));
            part
        };
        // Collected at once they would stay in the room of those they were made from, which is far larger.
        let mut places = Vec::with_capacity(parts.len());
        places.extend(parts.into_iter().map(one));
        Places(places)
    }

    /// The same blocks, in place of which stand those of another tree where these are equal. Trees of one repository most
    /// often fail to compile the same sources, and keep the same of them.
    pub fn same(&self, own: &mut [Arc<Block>]) {
        let mut known = self.known();
        for block in own {
            let same = known.own.entry(block.facts.pieces[0]).or_default();
            match same.iter().filter_map(Weak::upgrade).find(|one| one.facts == block.facts) {
                Some(known) => *block = known,
                None => same.push(Arc::downgrade(block)),
            }
        }
    }

    /// Forgets what the last tree has let go of.
    pub fn tidy(&self) {
        texts::tidy();
        let mut known = self.known();
        let Known { blocks, own, .. } = &mut *known;
        for all in [blocks, own] {
            all.retain(|_, all| {
                all.retain(|one| one.strong_count() > 0);
                !all.is_empty()
            });
        }
        known.parts.retain(|_, all| {
            all.retain(|one| one.strong_count() > 0);
            !all.is_empty()
        });
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|broken| broken.into_inner())
}

impl Known {
    fn number(&mut self, all: Vec<(u32, Facts)>) -> Vec<Arc<Block>> {
        let one = |(number, (file, facts))| Arc::new(Block { number, file, facts });
        let first = self.next;
        self.next += all.len() as u32;
        (first..).zip(all).map(one).collect()
    }
}

/// Cuts pieces, given with their files and in rising order, into blocks.
fn cut(mut pieces: Vec<(u32, u32)>) -> Vec<(u32, Box<[u32]>)> {
    pieces.sort_unstable();
    let blocks = pieces.chunk_by(|a, b| a.0 == b.0 && !ends(a.1));
    blocks.map(|all| (all[0].0, all.iter().map(|one| one.1).collect())).collect()
}

/// The blocks to read, each with its file, and by the number of a piece in which of them it is.
#[derive(Default)]
struct Unread {
    raws: Vec<(u32, Raw)>,
    of: Vec<u32>,
    wanted: Vec<bool>,
}

/// The rows of a block as the store has them.
#[derive(Default)]
struct Raw {
    pieces: Box<[u32]>,
    text: String,
    texts: HashMap<Box<str>, Text>,
    functions: Vec<FunctionRow>,
    things: Vec<ThingRow>,
    lines: HashSet<Lines>,
    edges: Vec<Edge>,
    open: Vec<OpenRow>,
    uses: Vec<Use>,
    skipped: Vec<(u32, u32, u32)>,
}

impl Raw {
    /// Many calls say the same of what they call.
    fn put(&mut self, text: &str) -> Text {
        if let Some(known) = self.texts.get(text) {
            return *known;
        }
        let new = Text { at: self.text.len() as u32, len: text.len() as u32 };
        self.text.push_str(text);
        self.texts.insert(text.into(), new);
        new
    }

    /// All whose keys are wanted.
    fn numbers(&self) -> impl Iterator<Item = u32> {
        let functions = self.functions.iter().map(|one| one.id);
        functions.chain(self.things.iter().map(|one| one.id)).chain(self.edges.iter().map(|one| one.source))
    }

    /// Leaves out where functions and things are when that is told as it is now, too, and no worse.
    fn leave_out(&mut self, now: &[Arc<Block>]) {
        self.functions.retain(|old| {
            let mut now = now.iter().filter_map(|now| now.facts.function(old.id));
            !now.any(|now| now.rank() <= old.rank())
        });
        self.things.retain(|old| now.iter().all(|now| now.facts.thing(old.id).is_none()));
    }

    fn finish(mut self, keys: &Keys) -> Facts {
        let mut tellers: Vec<(u32, u32)> = self.functions.iter().map(|one| (one.id, one.piece)).collect();
        tellers.sort_unstable();
        tellers.dedup();
        // The best of each comes first.
        self.functions.sort_by_key(|one| (one.id, one.rank()));
        self.functions.dedup_by_key(|one| one.id);
        self.things.sort_by_key(|one| (one.id, one.rank()));
        self.things.dedup_by_key(|one| one.id);
        let mut functions = std::mem::take(&mut self.functions);
        for one in &mut functions {
            let key = keys.of(one.id);
            (one.key, one.bare) = (key.clone(), Bare::of(key).hash);
        }
        let mut things = std::mem::take(&mut self.things);
        for one in &mut things {
            let key = keys.of(one.id);
            (one.key, one.bare) = (key.clone(), Bare::of(key).hash);
        }
        let mut sources: Vec<u32> = self.edges.iter().map(|one| one.source).collect();
        sources.sort_unstable();
        sources.dedup();
        sources.retain(|id| keys.of(*id).starts_with(OTHER));
        let others = sources.into_iter().map(|id| (id, keys.of(id).clone())).collect();
        let mut lines: Vec<Lines> = self.lines.into_iter().collect();
        lines.sort_unstable();
        let mut facts = Facts {
            pieces: self.pieces,
            text: self.text.into(),
            functions: functions.into(),
            things: things.into(),
            lines: lines.into(),
            others,
            skipped: self.skipped.into(),
            tellers: tellers.into(),
            ..Facts::default()
        };
        facts.put(self.edges, self.uses, self.open);
        facts
    }
}

/// Begins the key of code that is not ours.
pub(super) const OTHER: &str = "other:";

/// The keys of some functions and things, sorted by their numbers.
struct Keys(Vec<(u32, Arc<str>)>, Arc<str>);

impl Keys {
    fn of(&self, id: u32) -> &Arc<str> {
        of(&self.0, id, |one| one.0).first().map_or(&self.1, |one| &one.1)
    }
}

fn keys(conn: &Connection, wanted: &[bool]) -> Result<Keys> {
    if !wanted.contains(&true) {
        return Ok(Keys(Vec::new(), texts::shared("")));
    }
    choose(conn, "wanted_functions", wanted)?;
    let mut find = conn.prepare(&chosen("id, key", "functions", "wanted_functions", "id"))?;
    let rows = find.query_map([], |row| Ok((row.get(0)?, texts::shared(row.get_ref(1)?.as_str()?))))?;
    Ok(Keys(rows.collect::<Result<_, _>>()?, texts::shared("")))
}

impl Unread {
    fn add(&mut self, file: u32, pieces: Box<[u32]>) {
        for piece in &pieces {
            want(&mut self.wanted, *piece);
            self.of.resize(self.of.len().max(self.wanted.len()), NONE);
            self.of[*piece as usize] = self.raws.len() as u32;
        }
        self.raws.push((file, Raw { pieces, ..Raw::default() }));
    }

    /// Where the rows of a piece go.
    fn of(&mut self, piece: u32) -> &mut Raw {
        &mut self.raws[self.of[piece as usize] as usize].1
    }
}

/// Reads the chosen pieces, each into the rows of its block.
fn read(conn: &Connection, blocks: &mut Unread, states: &States) -> Result<()> {
    let told = |piece: u32| states.told(piece);
    let none = texts::shared("");
    let of_pieces =
        |columns: &str, table: &str| conn.prepare(&chosen(columns, table, "wanted_pieces", "piece"));

    let mut find = of_pieces("function, first, last, flags, name, piece", "definitions")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let piece = row.get(5)?;
        let (id, first, last, told) = (row.get(0)?, row.get(1)?, row.get(2)?, told(piece));
        let raw = blocks.of(piece);
        let flags = Flags::of(row.get_ref(3)?.as_str()?);
        if !flags.has("dli") {
            raw.lines.insert(Lines { function: id, first, last, told });
        }
        let name = texts::shared(row.get_ref(4)?.as_str()?);
        let (key, bare) = (none.clone(), 0);
        raw.functions.push(FunctionRow { id, piece, first, last, key, bare, name, flags, told });
    }

    let mut find = of_pieces("thing, name, line, kind, whole, piece", "things")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let piece = row.get(5)?;
        let (id, line, whole, told) = (row.get(0)?, row.get(2)?, row.get(4)?, told(piece));
        let raw = blocks.of(piece);
        let is_type = row.get_ref(3)?.as_str()? == "type";
        let name = texts::shared(row.get_ref(1)?.as_str()?);
        let (key, bare) = (none.clone(), 0);
        raw.things.push(ThingRow { id, piece, line, key, bare, name, is_type, whole, told });
    }

    let mut find = of_pieces("source, target, kind, file, line, piece", "edges")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let (source, target, kind) = (row.get(0)?, row.get(1)?, Kind::of(row.get_ref(2)?.as_str()?));
        let (file, line, piece) = (row.get(3)?, row.get(4)?, row.get(5)?);
        let told = told(piece);
        blocks.of(piece).edges.push(Edge { source, target, file, line, kind, told });
    }

    let mut find = of_pieces("source, line, pointer, what, piece", "unsettled")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let (source, line, pointer, piece) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(4)?);
        let (raw, told) = (blocks.of(piece), told(piece));
        let what = raw.put(row.get_ref(3)?.as_str()?);
        raw.open.push(OpenRow { source, line, pointer, what, told });
    }

    let mut find = of_pieces("thing, source, kind, file, line, piece", "uses")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let (thing, source, way) = (row.get(0)?, row.get(1)?, Way::of(row.get_ref(2)?.as_str()?));
        let (file, line, piece) = (row.get(3)?, row.get(4)?, row.get(5)?);
        let told = told(piece);
        blocks.of(piece).uses.push(Use { thing, way, source, file, line, told });
    }

    let mut find = of_pieces("piece, first, last", "skipped")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let piece = row.get(0)?;
        blocks.of(piece).skipped.push((piece, row.get(1)?, row.get(2)?));
    }
    Ok(())
}

fn read_loose(conn: &Connection, pieces: &[u32]) -> Result<Loose> {
    let mut wanted = Vec::new();
    pieces.iter().for_each(|piece| want(&mut wanted, *piece));
    choose(conn, "wanted_pieces", &wanted)?;
    let mut find = conn.prepare(&chosen("function, base", "overrides", "wanted_pieces", "piece"))?;
    let rows = find.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut bases: Vec<(u32, u32)> = rows.collect::<Result<_, _>>()?;
    bases.sort_unstable();
    bases.dedup();
    let mut overriders: Vec<(u32, u32)> = bases.iter().map(|(function, base)| (*base, *function)).collect();
    overriders.sort_unstable();
    let mut kinds: HashMap<Box<str>, Arc<str>> = HashMap::new();
    let mut types: Vec<(u32, Arc<str>)> = Vec::new();
    let mut find = conn.prepare(&chosen("function, type", "addresses", "wanted_pieces", "piece"))?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        let kind = row.get_ref(1)?.as_str()?;
        let kind = kinds.entry(kind.into()).or_insert_with(|| kind.into());
        types.push((row.get(0)?, kind.clone()));
    }
    types.sort_unstable();
    types.dedup();
    let mut of_type: Vec<(Arc<str>, u32)> = types.iter().map(|(id, kind)| (kind.clone(), *id)).collect();
    of_type.sort_unstable();
    for all in [&mut bases, &mut overriders] {
        all.shrink_to_fit();
    }
    types.shrink_to_fit();
    Ok(Loose { pieces: pieces.into(), bases, overriders, types, of_type })
}

pub(super) fn want(wanted: &mut Vec<bool>, id: u32) {
    let id = id as usize;
    if wanted.len() <= id {
        wanted.resize(id + 1 + id / 8, false);
    }
    wanted[id] = true;
}

/// Puts the numbers that are wanted into a table of this connection alone, as runs that lie together. Such a table is
/// written although others write into the store.
pub(super) fn choose(conn: &Connection, name: &str, wanted: &[bool]) -> Result<()> {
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
pub(super) fn chosen(columns: &str, table: &str, name: &str, by: &str) -> String {
    let columns: Vec<String> = columns.split(", ").map(|column| format!("t.{column}")).collect();
    format!(
        "SELECT {} FROM temp.{name} w CROSS JOIN {table} t WHERE t.{by} BETWEEN w.first AND w.last",
        columns.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::super::Graph;
    use super::super::store::{FACTS, Store};
    use super::*;

    /// Two trees of a store: `a.h` is the same in both, and `b.cpp` is not.
    fn graphs(file: &std::path::Path) -> [Graph; 2] {
        let common = Arc::default();
        ["", "other"].map(|tree| {
            let mut store = Store::of_tree(file, tree, Some("")).unwrap().sharing(&common);
            let told = format!(
                "H\ta.h\t1\nH\tb.cpp\t2{tree}\nF\tcpp|a\ta.h\t1\t2\td\ta\tint ()\n\
                 F\tcpp|b{tree}\tb.cpp\t1\t2\td\tb\tint ()\nE\tcpp|b{tree}\tcpp|a\tcall\tb.cpp\t2\t-\nZ\tb.cpp\twhole\n"
            );
            store.take(told.as_bytes()).unwrap();
            Graph::load(&store, file.parent().unwrap(), file.parent().unwrap()).unwrap()
        })
    }

    #[test]
    fn what_two_trees_have_in_common_is_in_memory_once() {
        let folder = tempfile::tempdir().unwrap();
        let [one, other] = graphs(&folder.path().join("facts.db"));
        let of = |graph: &Graph, path: &str| graph.shared_of(path).pop().unwrap();
        assert!(Arc::ptr_eq(&of(&one, "a.h"), &of(&other, "a.h")));
        assert!(!Arc::ptr_eq(&of(&one, "b.cpp"), &of(&other, "b.cpp")));
        for graph in [&one, &other] {
            let told = graph.answer(graph.named("a")[0], None, &super::super::Now::default());
            assert!(told.starts_with("called by 1:\n b.cpp:1-2 b @2\n"), "{told}");
        }
        let left = Arc::downgrade(&of(&one, "a.h"));
        let name = Arc::downgrade(&of(&one, "b.cpp").facts.functions[0].key);
        drop(one);
        assert!(left.upgrade().is_some());
        assert!(name.upgrade().is_none(), "nobody else has this one");
        drop(other);
        assert!(left.upgrade().is_none(), "the last tree takes it along");
    }

    /// A header that many units read has many pieces, and in another tree a few others.
    #[test]
    fn where_one_piece_differs_the_other_blocks_are_the_same() {
        let one: Vec<(u32, u32)> = (0..2000).map(|piece| (piece / 1000, piece)).collect();
        let mut other = one.clone();
        other[500].1 = 5000;
        let (one, other) = (cut(one), cut(other));
        assert_eq!(one.iter().map(|(_, pieces)| pieces.len()).sum::<usize>(), 2000);
        assert!(one.iter().all(|(file, pieces)| pieces.iter().all(|piece| piece / 1000 == *file)));
        let left = one.iter().filter(|block| !other.contains(block)).count();
        assert!(one.len() > 50 && left <= 2, "{left} of {}", one.len());
    }

    #[test]
    fn after_a_sweep_no_number_means_what_it_meant_before() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("facts.db")).unwrap();
        let before = Common::now(&store.common, &store.conn).unwrap();
        assert!(Arc::ptr_eq(&before, &store.common));
        before.known().file_of = Arc::new(vec![7]);
        sweeps(&store.conn).unwrap();
        let after = Common::now(&store.common, &store.conn).unwrap();
        assert!(Arc::ptr_eq(&after, &store.common) && after.known().file_of.is_empty());
        // Who still reads what was there before the sweep shares nothing.
        after.known().swept += 1;
        assert!(!Arc::ptr_eq(&Common::now(&store.common, &store.conn).unwrap(), &store.common));
    }

    /// A store has the rows of many trees. Each table is asked by an index for those of one, and none is gone through.
    #[test]
    fn the_rows_of_other_trees_are_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("facts.db")).unwrap();
        let mut asked: Vec<(&str, &str, &str)> =
            vec![("states", "wanted_states", "id"), ("functions", "wanted_functions", "id")];
        asked.push(("pieces", "wanted_pieces", "id"));
        asked.extend(FACTS.map(|table| (table, "wanted_pieces", "piece")));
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
