//! Keeps on disk what the readers wrote, for all working trees of a repository together. Every unit tells again what stands in
//! the headers it reads, so the facts of one function in one file are a piece, and an equal piece is kept once.
//!
//! What came of one unit in one content is a reading: the files it has read, each in its state, and the pieces it told.
//! What a program reads is all that its result depends on, so a tree with the same files needs no reading of its own,
//! whether another tree has them or this one had them before. A tree says of each unit which reading holds for it now.
//! A reading that no tree holds any more is kept for some days, since a branch comes back or is taken up by another tree.
//!
//! In a unit that no longer compiles much is not told any more, above all the calls that no longer fit. So a tree also
//! keeps the last whole reading of such a unit, until it is whole again.
//!
//! In a language that finds a function only when it runs, a unit is whole although what it calls is gone. So it is written
//! down for each tree what is not there any more: the functions that nobody tells of now, and the calls that have lost their
//! target while the text they stand in is the same.

use super::common::{Common, sweeps};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Raised when the tables change. The facts can be read anew at any time, so an older store is made afresh.
pub(super) const VERSION: i64 = 6;

/// A reading that no tree holds is kept this long.
const KEPT: Duration = Duration::from_secs(2 * 24 * 3600);

/// All trees write into one store, one after the other.
const PATIENCE: Duration = Duration::from_secs(300);

