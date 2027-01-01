//! Each working tree of a repository has facts of its own, in one store with all others. A new one begins with those of the
//! base tree. What is another there is taken from any tree that has read the same, and only the rest is read.
//!
//! The facts on a tree are in memory while somebody has them: whoever has asked about the tree, until that program ends; a
//! question or an update while it runs; and what is still being read. When the last one lets go they leave the memory at
//! once, and the next question brings them back from the store. A tree whose folder is gone has nobody any more.

use super::commands::{DATABASE, KEPT, Seen, in_tree, seen};
use super::common::Common;
use super::store::{self, Store};
use super::{Facts, LANGUAGES, Language, Places, Reader, Readers, gone};
use crate::askers::Asker;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, Weak};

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
    /// What all its trees share in memory.
    common: Arc<Common>,
    /// Nobody can open a store in the moment in which another makes it, or is the last to close it. So this one is made
    /// before anybody asks, and stays open.
    _open: Mutex<Store>,
}

impl Home {
    fn new(root: PathBuf, repository: Option<PathBuf>, folder: &Path) -> Result<Self> {
        std::fs::create_dir_all(folder)?;
        let store = folder.join(STORE);
        let open = Mutex::new(Store::open(&store)?);
        Ok(Self { root, repository, store, common: Arc::default(), _open: open })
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

/// What there is in a moment on the tree a file is in.
pub enum Known {
    Loaded(Arc<Facts>),
    Loading,
    /// Why it could not be loaded.
    Failed(String),
    /// The file is in no tree that facts are kept of.
    NoTree,
}

impl Projects {
    /// Those that are open now. Nobody holds the list while he works with them, so that another project can always come in.
    pub fn open(&self) -> Vec<Trees> {
        self.open.read().unwrap_or_else(|broken| broken.into_inner()).clone()
    }

    /// Keep each open tree and its one writer, including what it is reading now.
    pub fn put(&self, trees: Trees) {
        let mut open = self.open.write().unwrap_or_else(|broken| broken.into_inner());
        let Some(old) = open.iter().find(|one| one.base.folder == trees.base.folder) else {
            open.push(trees);
            return;
        };
        let new = trees.languages().clone();
        let mut old = old.languages.write().unwrap_or_else(|broken| broken.into_inner());
        old.missing = new.missing;
        // Only append: each tree takes the rest the next time it is asked for.
        for reader in new.readers {
            if !old.readers.iter().any(|one| one.language == reader.language) {
                old.readers.push(reader);
            }
        }
    }

    /// Which languages have already been set up, including those waiting for tools.
    pub fn languages(&self, path: &Path) -> Option<BTreeSet<Language>> {
        let open = self.open();
        let known = open.iter().find(|trees| trees.tree(path).is_some())?.languages();
        let readers = known.readers.iter().map(|reader| reader.language);
        Some(readers.chain(known.missing.keys().copied()).filter(|key| *key != Language::Names).collect())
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
        if !open.iter().any(|trees| trees.languages().missing.keys().any(applies)) {
            return String::new();
        }
        let Some(trees) = open.iter().find(|trees| trees.tree(path).is_some()) else {
            return String::new();
        };
        let known = trees.languages();
        known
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

    /// What there is on a file's tree now. When nobody loads it yet, that begins here, and no question waits for it.
    pub fn known(&self, file: &Path) -> Known {
        self.open().iter().find_map(|trees| trees.known(file)).unwrap_or(Known::NoTree)
    }

    /// This one has asked about the tree a file is in: from now on it is kept.
    pub fn keep(&self, file: &Path, asker: Asker) {
        for trees in self.open() {
            if let Some(found) = trees.tree(file) {
                return trees.keep(&found, asker);
            }
        }
    }

    /// This one asks no more.
    pub fn let_go(&self, asker: Asker) {
        for trees in self.open() {
            let stays = lock(&trees.kept).remove(&asker);
            // Others may keep theirs while these are given up.
            drop(stays);
        }
    }

    /// Whether some reader lacks what it needs.
    pub fn lacks(&self) -> bool {
        self.open().iter().any(|trees| !trees.languages().missing.is_empty())
    }
}

/// One project. Whoever has it shares it with all others.
#[derive(Clone)]
pub struct Trees(Arc<Project>);

impl std::ops::Deref for Trees {
    type Target = Project;

    fn deref(&self) -> &Project {
        &self.0
    }
}

pub struct Project {
    /// Its readers stand in `languages`.
    base: Base,
    languages: RwLock<Languages>,
    /// The tree that was built comes first.
    homes: Vec<Home>,
    places: Places,
    open: Mutex<HashMap<PathBuf, Arc<Tree>>>,
    /// Who keeps which trees.
    kept: Mutex<HashMap<Asker, HashMap<PathBuf, Stay>>>,
    this: Weak<Project>,
}

/// The languages that are read, and what others lack. More can come while the server runs.
#[derive(Clone, Default)]
struct Languages {
    readers: Vec<Reader>,
    missing: BTreeMap<Language, String>,
}

/// The facts on one tree, once somebody has asked for them. Nobody holds the lock while he loads them.
#[derive(Default)]
pub(super) struct Tree {
    state: Mutex<State>,
    /// Told whenever a loading has ended.
    ended: Condvar,
}

#[derive(Default)]
struct State {
    /// How many keep the facts, and these for as long as there are any.
    stays: usize,
    facts: Option<Arc<Facts>>,
    /// The same facts also when only those have them who still work with them.
    last: Weak<Facts>,
    is_loading: bool,
    failed: Option<Failed>,
}

/// Somebody keeps the facts on a tree in memory, also those that are being loaded.
struct Stay(Arc<Tree>);

impl Stay {
    fn new(tree: &Arc<Tree>) -> Self {
        let mut state = lock(&tree.state);
        state.stays += 1;
        state.facts = state.last.upgrade();
        drop(state);
        Self(tree.clone())
    }
}

impl Drop for Stay {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.stays -= 1;
        let facts = if state.stays == 0 { state.facts.take() } else { None };
        // They are given up when nobody waits for the lock.
        drop(state);
        drop(facts);
    }
}

/// Why a loading failed, and how all it depends on was when it began. While that is the same it is not tried again.
#[derive(Clone)]
struct Failed {
    on: Vec<Option<Seen>>,
    why: String,
}

/// What somebody who wants the facts finds.
enum Step {
    Known(Known),
    /// Nobody loads them: he is to do it.
    Ours,
}

/// A loading ends also when it breaks off.
struct Loading<'a> {
    tree: &'a Tree,
    done: Result<Arc<Facts>, Failed>,
}

impl Drop for Loading<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.tree.state);
        state.is_loading = false;
        match &self.done {
            Ok(facts) => {
                (state.last, state.failed) = (Arc::downgrade(facts), None);
                state.facts = (state.stays > 0).then(|| facts.clone());
            }
            Err(failed) => state.failed = Some(failed.clone()),
        }
        self.tree.ended.notify_all();
    }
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
            clear_unfinished(&folder.path());
        }
        let places = base.places.apart();
        let readers = std::mem::take(&mut base.readers);
        let languages = RwLock::new(Languages { readers, missing: BTreeMap::new() });
        let (open, kept) = (Mutex::default(), Mutex::default());
        let new =
            |this: &Weak<Project>| Project { base, languages, homes, places, open, kept, this: this.clone() };
        let trees = Self(Arc::new_cyclic(new));
        trees.tidy();
        Ok(trees)
    }

    /// The same without loading them here; another thread does that.
    fn known(&self, file: &Path) -> Option<Known> {
        let found = self.tree(file)?;
        self.keep(&found, Asker::now());
        let (home, root, tree) = found;
        let step = self.step(home, &root, &tree);
        // What has failed is so until another try has come to its end.
        let failed = lock(&tree.state).failed.as_ref().map(|failed| Known::Failed(failed.why.clone()));
        if matches!(step, Step::Ours) {
            let (trees, root, tree) = (self.clone(), root.clone(), tree.clone());
            let at = self.homes.iter().position(|one| one.root == home.root);
            std::thread::spawn(move || trees.load(&trees.homes[at.unwrap_or_default()], &root, &tree));
        } else if let Step::Known(known @ (Known::Loaded(_) | Known::Failed(_))) = step {
            return Some(known);
        }
        Some(failed.unwrap_or(Known::Loading))
    }
}

