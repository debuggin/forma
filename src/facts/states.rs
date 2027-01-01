//! From which state of its file a fact comes. While a changed file is read anew, its units tell of it as it was and as it
//! is, and of a unit that no longer compiles there is also its last whole reading. Facts of one state must not be taken
//! for those of another: their lines differ, and so can what is there.

use super::graph::NONE;
use super::store::{self, Held, Reading};
use super::texts::shared;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// Where a fact comes from; of two the smaller one is nearer to how things are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Told {
    /// The number of the file's state in `States`; 0 is the newest.
    pub state: u16,
    /// Only the last whole reading of units with errors tells it.
    pub kept: bool,
}

/// The states of a file with the units that read it so.
pub(super) type Reads = HashMap<u32, Vec<(Arc<str>, Vec<u32>)>>;

#[derive(Default)]
pub(super) struct States {
    /// The states in which a file was read, the one on the disk first.
    of: HashMap<u32, Vec<Arc<str>>>,
    /// The pieces that are not told of the newest state, or are only kept.
    pieces: HashMap<u32, Told>,
    /// The files with such pieces, and of their other pieces those that only units with errors tell.
    mixed: HashSet<u32>,
    broken: HashSet<u32>,
}

impl States {
    /// `state` gives the file of a state and its hash, `file_of` the file of a piece.
    pub fn load<'a>(
        held: &[Held],
        files: &[Arc<str>],
        reads: &Reads,
        state: impl Fn(u32) -> (u32, &'a Arc<str>),
        file_of: &[u32],
        roots: [&Path; 2],
    ) -> Self {
        let mut states = Self::default();
        let mut kept: HashMap<u32, Vec<Arc<str>>> = HashMap::new();
        for (file, sha256) in
            held.iter().flat_map(|one| &one.kept).flat_map(|one| &one.states).map(|id| state(*id))
        {
            let all = kept.entry(file).or_default();
            if !all.iter().any(|known| known == sha256) {
                all.push(sha256.clone());
            }
        }
        let found = reads.par_iter().map(|(file, read)| {
            let mut all: Vec<Arc<str>> = read.iter().map(|(state, _)| state.clone()).collect();
            for state in kept.get(file).into_iter().flatten() {
                if !all.contains(state) {
                    all.push(state.clone());
                }
            }
            if all.len() > 1 {
                let path = &*files[*file as usize];
                let on_disk = roots.iter().find_map(|root| std::fs::read(root.join(path)).ok());
                let on_disk = on_disk.map(store::state);
                all.sort_by_key(|state| Some(&**state) != on_disk.as_deref());
            }
            (*file, all)
        });
        states.of = found.collect();
        for (file, all) in kept {
            states.of.entry(file).or_insert(all);
        }

        // What is found of each piece. There are many, and most are of files in one state, where there is nothing to tell
        // apart.
        let mut found: Vec<Option<Told>> = vec![None; file_of.len()];
        let readings = held.iter().map(|one| (&one.reading, false));
        let readings = readings.chain(held.iter().filter_map(|one| Some((one.kept.as_ref()?, true))));
        let mut several = vec![false; files.len()];
        states
            .of
            .iter()
            .filter(|(_, all)| all.len() > 1)
            .for_each(|(file, _)| several[*file as usize] = true);
        for (reading, kept) in readings {
            let read = reading.states.iter().map(|id| state(*id)).filter(|(file, _)| several[*file as usize]);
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
                    let best = &mut found[*piece as usize];
                    *best = Some(best.map_or(told, |best| told.min(best)));
                }
            }
        }
        let told_by = |units: &mut dyn Iterator<Item = &Reading>| {
            let mut told = vec![false; file_of.len()];
            units.flat_map(|reading| &reading.pieces).for_each(|piece| told[*piece as usize] = true);
            told
        };
        let now = told_by(&mut held.iter().map(|one| &one.reading));
        for piece in held.iter().flat_map(|one| &one.kept).flat_map(|one| &one.pieces) {
            if !now[*piece as usize] {
                found[*piece as usize].get_or_insert_default().kept = true;
            }
        }
        let pieces = (0..).zip(found).filter_map(|(piece, told)| Some((piece, told?)));
        states.pieces = pieces.filter(|(_, told)| *told != Told::default()).collect();
        let mixed = states.pieces.keys().map(|piece| file_of[*piece as usize]);
        states.mixed = mixed.filter(|file| *file != NONE).collect();
        if !states.mixed.is_empty() && held.iter().any(|one| !one.reading.whole) {
            let whole = told_by(&mut held.iter().map(|one| &one.reading).filter(|reading| reading.whole));
            let is_broken = |piece: &u32| {
                let at = *piece as usize;
                now[at]
                    && !whole[at]
                    && states.mixed.contains(&file_of[at])
                    && !states.pieces.contains_key(piece)
            };
            states.broken = (0..file_of.len() as u32).filter(is_broken).collect();
        }
        states
    }

    pub fn told(&self, piece: u32) -> Told {
        self.pieces.get(&piece).copied().unwrap_or_default()
    }

    /// The number of a state that is only remembered. It is never that of the newest, unless it is the same.
    pub fn number(&mut self, file: u32, state: &str) -> u16 {
        let all = self.of.entry(file).or_insert_with(|| vec![shared("")]);
        let at = all.iter().position(|known| **known == *state).unwrap_or_else(|| {
            all.push(shared(state));
            all.len() - 1
        });
        at as u16
    }

    /// Whether a unit without errors tells this piece of the newest state. To be asked of the mixed files only.
    pub fn is_whole(&self, piece: u32) -> bool {
        !self.broken.contains(&piece) && !self.pieces.contains_key(&piece)
    }

    /// The state itself, by the SHA-256 of the file.
    pub fn state(&self, file: u32, told: Told) -> Option<&str> {
        self.of.get(&file)?.get(told.state as usize).map(|state| &**state)
    }
}