const TABLES: &str = "
CREATE TABLE units(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE states(id INTEGER PRIMARY KEY, file INTEGER NOT NULL, sha256 TEXT NOT NULL, UNIQUE(file, sha256)) STRICT;
CREATE TABLE functions(id INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE pieces(id INTEGER PRIMARY KEY, hash BLOB NOT NULL UNIQUE, file INTEGER) STRICT;
CREATE TABLE readings(id INTEGER PRIMARY KEY, unit INTEGER NOT NULL, reader TEXT NOT NULL, whole INTEGER NOT NULL,
    states BLOB NOT NULL, pieces BLOB NOT NULL, let_go INTEGER NOT NULL) STRICT;
CREATE INDEX readings_of_unit ON readings(unit);
CREATE TABLE trees(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE holds(tree INTEGER NOT NULL, unit INTEGER NOT NULL, reading INTEGER NOT NULL, kept INTEGER,
    PRIMARY KEY(tree, unit)) STRICT, WITHOUT ROWID;
CREATE TABLE gone(tree INTEGER NOT NULL, function INTEGER NOT NULL, file INTEGER NOT NULL, first INTEGER NOT NULL,
    last INTEGER NOT NULL, flags TEXT NOT NULL, name TEXT NOT NULL, sha256 TEXT NOT NULL, PRIMARY KEY(tree, function)) STRICT, WITHOUT ROWID;
CREATE TABLE lost(tree INTEGER NOT NULL, unit INTEGER NOT NULL, source INTEGER NOT NULL, target INTEGER NOT NULL, kind TEXT NOT NULL,
    file INTEGER NOT NULL, line INTEGER NOT NULL, sha256 TEXT NOT NULL,
    PRIMARY KEY(tree, unit, source, target, file, line, kind)) STRICT, WITHOUT ROWID;
CREATE TABLE definitions(piece INTEGER NOT NULL, function INTEGER NOT NULL, file INTEGER NOT NULL, first INTEGER NOT NULL,
    last INTEGER NOT NULL, flags TEXT NOT NULL, name TEXT NOT NULL, type TEXT NOT NULL) STRICT;
CREATE INDEX definitions_of_piece ON definitions(piece);
CREATE INDEX definitions_of_function ON definitions(function);
CREATE TABLE edges(piece INTEGER NOT NULL, source INTEGER NOT NULL, target INTEGER NOT NULL, kind TEXT NOT NULL,
    file INTEGER NOT NULL, line INTEGER NOT NULL, some INTEGER NOT NULL) STRICT;
CREATE INDEX edges_of_piece ON edges(piece);
CREATE TABLE unsettled(piece INTEGER NOT NULL, source INTEGER NOT NULL, file INTEGER NOT NULL, line INTEGER NOT NULL,
    pointer INTEGER NOT NULL, what TEXT NOT NULL) STRICT;
CREATE INDEX unsettled_of_piece ON unsettled(piece);
CREATE TABLE overrides(piece INTEGER NOT NULL, function INTEGER NOT NULL, base INTEGER NOT NULL) STRICT;
CREATE INDEX overrides_of_piece ON overrides(piece);
CREATE TABLE addresses(piece INTEGER NOT NULL, function INTEGER NOT NULL, type TEXT NOT NULL) STRICT;
CREATE INDEX addresses_of_piece ON addresses(piece);
CREATE TABLE skipped(piece INTEGER NOT NULL, file INTEGER NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL) STRICT;
CREATE INDEX skipped_of_piece ON skipped(piece);
CREATE TABLE things(piece INTEGER NOT NULL, thing INTEGER NOT NULL, file INTEGER NOT NULL, line INTEGER NOT NULL,
    kind TEXT NOT NULL, name TEXT NOT NULL, whole INTEGER NOT NULL) STRICT;
CREATE INDEX things_of_piece ON things(piece);
CREATE TABLE uses(piece INTEGER NOT NULL, source INTEGER NOT NULL, thing INTEGER NOT NULL, kind TEXT NOT NULL,
    file INTEGER NOT NULL, line INTEGER NOT NULL) STRICT;
CREATE INDEX uses_of_piece ON uses(piece);
";
pub(super) const FACTS: [&str; 8] =
    ["definitions", "edges", "unsettled", "overrides", "addresses", "skipped", "things", "uses"];

/// The state of a file as the readers write it: the SHA-256 of its bytes in small letters.
pub fn state(bytes: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(bytes))
}

pub(super) fn hex(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    digest.iter().fold(String::with_capacity(64), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub struct Store {
    pub(super) conn: Connection,
    /// The tree this one speaks for, by its path, and the one whose readings hold for it until it has its own.
    path: String,
    before: Option<String>,
    /// How many readings of this tree hold each piece. Counted when it is first asked for.
    counts: Option<Counts>,
    /// What the graphs of all trees of this store share.
    pub(super) common: Arc<Common>,
}

/// By the number of the piece.
type Counts = Vec<u32>;

/// What came of one unit in one content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reading {
    pub unit: u32,
    pub reader: String,
    pub whole: bool,
    /// The files it has read in their states, and what it told; both by number, sorted.
    pub states: Vec<u32>,
    pub pieces: Vec<u32>,
}

/// What a tree holds of one unit.
pub(super) struct Held {
    pub path: String,
    pub reading: Reading,
    /// The last whole one, when this one is not.
    pub kept: Option<Reading>,
}

/// What one unit told, sorted into pieces.
#[derive(Default)]
struct Unit {
    /// By the function and the file the facts belong to.
    pieces: BTreeMap<(String, String), Vec<String>>,
    /// Those that the reader itself has told apart, by their numbers.
    told: Vec<u32>,
    /// The one of them that is being told, with its hash, and whether it is one that is known.
    open: Option<(Vec<u8>, Vec<String>)>,
    is_known: bool,
    reads: Vec<(String, String)>,
}

/// The function and the file that a fact belongs to.
fn place<'a>(fields: &[&'a str]) -> Option<(&'a str, &'a str)> {
    Some(match fields {
        ["F" | "P" | "U", id, file, ..] | ["E" | "R", id, _, _, file, ..] => (id, file),
        ["N", _, file, ..] | ["S", file, ..] => ("", file),
        ["O" | "I", id, ..] => (id, ""),
        _ => return None,
    })
}

impl Store {
    /// The store for a repository with one tree.
    pub fn open(path: &Path) -> Result<Self> {
        Self::of_tree(path, "", None)
    }

    /// The part of a store that is on one tree, and `before` another one to begin with. That only reads, so nobody who opens
    /// it waits for somebody who writes; only the tables of a new store are made here.
    pub(super) fn of_tree(path: &Path, tree: &str, before: Option<&str>) -> Result<Self> {
        Self::remove_if(path, |version| version != 0 && version != VERSION)?;
        let mut conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(PATIENCE)?;
        // The facts can be read anew, so a lost last write costs time and nothing else.
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=OFF; PRAGMA cache_size=-65536; PRAGMA temp_store=MEMORY;
             PRAGMA journal_size_limit=67108864;",
        )?;
        let version =
            |conn: &Connection| conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0));
        if version(&conn)? == 0 {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Another may have made them meanwhile.
            if version(&tx)? == 0 {
                tx.execute_batch(&format!("{TABLES} PRAGMA user_version = {VERSION};"))?;
            }
            tx.commit()?;
        }
        Ok(Self {
            conn,
            path: tree.to_string(),
            before: before.map(String::from),
            counts: None,
            common: Arc::default(),
        })
    }

    /// The same store, whose graphs share what they have in common with those of another tree of it.
    pub(super) fn sharing(self, common: &Arc<Common>) -> Self {
        Self { common: common.clone(), ..self }
    }

    /// Deletes a store whose tables have such a version.
    fn remove_if(path: &Path, wrong: impl Fn(i64) -> bool) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(PATIENCE)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        drop(conn);
        if wrong(version) {
            remove(path)?;
        }
        Ok(())
    }

    /// The number of a tree that has written.
    fn known(conn: &Connection, path: &str) -> Result<Option<i64>> {
        let mut find = conn.prepare_cached("SELECT id FROM trees WHERE path = ?1")?;
        Ok(find.query_row([path], |row| row.get(0)).optional()?)
    }

    /// Whether this tree itself has written nothing yet.
    pub(super) fn is_new(&self) -> Result<bool> {
        Ok(Self::known(&self.conn, &self.path)?.is_none())
    }

    /// The tree whose readings hold for this one now, if there are any.
    pub(super) fn tree(&self) -> Result<Option<i64>> {
        let own = Self::known(&self.conn, &self.path)?;
        let before = || self.before.as_ref().and_then(|path| Self::known(&self.conn, path).transpose());
        own.map(Ok).or_else(before).transpose()
    }

    /// Writes down that this tree holds what it has begun with, so that nobody lets go of it.
    pub(super) fn settle(&mut self) -> Result<()> {
        if self.is_new()? && self.tree()?.is_some() { self.change(|_, _, _| Ok(())) } else { Ok(()) }
    }

    /// The number of this tree for whoever writes. With its first number come the readings it begins with.
    fn own(&self, tx: &Transaction) -> Result<i64> {
        if let Some(known) = Self::known(tx, &self.path)? {
            return Ok(known);
        }
        let tree = tx.prepare_cached("INSERT INTO trees(path) VALUES (?1)")?.insert([&self.path])?;
        let Some(before) = &self.before else { return Ok(tree) };
        for (table, columns) in [
            ("holds", "unit, reading, kept"),
            ("gone", "function, file, first, last, flags, name, sha256"),
            ("lost", "unit, source, target, kind, file, line, sha256"),
        ] {
            tx.execute(
                &format!(
                    "INSERT INTO {table}(tree, {columns}) SELECT ?1, {columns} FROM {table}
                     WHERE tree = (SELECT id FROM trees WHERE path = ?2)"
                ),
                params![tree, before],
            )?;
        }
        Ok(tree)
    }

    /// Takes in what a reader wrote: each unit's facts take the place of those it told before. Returns how many units.
    pub fn take(&mut self, lines: impl BufRead) -> Result<usize> {
        self.take_from(|_| "", lines)
    }

    /// The same, and keeps by which reader each unit was read.
    pub(super) fn take_from<'a>(
        &mut self,
        mut reader: impl FnMut(&str) -> &'a str,
        mut lines: impl BufRead,
    ) -> Result<usize> {
        self.change(|tx, tree, counts| {
            let mut unit = Unit::default();
            let mut count = 0;
            let mut names = Names::default();
            let mut line = Vec::new();
            loop {
                line.clear();
                if lines.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                // Most lines are of a piece that is known. One it has begun with ends at the next line that is of none.
                match line.first() {
                    Some(b'=' | b'H' | b'Z') => unit.close(tx, &mut names)?,
                    _ if unit.is_known => continue,
                    _ => {}
                }
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches(['\r', '\n']);
                if let Some(open) = &mut unit.open
                    && !line.starts_with(['=', 'H', 'Z'])
                {
                    open.1.push(line.to_string());
                    continue;
                }
                let fields: Vec<&str> = line.split('\t').collect();
                match fields[..] {
                    ["=", hash] => unit.begin(tx, hash)?,
                    ["H", file, sha256] => unit.reads.push((file.to_string(), sha256.to_string())),
                    ["Z", path, state] => {
                        let (unit, reader) = (std::mem::take(&mut unit), reader(path));
                        let reading = unit.keep(tx, &mut names, path, reader, state == "whole")?;
                        hold(tx, tree, counts, reading)?;
                        count += 1;
                    }
                    _ => {
                        let Some((of, file)) = place(&fields) else { continue };
                        let piece = (of.to_string(), file.to_string());
                        unit.pieces.entry(piece).or_default().push(line.to_string());
                    }
                }
            }
            Ok(count)
        })
    }

    /// Takes for each of these units, given with its reader, what is known of the content it has now, and returns whether
    /// there was any. `state` says how a file is now; it is asked once for each.
    pub(super) fn take_known(
        &mut self,
        units: &[(&str, &str)],
        mut state: impl FnMut(&str) -> String,
    ) -> Result<Vec<bool>> {
        let mut taken = Vec::new();
        {
            let tx = self.conn.transaction()?;
            let mut now: HashMap<String, String> = HashMap::new();
            let mut is_now: HashMap<u32, bool> = HashMap::new();
            for (unit, reader) in units {
                // Of two with the same files the later one counts.
                let known: Vec<(i64, Vec<u8>)> = tx
                    .prepare_cached(
                        "SELECT r.id, r.states FROM readings r JOIN units u ON u.id = r.unit
                         WHERE u.path = ?1 AND r.reader = ?2 ORDER BY r.id DESC",
                    )?
                    .query_map([unit, reader], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                let mut found = None;
                for (reading, states) in known {
                    let mut fits = true;
                    for id in numbers(&states) {
                        let is_same = match is_now.get(&id) {
                            Some(known) => *known,
                            None => {
                                let (file, then): (String, String) = tx
                                    .prepare_cached(
                                        "SELECT f.path, s.sha256 FROM states s JOIN files f ON f.id = s.file WHERE s.id = ?1",
                                    )?
                                    .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
                                let is_same = *now.entry(file).or_insert_with_key(|file| state(file)) == then;
                                is_now.insert(id, is_same);
                                is_same
                            }
                        };
                        if !is_same {
                            fits = false;
                            break;
                        }
                    }
                    if fits {
                        found = Some(reading);
                        break;
                    }
                }
                taken.push(found);
            }
        }
        // While it was looked for nobody was kept from writing. Only what has come out of it is written.
        if taken.iter().any(Option::is_some) {
            self.change(|tx, tree, counts| {
                taken.iter().flatten().try_for_each(|reading| hold(tx, tree, counts, *reading))
            })?;
        }
        Ok(taken.iter().map(Option::is_some).collect())
    }

    /// A source that is gone takes with it what only it told.
    pub fn forget(&mut self, unit: &str) -> Result<()> {
        self.change(|tx, tree, counts| {
            let unit: Option<i64> = tx
                .prepare_cached("SELECT id FROM units WHERE path = ?1")?
                .query_row([unit], |row| row.get(0))
                .optional()?;
            let Some(unit) = unit else { return Ok(()) };
            let Some((last, kept)) = held(tx, tree, unit)? else { return Ok(()) };
            tx.execute("DELETE FROM holds WHERE tree = ?1 AND unit = ?2", [tree, unit])?;
            let last = [Some(last), kept].into_iter().flatten().collect::<Vec<_>>();
            let before = count(tx, counts, &last, &[])?;
            let none = Reading {
                unit: unit as u32,
                reader: String::new(),
                whole: true,
                states: vec![],
                pieces: vec![],
            };
            lose(tx, tree, counts, &none, &before)?;
            tx.execute("DELETE FROM lost WHERE tree = ?1 AND unit = ?2", [tree, unit])?;
            Ok(())
        })
    }

    /// Does all of it or nothing.
    fn change<T>(&mut self, does: impl FnOnce(&Transaction, i64, &mut Counts) -> Result<T>) -> Result<T> {
        let counts = self.counts.take();
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let own = self.own(&tx)?;
        // They hold again only when all of it was done.
        let mut counts = match counts {
            Some(counts) => counts,
            None => {
                let mut counts = Counts::new();
                let mut find = tx.prepare(
                    "SELECT r.pieces FROM holds h JOIN readings r ON r.id = h.reading WHERE h.tree = ?1
                     UNION ALL SELECT r.pieces FROM holds h JOIN readings r ON r.id = h.kept WHERE h.tree = ?1",
                )?;
                let mut rows = find.query([own])?;
                while let Some(row) = rows.next()? {
                    for piece in numbers(row.get_ref(0)?.as_blob()?) {
                        *of(&mut counts, piece) += 1;
                    }
                }
                counts
            }
        };
        let done = does(&tx, own, &mut counts)?;
        tx.commit()?;
        self.counts = Some(counts);
        Ok(done)
    }

    /// All that a tree holds, by the number of the unit.
    pub(super) fn held(&self, tree: Option<i64>) -> Result<Vec<Held>> {
        let mut find = self.conn.prepare(
            "SELECT u.path, r.unit, r.reader, r.whole, r.states, r.pieces, k.unit, k.reader, k.whole, k.states, k.pieces
             FROM holds h JOIN units u ON u.id = h.unit JOIN readings r ON r.id = h.reading
             LEFT JOIN readings k ON k.id = h.kept WHERE h.tree = ?1 ORDER BY h.unit",
        )?;
        let mut rows = find.query([tree])?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            let kept = row.get::<_, Option<u32>>(6)?.map(|_| Reading::of(row, 6)).transpose()?;
            all.push(Held { path: row.get(0)?, reading: Reading::of(row, 1)?, kept });
        }
        Ok(all)
    }

    /// Lets go of the trees that are not there any more, and of what no tree has held for long. Returns those trees.
    pub(super) fn tidy(path: &Path, is_there: impl Fn(&str) -> bool) -> Result<Vec<String>> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(PATIENCE)?;
        conn.execute_batch("PRAGMA synchronous=OFF; PRAGMA cache_size=-65536; PRAGMA temp_store=MEMORY;")?;
        let trees: Vec<(i64, String)> = conn
            .prepare("SELECT id, path FROM trees WHERE path <> ''")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let gone: Vec<(i64, String)> = trees.into_iter().filter(|(_, path)| !is_there(path)).collect();
        let old = "let_go < ?1 AND id NOT IN (SELECT reading FROM holds)
                   AND id NOT IN (SELECT kept FROM holds WHERE kept IS NOT NULL)";
        let until = now() - KEPT.as_secs() as i64;
        if gone.is_empty()
            && !conn.prepare(&format!("SELECT 1 FROM readings WHERE {old}"))?.exists([until])?
        {
            return Ok(Vec::new());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (tree, _) in &gone {
            tx.execute(
                "UPDATE readings SET let_go = ?2 WHERE id IN (SELECT reading FROM holds WHERE tree = ?1
                 UNION SELECT kept FROM holds WHERE tree = ?1)",
                [*tree, now()],
            )?;
            for table in ["holds", "gone", "lost"] {
                tx.execute(&format!("DELETE FROM {table} WHERE tree = ?1"), [tree])?;
            }
            tx.execute("DELETE FROM trees WHERE id = ?1", [tree])?;
        }
        let left = tx.execute(&format!("DELETE FROM readings WHERE {old}"), [until])?;
        if left > 0 {
            sweep(&tx)?;
        }
        tx.commit()?;
        Ok(gone.into_iter().map(|(_, path)| path).collect())
    }
}

