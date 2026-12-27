//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer.

use crate::facts::Projects;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Instant;

/// Set once at the start, when facts are kept.
pub static TREES: OnceLock<Projects> = OnceLock::new();

/// The lines on the callers and callees of the function that stands in these lines of a file, or nothing when no
/// compiler has told of it. `until` is when the question stops to wait for what has changed.
pub fn calls(file: &Path, first: usize, last: usize, until: Instant) -> Option<String> {
    let projects = TREES.get()?;
    match projects.of(file) {
        Ok(Some(facts)) => facts.answer(file, first, last, until),
        Ok(None) if projects.broken.is_empty() => None,
        Ok(None) => Some(format!("callers and callees are not known: {}\n", projects.broken.join("; "))),
        Err(error) => Some(format!("callers and callees are not known: {error:#}")),
    }
}

/// Who uses what is made in these lines of a file and known by a name, as a table or a setting.
pub fn tied(file: &Path, lines: &[usize], until: Instant) -> Option<String> {
    TREES.get()?.of(file).ok()??.answer_lines(file, lines, until)
}

/// Until when a question that begins now waits for what has changed.
pub fn until() -> Instant {
    TREES.get().map_or_else(Instant::now, Projects::until)
}

/// What was changed in the tree this path is in since a commit, and is used where nothing was changed.
pub fn check(path: &Path, since: &str) -> Result<String> {
    let until = until();
    let projects = TREES.get().context("no facts are kept here")?;
    let facts = projects.of(path)?.with_context(|| {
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
    Ok(facts.untouched(&String::from_utf8_lossy(&told), &old, until))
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

fn git(root: &Path, words: &[&str]) -> Result<Vec<u8>> {
    let told = command(root, words).output().context("starting git")?;
    if !told.status.success() {
        let said = String::from_utf8_lossy(&told.stderr);
        // The rest is on how git is used.
        bail!("git: {}", said.trim().lines().next().unwrap_or_default());
    }
    Ok(told.stdout)
}
