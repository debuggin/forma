//! Each working tree of a repository has facts of its own. A new one begins with those of the base tree: whatever is
//! the same there needs no reading, and the rest is read as any changed file is.

use super::reader::DATABASE;
use super::store::Store;
use super::{Facts, Language, Places, Reader, Readers};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The tree that was built, by whose compile databases all others are read, and the folder the facts are kept in.
pub struct Base {
    pub root: PathBuf,
    pub folder: PathBuf,
    pub readers: Vec<Reader>,
    /// The one that reads names, with the file of the tree that says what the project's interfaces are called.
    pub names: Option<(Reader, String)>,
    /// So many readers at once, for all trees together.
    pub at_once: usize,
    /// Folders beside it whose code needs no build, as scripts: in git or not, and also where git ignores them.
    pub folders: Vec<PathBuf>,
    /// A question waits this long at most for what has changed.
    pub patience: Duration,
}

/// The file with the facts, in the folder of its tree.
const STORE: &str = "facts.db";

/// A folder that is named in the settings. Other working trees of its repository, if it is in one, begin with its facts.
struct Home {
    root: PathBuf,
    repository: Option<PathBuf>,
    store: PathBuf,
    /// Nobody can open a store in the moment in which another makes it, or is the last to close it. So this one is made
    /// before anybody asks, and stays open.
    _open: Mutex<Store>,
}

impl Home {
    fn new(root: PathBuf, repository: Option<PathBuf>, folder: &Path, store: &str) -> Result<Self> {
        std::fs::create_dir_all(folder)?;
        let store = folder.join(store);
        let open = Mutex::new(Store::open(&store)?);
        Ok(Self { root, repository, store, _open: open })
    }
}

pub struct Trees {
    base: Base,
    /// The tree that was built comes first.
    homes: Vec<Home>,
    places: Places,
    open: Mutex<HashMap<PathBuf, Arc<Tree>>>,
}

/// The facts on one tree, once somebody has asked for them. Whoever opens them holds up only those that ask for the same.
type Tree = Mutex<Option<Arc<Facts>>>;

impl Trees {
    pub fn new(mut base: Base) -> Result<Self> {
        base.root = plain(&base.root.canonicalize()?);
        let own =
            repository(&base.root).with_context(|| format!("{} is no git tree", base.root.display()))?;
        let mut homes = vec![Home::new(base.root.clone(), Some(own), &base.folder, "base.db")?];
        for folder in &base.folders {
            let root = folder.canonicalize().with_context(|| folder.display().to_string())?;
            let root = plain(&root);
            // What only lies in a repository, and is not its root, has no other working trees.
            let repository = root.join(".git").exists().then(|| repository(&root)).flatten();
            let own = base.folder.join(name(&root));
            homes.push(Home::new(root, repository, &own, STORE)?);
        }
        let places = Places::new(base.at_once);
        Ok(Self { base, homes, places, open: Mutex::default() })
    }

    /// Until when a question that begins now waits for what has changed.
    pub fn until(&self) -> Instant {
        Instant::now() + self.base.patience
    }

    /// The facts on the tree or named folder a file is in. None when it is in none of them.
    pub fn of(&self, file: &Path) -> Result<Option<Arc<Facts>>> {
        let there = file.ancestors().find_map(|part| part.canonicalize().ok()).map(|part| plain(&part));
        let Some(there) = there else { return Ok(None) };
        let tree = there.ancestors().find(|folder| folder.join(".git").exists());
        let within = self.homes.iter().filter(|home| there.starts_with(&home.root));
        let nearest = within.max_by_key(|home| home.root.components().count());
        // A working tree can stand in a folder of another one.
        let nearest =
            nearest.filter(|home| tree.is_none_or(|tree| tree == home.root || !tree.starts_with(&home.root)));
        let root = nearest.map(|home| home.root.as_path()).or(tree);
        let Some(root) = root.map(Path::to_path_buf) else { return Ok(None) };
        let home = nearest.or_else(|| {
            let own = repository(&root)?;
            self.homes.iter().find(|home| home.repository.as_ref() == Some(&own))
        });
        let Some(home) = home else { return Ok(None) };
        let is_there = |root: &PathBuf| {
            root.exists() && (self.homes.iter().any(|home| home.root == *root) || root.join(".git").exists())
        };
        let tree = {
            let mut open = lock(&self.open);
            // A tree that is gone takes its facts with it.
            open.retain(|root, _| is_there(root));
            open.entry(root.clone()).or_default().clone()
        };
        let mut facts = lock(&tree);
        if facts.is_none() {
            *facts = Some(Arc::new(self.begin(home, &root)?));
        }
        Ok(facts.clone())
    }

