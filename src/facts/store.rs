//! Keeps on disk what the readers wrote. Every unit tells again what stands in the headers it reads, so the facts of one
//! function in one file are a piece, an equal piece is kept once, and the units that told it are its holders. When a
//! unit is read anew it lets go of its old pieces, and a piece nobody holds is gone.
//!
//! In a unit that no longer compiles much is not told any more, above all the calls that no longer fit. So such a unit
//! also keeps its last whole reading, until it is whole again.
//!
//! In a language that finds a function only when it runs, a unit is whole although what it calls is gone. So it is written
//! down what is not there any more: the functions that nobody tells of now, and the calls that have lost their target while
//! the text they stand in is the same.

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;

/// Raised when the tables change. The facts can be read anew at any time, so an older store is made afresh.
const VERSION: i64 = 5;

const TABLES: &str = "
CREATE TABLE units(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, whole INTEGER NOT NULL, reader TEXT NOT NULL) STRICT;
CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE reads(unit INTEGER NOT NULL, file INTEGER NOT NULL, sha256 TEXT NOT NULL, PRIMARY KEY(unit, file)) STRICT, WITHOUT ROWID;
CREATE INDEX reads_of_file ON reads(file);
CREATE TABLE kept_reads(unit INTEGER NOT NULL, file INTEGER NOT NULL, sha256 TEXT NOT NULL, PRIMARY KEY(unit, file)) STRICT, WITHOUT ROWID;
CREATE TABLE functions(id INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE pieces(id INTEGER PRIMARY KEY, hash BLOB NOT NULL UNIQUE, file INTEGER) STRICT;
CREATE INDEX pieces_of_file ON pieces(file);
CREATE TABLE holds(unit INTEGER NOT NULL, piece INTEGER NOT NULL, PRIMARY KEY(unit, piece)) STRICT, WITHOUT ROWID;
CREATE INDEX holds_of_piece ON holds(piece);
CREATE TABLE kept_holds(unit INTEGER NOT NULL, piece INTEGER NOT NULL, PRIMARY KEY(unit, piece)) STRICT, WITHOUT ROWID;
CREATE INDEX kept_holds_of_piece ON kept_holds(piece);
CREATE TABLE definitions(piece INTEGER NOT NULL, function INTEGER NOT NULL, file INTEGER NOT NULL, first INTEGER NOT NULL,
    last INTEGER NOT NULL, flags TEXT NOT NULL, name TEXT NOT NULL, type TEXT NOT NULL) STRICT;
CREATE INDEX definitions_of_piece ON definitions(piece);
CREATE INDEX definitions_of_function ON definitions(function);
CREATE TABLE gone(function INTEGER PRIMARY KEY, file INTEGER NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL,
    flags TEXT NOT NULL, name TEXT NOT NULL, sha256 TEXT NOT NULL) STRICT;
CREATE TABLE lost(unit INTEGER NOT NULL, source INTEGER NOT NULL, target INTEGER NOT NULL, kind TEXT NOT NULL,
    file INTEGER NOT NULL, line INTEGER NOT NULL, sha256 TEXT NOT NULL, PRIMARY KEY(unit, source, target, file, line, kind)) STRICT, WITHOUT ROWID;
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
const FACTS: [&str; 8] =
    ["definitions", "edges", "unsettled", "overrides", "addresses", "skipped", "things", "uses"];

/// The state of a file as the readers write it: the SHA-256 of its bytes in small letters.
pub fn state(bytes: impl AsRef<[u8]>) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes).iter().fold(String::with_capacity(64), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub struct Store {
    pub(super) conn: Connection,
}

/// What one unit told, sorted into pieces.
#[derive(Default)]
struct Unit {
    /// By the function and the file the facts belong to.
    pieces: BTreeMap<(String, String), Vec<String>>,
    reads: Vec<(String, String)>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::remove_if(path, |version| version != 0 && version != VERSION)?;
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        // The facts can be read anew, so a lost last write costs time and nothing else.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=OFF; PRAGMA cache_size=-65536; PRAGMA temp_store=MEMORY;")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == 0 {
            conn.execute_batch(&format!("BEGIN; {TABLES} PRAGMA user_version = {VERSION}; COMMIT;"))?;
        }
        Ok(Self { conn })
    }

    /// Deletes a store whose tables have such a version.
    fn remove_if(path: &Path, wrong: impl Fn(i64) -> bool) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        drop(conn);
        if wrong(version) {
            for end in ["", "-wal", "-shm"] {
                let part = std::path::PathBuf::from(format!("{}{end}", path.display()));
                if part.exists() {
                    std::fs::remove_file(&part).with_context(|| format!("deleting {}", part.display()))?;
                }
            }
        }
        Ok(())
    }

    /// How many units the readers there are now have read; `is_now` says it of a unit and its reader.
    pub(super) fn count(path: &Path, is_now: impl Fn(&str, &str) -> bool) -> Result<usize> {
        let store = Self::open(path)?;
        let mut find = store.conn.prepare("SELECT path, reader FROM units")?;
        let units = find.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let units: Vec<(String, String)> = units.collect::<Result<_, _>>()?;
        Ok(units.iter().filter(|(unit, reader)| is_now(unit, reader)).count())
    }

    /// Takes in what a reader wrote: each unit's facts take the place of those it told before. Returns how many units.
    pub fn take(&mut self, lines: impl BufRead) -> Result<usize> {
        self.take_from(|_| "", lines)
    }

    /// The same, and keeps by which reader each unit was read.
    pub(super) fn take_from<'a>(
        &mut self,
        reader: impl Fn(&str) -> &'a str,
        lines: impl BufRead,
    ) -> Result<usize> {
        let mut unit = Unit::default();
        let mut count = 0;
        let mut names = Names::default();
        let mut tx = self.conn.transaction()?;
        for line in lines.split(b'\n') {
            let line = line?;
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches('\r');
            let fields: Vec<&str> = line.split('\t').collect();
            let piece = match fields[..] {
                ["F" | "P" | "U", id, file, ..] | ["E" | "R", id, _, _, file, ..] => (id, file),
                ["N", _, file, ..] => ("", file),
                ["O" | "I", id, ..] => (id, ""),
                ["S", file, ..] => ("", file),
                ["H", file, sha256] => {
                    unit.reads.push((file.to_string(), sha256.to_string()));
                    continue;
                }
                ["Z", path, state] => {
                    std::mem::take(&mut unit).keep(&tx, &mut names, path, reader(path), state == "whole")?;
                    count += 1;
                    if count % 50 == 0 {
                        tx.commit()?;
                        tx = self.conn.transaction()?;
                    }
                    continue;
                }
                _ => continue,
            };
            unit.pieces.entry((piece.0.to_string(), piece.1.to_string())).or_default().push(line.to_string());
        }
        tx.commit()?;
        Ok(count)
    }

    /// Writes all facts into a new file.
    pub fn copy(&self, to: &Path) -> Result<()> {
        // What was written beside an earlier one would be taken for the new one's.
        Self::remove_if(to, |_| true)?;
        let part = to.with_extension("part");
        if part.exists() {
            std::fs::remove_file(&part)?;
        }
        self.conn.execute("VACUUM INTO ?1", [part.to_string_lossy()])?;
        Ok(std::fs::rename(part, to)?)
    }

    /// A source that is gone takes with it what only it told.
    pub fn forget(&mut self, unit: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        // As whole it keeps nothing of what was before.
        Unit::default().keep(&tx, &mut Names::default(), unit, "", true)?;
        tx.execute("DELETE FROM lost WHERE unit = (SELECT id FROM units WHERE path = ?1)", [unit])?;
        tx.execute("DELETE FROM units WHERE path = ?1", [unit])?;
        Ok(tx.commit()?)
    }
}

