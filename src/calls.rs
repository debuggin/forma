//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer.

use crate::facts::Trees;
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Set once at the start, when facts are kept.
pub static TREES: OnceLock<Trees> = OnceLock::new();

/// The lines on the callers and callees of the function that stands in these lines of a file, or nothing when no
/// compiler has told of it.
pub fn calls(file: &Path, first: usize, last: usize) -> Option<String> {
    match TREES.get()?.of(file) {
        Ok(facts) => facts?.answer(file, first, last),
        Err(error) => Some(format!("callers and callees are not known: {error:#}")),
    }
}

/// What was changed in the tree this path is in since a commit, and is used where nothing was changed.
pub fn check(path: &Path, since: &str) -> Result<String> {
    let facts = TREES.get().context("no facts are kept here")?.of(path)?;
    let facts = facts.with_context(|| format!("{} is in no tree that facts are kept of", path.display()))?;
    if since.starts_with('-') {
        bail!("'{since}' is no commit");
    }
    let mut git = Command::new("git");
    git.arg("-C").arg(facts.root()).args([
        "-c",
        "core.quotepath=off",
        "diff",
        "-U0",
        "--no-color",
        "--no-ext-diff",
    ]);
    git.args([since, "--"]).stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut git, 0x0800_0000); // no window
    let told = git.output().context("starting git")?;
    if !told.status.success() {
        bail!("git: {}", String::from_utf8_lossy(&told.stderr).trim());
    }
    Ok(facts.untouched(&String::from_utf8_lossy(&told.stdout)))
}
