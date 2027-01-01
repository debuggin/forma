//! Learns from the system when the folder of a tree is gone, so that its facts leave the memory in the same moment. What is
//! watched is the folder it stands in: that keeps nobody from deleting the tree.

use super::trees::Project;
use notify::event::{EventKind, ModifyKind};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Weak};

/// The one that watches for all projects. It is made when the first tree comes. Its own thread never takes this: whoever
/// has it may be waiting for that thread.
static WATCHER: Mutex<Option<RecommendedWatcher>> = Mutex::new(None);

/// The trees that are watched: the folder they stand in once, for as long as there are any in it. Whoever has this waits for
/// nothing.
static TREES: Mutex<Vec<(PathBuf, Weak<Project>)>> = Mutex::new(Vec::new());

/// Has the project let go of a tree as soon as its folder is gone. Where the system doesn't tell, that is found out when
/// another tree is opened.
pub(super) fn watch(root: &Path, project: &Weak<Project>) {
    let Some(parent) = root.parent() else { return };
    // Whoever comes second finds the folder watched.
    let mut watcher = lock(&WATCHER);
    {
        let mut trees = lock(&TREES);
        if trees.iter().any(|(known, of)| known == root && of.ptr_eq(project)) {
            return;
        }
        let is_watched = trees.iter().any(|(known, _)| known.parent() == Some(parent));
        trees.push((root.to_path_buf(), project.clone()));
        if is_watched {
            return;
        }
    }
    let watched = match &mut *watcher {
        Some(watcher) => {
            // The folder can be another one than when trees stood in it before. A second watch of the same path would leave
            // the first one open.
            let _ = watcher.unwatch(parent);
            watcher.watch(parent, RecursiveMode::NonRecursive)
        }
        None => notify::recommended_watcher(told)
            .and_then(|new| watcher.insert(new).watch(parent, RecursiveMode::NonRecursive)),
    };
    if let Err(error) = watched {
        forget(root, project);
        tracing::warn!("nobody tells when {} is gone: {error}", root.display());
    }
}

/// The project has let go of this tree.
pub(super) fn forget(root: &Path, project: &Weak<Project>) {
    lock(&TREES).retain(|(known, of)| known != root || !of.ptr_eq(project));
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    #[allow(unsafe_code)]
    fn handles() -> u32 {
        let mut count = 0;
        // SAFETY: the number is written there.
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &raw mut count) };
        count
    }

    #[test]
    fn many_trees_of_one_folder_need_one_watch() {
        let folder = tempfile::tempdir().unwrap();
        let before = handles();
        for tree in 0..500 {
            watch(&folder.path().join(tree.to_string()), &Weak::new());
        }
        // Each watch has two, and the tests beside this one have some of their own.
        let more = handles().saturating_sub(before);
        assert!(more < 500, "{more} more");
    }
}
