//! Has units read by the programs of their languages, in a thread of its own that also keeps the store.

use super::files::Stale;
use super::graph::Graph;
use super::language::{Language, Reader};
use super::made::Made;
use super::places::{self, Claim, Ours, Place, Places, Reading};
use super::store::Store;
use super::{Facts, Failed, Shared, Unread};
use anyhow::{Context, Result, anyhow};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

/// While many units are read, what is new comes into the answers this often.
const SHOWN: Duration = Duration::from_secs(30);

type Units = Vec<Stale>;

/// The units to read, and the facts they are read for: these stay until all is read.
pub(super) type Order = (Units, Option<Arc<Facts>>);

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
    taken: u64,
    units: Vec<Open>,
    yielded: bool,
    estimate: usize,
    /// It gives way to the work of others, for nobody waits for it.
    is_low: bool,
    _place: Place,
}

/// A unit this tree is reading, for itself or also for others.
struct Open {
    unit: Stale,
    _ours: Option<Ours>,
}

/// A spelling is only a hint for scheduling. Clang resolves the real includes in each unit's own command.
fn includes(file: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    text.lines()
        .filter_map(|line| {
            let name = line.trim_start().strip_prefix("#include")?.trim_start();
            let end = match name.as_bytes().first()? {
                b'"' => '"',
                b'<' => '>',
                _ => return None,
            };
            Some(name[1..].split_once(end)?.0.to_owned())
        })
        .collect()
}

/// The sources that one program reads after each other, and how many distinct includes the broadest of them reaches, also
/// through headers of the project. The reader compiles the headers of the library that all of them include only once, so
/// those stand together that have the most of these in common. Where there are none, they at least begin with the same
/// header of the project, which is then asked of the disk once.
fn cpp_batches(shared: &Shared, open: &[Stale]) -> HashMap<String, (usize, usize)> {
    let sources: Vec<_> = open.iter().filter(|one| one.language == Language::Cpp).collect();
    if sources.len() < 2 {
        return HashMap::new();
    }
    let mut headers: HashMap<String, Vec<String>> = HashMap::new();
    for file in shared.seen().names() {
        if Language::of(Path::new(file)) == Some(Language::Cpp) {
            headers.entry(file.rsplit('/').next().unwrap_or(file).to_string()).or_default().push(file.into());
        }
    }
    let mut known = HashMap::new();
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut sizes = Vec::new();
    for unit in sources {
        let mut seen = HashSet::new();
        let mut outside = Names::default();
        let mut next = includes(&shared.root.join(&unit.unit));
        let mut number = |name: &str| {
            let next = numbers.len();
            *numbers.entry(name.to_string()).or_insert(next)
        };
        let mut direct = Names::default();
        next.iter().for_each(|name| direct.insert(number(name)));
        while let Some(name) = next.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let leaf = name.rsplit('/').next().unwrap_or(&name);
            let mut is_ours = false;
            for file in headers.get(leaf).into_iter().flatten().filter(|f| f.ends_with(&name)) {
                is_ours = true;
                let more = known.entry(file).or_insert_with(|| includes(&shared.root.join(file)));
                next.extend(more.iter().cloned());
            }
            if !is_ours {
                outside.insert(number(&name));
            }
        }
        sizes.push(Source { size: seen.len(), name: unit.unit.clone(), outside, direct });
    }
    together(sizes)
}

/// A source by what it includes.
#[derive(Clone)]
struct Source {
    size: usize,
    name: String,
    /// From outside the project, also through its headers.
    outside: Names,
    direct: Names,
}

/// Some of the names that all sources include, each a bit.
#[derive(Clone, Default)]
struct Names(Vec<u64>);

impl Names {
    fn insert(&mut self, number: usize) {
        self.0.resize(self.0.len().max(number / 64 + 1), 0);
        self.0[number / 64] |= 1 << (number % 64);
    }

    fn len(&self) -> usize {
        self.0.iter().map(|bits| bits.count_ones() as usize).sum()
    }