impl Project {
    /// The facts on the tree or named folder a file is in. None when it is in none of them.
    pub fn of(&self, file: &Path) -> Result<Option<Arc<Facts>>> {
        let Some((home, root, tree)) = self.tree(file) else { return Ok(None) };
        // Whoever waits finds what another one has loaded.
        let _stay = Stay::new(&tree);
        loop {
            match self.step(home, &root, &tree) {
                Step::Known(Known::Loaded(facts)) => return Ok(Some(facts)),
                Step::Known(Known::Failed(why)) => bail!(why),
                Step::Known(_) => tree.wait(),
                Step::Ours => self.load(home, &root, &tree),
            }
        }
    }

    /// From now on this one keeps the facts on a tree.
    fn keep(&self, (_, root, tree): &(&Home, PathBuf, Arc<Tree>), asker: Asker) {
        let mut kept = lock(&self.kept);
        // One that has ended since is let go of before or after this, and never comes back.
        if asker.is_alive() {
            let stay = kept.entry(asker).or_default().entry(root.clone()).or_insert_with(|| Stay::new(tree));
            // The folder has gone and come again since.
            if !Arc::ptr_eq(&stay.0, tree) {
                *stay = Stay::new(tree);
            }
        }
    }

    /// The folder of this tree is gone, and with it all that somebody has kept of it.
    pub(super) fn leave(&self, root: &Path) {
        gone::forget(root, &self.this);
        let tree = lock(&self.open).remove(root);
        let stays: Vec<Stay> = lock(&self.kept).values_mut().filter_map(|trees| trees.remove(root)).collect();
        drop((tree, stays));
    }

