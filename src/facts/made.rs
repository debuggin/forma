//! What a build has made: files that git leaves out of a tree. Only these are taken from the tree that was built when
//! another tree doesn't have them. Any other file that is not there is gone.

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The rules of a tree, each file of them read once, and what they said.
#[derive(Default)]
pub(super) struct Made {
    rules: HashMap<PathBuf, Gitignore>,
    known: HashMap<String, bool>,
}

impl Made {
    /// Whether git leaves out this file, or a folder it is in. The file need not be there.
    pub fn is(&mut self, root: &Path, file: &str) -> bool {
        if let Some(known) = self.known.get(file) {
            return *known;
        }
        let ends = file.match_indices('/').map(|(end, _)| end).chain([file.len()]);
        // What is in a folder that is left out cannot be taken in again.
        let is_made = ends.into_iter().any(|end| self.is_left_out(root, &file[..end], end < file.len()));
        self.known.insert(file.to_string(), is_made);
        is_made
    }

    fn is_left_out(&mut self, root: &Path, path: &str, is_folder: bool) -> bool {
        let whole = root.join(path);
        // The rules that stand nearest go before those above them.
        for folder in whole.ancestors().skip(1).take_while(|folder| folder.starts_with(root)) {
            let rules = self.rules.entry(folder.to_path_buf()).or_insert_with(|| {
                let mut rules = GitignoreBuilder::new(folder);
                if folder == root {
                    rules.add(root.join(".git/info/exclude"));
                }
                // One without rules has none.
                rules.add(folder.join(".gitignore"));
                rules.build().unwrap_or_else(|_| Gitignore::empty())
            });
            match rules.matched(&whole, is_folder) {
                Match::None => {}
                found => return found.is_ignore(),
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_git_says() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let git = |words: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(root).args(words).output().unwrap().status
        };
        assert!(git(&["init", "-q"]).success());
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::write(root.join(".gitignore"), "/build/\n*.gen.h\n!keep.gen.h\nsrc/made.cpp\n").unwrap();
        std::fs::write(root.join("src/deep/.gitignore"), "*.txt\n!/a.gen.h\n").unwrap();
        std::fs::write(root.join(".git/info/exclude"), "own/\n").unwrap();
        let mut made = Made::default();
        for file in [
            "build/a.h",
            "build/keep.gen.h",
            "src/build/a.h",
            "src/a.gen.h",
            "src/keep.gen.h",
            "src/made.cpp",
            "src/deep/a.gen.h",
            "src/deep/b.gen.h",
            "src/deep/a.txt",
            "src/a.txt",
            "src/own/a.h",
        ] {
            assert_eq!(made.is(root, file), git(&["check-ignore", "-q", file]).success(), "{file}");
        }
    }
}
