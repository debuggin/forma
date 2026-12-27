//! From which state of its file a fact comes. While a changed file is read anew, its units tell of it as it was and as it
//! is, and of a unit that no longer compiles there is also its last whole reading. Facts of one state must not be taken
//! for those of another: their lines differ, and so can what is there.

use super::store;
use anyhow::Result;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Where a fact comes from; of two the smaller one is nearer to how things are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Told {
    /// The number of the file's state in `States`; 0 is the newest.
    pub state: u16,
    /// Only the last whole reading of units with errors tells it.
    pub kept: bool,
}

/// The states of a file with the units that read it so.
type Reads = HashMap<u32, Vec<(String, Vec<u32>)>>;

#[derive(Default)]
pub(super) struct States {
    /// The states in which a file was read, the one on the disk first.
    of: HashMap<u32, Vec<String>>,
    /// The pieces that are not told of the newest state, or are only kept.
    pieces: HashMap<i64, Told>,
    /// Of the files with such pieces, those that a unit without errors tells of the newest state.
    whole: HashSet<i64>,
    mixed: HashSet<u32>,
    /// The files of which there is a last whole reading.
    kept: HashSet<u32>,
}

impl States {
    pub fn load(conn: &Connection, files: &[String], reads: &Reads, roots: [&Path; 2]) -> Result<Self> {
        let mut states = Self::default();
        let mut find = conn.prepare("SELECT DISTINCT file, sha256 FROM kept_reads")?;
        let mut rows = find.query([])?;
        let mut kept: HashMap<u32, Vec<String>> = HashMap::new();
        while let Some(row) = rows.next()? {
            kept.entry(row.get(0)?).or_default().push(row.get(1)?);
        }
        states.kept = kept.keys().copied().collect();
        for (file, read) in reads {
            let mut all: Vec<String> = read.iter().map(|(state, _)| state.clone()).collect();
            for state in kept.remove(file).unwrap_or_default() {
                if !all.contains(&state) {
                    all.push(state);
                }
            }
            if all.len() > 1 {
                let path = &files[*file as usize];
                let on_disk = roots.iter().find_map(|root| std::fs::read(root.join(path)).ok());
                let on_disk = on_disk.map(store::state);
                all.sort_by_key(|state| Some(state) != on_disk.as_ref());
            }
            states.of.insert(*file, all);
        }
        states.of.extend(kept);

        let mut found: HashMap<i64, Told> = HashMap::new();
        for (holds, reads, kept) in [("holds", "reads", false), ("kept_holds", "kept_reads", true)] {
            let mut find = conn.prepare(&format!(
                "SELECT DISTINCT p.id, r.sha256 FROM pieces p JOIN {holds} h ON h.piece = p.id
                 JOIN {reads} r ON r.unit = h.unit AND r.file = p.file WHERE p.file = ?1"
            ))?;
            for (file, all) in states.of.iter().filter(|(_, all)| all.len() > 1) {
                let mut rows = find.query([file])?;
                while let Some(row) = rows.next()? {
                    let sha256 = row.get_ref(1)?.as_str()?;
                    let state = all.iter().position(|state| state == sha256).unwrap_or_default() as u16;
                    let told = Told { state, kept };
                    found.entry(row.get(0)?).and_modify(|best| *best = told.min(*best)).or_insert(told);
                }
            }
        }
        let mut find = conn.prepare(
            "SELECT DISTINCT k.piece FROM kept_holds k WHERE NOT EXISTS (SELECT 1 FROM holds h WHERE h.piece = k.piece)",
        )?;
        let mut rows = find.query([])?;
        while let Some(row) = rows.next()? {
            found.entry(row.get(0)?).or_default().kept = true;
        }
        found.retain(|_, told| *told != Told::default());
        states.pieces = found;

        let mut file_of = conn.prepare("SELECT file FROM pieces WHERE id = ?1")?;
        for piece in states.pieces.keys() {
            if let Some(file) = file_of.query_row([piece], |row| row.get::<_, Option<u32>>(0))? {
                states.mixed.insert(file);
            }
        }
        let mut find = conn.prepare(
            "SELECT DISTINCT p.id FROM pieces p JOIN holds h ON h.piece = p.id JOIN units u ON u.id = h.unit
             WHERE p.file = ?1 AND u.whole",
        )?;
        for file in &states.mixed {
            let mut rows = find.query([file])?;
            while let Some(row) = rows.next()? {
                let piece = row.get(0)?;
                if !states.pieces.contains_key(&piece) {
                    states.whole.insert(piece);
                }
            }
        }
        Ok(states)
    }

    pub fn told(&self, piece: i64) -> Told {
        self.pieces.get(&piece).copied().unwrap_or_default()
    }

    /// The number of a state that is only remembered. It is never that of the newest, unless it is the same.
    pub fn number(&mut self, file: u32, state: &str) -> u16 {
        let all = self.of.entry(file).or_insert_with(|| vec![String::new()]);
        let at = all.iter().position(|known| known == state).unwrap_or_else(|| {
            all.push(state.to_string());
            all.len() - 1
        });
        at as u16
    }

    /// Whether some facts on this file are older than others.
    pub fn is_mixed(&self, file: u32) -> bool {
        self.mixed.contains(&file)
    }

    /// Whether a unit without errors tells this piece of the newest state. It is known of the mixed files only.
    pub fn is_whole(&self, piece: i64) -> bool {
        self.whole.contains(&piece)
    }

    /// Whether a last whole reading tells of this file.
    pub fn is_kept(&self, file: u32) -> bool {
        self.kept.contains(&file)
    }

    /// The state itself, by the SHA-256 of the file.
    pub fn state(&self, file: u32, told: Told) -> Option<&str> {
        self.of.get(&file)?.get(told.state as usize).map(String::as_str)
    }
}

/// Takes older facts on a function in a file out where newer ones have come in their place. `key` gives the function and the file,
/// and with them what the fact says without its line.
pub(super) fn newest<T, K: std::hash::Hash + Eq>(
    facts: &mut Vec<(T, Told)>,
    whole: &HashSet<(u32, u32)>,
    states: &States,
    place: impl Fn(&T) -> (u32, u32),
    key: impl Fn(&T) -> K,
) {
    let fresh: HashSet<K> = facts
        .iter()
        .filter(|(fact, told)| *told == Told::default() && states.is_mixed(place(fact).1))
        .map(|(fact, _)| key(fact))
        .collect();
    facts.retain(|(fact, told)| {
        *told == Told::default()
            || !whole.contains(&place(fact)) && (told.state == 0 || !fresh.contains(&key(fact)))
    });
}
