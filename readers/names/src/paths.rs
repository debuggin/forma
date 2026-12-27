//! What the readers of files share: a path that is being put together, and the names it stands for in the tree.
use crate::sql::Place;
use crate::tree::{Tree, normal};
use std::collections::BTreeSet;

/// The folder of the checkout, at the start of a text that is a path.
pub const ROOT: char = '\u{1}';
/// Something nobody knows beforehand.
pub const HOLE: char = '\u{2}';

#[derive(Default)]
pub struct Named {
    /// (name in the tree, place). A folder ends in a slash: it stands for everything in it.
    pub uses: BTreeSet<(String, Place)>,
    /// What is known of a path that is put together at run time.
    pub open: BTreeSet<(String, Place)>,
    /// A file that a list names and that isn't in the tree.
    pub absent: BTreeSet<(String, Place)>,
}

impl Named {
    /// A path from the root: the tree's file or folder, or, when git holds neither, the path of something made in the checkout.
    pub fn path(&mut self, tree: &Tree, path: &str, at: &Place) {
        let Some(p) = normal(path).filter(|p| !p.is_empty()) else { return };
        if tree.folders.contains(&p) {
            self.uses.insert((format!("{p}/"), at.clone()));
        } else if tree.paths.contains(&p) || made(tree, &p) {
            self.uses.insert((p, at.clone()));
        } else {
            self.absent.insert((p, at.clone()));
        }
    }
    /// A text that begins at the root, whole or in part.
    pub fn rooted(&mut self, tree: &Tree, text: &str, at: &Place) -> bool {
        let Some(rest) = text.strip_prefix(ROOT) else { return false };
        if !rest.is_empty() && !rest.starts_with(['/', '\\']) {
            return false;
        }
        let rest = rest.replace('\\', "/");
        if let Some(i) = rest.find(HOLE) {
            // The folder is known as far as it is whole.
            let known = rest[..i].rfind('/').map_or("", |j| &rest[..j]).trim_matches('/');
            if !known.is_empty() {
                self.open.insert((shown(&rest), at.clone()));
            }
        } else if rest.contains(['*', '?']) {
            self.pattern(tree, rest.trim_matches('/'), at);
        } else if !rest.contains([ROOT, '\n', ' ', ':', ';', '"', '|', '<', '>', '$', '%']) {
            self.path(tree, &rest, at);
        }
        true
    }
    /// Every file and folder a pattern names.
    pub fn pattern(&mut self, tree: &Tree, pattern: &str, at: &Place) {
        let mut any = false;
        for p in tree.paths.iter().filter(|p| fits(pattern, p)) {
            self.uses.insert((p.clone(), at.clone()));
            any = true;
        }
        for p in tree.folders.iter().filter(|p| fits(pattern, p)) {
            self.uses.insert((format!("{p}/"), at.clone()));
            any = true;
        }
        if !any {
            self.open.insert((pattern.to_string(), at.clone()));
        }
    }
}

/// Whether a path that git doesn't hold may be made by the build: it stands in a top folder that git doesn't hold either.
pub fn made(tree: &Tree, p: &str) -> bool {
    p.split_once('/').is_some_and(|(top, _)| !tree.folders.contains(top))
}

pub fn shown(s: &str) -> String {
    s.replace(HOLE, "...").replace(ROOT, "")
}

/// `*` and `?` within one name, `**` over any number of folders.
pub fn fits(pattern: &str, path: &str) -> bool {
    fn name(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => name(&p[1..], s) || !s.is_empty() && name(p, &s[1..]),
            (Some(b'?'), Some(_)) => name(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a == b => name(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn go(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => go(&p[1..], s) || !s.is_empty() && go(p, &s[1..]),
            (Some(a), Some(b)) => name(a.as_bytes(), b.as_bytes()) && go(&p[1..], &s[1..]),
            _ => false,
        }
    }
    go(&pattern.split('/').collect::<Vec<_>>(), &path.split('/').collect::<Vec<_>>())
}

pub fn folder(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |x| x.0)
}