    fn both(&self, other: &Self) -> Self {
        Self(self.0.iter().zip(&other.0).map(|(one, other)| one & other).collect())
    }
}

/// Puts each source into a batch of this number and size.
fn together(mut sources: Vec<Source>) -> HashMap<String, (usize, usize)> {
    // After sixteen sources the cache has earned its keep. Give the queue another
    // chance to pair the next sources with what is still running.
    const TOGETHER: usize = 16;
    sources.sort_by(|one, other| (other.size, &one.name).cmp(&(one.size, &other.name)));
    let mut batches = HashMap::new();
    let mut group = 0;
    while !sources.is_empty() {
        let Source { size, name, outside: mut common, direct } = sources.remove(0);
        batches.insert(name, (group, size));
        for _ in 1..TOGETHER {
            // What both have counts for it, and what only one of them has against it.
            let near = |other: &Source| {
                let both = common.both(&other.outside).len();
                let fits = if common.len() == 0 {
                    direct.both(&other.direct).len() > 0
                } else {
                    both * 4 >= common.len() * 3
                };
                fits.then(|| (both * 3).cast_signed() - other.outside.len().cast_signed())
            };
            let nearest = sources.iter().enumerate().filter_map(|(at, one)| Some((near(one)?, at)));
            // Of those that are equally near the broadest, which stands first.
            let nearest = nearest.max_by_key(|(near, at)| (*near, std::cmp::Reverse(*at)));
            let Some((_, at)) = nearest else { break };
            let other = sources.remove(at);
            common = common.both(&other.outside);
            batches.insert(other.name, (group, size));
        }
        group += 1;
    }
    batches
}

