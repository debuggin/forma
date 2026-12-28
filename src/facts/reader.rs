//! Has units read by the programs of their languages, in a thread of its own that also keeps the store.

use super::files::Stale;
use super::graph::Graph;
use super::language::{Language, Reader};
use super::places::{self, Claim, Ours, Place, Places, Reading};
use super::store::Store;
use super::{Failed, Shared, Unread};
use anyhow::{Context, Result, anyhow};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

/// While many units are read, what is new comes into the answers this often.
const SHOWN: Duration = Duration::from_secs(30);

pub(super) type Order = Vec<Stale>;

/// The readers of the languages of one tree.
pub struct Readers {
    pub all: Vec<Reader>,
    /// The one that reads names, with the file that says what the project's interfaces are called, and the folder of a
    /// tree whose last reading is a good beginning for this one.
    pub names: Option<(Reader, String)>,
    pub before: Option<PathBuf>,
    /// For what they write until it is taken into the store.
    pub folder: PathBuf,
    /// The tree whose build made the files that are not in git.
    pub built: PathBuf,
    pub places: Places,
}

/// One running program with the units it reads.
struct Running {
    language: Language,
    child: Child,
    out: PathBuf,
    units: Vec<Open>,
    /// It gives way to the work of others, for nobody waits for it.
    is_low: bool,
    _place: Place,
}

/// A unit this tree is reading, for itself or also for others.
struct Open {
    unit: Stale,
    _ours: Option<Ours>,
}

