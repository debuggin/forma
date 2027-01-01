//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer.

use crate::askers::Asker;
use crate::facts::{Facts, Known, Language, Moment, Projects, Written, by_name, working_tree, written};
use crate::find::Counted;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Set once at the start, when facts are kept.
pub static TREES: OnceLock<Projects> = OnceLock::new();

/// A session can take searches before it knows which readers are available.
pub static OPENING: AtomicBool = AtomicBool::new(false);

/// Only the installed server has the helper that sets up readers. It takes one tree at a time, with whoever has asked about
/// it and keeps it then.
pub static SETUP: OnceLock<Sender<(PathBuf, Asker)>> = OnceLock::new();

/// The trees a project could not be made for, each with the reason.
pub static NOT_SET_UP: Mutex<BTreeMap<PathBuf, String>> = Mutex::new(BTreeMap::new());

/// A session asks about the whole tree. A search asks about the languages of the hits.
pub fn discover(paths: &[PathBuf], hits: Option<&[Counted]>) {
    discover_if(paths, |path, known| {
        hits.is_none_or(|hits| {
            let mut here = hits.iter().filter(|hit| hit.path.starts_with(path));
            here.any(|hit| Language::of(&hit.path).is_some_and(|key| !known.contains(&key)))
        })
    });
}

/// A read names its input files even if a later filter drops all their lines.
pub fn discover_files(paths: &[PathBuf]) {
    discover_if(paths, |path, known| Language::of(path).is_some_and(|key| !known.contains(&key)));
}

fn discover_if(paths: &[PathBuf], needs: impl Fn(&Path, &BTreeSet<Language>) -> bool) {
    let Some(setup) = SETUP.get() else { return };
    for path in paths {
        let Some(root) = working_tree(path) else { continue };
        let known = TREES.get().and_then(|projects| projects.languages(&root));
        if known.is_none() && TREES.get().is_some_and(|projects| projects.excluded(&root)) {
            continue;
        }
        if known.as_ref().is_some_and(|known| !needs(path, known)) {
            continue;
        }
        let _ = setup.send((root, Asker::now()));
    }
}

/// Why a file's tree has no facts in this moment, and the root of that tree, when it is in one.
struct Without {
    failed: Option<String>,
    /// Somebody reads it, or will.
    is_coming: bool,
    root: Option<PathBuf>,
}

impl Without {
    /// Nothing for what the settings leave out.
    fn new(file: &Path, known: Known) -> Option<Self> {
        let projects = TREES.get();
        let root = projects.and_then(|projects| projects.root(file)).or_else(|| working_tree(file));
        let is_kept = !matches!(known, Known::NoTree);
        let failed = match known {
            Known::Loaded(_) => return None,
            Known::Failed(why) => Some(why),
            Known::Loading => None,
            Known::NoTree => {
                let projects = projects?;
                if root.as_ref().is_some_and(|root| projects.excluded(root)) {
                    return None;
                }
                let not_set_up = NOT_SET_UP.lock().unwrap_or_else(|broken| broken.into_inner());
                let why = root.as_ref().and_then(|root| not_set_up.get(root).cloned());
                why.or_else(|| (!projects.broken.is_empty()).then(|| projects.broken.join("; ")))
            }
        };
        let is_coming = Language::of(file).is_some() && root.is_some() && (is_kept || SETUP.get().is_some());
        Some(Self { failed, is_coming, root })
    }

    fn say(&self, what: &str) -> String {
        match &self.failed {
            Some(why) => format!("indexing {what} failed: {why}\n"),
            None if self.is_coming => format!("indexing {what} has not completed\n"),
            None => String::new(),
        }
    }
}

/// What there is on the tree of a file now. While a server opens its projects nothing is, and without any project nobody
/// asks.
fn known(file: &Path) -> Option<Known> {
    match TREES.get() {
        Some(projects) => Some(projects.known(file)),
        None => OPENING.load(Ordering::Relaxed).then_some(Known::Loading),
    }
}

/// All that is known in one moment of the functions and types an answer is about. Their names are looked up together.
#[derive(Default)]
pub struct Connections {
    asked: Vec<Written>,
    from: Vec<From>,
    /// Most often all are in one tree.
    trees: Vec<(Arc<Facts>, Moment)>,
}

/// Where what is said of one of them comes from.
enum From {
    /// The number of the tree, and that in its moment.
    Tree(usize, usize),
    /// With where its name stands.
    Without(Without, String),
    Nobody,
}