impl Readers {
    pub(super) fn serve(&self, mut store: Store, shared: &Shared, orders: &Receiver<Order>) {
        let mut open = Units::new();
        let mut facts = None;
        let mut batches = HashMap::new();
        let turn = self.places.turn();
        let mut running: Vec<Running> = Vec::new();
        // What another tree reads in the same content.
        let mut elsewhere: Vec<(Stale, Arc<Reading>)> = Vec::new();
        let mut read: Vec<Stale> = Vec::new();
        let mut shown = Instant::now();
        let mut checked = shown;
        if let Err(error) = store.settle() {
            tracing::error!("{} has not its own place in the store: {error:#}", shared.root.display());
        }
        loop {
            let mut new = Units::new();
            if open.is_empty() && running.is_empty() && elsewhere.is_empty() {
                batches = HashMap::new();
                // The graph has what answers need. Give back the store's page cache between readings.
                let _ = store.conn.execute_batch("PRAGMA shrink_memory");
                // If nobody else has them, the orders end with this.
                drop(facts.take());
                match orders.recv() {
                    Ok((units, of)) => (new, facts) = (units, of),
                    Err(_) => return,
                }
            }
            new.extend(orders.try_iter().flat_map(|(units, _)| units));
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
            let (gone, new): (Units, Units) = new.into_iter().partition(|unit| unit.is_gone);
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
                batches = cpp_batches(shared, &open);
            }
            let is_asked = {
                let unread = lock(shared);
                let wanted = |unit: &Stale| unread.wanted.contains(&unit.unit);
                if unread.wanted.is_empty() {
                    open.sort_by_key(|unit| !unit.first);
                } else {
                    open.sort_by_key(|unit| (!wanted(unit), !unit.first));
                    for unit in open.iter_mut().take_while(|unit| wanted(unit)) {
                        unit.first = true;
                    }
                    for one in &mut running {
                        if one.language == Language::Cpp
                            && !one.yielded
                            && one.units.iter().skip(1).any(|u| wanted(&u.unit))
                        {
                            // Finish the current source. The rest return to the queue in take().
                            one.yielded = std::fs::remove_file(one.out.with_extension("list")).is_ok();
                        }
                    }
                }
                unread.is_asked
            };
            let wait = |open: &Units| turn.wait(open.len(), lock(shared).is_asked);
            wait(&open);
            while let Some((place, count)) =
                open.first().and_then(|unit| self.places.take_in(&turn, unit.first))
            {
                // On a large tree Clang took about 80 MiB to start, five per reachable
                // include up to 200, then two more per include. Count the compilers
                // that Cargo and Go run too, leaving room for small sources beside them.
                let estimate = |unit: &Stale| match unit.language {
                    Language::Cpp => batches.get(&unit.unit).map_or(0, |&(_, n)| 80 + n * 2 + n.min(200) * 3),
                    Language::CSharp => 500,
                    Language::Go => 2000,
                    Language::Rust => 2250,
                    _ => 0,
                };
                if !(open[0].first && is_asked || batches.is_empty()) {
                    let used: usize = running.iter().map(|one| one.estimate).sum();
                    let room = self.places.starting_room(running.len() + 1).saturating_sub(used);
                    let next = open
                        .iter()
                        .enumerate()
                        .filter(|(_, unit)| estimate(unit) <= room)
                        .min_by_key(|(_, unit)| (!unit.first, std::cmp::Reverse(estimate(unit))));
                    let next = next.or_else(|| (used == 0 && room > 0).then(|| (0, &open[0])));
                    let Some((i, _)) = next else { break };
                    open.swap(0, i);
                }
                let estimate = estimate(&open[0]);
                let language = open[0].language;
                let most = language.together(open[0].first && (is_asked || language != Language::Cpp));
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
                // Another tree may have read them since they came.
                let known = self.known(&mut store, shared, units.iter().map(|one| &one.unit));
                let mut known = known.into_iter();
                let is_known = |_: &mut Open| known.next().unwrap_or_default();
                read.extend(units.extract_if(.., is_known).map(|one| one.unit));
                if units.is_empty() {
                    wait(&open);
                    continue;
                }
                turn.has_begun(units.len());
                let is_asked = lock(shared).is_asked;
                match self.start(shared, count, &units, is_asked) {
                    Ok((child, out)) => {
                        let is_low = !is_asked;
                        running.push(Running {
                            language,
                            child,
                            out,
                            units,
                            yielded: false,
                            estimate,
                            taken: 0,
                            is_low,
                            _place: place,
                        });
                    }
                    Err(error) => give_up(shared, &units, &error),
                }
                // Keep our turn until the last reader has actually started.
                wait(&open);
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
            // A batch can outlast many changes in other trees. Let them take each finished reading.
            if checked.elapsed() >= Duration::from_millis(250) {
                checked = Instant::now();
                for one in &mut running {
                    if one.language == Language::Cpp && one.units.len() > 1 {
                        // A file may still be open for writing only. The last take reports any error.
                        let _ = one.collect(&mut store, &mut read, false);
                    }
                }
            }
            let waiting = done.is_empty() && read.len() == before;
            for mut one in done {
                match one.take(&mut store, &mut read) {
                    Ok(unread) => {
                        for (unit, why) in unread {
                            match why {
                                Some(why) => give_up(shared, &[unit], &why),
                                None => open.push(unit.unit),
                            }
                        }
                    }
                    Err(error) => give_up(shared, &one.units, &error),
                }
            }
            // The store is always current. Only build intermediate graphs when somebody uses them.
            let last = open.is_empty() && running.is_empty() && elsewhere.is_empty();
            let wanted = {
                let unread = lock(shared);
                unread.is_asked
                    && (shown.elapsed() >= SHOWN
                        || read.iter().any(|unit| unit.first || unread.wanted.contains(&unit.unit)))
            };
            if read.is_empty() || !last && !wanted {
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
        let (files, mut made) = (shared.seen(), Made::default());
        let state = |file: &str| files.state_now(&mut made, &shared.root, &self.built, file);
        let known = store.take_known(&asked, state);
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
    fn collect(&mut self, store: &mut Store, read: &mut Units, ended: bool) -> Result<()> {
        let mut file = File::open(&self.out)?;
        let end = file.metadata()?.len();
        if end <= self.taken {
            return Ok(());
        }
        if !ended {
            // Clang flushes a T line after each unit. Never take half a piece or part of a line.
            let mut tail = [0; 4096];
            let len = end.min(tail.len() as u64) as usize;
            file.seek(SeekFrom::Start(end - len as u64))?;
            file.read_exact(&mut tail[..len])?;
            let Some(through) = tail[..len].strip_suffix(b"\n") else { return Ok(()) };
            let Some(last) = through.iter().rposition(|&c| c == b'\n') else { return Ok(()) };
            if !through[last + 1..].starts_with(b"T\t") {
                return Ok(());
            }
        }
        file.seek(SeekFrom::Start(self.taken))?;
        let by: HashMap<&str, &str> =
            self.units.iter().map(|one| (one.unit.unit.as_str(), one.unit.reader.as_str())).collect();
        let mut told = HashSet::new();
        let reader = |unit: &str| {
            told.insert(unit.to_string());
            by.get(unit).copied().unwrap_or_default()
        };
        store.take_from(reader, BufReader::new(file.take(end - self.taken)))?;
        self.taken = end;
        let done = self.units.extract_if(.., |one| told.contains(&one.unit.unit));
        read.extend(done.map(|one| one.unit));
        Ok(())
    }

    /// Keeps what was read, and returns the units that were not, each with the reason. One without a reason is to be read
    /// again: the program went down before it came to it.
    fn take(&mut self, store: &mut Store, read: &mut Units) -> Result<Vec<(Open, Option<anyhow::Error>)>> {
        let ended = self.child.wait()?;
        let list = self.out.with_extension("list");
        if ended.success() || self.out.exists() {
            self.collect(store, read, true)?;
        }
        let said = if self.units.is_empty() {
            String::new()
        } else {
            std::fs::read_to_string(self.out.with_extension("err")).unwrap_or_default()
        };
        let mut unread = Vec::new();
        for one in std::mem::take(&mut self.units) {
            // The one it went down with is the first of which it has told nothing.
            if self.yielded || self.language == Language::Cpp && !ended.success() && !unread.is_empty() {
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
        if unread.is_empty() || self.yielded {
            if !self.yielded {
                std::fs::remove_file(list)?;
            }
            std::fs::remove_file(&self.out)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_that_include_the_same_from_outside_stand_together() {
        let names = |numbers: &[usize]| {
            let mut names = Names::default();
            numbers.iter().for_each(|number| names.insert(*number));
            names
        };
        let source = |size, name: &str, outside: &[usize], direct: &[usize]| {
            let (outside, direct) = (names(outside), names(direct));
            Source { size, name: name.to_string(), outside, direct }
        };
        let mut sources = vec![
            source(90, "broad", &[1, 2, 3, 70], &[8]),
            source(80, "other", &[4, 5], &[8]),
            source(30, "less", &[1, 2, 3], &[9]),
            source(20, "like it", &[1, 2, 3, 70], &[]),
            source(10, "like other", &[4, 5], &[]),
            source(5, "only ours", &[], &[8, 9]),
            source(4, "the same of ours", &[], &[9]),
            source(3, "nothing", &[], &[]),
            source(2, "nothing either", &[], &[]),
        ];
        let batches = together(sources.clone());
        let of = |name: &str| batches[name];
        assert_eq!((of("broad"), of("like it"), of("less")), ((0, 90), (0, 90), (0, 90)));
        assert_eq!((of("other"), of("like other")), ((1, 80), (1, 80)));
        assert_eq!((of("only ours"), of("the same of ours")), ((2, 5), (2, 5)));
        assert_eq!((of("nothing"), of("nothing either")), ((3, 3), (4, 2)));
        sources.extend((0..40).map(|number| source(1, &format!("{number}"), &[9], &[])));
        let batches = together(sources);
        let first = batches["0"].0;
        assert_eq!(batches.values().filter(|(group, _)| *group == first).count(), 16);
    }
}
