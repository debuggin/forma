//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer.

use crate::facts::{Facts, Language, Projects, Written, working_tree};
use crate::find::Counted;
use anyhow::{Context, Result, anyhow, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Set once at the start, when facts are kept.
pub static TREES: OnceLock<Projects> = OnceLock::new();

/// A session can take searches before it knows which readers are available.
pub static OPENING: AtomicBool = AtomicBool::new(false);

/// Only the installed server has the helper that sets up readers. It takes one tree at a time.
pub static SETUP: OnceLock<Sender<PathBuf>> = OnceLock::new();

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
        let _ = setup.send(root);
    }
}

/// The facts on a tree are loaded when it is first asked about, which can take some seconds. A question waits this long
/// for it.
const LOADING: Duration = Duration::from_millis(500);

/// What there is in this moment on the tree a file is in. That it cannot be loaded is an error and none of these.
enum Known {
    Loaded(Arc<Facts>),
    Loading,
    /// The file is in no tree that facts are kept of.
    NoTree,
}

fn facts(projects: &'static Projects, file: &Path, since: Instant) -> Result<Known> {
    let Some(loaded) = projects.loaded(file) else { return Ok(Known::NoTree) };
    if let Some(facts) = loaded {
        return Ok(Known::Loaded(facts));
    }
    let (done, facts) = channel();
    let (asked, file) = (file, file.to_path_buf());
    std::thread::spawn(move || {
        // Nobody may wait any more.
        let _ = done.send(projects.of(&file));
    });
    let left = LOADING.saturating_sub(since.elapsed());
    match facts.recv_timeout(left) {
        Ok(facts) => Ok(facts?.map_or(Known::NoTree, Known::Loaded)),
        // What has failed is tried again with each question, and can take longer than one waits.
        Err(RecvTimeoutError::Timeout) => match projects.failed(asked) {
            Some(why) => Err(anyhow!(why)),
            None => Ok(Known::Loading),
        },
        Err(RecvTimeoutError::Disconnected) => bail!("loading what is known of this tree broke off"),
    }
}

/// The lines on the callers and callees of the function that stands in these lines of a file, or nothing when no
/// compiler has told of it. `since` is when the question began.
pub fn calls(file: &Path, first: usize, last: usize, since: Instant) -> Option<String> {
    let projects = TREES.get()?;
    match facts(projects, file, since) {
        Ok(Known::Loaded(facts)) => facts.answer(file, first, last, since),
        Ok(Known::Loading) => Some("indexing callers and callees has not completed\n".into()),
        Ok(Known::NoTree) if projects.broken.is_empty() => None,
        Ok(Known::NoTree) => {
            Some(format!("indexing callers and callees failed: {}\n", projects.broken.join("; ")))
        }
        Err(error) => Some(format!("indexing callers and callees failed: {error:#}\n")),
    }
}

/// Of each of these functions who calls it, in one line. Before that stands what of it
/// is not indexed.
pub fn callers(asked: &[Written], since: Instant) -> (String, Vec<Option<String>>) {
    let (mut behind, mut told) = (String::new(), vec![None; asked.len()]);
    let Some(projects) = TREES.get() else { return (behind, told) };
    // Most often all are in one tree.
    let mut trees: Vec<(Arc<Facts>, Vec<usize>)> = Vec::new();
    for (at, one) in asked.iter().enumerate() {
        let why = match facts(projects, one.file, since) {
            Ok(Known::Loaded(facts)) => {
                match trees.iter_mut().find(|(known, _)| Arc::ptr_eq(known, &facts)) {
                    Some((_, all)) => all.push(at),
                    None => trees.push((facts, vec![at])),
                }
                continue;
            }
            Ok(Known::NoTree) => continue,
            Ok(Known::Loading) => "indexing callers has not completed\n".to_string(),
            Err(error) => format!("indexing callers failed: {error:#}\n"),
        };
        if !behind.contains(&why) {
            behind += &why;
        }
    }
    for (facts, all) in trees {
        let of: Vec<Written> = all.iter().map(|at| Written { ..asked[*at] }).collect();
        let (late, lines) = facts.callers(&of, since);
        behind += &late.unwrap_or_default();
        for (at, line) in all.into_iter().zip(lines) {
            told[at] = line;
        }
    }
    (behind, told)
}

/// Who uses what is made in these lines of a file and known by a name, as a table or a setting.
pub fn tied(file: &Path, lines: &[usize], since: Instant) -> Option<String> {
    let why = match facts(TREES.get()?, file, since) {
        Ok(Known::Loaded(facts)) => return facts.answer_lines(file, lines, since),
        Ok(Known::NoTree) => return None,
        Ok(Known::Loading) => "indexing uses by name has not completed\n".to_string(),
        Err(error) => format!("indexing uses by name failed: {error:#}\n"),
    };
    file.to_str().is_some_and(forma_lines::has_names).then_some(why)
}

/// The trees that are being updated, each with whether somebody has wished for it since it began to look.
static UPDATING: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

/// Has read what has changed in the trees these paths are in, and returns at once. For each tree one update runs at a
/// time: a wish that comes meanwhile joins it. Where a question that began at `since` has looked at the files itself, there
/// is nothing to do.
pub fn update(paths: Vec<PathBuf>, since: Option<Instant>) {
    let Some(projects) = TREES.get() else { return };
    let updating = || UPDATING.lock().unwrap_or_else(|broken| broken.into_inner());
    std::thread::spawn(move || {
        let roots: BTreeSet<PathBuf> = paths.iter().filter_map(|path| projects.root(path)).collect();
        for root in roots {
            let facts = projects.loaded(&root).flatten();
            if since.zip(facts).is_some_and(|(since, facts)| facts.is_up_to_date(since)) {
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
    let facts =
        projects.of(path).map_err(|e| Broken(format!("indexing failed: {e:#}")))?.with_context(|| {
            let broken: String = projects.broken.iter().map(|one| format!("; {one}")).collect();
            format!("{} is in no tree that facts are kept of{broken}", path.display())
        })?;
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