/// Numbers of names already seen in this run.
#[derive(Default)]
struct Names {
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
    fn keep(self, tx: &Transaction, names: &mut Names, path: &str, reader: &str, whole: bool) -> Result<()> {
        let last: Option<(bool, String)> = tx
            .prepare_cached("SELECT whole, reader FROM units WHERE path = ?1")?
            .query_row([path], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let unit: i64 = tx
            .prepare_cached("INSERT INTO units(path, whole, reader) VALUES (?1, ?2, ?3) ON CONFLICT(path) DO UPDATE SET whole = ?2, reader = ?3 RETURNING id")?
            .query_row(params![path, whole, reader], |row| row.get(0))?;
        let mut before: Vec<i64> = tx
            .prepare_cached(
                "SELECT piece FROM holds WHERE unit = ?1 UNION SELECT piece FROM kept_holds WHERE unit = ?1",
            )?
            .query_map([unit], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        // The pieces with their files as this unit has read them.
        let then: Vec<(i64, i64, String)> = tx
            .prepare_cached(
                "SELECT h.piece, p.file, r.sha256 FROM holds h JOIN pieces p ON p.id = h.piece
                 JOIN reads r ON r.unit = ?1 AND r.file = p.file WHERE h.unit = ?1
                 UNION SELECT h.piece, p.file, r.sha256 FROM kept_holds h JOIN pieces p ON p.id = h.piece
                 JOIN kept_reads r ON r.unit = ?1 AND r.file = p.file WHERE h.unit = ?1",
            )?
            .query_map([unit], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let keeps_last = !whole && last.as_ref().is_some_and(|(was_whole, _)| *was_whole);
        for (table, last) in [("holds", "kept_holds"), ("reads", "kept_reads")] {
            if whole || keeps_last {
                tx.prepare_cached(&format!("DELETE FROM {last} WHERE unit = ?1"))?.execute([unit])?;
            }
            if keeps_last {
                tx.prepare_cached(&format!("INSERT INTO {last} SELECT * FROM {table} WHERE unit = ?1"))?
                    .execute([unit])?;
            }
        }
        tx.prepare_cached("DELETE FROM holds WHERE unit = ?1")?.execute([unit])?;
        tx.prepare_cached("DELETE FROM reads WHERE unit = ?1")?.execute([unit])?;
        for (file, sha256) in &self.reads {
            let file = names.file(tx, file)?;
            tx.prepare_cached("INSERT OR IGNORE INTO reads(unit, file, sha256) VALUES (?1, ?2, ?3)")?
                .execute(params![unit, file, sha256])?;
        }
        for ((_, file), lines) in &self.pieces {
            let mut lines = lines.clone();
            lines.sort_unstable();
            let mut hash = Sha256::new();
            for line in &lines {
                hash.update(line);
                hash.update(b"\n");
            }
            let hash = hash.finalize();
            let known: Option<i64> = tx
                .prepare_cached("SELECT id FROM pieces WHERE hash = ?1")?
                .query_row([hash.as_slice()], |row| row.get(0))
                .optional()?;
            let piece = match known {
                Some(piece) => piece,
                None => {
                    let file = (!file.is_empty()).then(|| names.file(tx, file)).transpose()?;
                    let piece = tx
                        .prepare_cached("INSERT INTO pieces(hash, file) VALUES (?1, ?2)")?
                        .insert(params![hash.as_slice(), file])?;
                    for line in &lines {
                        write(tx, names, piece, line)?;
                    }
                    piece
                }
            };
            tx.prepare_cached("INSERT INTO holds(unit, piece) VALUES (?1, ?2)")?.execute([unit, piece])?;
        }
        before.retain(|piece| {
            let held = tx
                .prepare_cached(
                    "SELECT 1 FROM holds WHERE piece = ?1 UNION ALL SELECT 1 FROM kept_holds WHERE piece = ?1",
                )
                .and_then(|mut find| find.exists([piece]));
            !matches!(held, Ok(true))
        });
        if last.is_some_and(|(_, last)| last != reader) && !self.reads.is_empty() {
            // Another reader, or other commands: what is told no more was wrong, or is not compiled now.
            tx.prepare_cached("DELETE FROM lost WHERE unit = ?1")?.execute([unit])?;
        } else if whole {
            self.lose(tx, unit, &before, &then)?;
        }
        for piece in before {
            for table in FACTS {
                tx.prepare_cached(&format!("DELETE FROM {table} WHERE piece = ?1"))?.execute([piece])?;
            }
            tx.prepare_cached("DELETE FROM pieces WHERE id = ?1")?.execute([piece])?;
        }
        Ok(())
    }
}

/// The name of a function without the place of its declaration, which moves with every line above it.
fn bare(key: &str) -> &str {
    key.split("@@").next().unwrap_or_default()
}

impl Unit {
    /// Writes down what goes with these pieces, which nobody holds any more. `then` are the files of the pieces, as they
    /// were read.
    fn lose(&self, tx: &Transaction, unit: i64, pieces: &[i64], then: &[(i64, i64, String)]) -> Result<()> {
        // Calls whose text has changed since are not lost, and neither are those that are told again.
        let mut told: HashSet<(&str, &str, &str, &str)> = HashSet::new();
        for line in self.pieces.values().flatten() {
            if let ["E", from, to, _, file, at, _] = line.split('\t').collect::<Vec<_>>()[..] {
                told.insert((bare(from), bare(to), file, at));
            }
        }
        tx.prepare_cached(
            "DELETE FROM lost WHERE unit = ?1 AND NOT EXISTS
             (SELECT 1 FROM reads r WHERE r.unit = ?1 AND r.file = lost.file AND r.sha256 = lost.sha256)",
        )?
        .execute([unit])?;
        type Call = (i64, i64, String, i64, i64, String, String, String);
        let as_call = |row: &rusqlite::Row| -> rusqlite::Result<Call> {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ))
        };
        let is_told = |(_, _, _, _, line, from, to, file): &Call| {
            told.contains(&(bare(from), bare(to), file.as_str(), line.to_string().as_str()))
        };
        let known: Vec<Call> = tx
            .prepare_cached(
                "SELECT l.source, l.target, l.kind, l.file, l.line, s.key, t.key, f.path FROM lost l
                 JOIN functions s ON s.id = l.source JOIN functions t ON t.id = l.target JOIN files f ON f.id = l.file
                 WHERE l.unit = ?1",
            )?
            .query_map([unit], as_call)?
            .collect::<Result<_, _>>()?;
        for (source, target, _, file, line, ..) in known.iter().filter(|call| is_told(call)) {
            tx.prepare_cached(
                "DELETE FROM lost WHERE unit = ?1 AND source = ?2 AND target = ?3 AND file = ?4 AND line = ?5",
            )?
            .execute([unit, *source, *target, *file, *line])?;
        }
        let pieces: HashSet<i64> = pieces.iter().copied().collect();
        for (piece, file, sha256) in then.iter().filter(|(piece, ..)| pieces.contains(piece)) {
            let is_same = tx
                .prepare_cached("SELECT 1 FROM reads WHERE unit = ?1 AND file = ?2 AND sha256 = ?3")?
                .exists(params![unit, file, sha256])?;
            if is_same {
                let calls: Vec<Call> = tx
                    .prepare_cached(
                        "SELECT e.source, e.target, e.kind, e.file, e.line, s.key, t.key, f.path FROM edges e
                         JOIN functions s ON s.id = e.source JOIN functions t ON t.id = e.target
                         JOIN files f ON f.id = e.file WHERE e.piece = ?1",
                    )?
                    .query_map([piece], as_call)?
                    .collect::<Result<_, _>>()?;
                for call in calls.iter().filter(|call| !is_told(call)) {
                    let (source, target, kind, file, line, ..) = call;
                    tx.prepare_cached("INSERT OR REPLACE INTO lost VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?
                        .execute(params![unit, source, target, kind, file, line, sha256])?;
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
                let still = tx
                    .prepare_cached(
                        "SELECT 1 FROM functions f JOIN definitions d ON d.function = f.id AND d.piece <> ?1
                         WHERE (f.key = ?2 OR f.key >= ?3 AND f.key < ?4) AND instr(d.flags, 'd')",
                    )?
                    .exists(params![
                        piece,
                        bare(&key),
                        format!("{}@@", bare(&key)),
                        format!("{}@A", bare(&key))
                    ])?;
                if !still {
                    tx.prepare_cached(
                        "INSERT OR REPLACE INTO gone SELECT function, file, first, last, flags, name, ?2 FROM definitions
                         WHERE piece = ?1 AND function = ?3",
                    )?
                    .execute(params![piece, sha256, function])?;
                }
            }
        }
        Ok(())
    }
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