/// Deletes a store with the files beside it.
pub(super) fn remove(path: &Path) -> Result<()> {
    for end in ["", "-wal", "-shm"] {
        let part = std::path::PathBuf::from(format!("{}{end}", path.display()));
        if part.exists() {
            std::fs::remove_file(&part).with_context(|| format!("deleting {}", part.display()))?;
        }
    }
    Ok(())
}

/// Seconds since 1970.
fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// Deletes what no reading tells any more.
fn sweep(tx: &Transaction) -> Result<()> {
    sweeps(tx)?;
    let (mut told, mut read) = (Counts::new(), Counts::new());
    let mut find = tx.prepare("SELECT pieces, states FROM readings")?;
    let mut rows = find.query([])?;
    while let Some(row) = rows.next()? {
        numbers(row.get_ref(0)?.as_blob()?).for_each(|piece| *of(&mut told, piece) += 1);
        numbers(row.get_ref(1)?.as_blob()?).for_each(|state| *of(&mut read, state) += 1);
    }
    for (table, counts) in [("pieces", &told), ("states", &read)] {
        let all: Vec<u32> = tx
            .prepare(&format!("SELECT id FROM {table}"))?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for id in all.into_iter().filter(|id| counts.get(*id as usize).is_none_or(|count| *count == 0)) {
            if table == "pieces" {
                for table in FACTS {
                    tx.prepare_cached(&format!("DELETE FROM {table} WHERE piece = ?1"))?.execute([id])?;
                }
            }
            tx.prepare_cached(&format!("DELETE FROM {table} WHERE id = ?1"))?.execute([id])?;
        }
    }
    Ok(tx.execute_batch(
        "DELETE FROM functions WHERE id NOT IN (SELECT function FROM definitions UNION SELECT source FROM edges
         UNION SELECT target FROM edges UNION SELECT source FROM unsettled UNION SELECT function FROM overrides
         UNION SELECT base FROM overrides UNION SELECT function FROM addresses UNION SELECT thing FROM things
         UNION SELECT source FROM uses UNION SELECT thing FROM uses UNION SELECT function FROM gone
         UNION SELECT source FROM lost UNION SELECT target FROM lost);",
    )?)
}