/// Sources that include a common header can share the reader's file cache and dictionary of
/// pieces. The spelling only decides who runs together. Clang resolves every include in its
/// own command and reports the actual file and state, even when the spelling is the same.
fn cpp_batches(root: &Path, open: &[Stale]) -> HashMap<String, usize> {
    let mut headers = HashMap::new();
    let mut batch = HashMap::new();
    let mut parent: Vec<_> = (0..open.len()).collect();
    let group = |mut i: usize, parent: &[usize]| {
        while parent[i] != i {
            i = parent[i];
        }
        i
    };
    for (i, unit) in open.iter().enumerate().filter(|(_, one)| one.language == Language::Cpp) {
        batch.insert(unit.unit.clone(), i);
        let Ok(source) = std::fs::read_to_string(root.join(&unit.unit)) else { continue };
        for line in source.lines() {
            let Some(name) = line.trim_start().strip_prefix("#include") else { continue };
            let name = name.trim_start();
            let end = match name.as_bytes().first() {
                Some(b'"') => '"',
                Some(b'<') => '>',
                _ => continue,
            };
            if let Some((name, _)) = name[1..].split_once(end) {
                let other = *headers.entry(name.to_string()).or_insert(i);
                let (a, b) = (group(i, &parent), group(other, &parent));
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    for i in batch.values_mut() {
        *i = group(*i, &parent);
    }
    batch
}

impl Readers {
    pub(super) fn serve(&self, mut store: Store, shared: &Shared, orders: &Receiver<Order>) {
        let mut open = Order::new();
        let mut batches = HashMap::new();
        let turn = self.places.turn();
        let mut running: Vec<Running> = Vec::new();
        // What another tree reads in the same content.
        let mut elsewhere: Vec<(Stale, Arc<Reading>)> = Vec::new();
        let mut count = 0;
        let mut read: Vec<Stale> = Vec::new();
        let mut shown = Instant::now();
        loop {
            let mut new = Order::new();
            if open.is_empty() && running.is_empty() && elsewhere.is_empty() {
                // The graph has what answers need. Give back the store's page cache between readings.
                let _ = store.conn.execute_batch("PRAGMA shrink_memory");
                match orders.recv() {
                    Ok(order) => new.extend(order),
                    Err(_) => return,
                }
            }
            new.extend(orders.try_iter().flatten());
            let before = read.len();
            // What another tree has read stands in the store now, unless it could not be read.
            let mut at = 0;
            while at < elsewhere.len() {
                if elsewhere[at].1.has_ended() {
                    new.push(elsewhere.swap_remove(at).0);
                } else {
                    at += 1;
                }
            }
            let (gone, new): (Order, Order) = new.into_iter().partition(|unit| unit.is_gone);
            for unit in gone {
                match store.forget(&unit.unit) {
                    Ok(()) => read.push(unit),
                    Err(error) => failed(shared, &[&unit], &error),
                }
            }
            let known = self.known(&mut store, shared, new.iter());
            let mut added = false;
            for (unit, is_known) in new.into_iter().zip(known) {
                added |= !is_known && unit.language == Language::Cpp;
                if is_known { &mut read } else { &mut open }.push(unit);
            }
            if added {
                batches = cpp_batches(&shared.root, &open);
            }
            open.sort_by_key(|unit| !unit.first);
            let wait = |open: &Order| turn.wait(open.len(), lock(shared).is_asked);
            wait(&open);
            while let Some(place) = open.first().and_then(|unit| self.places.take_in(&turn, unit.first)) {
                let (language, most) = (open[0].language, open[0].language.together(open[0].first));
                let batch = batches.get(&open[0].unit);
                let mut units = Vec::new();
                let mut at = 0;
                while at < open.len() && units.len() < most {
                    if open[at].language != language || batches.get(&open[at].unit) != batch {
                        at += 1;
                        continue;
                    }
                    // Only now, so that no tree waits for one whose turn comes later.
                    let unit = open.remove(at);
                    match self.places.claim(&unit) {
                        Some(Claim::Others(reading)) => elsewhere.push((unit, reading)),
                        Some(Claim::Ours(ours)) => units.push(Open { unit, _ours: Some(ours) }),
                        None => units.push(Open { unit, _ours: None }),
                    }
                }
                wait(&open);
                // Another tree may have read them since they came.
                let known = self.known(&mut store, shared, units.iter().map(|one| &one.unit));
                let mut known = known.into_iter();
                let is_known = |_: &mut Open| known.next().unwrap_or_default();
                read.extend(units.extract_if(.., is_known).map(|one| one.unit));
                if units.is_empty() {
                    continue;
                }
                turn.has_begun(units.len());
                count += 1;
                let is_asked = lock(shared).is_asked;
                match self.start(shared, count, &units, is_asked) {
                    Ok((child, out)) => {
                        let is_low = !is_asked;
                        running.push(Running { language, child, out, units, is_low, _place: place });
                    }
                    Err(error) => give_up(shared, &units, &error),
                }
            }
            if running.iter().any(|one| one.is_low) && lock(shared).is_asked {
                for one in running.iter_mut().filter(|one| one.is_low) {
                    places::raise(&one.child);
                    one.is_low = false;
                }
            }
            let mut done = Vec::new();
            let mut at = 0;
            while at < running.len() {
                match running[at].child.try_wait() {
                    Ok(None) => at += 1,
                    _ => done.push(running.swap_remove(at)),
                }
            }
            let waiting = done.is_empty() && read.len() == before;
            for mut one in done {
                match one.take(&mut store) {
                    Ok(unread) => {
                        for (unit, why) in unread {
                            match why {
                                Some(why) => give_up(shared, &[unit], &why),
                                None => open.push(unit.unit),
                            }
                        }
                        read.extend(one.units.into_iter().map(|one| one.unit));
                    }
                    Err(error) => give_up(shared, &one.units, &error),
                }
            }
            // The graph is made anew when somebody has asked for one of them, when nothing is left, and now and then between.
            let last = open.is_empty() && running.is_empty() && elsewhere.is_empty();
            let wanted = lock(shared).is_asked && read.iter().any(|unit| unit.first);
            if read.is_empty() || !last && !wanted && shown.elapsed() < SHOWN {
                if !last && waiting {
                    // Programs, places and what others read cannot be waited for together.
                    std::thread::sleep(Duration::from_millis(10));
                }
                continue;
            }
            shown = Instant::now();
            let read = std::mem::take(&mut read);
            match Graph::load(&store, &shared.root, &self.built) {
                Ok(graph) => {
                    *shared.graph.write().unwrap_or_else(|broken| broken.into_inner()) = Arc::new(graph);
                    let mut unread = lock(shared);
                    for unit in read {
                        unread.is_done(&unit.unit);
                        unread.failed.retain(|one| one.unit != unit.unit);
                    }
                    shared.read.notify_all();
                }
                Err(error) => failed(shared, &read.iter().collect::<Vec<_>>(), &error),
            }
        }
    }

    /// Takes what the store knows of these units as they are now, and says of each whether there was any.
    fn known<'a>(
        &self,
        store: &mut Store,
        shared: &Shared,
        units: impl Iterator<Item = &'a Stale>,
    ) -> Vec<bool> {
        let asked: Vec<(&str, &str)> = units.map(|unit| (unit.unit.as_str(), unit.reader.as_str())).collect();
        if asked.is_empty() {
            return Vec::new();
        }
        let mut files = shared.files.lock().unwrap_or_else(|broken| broken.into_inner());
        let known = store.take_known(&asked, |file| files.state_now(&shared.root, &self.built, file));
        known.unwrap_or_else(|error| {
            tracing::error!("what is known was not found: {error:#}");
            vec![false; asked.len()]
        })
    }

    fn start(
        &self,
        shared: &Shared,
        count: usize,
        units: &[Open],
        is_asked: bool,
    ) -> Result<(Child, PathBuf)> {
        let own = std::process::id();
        let list = self.folder.join(format!("{own}.{count}.list"));
        let out = self.folder.join(format!("{own}.{count}.tsv"));
        let names: String = units.iter().map(|one| one.unit.unit.clone() + "\n").collect();
        std::fs::write(&list, names)?;
        let language = units[0].unit.language;
        let readers = shared.readers();
        let reader = readers.iter().find(|(reader, _)| reader.language == language);
        let (reader, _) = reader.with_context(|| format!("no reader for {}", language.name()))?;
        let mut command = reader.command(&shared.root, &self.built, &list, &out);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(File::create(out.with_extension("err"))?);
        let child = places::start(&mut command, is_asked)
            .with_context(|| format!("starting {}", reader.program.display()))?;
        Ok((child, out))
    }
}

impl Running {
    /// Keeps what was read, and returns the units that were not, each with the reason. One without a reason is to be read
    /// again: the program went down before it came to it.
    fn take(&mut self, store: &mut Store) -> Result<Vec<(Open, Option<anyhow::Error>)>> {
        let ended = self.child.wait()?;
        let said = std::fs::read_to_string(self.out.with_extension("err")).unwrap_or_default();
        // A reader may have finished some units before it failed. Record each one at its final line, as
        // the store takes it, without keeping the whole output or looking through it twice.
        let mut told = HashSet::new();
        match File::open(&self.out) {
            Ok(file) => {
                let by: HashMap<&str, &str> =
                    self.units.iter().map(|one| (one.unit.unit.as_str(), one.unit.reader.as_str())).collect();
                let reader = |unit: &str| {
                    told.insert(unit.to_string());
                    by.get(unit).copied().unwrap_or_default()
                };
                store.take_from(reader, BufReader::new(file))?;
            }
            Err(error) if ended.success() => return Err(error.into()),
            Err(_) => {}
        }
        let mut unread = Vec::new();
        for one in std::mem::take(&mut self.units) {
            if told.contains(one.unit.unit.as_str()) {
                self.units.push(one);
                continue;
            }
            // The one it went down with is the first of which it has told nothing.
            if self.language == Language::Cpp && !ended.success() && !unread.is_empty() {
                unread.push((one, None));
                continue;
            }
            let start = format!("{}: ", one.unit.unit);
            let own = said.lines().filter_map(|line| line.strip_prefix(&start)).next_back();
            let why = match own.unwrap_or(said.trim()) {
                _ if ended.success() => "nothing was told of it".to_string(),
                "" => format!("it ended with {ended}"),
                why => why.to_string(),
            };
            unread.push((one, Some(anyhow!("the reader of {} says: {why}", self.language.name()))));
        }
        if unread.is_empty() {
            std::fs::remove_file(&self.out)?;
            std::fs::remove_file(self.out.with_extension("list"))?;
            std::fs::remove_file(self.out.with_extension("err"))?;
        }
        Ok(unread)
    }
}

fn lock(shared: &Shared) -> MutexGuard<'_, Unread> {
    shared.unread.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Nothing came of a reading.
fn give_up(shared: &Shared, units: &[Open], error: &anyhow::Error) {
    failed(shared, &units.iter().map(|one| &one.unit).collect::<Vec<_>>(), error);
}

/// They stay unread until something of them changes; the answers name them with the reason.
fn failed(shared: &Shared, units: &[&Stale], error: &anyhow::Error) {
    let names: Vec<&str> = units.iter().map(|unit| unit.unit.as_str()).collect();
    tracing::error!("not read: {}: {error:#}", names.join(", "));
    let mut unread = lock(shared);
    for unit in units {
        unread.is_done(&unit.unit);
        unread.failed.retain(|one| one.unit != unit.unit);
        let why = format!("{error:#}").lines().next().unwrap_or_default().to_string();
        unread.failed.push(Failed { unit: unit.unit.clone(), state: unit.state.clone(), why });
    }
    shared.read.notify_all();
}
