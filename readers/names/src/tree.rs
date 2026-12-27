//! The files of a working tree, spelled as git spells them.
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Default)]
pub struct Tree {
    pub paths: BTreeSet<String>,
    pub folders: BTreeSet<String>,
    pub texts: BTreeMap<String, String>,
    /// The hash of each file that was read, over its bytes as they are.
    pub sums: BTreeMap<String, String>,
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("git cannot be started")?;
    if !out.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

impl Tree {
    /// The files git knows of or would take. `wanted` says which are read; all are known by their path.
    pub fn read(root: &Path, wanted: impl Fn(&str) -> bool + Sync) -> Result<Tree> {
        use rayon::prelude::*;
        let list = git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
        let listed: BTreeSet<String> =
            String::from_utf8_lossy(&list).split('\0').filter(|l| !l.is_empty()).map(String::from).collect();
        type One = (String, Option<(String, String)>);
        let read: Vec<Option<One>> = listed
            .into_par_iter()
            .map(|path| -> Result<Option<One>> {
                let file = root.join(&path);
                if !wanted(&path) {
                    return Ok(file.exists().then_some((path, None)));
                }
                match std::fs::read(&file) {
                    Ok(b) => Ok(Some((path, Some((forma_lines::sha256(&b), text(b)))))),
                    // One that git still knows and that is gone, is gone.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e).with_context(|| format!("cannot read {path}")),
                }
            })
            .collect::<Result<_>>()?;
        let mut t = Tree::default();
        for (path, held) in read.into_iter().flatten() {
            if let Some((sum, text)) = held {
                t.sums.insert(path.clone(), sum);
                t.texts.insert(path.clone(), text);
            }
            let mut p = path.as_str();
            while let Some(i) = p.rfind('/') {
                p = &p[..i];
                if !t.folders.insert(p.to_string()) {
                    break;
                }
            }
            t.paths.insert(path);
        }
        Ok(t)
    }
}

fn text(b: Vec<u8>) -> String {
    let s = String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    let s = s.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(s);
    if s.contains('\r') { s.replace("\r\n", "\n") } else { s }
}

/// `a/./b/../c` as `a/c`; nothing when it leaves the tree.
pub fn normal(path: &str) -> Option<String> {
    let mut out: Vec<&str> = vec![];
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            p => out.push(p),
        }
    }
    Some(out.join("/"))
}
