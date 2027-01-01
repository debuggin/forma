//! Learns from the system when the folder of a tree is gone, so that its facts leave the memory in the same moment. What is
//! watched is the folder it stands in: that keeps nobody from deleting the tree.

use super::trees::Project;
use notify::event::{EventKind, ModifyKind};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Weak};

/// The one that watches for all projects. It is made when the first tree comes.
static WATCHER: Mutex<Option<RecommendedWatcher>> = Mutex::new(None);

/// The trees that are watched. Whoever has this waits for nothing.
static TREES: Mutex<Vec<(PathBuf, Weak<Project>)>> = Mutex::new(Vec::new());

/// Has the project let go of a tree as soon as its folder is gone. Where the system doesn't tell, that is found out when
/// another tree is opened.
pub(super) fn watch(root: &Path, project: &Weak<Project>) {
    let Some(parent) = root.parent() else { return };
    {
        let mut trees = lock(&TREES);
        if trees.iter().any(|(known, of)| known == root && of.ptr_eq(project)) {
            return;
        }
        trees.push((root.to_path_buf(), project.clone()));
    }
    let mut watcher = lock(&WATCHER);
    let watched = match &mut *watcher {
        Some(watcher) => watcher.watch(parent, RecursiveMode::NonRecursive),
        None => notify::recommended_watcher(told)
            .and_then(|new| watcher.insert(new).watch(parent, RecursiveMode::NonRecursive)),
    };
    if let Err(error) = watched {
        tracing::warn!("nobody tells when {} is gone: {error}", root.display());
    }
}

/// Something has changed in a folder with trees.
fn told(event: notify::Result<Event>) {
    let Ok(event) = event else { return };
    if !matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))) {
        return;
    }
    let is_told = |root: &Path| event.paths.iter().any(|path| root.starts_with(path));
    let mut gone = Vec::new();
    lock(&TREES).retain(|(root, project)| {
        let Some(project) = project.upgrade() else { return false };
        let is_gone = is_told(root) && !project.is_there(root);
        if is_gone {
            gone.push((root.clone(), project));
        }
        !is_gone
    });
    gone.into_iter().for_each(|(root, project)| project.leave(&root));
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|broken| broken.into_inner())
}
