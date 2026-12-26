//! Has units read by the program of their language, in a thread of its own that also keeps the store.

use super::files::Stale;
use super::graph::Graph;
use super::store::Store;
use super::{Shared, Unread};
use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

/// While many units are read, what is new comes into the answers this often.
const SHOWN: Duration = Duration::from_secs(30);

/// The file a compile database is in.
pub(super) const DATABASE: &str = "compile_commands.json";

pub(super) type Order = Vec<Stale>;

/// The program that reads C++, and the folder with the compile database it reads by.
pub struct Reader {
    pub program: PathBuf,
    pub database: PathBuf,
    /// For what it writes until it is taken into the store.
    pub folder: PathBuf,
    /// So many at once.
    pub at_once: usize,
}

/// One running program with the units it reads.
struct Running {
    child: Child,
    out: PathBuf,
    units: Vec<Stale>,
}

impl Reader {
    /// The sources in the tree that the compile database names.
    pub(super) fn units(&self, root: &Path) -> Result<Vec<String>> {
        let path = self.database.join(DATABASE);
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
        Ok(units)
    }

    pub(super) fn serve(&self, mut store: Store, shared: &Shared, orders: &Receiver<Order>) {
        let mut open: Vec<Stale> = Vec::new();
        let mut running: Vec<Running> = Vec::new();
        let mut count = 0;
        let mut read: Vec<Stale> = Vec::new();
        let mut shown = Instant::now();
        loop {
            if open.is_empty() && running.is_empty() {
                match orders.recv() {
                    Ok(order) => open.extend(order),
                    Err(_) => return,
                }
            }
            for order in orders.try_iter() {
                open.extend(order);
                open.sort_by_key(|unit| !unit.first);
            }
            let (gone, there) = std::mem::take(&mut open).into_iter().partition(Stale::is_gone);
            open = there;
            for unit in gone {
                match store.forget(&unit.unit) {
                    Ok(()) => read.push(unit),
                    Err(error) => failed(shared, &[unit], &error),
                }
            }
            while running.len() < self.at_once && !open.is_empty() {
                // Those an answer waits for go alone; a program for each of the others would start more than it reads.
                let many = if open[0].first { 1 } else { open.len().div_ceil(self.at_once).min(8) };
                let units: Vec<Stale> = open.drain(..many).collect();
                count += 1;
                match self.start(&shared.root, count, units.clone()) {
                    Ok(one) => running.push(one),
                    Err(error) => failed(shared, &units, &error),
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
            if done.is_empty() && !running.is_empty() {
                // The programs cannot be waited for together.
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            for mut one in done {
                match one.take(&mut store) {
                    Ok(()) => read.extend(one.units),
                    Err(error) => failed(shared, &one.units, &error),
                }
            }
            // The graph is made anew when an answer waits for it, when nothing is left, and now and then between.
            let last = open.is_empty() && running.is_empty();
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
                        unread.failed.retain(|(name, _)| *name != unit.unit);
                    }
                    shared.read.notify_all();
                }
                Err(error) => failed(shared, &read, &error),
            }
        }
    }

    fn start(&self, root: &Path, count: usize, units: Vec<Stale>) -> Result<Running> {
        let own = std::process::id();
        let list = self.folder.join(format!("{own}.{count}.list"));
        let out = self.folder.join(format!("{own}.{count}.tsv"));
        let names: String = units.iter().map(|unit| unit.unit.clone() + "\n").collect();
        std::fs::write(&list, names)?;
        let mut root = root.to_string_lossy().replace('\\', "/");
        if !root.ends_with('/') {
            root.push('/');
        }
        let mut command = Command::new(&self.program);
        command.arg(&self.database).arg(root).arg(&out).arg("these").arg(&list);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(File::create(out.with_extension("err"))?);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no window
        let child = command.spawn().with_context(|| format!("starting {}", self.program.display()))?;
        Ok(Running { child, out, units })
    }
}

impl Running {
    fn take(&mut self, store: &mut Store) -> Result<()> {
        let ended = self.child.wait()?;
        if !ended.success() {
            let said = std::fs::read_to_string(self.out.with_extension("err")).unwrap_or_default();
            bail!("the reader ended with {ended} and said: {}", said.trim());
        }
        let taken = store.take(BufReader::with_capacity(1 << 20, File::open(&self.out)?))?;
        if taken != self.units.len() {
            bail!("the reader told of {taken} units and not of {}", self.units.len());
        }
        std::fs::remove_file(&self.out)?;
        std::fs::remove_file(self.out.with_extension("list"))?;
        std::fs::remove_file(self.out.with_extension("err"))?;
        Ok(())
    }
}

fn lock(shared: &Shared) -> MutexGuard<'_, Unread> {
    shared.unread.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// They stay unread until their files change again; the answers name them.
fn failed(shared: &Shared, units: &[Stale], error: &anyhow::Error) {
    let names: Vec<&str> = units.iter().map(|unit| unit.unit.as_str()).collect();
    tracing::error!("not read: {}: {error:#}", names.join(", "));
    let mut unread = lock(shared);
    for unit in units {
        unread.waiting.remove(&unit.unit);
        unread.failed.push((unit.unit.clone(), unit.state.clone()));
    }
    shared.read.notify_all();
}