    fn begin(&self, home: &Home, root: &Path) -> Result<Facts> {
        let is_built = home.root == self.base.root;
        let is_base = root == home.root;
        let folder = if is_built && is_base { "base".to_string() } else { name(root) };
        let folder = self.base.folder.join(folder);
        std::fs::create_dir_all(&folder)?;
        let store = if is_base { home.store.clone() } else { folder.join(STORE) };
        if !is_base {
            // Also one that is older than the base: when a reader has been replaced, only the base has to be read again.
            let now: Vec<(Language, Option<String>)> =
                self.base.readers.iter().map(|reader| (reader.language, reader.identity())).collect();
            let is_now = |unit: &str, reader: &str| {
                let language = Language::of_unit(unit);
                now.iter().any(|(one, now)| Some(*one) == language && now.as_deref() == Some(reader))
            };
            if !store.exists() || Store::count(&store, is_now)? < Store::count(&home.store, is_now)? {
                Store::open(&home.store)?.copy(&store)?;
            }
        }
        let mut readers = self.base.readers.clone();
        // Only one tree was built.
        readers.retain(|reader| is_built || reader.language.needs_no_build());
        // The base tree has copies too: a build has to be able to write its own while readers have one open.
        for reader in &mut readers {
            let Some(database) = &reader.database else { continue };
            let text = std::fs::read_to_string(database.join(DATABASE))
                .with_context(|| format!("reading {} in {}", DATABASE, database.display()))?;
            let own = folder.join(reader.language.key());
            std::fs::create_dir_all(&own)?;
            std::fs::write(own.join(DATABASE), moved(&text, &self.base.root, root)?)?;
            reader.database = Some(own);
        }
        let (built, places) = (home.root.clone(), self.places.clone());
        let names = self.base.names.clone().filter(|_| is_built);
        let before = (!is_base).then(|| self.base.folder.join("base"));
        Facts::open(&store, root, Some(Readers { all: readers, names, before, folder, built, places }))
    }
}

/// What the folder of a tree is called.
fn name(root: &Path) -> String {
    root.to_string_lossy().replace(|c: char| !c.is_alphanumeric(), "_")
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// The compile database of one tree for another. What a build makes is ignored by git and stays where it was made.
fn moved(database: &str, from: &Path, to: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for entry in ignore::WalkBuilder::new(from).hidden(false).max_depth(Some(1)).build().flatten().skip(1) {
        parts.push(entry.file_name().to_string_lossy().into_owned());
    }
    let mut commands: Vec<serde_json::Value> = serde_json::from_str(database)?;
    let (from, to) = (slashes(from), slashes(to));
    let move_one = |text: &str| {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        // Paths come with either slash and, on Windows, in any case.
        while let Some(at) = find(rest, &from) {
            let after = &rest[at + from.len()..];
            let part = parts.iter().any(|part| {
                after.get(1..=part.len()).is_some_and(|name| name.eq_ignore_ascii_case(part))
                    && !after[1 + part.len()..]
                        .starts_with(|c: char| c.is_alphanumeric() || "_-.".contains(c))
            });
            out.push_str(&rest[..at]);
            out.push_str(if part { &to } else { &rest[at..at + from.len()] });
            rest = after;
        }
        out + rest
    };
    for command in &mut commands {
        for key in ["file", "command"] {
            if let Some(text) = command[key].as_str() {
                command[key] = move_one(text).into();
            }
        }
        if let Some(words) = command.get_mut("arguments").and_then(|words| words.as_array_mut()) {
            for word in words {
                *word = move_one(word.as_str().unwrap_or_default()).into();
            }
        }
    }
    Ok(serde_json::to_string(&commands)?)
}

/// Where a path that is written with forward slashes begins in a text.
fn find(text: &str, path: &str) -> Option<usize> {
    let same =
        |a: u8, b: u8| a == b || (a == b'\\' && b == b'/') || (cfg!(windows) && a.eq_ignore_ascii_case(&b));
    let (text, path) = (text.as_bytes(), path.as_bytes());
    let ends = |at: usize| text.get(at + path.len()).is_some_and(|c| matches!(c, b'/' | b'\\'));
    (0..text.len().saturating_sub(path.len()))
        .find(|at| ends(*at) && text[*at..*at + path.len()].iter().zip(path).all(|(a, b)| same(*a, *b)))
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Without the mark Windows puts before a full path.
pub(super) fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// The folder all working trees of a repository share.
fn repository(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    let shared = if git.is_dir() {
        git
    } else {
        let text = std::fs::read_to_string(git).ok()?;
        let own = root.join(text.strip_prefix("gitdir:")?.trim());
        let common = std::fs::read_to_string(own.join("commondir")).ok()?;
        own.join(common.trim())
    };
    shared.canonicalize().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_moves_with_what_git_keeps() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("one");
        std::fs::create_dir_all(from.join("src")).unwrap();
        std::fs::create_dir_all(from.join("build")).unwrap();
        std::fs::create_dir_all(from.join(".git")).unwrap();
        std::fs::write(from.join(".gitignore"), "build/\n").unwrap();
        let one = slashes(&from);
        let text = serde_json::json!([{
            "directory": format!("{one}/build"),
            "file": format!("{one}/src/a.cpp"),
            "command": format!("cc -I{one}/build/made -I{}\\src\\x -I{one}/src2 {one}/src/a.cpp", one.replace('/', "\\")),
        }]);
        let moved: serde_json::Value =
            serde_json::from_str(&moved(&text.to_string(), &from, Path::new("/two")).unwrap()).unwrap();
        assert_eq!(moved[0].as_object().unwrap().len(), 3, "nothing is added");
        assert_eq!(moved[0]["directory"], format!("{one}/build"));
        assert_eq!(moved[0]["file"], "/two/src/a.cpp");
        assert_eq!(
            moved[0]["command"],
            format!("cc -I{one}/build/made -I/two\\src\\x -I{one}/src2 /two/src/a.cpp")
        );
    }
}