/// Numbers in rising order as bytes: of each how much it is more than the one before, seven bits in a byte.
fn bytes(numbers: &[u32]) -> Vec<u8> {
    let (mut out, mut last) = (Vec::with_capacity(numbers.len() * 2), 0);
    for number in numbers {
        let mut more = number - last;
        last = *number;
        while more >= 0x80 {
            out.push(more as u8 | 0x80);
            more >>= 7;
        }
        out.push(more as u8);
    }
    out
}

fn numbers(bytes: &[u8]) -> impl Iterator<Item = u32> {
    let (mut bytes, mut last) = (bytes.iter(), 0_u32);
    std::iter::from_fn(move || {
        let (mut more, mut shift) = (0, 0);
        loop {
            let byte = *bytes.next()?;
            more |= u32::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                break;
            }
            shift += 7;
        }
        last += more;
        Some(last)
    })
}

fn of(counts: &mut Counts, id: u32) -> &mut u32 {
    let id = id as usize;
    if counts.len() <= id {
        counts.resize(id + 1 + id / 8, 0);
    }
    &mut counts[id]
}

impl Reading {
    /// The one whose columns begin here.
    fn of(row: &rusqlite::Row, at: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            unit: row.get(at)?,
            reader: row.get(at + 1)?,
            whole: row.get(at + 2)?,
            states: numbers(row.get_ref(at + 3)?.as_blob()?).collect(),
            pieces: numbers(row.get_ref(at + 4)?.as_blob()?).collect(),
        })
    }

    fn find(tx: &Transaction, id: i64) -> Result<Self> {
        let find = "SELECT unit, reader, whole, states, pieces FROM readings WHERE id = ?1";
        Ok(tx.prepare_cached(find)?.query_row([id], |row| Self::of(row, 0))?)
    }

    /// The files it has read, each with its state.
    fn files(&self, tx: &Transaction) -> Result<HashMap<i64, String>> {
        let mut find = tx.prepare_cached("SELECT file, sha256 FROM states WHERE id = ?1")?;
        let files = self.states.iter().map(|id| find.query_row([id], |row| Ok((row.get(0)?, row.get(1)?))));
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }
}

