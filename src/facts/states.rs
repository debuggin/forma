//! From which state of its file a fact comes. While a changed file is read anew, its units tell of it as it was and as it
//! is, and of a unit that no longer compiles there is also its last whole reading. Facts of one state must not be taken
//! for those of another: their lines differ, and so can what is there.

use super::graph::NONE;
use super::store::{self, Held};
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
    pieces: HashMap<u32, Told>,
    /// Of the files with such pieces, those that a unit without errors tells of the newest state.
    whole: HashSet<u32>,
    mixed: HashSet<u32>,
    /// The files of which there is a last whole reading.
    kept: HashSet<u32>,
}

impl States {
    /// `state` gives the file of a state and its hash, `file_of` the file of a piece.
    pub fn load<'a>(
        held: &[Held],
        files: &[String],
        reads: &Reads,
        state: impl Fn(u32) -> (u32, &'a str),
        file_of: &[u32],
        roots: [&Path; 2],
    ) -> Self {
        let mut states = Self::default();
        let mut kept: HashMap<u32, Vec<String>> = HashMap::new();
        for (file, sha256) in
            held.iter().flat_map(|one| &one.kept).flat_map(|one| &one.states).map(|id| state(*id))
        {
            let all = kept.entry(file).or_default();
            if !all.iter().any(|known| known == sha256) {
                all.push(sha256.to_string());
            }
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

        let mut found: HashMap<u32, Told> = HashMap::new();
        let readings = held.iter().map(|one| (&one.reading, false));
        let readings = readings.chain(held.iter().filter_map(|one| Some((one.kept.as_ref()?, true))));
        // Of a file in one state there is nothing to tell apart.
        let several: HashSet<u32> =
            states.of.iter().filter(|(_, all)| all.len() > 1).map(|(file, _)| *file).collect();
        for (reading, kept) in readings.clone() {
            let read = reading.states.iter().map(|id| state(*id)).filter(|(file, _)| several.contains(file));
            let read: HashMap<u32, u16> = read
                .map(|(file, sha256)| {
                    let at = states.of[&file].iter().position(|state| state == sha256);
                    (file, at.unwrap_or_default() as u16)
                })
                .collect();
            if read.is_empty() {
                continue;
            }
            for piece in &reading.pieces {
                if let Some(state) = read.get(&file_of[*piece as usize]) {
                    let told = Told { state: *state, kept };
                    found.entry(*piece).and_modify(|best| *best = told.min(*best)).or_insert(told);
                }
            }
        }
        if held.iter().any(|one| one.kept.is_some()) {
            let mut now = vec![false; file_of.len()];
            held.iter().flat_map(|one| &one.reading.pieces).for_each(|piece| now[*piece as usize] = true);
            for piece in held.iter().flat_map(|one| &one.kept).flat_map(|one| &one.pieces) {
                if !now[*piece as usize] {
                    found.entry(*piece).or_default().kept = true;
                }
            }
        }
        found.retain(|_, told| *told != Told::default());
        states.pieces = found;

        let files = states.pieces.keys().map(|piece| file_of[*piece as usize]);
        states.mixed = files.filter(|file| *file != NONE).collect();
        if !states.mixed.is_empty() {
            for (reading, _) in readings.filter(|(reading, kept)| reading.whole && !kept) {
                for piece in &reading.pieces {
                    if states.mixed.contains(&file_of[*piece as usize]) && !states.pieces.contains_key(piece)
                    {
                        states.whole.insert(*piece);
                    }
                }
            }
        }
        states
    }

    pub fn told(&self, piece: u32) -> Told {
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
    pub fn is_whole(&self, piece: u32) -> bool {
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
