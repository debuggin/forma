//! Each working tree of a repository has facts of its own, in one store with all others. A new one begins with those of the
//! base tree. What is another there is taken from any tree that has read the same, and only the rest is read.

use super::commands::{DATABASE, KEPT};
use super::store::{self, Store};
use super::{Facts, LANGUAGES, Language, Places, Reader, Readers};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard};

/// The tree that was built, by whose compile databases all others are read, and the folder the facts are kept in.
pub struct Base {
    pub root: PathBuf,
    pub folder: PathBuf,
    pub readers: Vec<Reader>,
    /// The one that reads names, with the file of the tree that says what the project's interfaces are called.
    pub names: Option<(Reader, String)>,
    /// How many readers run at once, for all trees of all projects together.
    pub places: Places,
    /// Folders beside it whose code needs no build, as scripts: in git or not, and also where git ignores them.
    pub folders: Vec<PathBuf>,
}

/// The file with the facts on a repository, for all its trees. Once each tree had one of its own.
const STORE: &str = "base.db";
const ONCE: &str = "facts.db";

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
    fn new(root: PathBuf, repository: Option<PathBuf>, folder: &Path) -> Result<Self> {
        std::fs::create_dir_all(folder)?;
        let store = folder.join(STORE);
        let open = Mutex::new(Store::open(&store)?);
        Ok(Self { root, repository, store, _open: open })
    }
}

/// The projects of a server. Each has facts of its own, and the path that is asked about decides which one answers.
#[derive(Default)]
pub struct Projects {
    pub open: RwLock<Vec<Trees>>,
    pub disabled: Vec<PathBuf>,
    /// Those that could not be opened, each with why. They are named where nothing is known, and hold up no other.
    pub broken: Vec<String>,
}

impl Projects {
    pub fn open(&self) -> RwLockReadGuard<'_, Vec<Trees>> {
        self.open.read().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Keep each open tree and its one writer, including what it is reading now.
    pub fn put(&self, trees: Trees) {
        let mut open = self.open.write().unwrap_or_else(|broken| broken.into_inner());
        let Some(old) = open.iter_mut().find(|one| one.base.folder == trees.base.folder) else {
            open.push(trees);
            return;
        };
        old.missing = trees.missing;
        // Only append: each tree takes the rest the next time it is asked for.
        for reader in trees.base.readers {
            if !old.base.readers.iter().any(|one| one.language == reader.language) {
                old.base.readers.push(reader);
            }
        }
    }

    /// Which languages have already been set up, including those waiting for tools.
    pub fn languages(&self, path: &Path) -> Option<BTreeSet<Language>> {
        let open = self.open();
        let trees = open.iter().find(|trees| trees.tree(path).is_some())?;
        let readers = trees.base.readers.iter().map(|reader| reader.language);
        Some(readers.chain(trees.missing.keys().copied()).filter(|key| *key != Language::Names).collect())
    }

    /// A repository below a named folder doesn't get a project of its own. A worktree can lie elsewhere.
    pub fn excluded(&self, root: &Path) -> bool {
        let common = repository(root);
        let built = common.as_deref().and_then(Path::parent).map(plain);
        let within =
            |folder: &Path| root.starts_with(folder) || built.as_ref().is_some_and(|p| p.starts_with(folder));
        self.disabled.iter().filter_map(|path| path.canonicalize().ok()).any(|path| within(&plain(&path)))
            || self.open().iter().flat_map(|trees| &trees.homes).any(|home| within(&home.root))
    }