    /// Whether a tree that was opened is still there.
    pub(super) fn is_there(&self, root: &Path) -> bool {
        root.exists() && (self.homes.iter().any(|home| home.root == *root) || root.join(".git").exists())
    }

    fn step(&self, home: &Home, root: &Path, tree: &Tree) -> Step {
        let all = self.readers(home).len();
        let is_whole = |facts: &Arc<Facts>| facts.shared.readers().len() == all;
        let failed = lock(&tree.state).failed.clone();
        // The disk is asked before the lock is taken.
        let is_same = failed.as_ref().is_some_and(|failed| failed.on == self.depends(home, root));
        let mut state = lock(&tree.state);
        if let Some(facts) = state.last.upgrade().filter(is_whole) {
            return Step::Known(Known::Loaded(facts));
        }
        if state.is_loading {
            return Step::Known(Known::Loading);
        }
        if let Some(failed) = failed.filter(|_| is_same) {
            return Step::Known(Known::Failed(failed.why));
        }
        state.is_loading = true;
        Step::Ours
    }

    /// Opens what isn't open yet, and gives it the readers that have come since. Only for whom `step` has told to.
    fn load(&self, home: &Home, root: &Path, tree: &Tree) {
        let on = self.depends(home, root);
        let broken = Failed { on, why: "loading what is known of this tree broke off".to_string() };
        let mut loading = Loading { tree, done: Err(broken.clone()) };
        let known = lock(&tree.state).last.upgrade();
        let done = match known {
            Some(known) => {
                let more = self.readers(home).into_iter().skip(known.shared.readers().len());
                known.shared.add_readers(more, &home.root, &self.folder(root)).map(|()| known)
            }
            None => self.begin(home, root).map(Facts::shared),
        };
        loading.done = done.map_err(|error| Failed { why: format!("{error:#}"), ..broken });
    }

    /// The size and time of all files a loading depends on: the store with what was written last, and for each reader the
    /// commands it goes by.
    fn depends(&self, home: &Home, root: &Path) -> Vec<Option<Seen>> {
        let log = PathBuf::from(format!("{}-wal", home.store.display()));
        let mut files = vec![home.store.clone(), log];
        for from in self.readers(home).into_iter().filter_map(|reader| reader.database) {
            files.extend(in_tree(&from, &home.root, root).map(|folder| folder.join(DATABASE)));
            files.push(from.join(DATABASE));
        }
        files.iter().map(|file| seen(file).ok()).collect()
    }

