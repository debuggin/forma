//! Has units read by the programs of their languages, in a thread of its own that also keeps the store.

use super::files::Stale;
use super::graph::Graph;
use super::language::{Language, Reader};
use super::places::{Claim, Ours, Place, Places, Reading, tie};
use super::store::Store;
use super::{Failed, Shared, Unread};
use anyhow::{Context, Result, anyhow};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

/// While many units are read, what is new comes into the answers this often.
const SHOWN: Duration = Duration::from_secs(30);

/// The file a compile database is in.
pub(super) const DATABASE: &str = "compile_commands.json";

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
    _place: Place,
}

/// A unit this tree reads, for itself or also for others.
struct Open {
    unit: Stale,
    ours: Option<Ours>,
}

impl Open {
    fn is_urgent(&self) -> bool {
        self.unit.first || self.ours.as_ref().is_some_and(Ours::is_urgent)
    }
}

impl Reader {
    /// The units its compile database names. None when it has no database.
    pub(super) fn listed(&self, root: &Path) -> Result<Option<Vec<String>>> {
        let Some(database) = &self.database else { return Ok(None) };
        let path = database.join(DATABASE);
        let text = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let commands: Vec<serde_json::Value> = serde_json::from_slice(&text)?;
        let root = root.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string() + "/";
        let files = commands.iter().filter_map(|command| command["file"].as_str());
        let mut units: Vec<String> = files
            .map(|file| file.replace('\\', "/"))
            .filter(|file| file.get(..root.len()).is_some_and(|start| start.eq_ignore_ascii_case(&root)))
            .map(|file| file[root.len()..].to_string())
            .collect();
        units.sort();
        units.dedup();
        Ok(Some(units))
    }
}