    /// At session start the whole project matters. In a search only the languages with hits do.
    pub fn notice(&self, path: &Path, language: Option<Language>) -> String {
        let applies = |key: &Language| language.is_none_or(|lang| lang == *key || *key == Language::Names);
        let open = self.open();
        if !open.iter().any(|trees| trees.missing.keys().any(applies)) {
            return String::new();
        }
        let Some(trees) = open.iter().find(|trees| trees.tree(path).is_some()) else {
            return String::new();
        };
        trees
            .missing
            .iter()
            .filter(|(key, _)| applies(key))
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The facts on the tree or named folder a file is in. None when it is in no project.
    pub fn of(&self, file: &Path) -> Result<Option<Arc<Facts>>> {
        self.open().iter().find_map(|trees| trees.of(file).transpose()).transpose()
    }

    /// The trees and folders the settings name.
    pub fn named(&self) -> Vec<PathBuf> {
        self.open().iter().flat_map(|trees| &trees.homes).map(|home| home.root.clone()).collect()
    }

    /// The root of the tree or named folder a file is in.
    pub fn root(&self, file: &Path) -> Option<PathBuf> {
        self.open().iter().find_map(|trees| trees.tree(file)).map(|(_, root, _)| root)
    }

    /// Why the facts on this tree could not be loaded the last time, when they are not there since.
    pub fn failed(&self, file: &Path) -> Option<String> {
        let (_, _, tree) = self.open().iter().find_map(|trees| trees.tree(file))?;
        lock(&tree.failed).clone()
    }

    /// The facts as `of` gives them, but it waits for nothing: nothing within when they are not loaded yet.
    pub fn loaded(&self, file: &Path) -> Option<Option<Arc<Facts>>> {
        self.open().iter().find_map(|trees| trees.loaded(file))
    }
}

pub struct Trees {
    base: Base,
    pub missing: BTreeMap<Language, String>,
    /// The tree that was built comes first.
    homes: Vec<Home>,
    places: Places,
    open: Mutex<HashMap<PathBuf, Arc<Tree>>>,
}

/// The facts on one tree, once somebody has asked for them. Whoever opens them holds up only those that ask for the same.
#[derive(Default)]
struct Tree {
    facts: Mutex<Option<Arc<Facts>>>,
    failed: Mutex<Option<String>>,
}

impl Trees {
    pub fn new(mut base: Base) -> Result<Self> {
        base.root = plain(&base.root.canonicalize()?);
        let own =
            repository(&base.root).with_context(|| format!("{} is no git tree", base.root.display()))?;
        let mut homes = vec![Home::new(base.root.clone(), Some(own), &base.folder)?];
        for folder in &base.folders {
            let root = folder.canonicalize().with_context(|| folder.display().to_string())?;
            let root = plain(&root);
            // What only lies in a repository, and is not its root, has no other working trees.
            let repository = root.join(".git").exists().then(|| repository(&root)).flatten();
            let own = base.folder.join(name(&root));
            homes.push(Home::new(root, repository, &own)?);
        }
        for folder in base.folder.read_dir()?.flatten() {
            store::remove(&folder.path().join(ONCE))?;
        }
        let places = base.places.apart();
        let trees = Self { base, homes, places, open: Mutex::default(), missing: BTreeMap::new() };
        trees.tidy();
        Ok(trees)
    }

    /// The facts on the tree or named folder a file is in. None when it is in none of them.
    pub fn of(&self, file: &Path) -> Result<Option<Arc<Facts>>> {
        let Some((home, root, tree)) = self.tree(file) else { return Ok(None) };
        let mut facts = lock(&tree.facts);
        let done = self.load(home, &root, &mut facts);
        *lock(&tree.failed) = done.as_ref().err().map(|error| format!("{error:#}"));
        done.map(|()| facts.clone())
    }

    /// Opens what isn't open yet, and gives it the readers that have come since.
    fn load(&self, home: &Home, root: &Path, facts: &mut Option<Arc<Facts>>) -> Result<()> {
        if let Some(known) = facts.as_ref() {
            let have = known.shared.readers().len();
            if have < self.readers(home).count() {
                let more = self.readers(home).skip(have).cloned();
                known.shared.add_readers(more, &home.root, &self.folder(root))?;
            }
        } else {
            *facts = Some(Arc::new(self.begin(home, root)?));
        }
        Ok(())
    }

    /// The same without waiting: nothing within when they are not loaded yet.
    fn loaded(&self, file: &Path) -> Option<Option<Arc<Facts>>> {
        let (home, _, tree) = self.tree(file)?;
        // Whoever holds it is loading them.
        let facts = tree.facts.try_lock().ok().and_then(|facts| facts.clone());
        Some(facts.filter(|known| known.shared.readers().len() == self.readers(home).count()))
    }

    fn folder(&self, root: &Path) -> PathBuf {
        self.base.folder.join(if root == self.base.root { "base".to_string() } else { name(root) })
    }

    fn readers(&self, home: &Home) -> impl Iterator<Item = &Reader> {
        let built = home.root == self.base.root;
        self.base.readers.iter().filter(move |reader| built || reader.language.needs_no_build())
    }

    /// The tree a file is in, and the folder of the settings it belongs to.
    fn tree(&self, file: &Path) -> Option<(&Home, PathBuf, Arc<Tree>)> {
        let there = file.ancestors().find_map(|part| part.canonicalize().ok()).map(|part| plain(&part));
        let there = there?;
        let tree = there.ancestors().find(|folder| folder.join(".git").exists());
        let within = self.homes.iter().filter(|home| there.starts_with(&home.root));
        let nearest = within.max_by_key(|home| home.root.components().count());
        // A working tree can stand in a folder of another one.
        let nearest =
            nearest.filter(|home| tree.is_none_or(|tree| tree == home.root || !tree.starts_with(&home.root)));
        let root = nearest.map(|home| home.root.as_path()).or(tree);
        let root = root.map(Path::to_path_buf)?;
        let home = nearest.or_else(|| {
            let own = repository(&root)?;
            self.homes.iter().find(|home| home.repository.as_ref() == Some(&own))
        })?;
        let is_there = |root: &PathBuf| {
            root.exists() && (self.homes.iter().any(|home| home.root == *root) || root.join(".git").exists())
        };
        let tree = {
            let mut open = lock(&self.open);
            // A tree that is gone takes its facts with it.
            open.retain(|root, _| is_there(root));
            open.entry(root.clone()).or_default().clone()
        };
        Some((home, root, tree))
    }