    fn folder(&self, root: &Path) -> PathBuf {
        self.base.folder.join(if root == self.base.root { "base".to_string() } else { name(root) })
    }

    fn languages(&self) -> RwLockReadGuard<'_, Languages> {
        self.languages.read().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Says what a language needs that has no reader for that reason.
    pub fn needs(&self, language: Language, what: String) {
        let mut languages = self.languages.write().unwrap_or_else(|broken| broken.into_inner());
        languages.missing.insert(language, what);
    }

    fn readers(&self, home: &Home) -> Vec<Reader> {
        let built = home.root == self.base.root;
        let languages = self.languages();
        languages.readers.iter().filter(|one| built || one.language.needs_no_build()).cloned().collect()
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
        let known = lock(&self.open).get(&root).cloned();
        if let Some(tree) = known {
            return Some((home, root, tree));
        }
        // The system tells when a folder goes, but not of every disk.
        let mut gone: Vec<PathBuf> = lock(&self.open).keys().cloned().collect();
        gone.retain(|root| !self.is_there(root));
        gone.iter().for_each(|root| self.leave(root));
        let tree = lock(&self.open).entry(root.clone()).or_default().clone();
        Some((home, root, tree))
    }

    fn begin(&self, home: &Home, root: &Path) -> Result<Facts> {
        let is_built = home.root == self.base.root;
        let is_base = root == home.root;
        let folder = self.folder(root);
        std::fs::create_dir_all(&folder)?;
        gone::watch(root, &self.this);
        // Of itself the first tree has no name in the store.
        let store = if is_base {
            Store::open(&home.store)?
        } else {
            let store = Store::of_tree(&home.store, &root.to_string_lossy(), Some(""))?;
            if store.is_new()? {
                // Somebody works on another branch now; one that is done may be gone.
                self.tidy();
            }
            store
        };
        let store = store.sharing(&home.common);
        let readers = self.readers(home);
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

/// Deletes what an earlier server had its readers write into the folder of a tree and never took in, since it ended before
/// they did. Nobody knows of it any more.
fn clear_unfinished(folder: &Path) {
    let own = std::process::id().to_string();
    for file in folder.read_dir().into_iter().flatten().flatten() {
        if server_of(&file.file_name().to_string_lossy()).is_some_and(|server| server != own) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// The number of the server that has given a file its name, if it is one for what a reader was asked and told.
fn server_of(file: &str) -> Option<&str> {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    match file.split('.').collect::<Vec<_>>()[..] {
        [server, run, "tsv" | "list" | "err"] if is_number(server) && is_number(run) => Some(server),
        _ => None,
    }
}

/// Whether a file has one of the names that are given here: `12.3.tsv`, `.list` or `.err` for what a reader was asked and
/// told, by the numbers of the server and the run, `names.list`, `names.err`, and `names.0123456789abcdef.tsv`.
fn is_ours(file: &str) -> bool {
    let is_hash = |text: &str| text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    match file.split('.').collect::<Vec<_>>()[..] {
        ["names", "list" | "err"] => true,
        ["names", hash, "tsv"] => is_hash(hash),
        _ => server_of(file).is_some(),
    }
}

impl Tree {
    /// Waits until nobody loads.
    fn wait(&self) {
        let loads = |state: &mut State| state.is_loading;
        drop(self.ended.wait_while(lock(&self.state), loads));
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
    use rusqlite::Connection;

    /// A project whose reader goes by the commands in `build`.
    fn project(folder: &Path, name: &str) -> Trees {
        let root = folder.join(name);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let reader = Reader {
            language: Language::Cpp,
            program: "none".into(),
            database: Some(folder.join("build")),
            arguments: Vec::new(),
            environment: Vec::new(),
        };
        let (places, folder) = (Places::new(1), folder.join(format!("{name}-stores")));
        let (readers, folders) = (vec![reader], Vec::new());
        Trees::new(Base { root, folder, readers, names: None, places, folders }).unwrap()
    }

    fn build(folder: &Path) {
        std::fs::create_dir(folder.join("build")).unwrap();
        std::fs::write(folder.join("build").join(DATABASE), "[]").unwrap();
    }

    #[test]
    fn one_loads_and_what_failed_is_tried_again_only_when_something_has_changed() {
        let folder = tempfile::tempdir().unwrap();
        let trees = project(folder.path(), "one");
        let (home, root, tree) = trees.tree(&folder.path().join("one")).unwrap();
        let _stay = Stay::new(&tree);
        let step = || trees.step(home, &root, &tree);
        assert!(matches!(step(), Step::Ours));
        assert!(matches!(step(), Step::Known(Known::Loading)), "another one asks meanwhile");
        trees.load(home, &root, &tree);
        assert!(matches!(step(), Step::Known(Known::Failed(why)) if why.contains(DATABASE)));
        assert!(matches!(step(), Step::Known(Known::Failed(_))), "nothing has changed");
        build(folder.path());
        assert!(matches!(step(), Step::Ours));
        trees.load(home, &root, &tree);
        assert!(matches!(step(), Step::Known(Known::Loaded(_))));
    }

    #[test]
    fn a_loading_holds_up_no_other_project() {
        let folder = tempfile::tempdir().unwrap();
        build(folder.path());
        let projects = Projects::default();
        projects.put(project(folder.path(), "slow"));
        projects.put(project(folder.path(), "quick"));
        let [slow, quick] = ["slow", "quick"].map(|name| folder.path().join(name));
        // Somebody has asked about this one.
        until(|| matches!(projects.known(&quick), Known::Loaded(_)));
        // As if another were just making the tables of its store: whoever loads from it waits for that.
        let conn = Connection::open(folder.path().join("slow-stores").join(STORE)).unwrap();
        conn.execute_batch("PRAGMA user_version = 0; BEGIN IMMEDIATE").unwrap();
        std::thread::scope(|scope| {
            let loads = scope.spawn(|| projects.of(&slow).unwrap().is_some());
            while !matches!(projects.known(&slow), Known::Loading) {}
            // One that comes in has to write itself into the list.
            projects.put(project(folder.path(), "new"));
            assert!(matches!(projects.known(&quick), Known::Loaded(_)));
            assert!(projects.languages(&folder.path().join("new")).is_some());
            assert!(!loads.is_finished());
            conn.execute_batch(&format!("PRAGMA user_version = {}; COMMIT", store::VERSION)).unwrap();
            assert!(loads.join().unwrap());
        });
    }

    fn is_in_memory(trees: &Trees, root: &Path) -> bool {
        lock(&trees.open).get(root).is_some_and(|tree| lock(&tree.state).last.strong_count() > 0)
    }

    fn until(done: impl Fn() -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !done() {
            assert!(std::time::Instant::now() < end, "it did not come about");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_tree_is_in_memory_while_somebody_has_it() {
        let folder = tempfile::tempdir().unwrap();
        build(folder.path());
        let projects = Projects::default();
        projects.put(project(folder.path(), "one"));
        let (trees, root) = (&projects.open()[0], plain(&folder.path().join("one").canonicalize().unwrap()));
        // The server has it read for itself.
        let facts = trees.of(&root).unwrap().unwrap();
        assert!(is_in_memory(trees, &root));
        drop(facts);
        until(|| !is_in_memory(trees, &root));
        // Somebody asks, and has it from then on.
        until(|| matches!(projects.known(&root), Known::Loaded(_)));
        assert!(is_in_memory(trees, &root));
        // A question that runs has it to its end.
        let facts = trees.of(&root).unwrap().unwrap();
        projects.let_go(Asker::UNSEEN);
        assert!(is_in_memory(trees, &root));
        // Whoever comes meanwhile gets the same.
        assert!(Arc::ptr_eq(&facts, &trees.of(&root).unwrap().unwrap()));
        drop(facts);
        until(|| !is_in_memory(trees, &root));
    }

    #[test]
    fn a_tree_whose_folder_goes_leaves_the_memory_at_once() {
        let folder = tempfile::tempdir().unwrap();
        build(folder.path());
        let projects = Projects::default();
        projects.put(project(folder.path(), "one"));
        let trees = &projects.open()[0];
        // Other trees of the same repository in a folder of their own, which nobody opens a further one after.
        let place = plain(&folder.path().canonicalize().unwrap()).join("trees");
        let make = |name: &str| {
            let (root, own) = (place.join(name), folder.path().join("one/.git/worktrees").join(name));
            std::fs::create_dir_all(&own).unwrap();
            std::fs::write(own.join("commondir"), "../..").unwrap();
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(".git"), format!("gitdir: {}", own.display())).unwrap();
            until(|| matches!(projects.known(&root), Known::Loaded(_)));
            let last = lock(&lock(&trees.open)[&root].state).last.clone();
            (root, last)
        };
        let is_gone = |(root, last): &(PathBuf, Weak<Facts>)| {
            last.strong_count() == 0 && !lock(&trees.open).contains_key(root)
        };
        let (one, mut other) = (make("other"), make("further"));
        std::fs::remove_dir_all(&one.0).unwrap();
        until(|| is_gone(&one));
        assert!(!is_gone(&other));
        // The folder they stand in goes as well, and comes again.
        for _ in 0..3 {
            std::fs::remove_dir_all(&place).unwrap();
            until(|| is_gone(&other));
            let again = make("other");
            std::fs::remove_dir_all(&again.0).unwrap();
            until(|| is_gone(&again));
            other = make("further");
        }
    }

    /// Where the system can only be asked anew about all folders at once, as on macOS, what it had not told yet is lost.
    #[test]
    fn a_tree_that_goes_while_nobody_is_told_leaves_when_the_next_folder_is_watched() {
        let (folder, next) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for one in [&folder, &next] {
            build(one.path());
        }
        let (projects, others) = (Projects::default(), Projects::default());
        projects.put(project(folder.path(), "one"));
        others.put(project(next.path(), "one"));
        let root = plain(&folder.path().join("one").canonicalize().unwrap());
        until(|| matches!(projects.known(&root), Known::Loaded(_)));
        gone::miss(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let trees = &projects.open()[0];
        assert!(lock(&trees.open).contains_key(&root));
        until(|| matches!(others.known(&next.path().join("one")), Known::Loaded(_)));
        until(|| !lock(&trees.open).contains_key(&root));
    }

    #[test]
    fn who_loads_does_not_wait_for_who_writes() {
        let folder = tempfile::tempdir().unwrap();
        build(folder.path());
        let trees = project(folder.path(), "one");
        let file = folder.path().join("one-stores").join(STORE);
        Store::open(&file).unwrap().take("Z\ta.cpp\twhole\n".as_bytes()).unwrap();
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(trees.of(&folder.path().join("one")).unwrap().is_some());
        // Another server that starts.
        project(folder.path(), "one");
        // A tree that has written nothing yet goes by what the first one holds.
        let mut other = Store::of_tree(&file, "other", Some("")).unwrap();
        let units = |store: &Store| store.held(store.tree().unwrap()).unwrap().len();
        assert_eq!((other.is_new().unwrap(), units(&other)), (true, 1));
        conn.execute_batch("COMMIT").unwrap();
        other.settle().unwrap();
        assert_eq!((other.is_new().unwrap(), units(&other)), (false, 1));
        other.forget("a.cpp").unwrap();
        assert_eq!(
            (units(&other), units(&Store::open(&file).unwrap())),
            (0, 1),
            "from then on it has its own"
        );
    }

    #[test]
    fn what_an_earlier_server_left_unfinished_goes_when_the_next_one_starts() {
        let folder = tempfile::tempdir().unwrap();
        build(folder.path());
        let tree = folder.path().join("one-stores").join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        // Another project can be opened while the readers of this server write.
        let own = format!("{}.4.tsv", std::process::id());
        let left = ["0.3.tsv", "0.3.list", "0.3.err"];
        let kept = [own.as_str(), "names.list", "names.0123456789abcdef.tsv", "notes.3.tsv"];
        left.iter().chain(&kept).for_each(|file| std::fs::write(tree.join(file), "").unwrap());
        project(folder.path(), "one");
        assert!(left.iter().all(|file| !tree.join(file).exists()));
        assert!(kept.iter().all(|file| tree.join(file).exists()));
    }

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