impl Connections {
    /// `since` is when the question began.
    pub fn new(asked: Vec<Written>, since: Instant) -> Self {
        let mut from = Vec::new();
        let mut trees: Vec<(Arc<Facts>, Vec<Written>)> = Vec::new();
        let mut unread: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
        for (at, one) in asked.iter().enumerate() {
            from.push(match known(&one.file) {
                Some(Known::Loaded(facts)) => {
                    let tree = trees.iter().position(|(known, _)| Arc::ptr_eq(known, &facts));
                    let tree = tree.unwrap_or_else(|| {
                        trees.push((facts, Vec::new()));
                        trees.len() - 1
                    });
                    trees[tree].1.push(one.clone());
                    From::Tree(tree, trees[tree].1.len() - 1)
                }
                Some(known) => match Without::new(&one.file, known) {
                    Some(without) => {
                        if let Some(root) = without.root.clone().filter(|_| !one.name.is_empty()) {
                            unread.entry(root).or_default().push(at);
                        }
                        From::Without(without, String::new())
                    }
                    None => From::Nobody,
                },
                None => From::Nobody,
            });
        }
        for (root, all) in unread {
            let these: Vec<Written> = all.iter().map(|at| asked[*at].clone()).collect();
            for (at, line) in all.into_iter().zip(by_name(&root, &these)) {
                if let From::Without(_, names) = &mut from[at] {
                    *names = line;
                }
            }
        }
        let moment = |(facts, asked): (Arc<Facts>, Vec<Written>)| {
            let moment = facts.moment(asked, since);
            (facts, moment)
        };
        Self { asked, from, trees: trees.into_iter().map(moment).collect() }
    }

    /// Of each of the functions who calls it, in short. Before that stands what of it is not indexed.
    pub fn callers(&self) -> (String, Vec<Option<String>>) {
        let short: Vec<_> = self.trees.iter().map(|(facts, moment)| facts.in_short(moment)).collect();
        let mut behind = String::new();
        let told = self.asked.iter().zip(&self.from).map(|(one, from)| match from {
            From::Tree(tree, at) => short[*tree].1[*at].clone(),
            From::Without(without, names) if one.is_function => {
                let said = without.say("callers");
                if !behind.contains(&said) {
                    behind += &said;
                }
                Some(names.clone()).filter(|names| !names.is_empty())
            }
            _ => None,
        });
        let told = told.collect();
        short.iter().for_each(|(late, _)| behind += late.as_deref().unwrap_or_default());
        (behind, told)
    }

    /// All that is known of what is written in these lines of a file, or nothing.
    pub fn calls(&self, file: &Path, first: usize, last: usize, since: Instant) -> Option<String> {
        let is_it = |one: &Written| one.first == first && one.last == last && one.file == file;
        let Some(at) = self.asked.iter().position(is_it) else { return calls(file, first, last, since) };
        match &self.from[at] {
            From::Tree(tree, at) => {
                let (facts, moment) = &self.trees[*tree];
                facts.in_full(moment, *at)
            }
            From::Without(without, names) => {
                Some(without.say("callers and callees") + names).filter(|told| !told.is_empty())
            }
            From::Nobody => None,
        }
    }
}

/// The same for these lines alone.
pub fn calls(file: &Path, first: usize, last: usize, since: Instant) -> Option<String> {
    Connections::new(vec![written(file, first, last)], since).calls(file, first, last, since)
}

/// Who uses what is made in these lines of a file and known by a name, as a table or a setting.
pub fn tied(file: &Path, lines: &[usize], since: Instant) -> Option<String> {
    let why = match known(file)? {
        Known::Loaded(facts) => return facts.answer_lines(file, lines, since),
        Known::NoTree => return None,
        Known::Loading => "indexing uses by name has not completed\n".to_string(),
        Known::Failed(why) => format!("indexing uses by name failed: {why}\n"),
    };
    file.to_str().is_some_and(forma_lines::has_names).then_some(why)
}

/// The trees that are being updated, each with whether somebody has wished for it since it began to look.
static UPDATING: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