    fn begin(&self, home: &Home, root: &Path) -> Result<Facts> {
        let is_built = home.root == self.base.root;
        let is_base = root == home.root;
        let folder = self.folder(root);
        std::fs::create_dir_all(&folder)?;
        // Of itself the first tree has no name in the store.
        let store = if is_base {
            Store::open(&home.store)?
        } else {
            let mut store = Store::of_tree(&home.store, &root.to_string_lossy())?;
            if store.is_empty()? {
                store.begin_with("")?;
                // Somebody works on another branch now; one that is done may be gone.
                self.tidy();
            }
            store
        };
        let readers = self.readers(home).cloned().collect();
        let (built, places) = (home.root.clone(), self.places.clone());
        let names = self.base.names.clone().filter(|_| is_built);
        let before = (!is_base).then(|| self.base.folder.join("base"));
        Facts::open(store, root, Some(Readers { all: readers, names, before, folder, built, places }))
    }

    /// Takes away what is kept for trees that are not there any more. Nobody waits for it.
    fn tidy(&self) {
        let stores: Vec<PathBuf> = self.homes.iter().map(|home| home.store.clone()).collect();
        let folder = self.base.folder.clone();
        std::thread::spawn(move || {
            for store in stores {
                match Store::tidy(&store, |tree| Path::new(tree).join(".git").exists()) {
                    Ok(gone) => {
                        for tree in gone {
                            clear(&folder.join(name(Path::new(&tree))));
                        }
                    }
                    Err(error) => tracing::error!("{} was not tidied: {error:#}", store.display()),
                }
            }
        });
    }
}

/// Deletes the files the server and its readers have written into the folder of a tree, each by its name, and the folder
/// when nothing else is in it.
fn clear(folder: &Path) {
    for reader in LANGUAGES.map(|language| folder.join(language.key())) {
        for name in [DATABASE, KEPT] {
            let _ = std::fs::remove_file(reader.join(name));
        }
        let _ = std::fs::remove_dir(reader);
    }
    for file in folder.read_dir().into_iter().flatten().flatten() {
        if is_ours(&file.file_name().to_string_lossy()) {
            let _ = std::fs::remove_file(file.path());
        }
    }
    let _ = std::fs::remove_dir(folder);
}

/// Whether a file has one of the names that are given here: `12.3.tsv`, `.list` or `.err` for what a reader was asked and
/// told, by the numbers of the server and the run, `names.list`, `names.err`, and `names.0123456789abcdef.tsv`.
fn is_ours(file: &str) -> bool {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let is_hash = |text: &str| text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    match file.split('.').collect::<Vec<_>>()[..] {
        ["names", "list" | "err"] => true,
        ["names", hash, "tsv"] => is_hash(hash),
        [server, run, "tsv" | "list" | "err"] => is_number(server) && is_number(run),
        _ => false,
    }
}

/// What the folder of a tree is called.
fn name(root: &Path) -> String {
    root.to_string_lossy().replace(|c: char| !c.is_alphanumeric(), "_")
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Without the mark Windows puts before a full path.
pub(super) fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// Only a working tree somebody actually named can become a project.
pub fn working_tree(path: &Path) -> Option<PathBuf> {
    let path = plain(&path.canonicalize().ok()?);
    let root = path.ancestors().find(|part| part.join(".git").exists())?;
    Some(root.to_path_buf())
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
    fn only_files_with_our_names_go_with_a_tree() {
        let folder = tempfile::tempdir().unwrap();
        let tree = folder.path().join("tree");
        std::fs::create_dir_all(tree.join("cpp")).unwrap();
        let ours = [
            "cpp/compile_commands.json",
            "cpp/kept.txt",
            "12.3.tsv",
            "12.3.err",
            "names.list",
            "names.0123456789abcdef.tsv",
        ];
        let others = ["notes.tsv", "names.tsv", "12.tsv", "cpp/mine.json", "a.3.list"];
        ours.iter().chain(&others).for_each(|file| std::fs::write(tree.join(file), "").unwrap());
        clear(&tree);
        assert!(ours.iter().all(|file| !tree.join(file).exists()));
        assert!(others.iter().all(|file| tree.join(file).exists()));
        others.iter().for_each(|file| std::fs::remove_file(tree.join(file)).unwrap());
        clear(&tree);
        assert!(!tree.exists(), "nothing else is in it");
    }
}