/// What a tree holds of a unit: the reading, and the last whole one.
fn held(tx: &Transaction, tree: i64, unit: i64) -> Result<Option<(i64, Option<i64>)>> {
    Ok(tx
        .prepare_cached("SELECT reading, kept FROM holds WHERE tree = ?1 AND unit = ?2")?
        .query_row([tree, unit], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

/// A piece that the tree doesn't hold any more, with its file as it was read.
struct Left {
    piece: u32,
    file: i64,
    sha256: String,
}

/// Counts these readings out and those in, and returns what the tree holds no more with them, of the pieces of a file.
fn count(tx: &Transaction, counts: &mut Counts, out: &[i64], into: &[i64]) -> Result<Vec<Left>> {
    for id in into {
        Reading::find(tx, *id)?.pieces.iter().for_each(|piece| *of(counts, *piece) += 1);
    }
    let out = out.iter().map(|id| Reading::find(tx, *id)).collect::<Result<Vec<_>>>()?;
    out.iter().flat_map(|reading| &reading.pieces).for_each(|piece| *of(counts, *piece) -= 1);
    let mut left = Vec::new();
    for reading in &out {
        let mut files = None;
        for piece in reading.pieces.iter().filter(|piece| counts[**piece as usize] == 0) {
            let file: Option<i64> = tx
                .prepare_cached("SELECT file FROM pieces WHERE id = ?1")?
                .query_row([piece], |row| row.get(0))?;
            let files = match &files {
                Some(files) => files,
                None => files.insert(reading.files(tx)?),
            };
            if let Some((file, sha256)) = file.and_then(|file| Some((file, files.get(&file)?))) {
                left.push(Left { piece: *piece, file, sha256: sha256.clone() });
            }
        }
    }
    Ok(left)
}

/// From now on this reading holds for its unit in this tree.
fn hold(tx: &Transaction, tree: i64, counts: &mut Counts, id: i64) -> Result<()> {
    let reading = Reading::find(tx, id)?;
    let last = held(tx, tree, i64::from(reading.unit))?;
    if last.is_some_and(|(last, _)| last == id) {
        return Ok(());
    }
    let before = last.map(|(last, _)| Reading::find(tx, last)).transpose()?;
    let kept = match (&before, last) {
        _ if reading.whole => None,
        (Some(before), Some((last, _))) if before.whole => Some(last),
        (_, last) => last.and_then(|(_, kept)| kept),
    };
    tx.prepare_cached("INSERT OR REPLACE INTO holds(tree, unit, reading, kept) VALUES (?1, ?2, ?3, ?4)")?
        .execute(params![tree, reading.unit, id, kept])?;
    let out: Vec<i64> = last.into_iter().flat_map(|(last, kept)| [Some(last), kept]).flatten().collect();
    let into: Vec<i64> = [Some(id), kept].into_iter().flatten().collect();
    for id in &out {
        tx.prepare_cached("UPDATE readings SET let_go = ?2 WHERE id = ?1")?.execute([*id, now()])?;
    }
    let left = count(tx, counts, &out, &into)?;
    if before.is_some_and(|before| before.reader != reading.reader) {
        // Another reader, or other commands: what is told no more was wrong, or is not compiled now.
        tx.prepare_cached("DELETE FROM lost WHERE tree = ?1 AND unit = ?2")?
            .execute(params![tree, reading.unit])?;
    } else if reading.whole {
        lose(tx, tree, counts, &reading, &left)?;
    }
    Ok(())
}

/// Numbers of names already seen in this run.
#[derive(Default)]
struct Names {
    units: HashMap<String, i64>,
    functions: HashMap<String, i64>,
    files: HashMap<String, i64>,
}

impl Names {
    fn function(&mut self, tx: &Transaction, key: &str) -> Result<i64> {
        number(tx, &mut self.functions, "functions", "key", key)
    }

    fn file(&mut self, tx: &Transaction, path: &str) -> Result<i64> {
        number(tx, &mut self.files, "files", "path", path)
    }
}

fn number(
    tx: &Transaction,
    seen: &mut HashMap<String, i64>,
    table: &str,
    column: &str,
    name: &str,
) -> Result<i64> {
    if let Some(id) = seen.get(name) {
        return Ok(*id);
    }
    let known: Option<i64> = tx
        .prepare_cached(&format!("SELECT id FROM {table} WHERE {column} = ?1"))?
        .query_row([name], |row| row.get(0))
        .optional()?;
    let id = match known {
        Some(id) => id,
        None => tx.prepare_cached(&format!("INSERT INTO {table}({column}) VALUES (?1)"))?.insert([name])?,
    };
    seen.insert(name.to_string(), id);
    Ok(id)
}

impl Unit {
    /// From here on the reader tells a piece with this hash, or nothing when it has told it before.
    fn begin(&mut self, tx: &Transaction, hash: &str) -> Result<()> {
        let pairs =
            hash.as_bytes().chunks(2).map(|pair| u8::from_str_radix(str::from_utf8(pair).ok()?, 16).ok());
        let hash =
            pairs.collect::<Option<Vec<u8>>>().with_context(|| format!("no hash of a piece: {hash}"))?;
        match known_piece(tx, &hash)? {
            Some(piece) => {
                self.told.push(piece);
                self.is_known = true;
            }
            None => self.open = Some((hash, Vec::new())),
        }
        Ok(())
    }

    /// The piece that was being told is at its end.
    fn close(&mut self, tx: &Transaction, names: &mut Names) -> Result<()> {
        self.is_known = false;
        if let Some((hash, lines)) = self.open.take() {
            let fields: Vec<&str> = lines.first().context("a piece without a line")?.split('\t').collect();
            let (_, file) =
                place(&fields).with_context(|| format!("no fact begins a piece: {}", lines[0]))?;
            self.told.push(new_piece(tx, names, &hash, file, &lines)?);
        }
        Ok(())
    }

    /// Writes down what came of this unit, and returns the number of the reading.
    fn keep(self, tx: &Transaction, names: &mut Names, path: &str, reader: &str, whole: bool) -> Result<i64> {
        let unit = number(tx, &mut names.units, "units", "path", path)? as u32;
        let mut states = Vec::new();
        for (file, sha256) in &self.reads {
            let file = names.file(tx, file)?;
            let known: Option<u32> = tx
                .prepare_cached("SELECT id FROM states WHERE file = ?1 AND sha256 = ?2")?
                .query_row(params![file, sha256], |row| row.get(0))
                .optional()?;
            states.push(match known {
                Some(known) => known,
                None => tx
                    .prepare_cached("INSERT INTO states(file, sha256) VALUES (?1, ?2)")?
                    .insert(params![file, sha256])? as u32,
            });
        }
        let mut pieces = self.told;
        for ((_, file), mut lines) in self.pieces {
            lines.sort_unstable();
            let mut hash = Sha256::new();
            for line in &lines {
                hash.update(line);
                hash.update(b"\n");
            }
            let hash = hash.finalize();
            pieces.push(match known_piece(tx, &hash)? {
                Some(piece) => piece,
                None => new_piece(tx, names, &hash, &file, &lines)?,
            });
        }
        for all in [&mut states, &mut pieces] {
            all.sort_unstable();
            all.dedup();
        }
        let (states, pieces) = (bytes(&states), bytes(&pieces));
        let known: Option<i64> = tx
            .prepare_cached(
                "SELECT id FROM readings WHERE unit = ?1 AND reader = ?2 AND whole = ?3 AND states = ?4 AND pieces = ?5",
            )?
            .query_row(params![unit, reader, whole, states, pieces], |row| row.get(0))
            .optional()?;
        if let Some(known) = known {
            return Ok(known);
        }
        Ok(tx
            .prepare_cached(
                "INSERT INTO readings(unit, reader, whole, states, pieces, let_go) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .insert(params![unit, reader, whole, states, pieces, now()])?)
    }
}

fn known_piece(tx: &Transaction, hash: &[u8]) -> Result<Option<u32>> {
    let mut find = tx.prepare_cached("SELECT id FROM pieces WHERE hash = ?1")?;
    Ok(find.query_row([hash], |row| row.get(0)).optional()?)
}

fn new_piece(tx: &Transaction, names: &mut Names, hash: &[u8], file: &str, lines: &[String]) -> Result<u32> {
    let file = (!file.is_empty()).then(|| names.file(tx, file)).transpose()?;
    let piece =
        tx.prepare_cached("INSERT INTO pieces(hash, file) VALUES (?1, ?2)")?.insert(params![hash, file])?;
    for line in lines {
        write(tx, names, piece, line)?;
    }
    Ok(piece as u32)
}

/// The name of a function without the place of its declaration, which moves with every line above it.
fn bare(key: &str) -> &str {
    key.split("@@").next().unwrap_or_default()
}

/// Writes down what goes with the pieces that a tree holds no more, now that `reading` holds for their unit.
fn lose(tx: &Transaction, tree: i64, counts: &Counts, reading: &Reading, left: &[Left]) -> Result<()> {
    type Call = (i64, i64, String, i64, i64, String, String);
    let as_call = |row: &rusqlite::Row| -> rusqlite::Result<Call> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?))
    };
    let known: Vec<(Call, String)> = tx
        .prepare_cached(
            "SELECT l.source, l.target, l.kind, l.file, l.line, s.key, t.key, l.sha256 FROM lost l
             JOIN functions s ON s.id = l.source JOIN functions t ON t.id = l.target
             WHERE l.tree = ?1 AND l.unit = ?2",
        )?
        .query_map(params![tree, reading.unit], |row| Ok((as_call(row)?, row.get(7)?)))?
        .collect::<Result<_, _>>()?;
    if known.is_empty() && left.is_empty() {
        return Ok(());
    }
    let read = reading.files(tx)?;
    let is_same = |file: i64, sha256: &str| read.get(&file).is_some_and(|now| now == sha256);
    let pieces_of = "SELECT e.source, e.target, e.kind, e.file, e.line, s.key, t.key FROM edges e
                     JOIN functions s ON s.id = e.source JOIN functions t ON t.id = e.target WHERE e.piece = ?1";
    // Calls whose text has changed since are not lost, and neither are those that are told again. Only those files count
    // that are the same.
    let mut files: HashSet<i64> =
        known.iter().filter(|(call, state)| is_same(call.3, state)).map(|(call, _)| call.3).collect();
    files.extend(left.iter().filter(|one| is_same(one.file, &one.sha256)).map(|one| one.file));
    let mut told: HashSet<(String, String, i64, i64)> = HashSet::new();
    if !files.is_empty() {
        let mut file_of = tx.prepare_cached("SELECT file FROM pieces WHERE id = ?1")?;
        for piece in &reading.pieces {
            let file: Option<i64> = file_of.query_row([piece], |row| row.get(0))?;
            if file.is_some_and(|file| files.contains(&file)) {
                let mut find = tx.prepare_cached(pieces_of)?;
                for call in find.query_map([piece], as_call)? {
                    let (_, _, _, file, line, from, to) = call?;
                    told.insert((bare(&from).to_string(), bare(&to).to_string(), file, line));
                }
            }
        }
    }
    let is_told = |(_, _, _, file, line, from, to): &Call| {
        told.contains(&(bare(from).to_string(), bare(to).to_string(), *file, *line))
    };
    for (call, state) in &known {
        if !is_same(call.3, state) || is_told(call) {
            let (source, target, kind, file, line, ..) = call;
            tx.prepare_cached(
                "DELETE FROM lost WHERE tree = ?1 AND unit = ?2 AND source = ?3 AND target = ?4 AND kind = ?5
                 AND file = ?6 AND line = ?7",
            )?
            .execute(params![tree, reading.unit, source, target, kind, file, line])?;
        }
    }
    for Left { piece, file, sha256 } in left {
        if is_same(*file, sha256) {
            let calls: Vec<Call> =
                tx.prepare_cached(pieces_of)?.query_map([piece], as_call)?.collect::<Result<_, _>>()?;
            for call in calls.iter().filter(|call| !is_told(call)) {
                let (source, target, kind, file, line, ..) = call;
                tx.prepare_cached("INSERT OR REPLACE INTO lost VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?
                    .execute(params![tree, reading.unit, source, target, kind, file, line, sha256])?;
            }
            // What is written in it is still there.
            continue;
        }
        let written: Vec<(i64, String)> = tx
            .prepare_cached(
                "SELECT d.function, f.key FROM definitions d JOIN functions f ON f.id = d.function
                 WHERE d.piece = ?1 AND instr(d.flags, 'd') AND NOT instr(d.flags, 'l') AND NOT instr(d.flags, 'i')",
            )?
            .query_map([piece], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (function, key) in written {
            // Under any place of its declaration: `A` is the sign behind `@`.
            let mut find = tx.prepare_cached(
                "SELECT d.piece FROM functions f JOIN definitions d ON d.function = f.id
                 WHERE (f.key = ?1 OR f.key >= ?2 AND f.key < ?3) AND instr(d.flags, 'd')",
            )?;
            let bare = bare(&key);
            let mut others = find.query(params![bare, format!("{bare}@@"), format!("{bare}@A")])?;
            let mut still = false;
            while let Some(row) = others.next()? {
                still |= counts.get(row.get::<_, usize>(0)?).is_some_and(|count| *count > 0);
            }
            if !still {
                tx.prepare_cached(
                    "INSERT OR REPLACE INTO gone SELECT ?4, function, file, first, last, flags, name, ?2 FROM definitions
                     WHERE piece = ?1 AND function = ?3",
                )?
                .execute(params![piece, sha256, function, tree])?;
            }
        }
    }
    Ok(())
}

/// One line of a reader as a row.
fn write(tx: &Transaction, names: &mut Names, piece: i64, line: &str) -> Result<()> {
    let bad = || format!("a reader wrote a line that cannot be read: {line}");
    let count = |text: &str| text.parse::<i64>().with_context(bad);
    let fields: Vec<&str> = line.split('\t').collect();
    match fields[..] {
        ["F", id, file, first, last, flags, name, kind] => {
            let (id, file) = (names.function(tx, id)?, names.file(tx, file)?);
            tx.prepare_cached("INSERT INTO definitions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?
                .execute(params![piece, id, file, count(first)?, count(last)?, flags, name, kind])?;
        }
        ["E", from, to, kind, file, at, some] => {
            let (from, to, file) =
                (names.function(tx, from)?, names.function(tx, to)?, names.file(tx, file)?);
            tx.prepare_cached("INSERT INTO edges VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?.execute(params![
                piece,
                from,
                to,
                kind,
                file,
                count(at)?,
                some == "i"
            ])?;
        }
        [sort @ ("P" | "U"), from, file, at, what] => {
            let (from, file) = (names.function(tx, from)?, names.file(tx, file)?);
            tx.prepare_cached("INSERT INTO unsettled VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?.execute(params![
                piece,
                from,
                file,
                count(at)?,
                sort == "P",
                what
            ])?;
        }
        ["O", id, base] => {
            let (id, base) = (names.function(tx, id)?, names.function(tx, base)?);
            tx.prepare_cached("INSERT INTO overrides VALUES (?1, ?2, ?3)")?.execute([piece, id, base])?;
        }
        ["I", id, kind] => {
            let id = names.function(tx, id)?;
            tx.prepare_cached("INSERT INTO addresses VALUES (?1, ?2, ?3)")?
                .execute(params![piece, id, kind])?;
        }
        ["S", file, first, last] => {
            let file = names.file(tx, file)?;
            tx.prepare_cached("INSERT INTO skipped VALUES (?1, ?2, ?3, ?4)")?.execute([
                piece,
                file,
                count(first)?,
                count(last)?,
            ])?;
        }
        ["N", id, file, at, kind, name, named] => {
            let (id, file) = (names.function(tx, id)?, names.file(tx, file)?);
            tx.prepare_cached("INSERT INTO things VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?.execute(params![
                piece,
                id,
                file,
                count(at)?,
                kind,
                name,
                named != "named"
            ])?;
        }
        ["R", from, id, kind, file, at] => {
            let (from, id, file) =
                (names.function(tx, from)?, names.function(tx, id)?, names.file(tx, file)?);
            tx.prepare_cached("INSERT INTO uses VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?.execute(params![
                piece,
                from,
                id,
                kind,
                file,
                count(at)?
            ])?;
        }
        _ => bail!(bad()),
    }
    Ok(())
}