impl Readers {
    pub(super) fn serve(&self, mut store: Store, shared: &Shared, orders: &Receiver<Order>) {
        let mut open: Vec<Open> = Vec::new();
        let mut running: Vec<Running> = Vec::new();
        // What another tree reads in the same content.
        let mut elsewhere: Vec<(Stale, Arc<Reading>)> = Vec::new();
        let mut count = 0;
        let mut read: Vec<Stale> = Vec::new();
        let mut shown = Instant::now();
        loop {
            let mut new = Order::new();
            if open.is_empty() && running.is_empty() && elsewhere.is_empty() {
                match orders.recv() {
                    Ok(order) => new.extend(order),
                    Err(_) => return,
                }
            }
            new.extend(orders.try_iter().flatten());
            for unit in new {
                if unit.is_gone {
                    match store.forget(&unit.unit) {
                        Ok(()) => read.push(unit),
                        Err(error) => failed(shared, &[&unit], &error),
                    }
                    continue;
                }
                match self.places.claim(&unit) {
                    Some(Claim::Others(reading)) => elsewhere.push((unit, reading)),
                    Some(Claim::Ours(ours)) => open.push(Open { unit, ours: Some(ours) }),
                    None => open.push(Open { unit, ours: None }),
                }
            }
            open.sort_by_key(|one| !one.is_urgent());
            while let Some(place) = open.first().and_then(|one| self.places.take(one.is_urgent())) {
                let (language, is_urgent) = (open[0].unit.language, open[0].is_urgent());
                let mut units = Vec::new();
                let mut at = 0;
                while at < open.len() {
                    let is_with = units.is_empty() || language.reads_many(is_urgent);
                    if is_with && open[at].unit.language == language {
                        units.push(open.remove(at));
                    } else {
                        at += 1;
                    }
                }
                count += 1;
                match self.start(&shared.root, count, &units) {
                    Ok((child, out)) => running.push(Running { language, child, out, units, _place: place }),
                    Err(error) => give_up(shared, &units, &error),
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
            let before = read.len();
            elsewhere.retain(|(unit, reading)| {
                let taken = match reading.told() {
                    None => return true,
                    Some(Ok(lines)) => store.take_from(&unit.reader, lines.as_slice()).map(|_| ()),
                    Some(Err(why)) => Err(anyhow!("{why}")),
                };
                match taken {
                    Ok(()) => read.push(unit.clone()),
                    Err(error) => failed(shared, &[unit], &error),
                }
                false
            });
            let is_working = !(running.is_empty() && open.is_empty() && elsewhere.is_empty());
            if done.is_empty() && read.len() == before && is_working {
                // Programs, places and what others read cannot be waited for together.
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            for mut one in done {
                match one.take(&mut store) {
                    Ok(unread) => {
                        for (unit, why) in unread {
                            give_up(shared, &[unit], &why);
                        }
                        read.extend(one.units.into_iter().map(|one| one.unit));
                    }
                    Err(error) => give_up(shared, &one.units, &error),
                }
            }
            // The graph is made anew when an answer waits for it, when nothing is left, and now and then between.
            let last = open.is_empty() && running.is_empty() && elsewhere.is_empty();
            if read.is_empty() || !last && !read.iter().any(|unit| unit.first) && shown.elapsed() < SHOWN {
                continue;
            }
            shown = Instant::now();
            let read = std::mem::take(&mut read);
            match Graph::load(&store, &shared.root) {
                Ok(graph) => {
                    *shared.graph.write().unwrap_or_else(|broken| broken.into_inner()) = Arc::new(graph);
                    let mut unread = lock(shared);
                    for unit in read {
                        unread.waiting.remove(&unit.unit);
                        unread.failed.retain(|one| one.unit != unit.unit);
                    }
                    shared.read.notify_all();
                }
                Err(error) => failed(shared, &read.iter().collect::<Vec<_>>(), &error),
            }
        }
    }

    fn start(&self, root: &Path, count: usize, units: &[Open]) -> Result<(Child, PathBuf)> {
        let own = std::process::id();
        let list = self.folder.join(format!("{own}.{count}.list"));
        let out = self.folder.join(format!("{own}.{count}.tsv"));
        let names: String = units.iter().map(|one| one.unit.unit.clone() + "\n").collect();
        std::fs::write(&list, names)?;
        let language = units[0].unit.language;
        let reader = self.all.iter().find(|reader| reader.language == language);
        let reader = reader.with_context(|| format!("no reader for {}", language.name()))?;
        let mut command = reader.command(root, &self.built, &list, &out);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(File::create(out.with_extension("err"))?);
        tie(&mut command);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no window
        let child = command.spawn().with_context(|| format!("starting {}", reader.program.display()))?;
        Ok((child, out))
    }
}

impl Running {
    /// Keeps what was read, and returns the units that could not be, each with the reason.
    fn take(&mut self, store: &mut Store) -> Result<Vec<(Open, anyhow::Error)>> {
        let ended = self.child.wait()?;
        let said = std::fs::read_to_string(self.out.with_extension("err")).unwrap_or_default();
        let lines = match std::fs::read(&self.out) {
            // It may have handed over the units it could read before it said that it failed.
            Err(error) if ended.success() => return Err(error.into()),
            read => read.unwrap_or_default(),
        };
        let mut each = by_unit(&lines);
        let mut unread = Vec::new();
        for one in std::mem::take(&mut self.units) {
            if each.contains_key(one.unit.unit.as_str()) {
                self.units.push(one);
                continue;
            }
            let start = format!("{}: ", one.unit.unit);
            let own = said.lines().filter_map(|line| line.strip_prefix(&start)).next_back();
            let why = match own.unwrap_or(said.trim()) {
                _ if ended.success() => "nothing was told of it".to_string(),
                "" => format!("it ended with {ended}"),
                why => why.to_string(),
            };
            unread.push((one, anyhow!("the reader of {} says: {why}", self.language.name())));
        }
        if let Some(one) = self.units.first()
            && let Err(error) = store.take_from(&one.unit.reader, lines.as_slice())
        {
            self.units.extend(unread.into_iter().map(|(one, _)| one));
            return Err(error);
        }
        for (one, ours) in self.units.iter().filter_map(|one| Some((one, one.ours.as_ref()?))) {
            ours.tell(|| {
                each.remove(one.unit.unit.as_str())
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| "nothing was told of it".into())
            });
        }
        if unread.is_empty() {
            std::fs::remove_file(&self.out)?;
            std::fs::remove_file(self.out.with_extension("list"))?;
            std::fs::remove_file(self.out.with_extension("err"))?;
        }
        Ok(unread)
    }
}

/// What a reader wrote, for each unit: its last line names it.
fn by_unit(lines: &[u8]) -> HashMap<&str, &[u8]> {
    let (mut found, mut from, mut at) = (HashMap::new(), 0, 0);
    for line in lines.split_inclusive(|byte| *byte == b'\n') {
        at += line.len();
        if let Some(unit) =
            line.strip_prefix(b"Z\t").and_then(|rest| rest.split(|byte| *byte == b'\t').next())
        {
            found.insert(std::str::from_utf8(unit).unwrap_or_default(), &lines[from..at]);
            from = at;
        }
    }
    found
}

fn lock(shared: &Shared) -> MutexGuard<'_, Unread> {
    shared.unread.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Nothing came of a reading, for this tree and for all that wait for it.
fn give_up(shared: &Shared, units: &[Open], error: &anyhow::Error) {
    for ours in units.iter().filter_map(|one| one.ours.as_ref()) {
        ours.tell(|| Err(format!("{error:#}")));
    }
    failed(shared, &units.iter().map(|one| &one.unit).collect::<Vec<_>>(), error);
}

/// They stay unread until something of them changes; the answers name them with the reason.
fn failed(shared: &Shared, units: &[&Stale], error: &anyhow::Error) {
    let names: Vec<&str> = units.iter().map(|unit| unit.unit.as_str()).collect();
    tracing::error!("not read: {}: {error:#}", names.join(", "));
    let mut unread = lock(shared);
    for unit in units {
        unread.waiting.remove(&unit.unit);
        unread.failed.retain(|one| one.unit != unit.unit);
        let why = format!("{error:#}").lines().next().unwrap_or_default().to_string();
        unread.failed.push(Failed { unit: unit.unit.clone(), state: unit.state.clone(), why });
    }
    shared.read.notify_all();
}
