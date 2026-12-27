//! What the readers written in Rust share: their arguments, and the lines they write (readers/FORMAT.md).

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Whether a file is read for the names that tie code together. The server watches the same files.
pub fn has_names(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    let code = ["cc", "cpp", "cs", "go", "h", "hpp", "inc", "lua", "mod", "sql"];
    let lists = ["bat", "cmake", "cmd", "Dockerfile", "dockerignore", "json", "jsonc", "sh"];
    code.contains(&end) || lists.contains(&end) || name == "CMakeLists.txt" || name.ends_with("Dockerfile")
}

/// Whether git leaves a path out of a tree. It may be a repository of its own, so the tree is asked. Only what is left out is
/// taken from the tree that was built when it is missing: what git keeps and is missing has been deleted.
pub fn is_ignored(tree: &str, path: &Path) -> bool {
    let told = Command::new("git").args(["-C", tree, "check-ignore", "-q"]).arg(path).output();
    told.is_ok_and(|told| told.status.success())
}

/// The arguments every reader takes. What is no argument of these is the reader's own.
pub struct Asked {
    /// The tree, as `whole` writes it.
    pub root: String,
    /// The tree that has the files a build made; most often the same.
    pub built: String,
    pub units: Vec<String>,
    pub out: PathBuf,
    pub own: Vec<String>,
}

impl Asked {
    pub fn read(words: impl Iterator<Item = String>) -> Result<Self> {
        let (mut root, mut built, mut units, mut out, mut own) = (None, None, None, None, Vec::new());
        let mut words = words.peekable();
        while let Some(word) = words.next() {
            let into = match word.as_str() {
                "--root" => &mut root,
                "--built" => &mut built,
                "--units" => &mut units,
                "--out" => &mut out,
                _ => {
                    own.push(word);
                    continue;
                }
            };
            *into = Some(words.next().with_context(|| format!("{word} needs a value"))?);
        }
        let need = |value: Option<String>, name: &str| value.with_context(|| format!("{name} is missing"));
        let (root, units) = (need(root, "--root")?, need(units, "--units")?);
        let units = std::fs::read_to_string(&units).with_context(|| format!("reading {units}"))?;
        let units: Vec<String> = units.lines().filter(|unit| !unit.is_empty()).map(String::from).collect();
        if units.is_empty() {
            bail!("no unit is asked for");
        }
        Ok(Self {
            built: whole(Path::new(built.as_ref().unwrap_or(&root)))?,
            root: whole(Path::new(&root))?,
            units,
            out: need(out, "--out")?.into(),
            own,
        })
    }

    /// The path of a file from its tree; nothing for one that is in neither.
    pub fn inside(&self, path: &Path) -> Option<String> {
        let path = whole(path).ok()?;
        let from = |tree: &str| Some(path.strip_prefix(tree)?.strip_prefix('/')?.to_string());
        from(&self.root).or_else(|| from(&self.built))
    }
}

/// The lines of one unit, each once.
#[derive(Default)]
pub struct Lines(BTreeSet<String>);

impl Lines {
    pub fn say(&mut self, fields: &[&str]) {
        let whole: Vec<String> =
            fields.iter().map(|field| field.replace(['\t', '\n'], " ").replace('\r', "")).collect();
        self.0.insert(whole.join("\t"));
    }

    pub fn read(&mut self, path: &str, text: &[u8]) {
        self.say(&["H", path, &sha256(text)]);
    }

    /// The unit as text, with its last line.
    pub fn end(self, unit: &str, is_whole: bool) -> String {
        let mut out: String = self.0.into_iter().map(|line| line + "\n").collect();
        out += &format!("Z\t{unit}\t{}\n", if is_whole { "whole" } else { "errors" });
        out
    }
}

/// A text on one line; what is no writing, such as a control character, as \x with its number.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 32 || c as u32 == 127 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The full path with forward slashes, without the mark Windows puts before it.
pub fn whole(path: &Path) -> Result<String> {
    let real = std::fs::canonicalize(path).with_context(|| path.display().to_string())?;
    let text = real.to_string_lossy().replace('\\', "/");
    Ok(text.strip_prefix("//?/").map(String::from).unwrap_or(text))
}

/// The end of a reader: what went wrong is said in one line, for forma hands it on to who asked.
pub fn ended(result: Result<()>) -> std::process::ExitCode {
    let Err(error) = result else { return std::process::ExitCode::SUCCESS };
    eprintln!("{}", format!("{error:#}").replace('\n', " "));
    std::process::ExitCode::FAILURE
}

/// Written under another name and renamed when it is whole.
pub fn hand_over(to: &Path, text: &str) -> Result<()> {
    let mut part = to.as_os_str().to_owned();
    part.push(format!(".{}.part", std::process::id()));
    std::fs::write(&part, text).with_context(|| to.display().to_string())?;
    Ok(std::fs::rename(&part, to)?)
}