/// Has read what has changed in the trees these paths are in, and returns at once. For each tree one update runs at a
/// time: a wish that comes meanwhile joins it. Where a question that began at `since` has looked at the files itself, there
/// is nothing to do. Whoever has asked keeps these trees; what the server wishes for itself nobody keeps.
pub fn update(paths: Vec<PathBuf>, since: Option<Instant>, asker: Option<Asker>) {
    let Some(projects) = TREES.get() else { return };
    let updating = || UPDATING.lock().unwrap_or_else(|broken| broken.into_inner());
    std::thread::spawn(move || {
        let roots: BTreeSet<PathBuf> = paths.iter().filter_map(|path| projects.root(path)).collect();
        for root in roots {
            if let Some(asker) = asker {
                projects.keep(&root, asker);
            }
            if let Some(since) = since
                && let Known::Loaded(facts) = asker.unwrap_or(Asker::UNSEEN).during(|| projects.known(&root))
                && facts.is_up_to_date(since)
            {
                continue;
            }
            {
                let mut updating = updating();
                if let Some(again) = updating.get_mut(&root) {
                    *again = true;
                    continue;
                }
                updating.insert(root.clone(), false);
            }
            std::thread::spawn(move || {
                loop {
                    match projects.of(&root) {
                        Ok(facts) => facts.iter().for_each(|facts| facts.update()),
                        Err(error) => tracing::error!("{} was not updated: {error:#}", root.display()),
                    }
                    let mut updating = updating();
                    match updating.get_mut(&root) {
                        Some(again) if *again => *again = false,
                        _ => {
                            updating.remove(&root);
                            return;
                        }
                    }
                }
            });
        }
    });
}

/// This one has ended and asks no more.
pub(crate) fn let_go(asker: Asker) {
    if let Some(projects) = TREES.get() {
        projects.let_go(asker);
    }
}

/// What is known of a tree cannot be read: nothing that was asked wrongly.
#[derive(Debug)]
pub struct Broken(String);

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Broken {}

/// What was changed in the tree this path is in since a commit, and is used where nothing was changed.
pub fn check(path: &Path, since: &str) -> Result<String> {
    let projects = TREES.get().context("no facts are kept here")?;
    let facts = match projects.known(path) {
        Known::Loaded(facts) => facts,
        Known::Loading => return Ok("indexing has not completed\n".into()),
        Known::Failed(why) => bail!(Broken(format!("indexing failed: {why}"))),
        Known::NoTree => {
            let broken: String = projects.broken.iter().map(|one| format!("; {one}")).collect();
            bail!("{} is in no tree that facts are kept of{broken}", path.display())
        }
    };
    if since.starts_with('-') {
        bail!("'{since}' is no commit");
    }
    let root = facts.root();
    // The paths go from the folder, which can stand in a repository, and are written so whatever the user has set.
    let words = ["-c", "core.quotepath=off", "diff", "-U0", "--no-color", "--no-ext-diff"];
    let form = ["--relative", "--src-prefix=a/", "--dst-prefix=b/", since, "--"];
    let told = git(root, &[&words[..], &form[..]].concat())?;
    if told.is_empty() && command(root, &["check-ignore", "-q", "."]).status()?.success() {
        bail!("{} is left out by git, which keeps nothing to compare it with", root.display());
    }
    let old = |files: &[&String]| contents(root, since, files).unwrap_or_default();
    Ok(facts.untouched(&String::from_utf8_lossy(&told), &old))
}

/// Files as they were at a commit; one that was not there is left out.
fn contents(root: &Path, since: &str, files: &[&String]) -> Result<HashMap<String, Vec<u8>>> {
    let mut git = command(root, &["cat-file", "--batch"]);
    let mut git = git.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let (mut to, from) = (git.stdin.take().context("git takes nothing")?, git.stdout.take());
    let mut from = BufReader::new(from.context("git gives nothing")?);
    let asked: String = files.iter().map(|file| format!("{since}:./{file}\n")).collect();
    // It answers while it is still being asked.
    let writer = std::thread::spawn(move || to.write_all(asked.as_bytes()));
    let mut found = HashMap::new();
    for file in files {
        let mut head = String::new();
        from.read_line(&mut head)?;
        let Some(size) =
            head.trim_end().strip_suffix("missing").map_or(head.trim_end().rsplit(' ').next(), |_| None)
        else {
            continue;
        };
        let mut bytes = vec![0; size.parse::<usize>().context("git said something else")? + 1];
        from.read_exact(&mut bytes)?;
        bytes.pop();
        found.insert(file.to_string(), bytes);
    }
    writer.join().ok().context("asking git")??;
    git.wait()?;
    Ok(found)
}

fn command(root: &Path, words: &[&str]) -> Command {
    let mut git = Command::new("git");
    git.arg("-C").arg(root).args(words).stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut git, 0x0800_0000); // no window
    git
}

pub(crate) fn git(root: &Path, words: &[&str]) -> Result<Vec<u8>> {
    let told = command(root, words).output().context("starting git")?;
    if !told.status.success() {
        let said = String::from_utf8_lossy(&told.stderr);
        // The rest is on how git is used.
        bail!("git: {}", said.trim().lines().next().unwrap_or_default());
    }
    Ok(told.stdout)
}
