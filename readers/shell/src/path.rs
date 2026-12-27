//! A path that a script puts together.

use std::path::Path;

/// The folder of the tree, at the start of a text that is a path.
pub const ROOT: char = '\u{1}';
/// Something nobody knows beforehand.
pub const HOLE: char = '\u{2}';

/// So many values are followed for one text; with more it counts as unknown.
pub const MOST: usize = 12;

/// Every text that the parts give when one value is taken for each.
pub fn joined(parts: Vec<Vec<String>>) -> Vec<String> {
    let mut out = vec![String::new()];
    for part in parts {
        let part = if part.is_empty() { vec![HOLE.to_string()] } else { part };
        if out.len() * part.len() > MOST {
            return vec![HOLE.to_string()];
        }
        out = out.iter().flat_map(|a| part.iter().map(move |b| format!("{a}{b}"))).collect();
        if out.iter().any(|text| text.len() > 4096) {
            return vec![HOLE.to_string()];
        }
    }
    out
}

/// `a/./b/../c` as `a/c`; nothing when it leaves the tree.
pub fn normal(path: &str) -> Option<String> {
    let mut out: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            part => out.push(part),
        }
    }
    Some(out.join("/"))
}

/// `root/a/..` as what it leads to.
pub fn tidy(path: &str) -> Option<String> {
    if let Some(rest) = path.strip_prefix(ROOT) {
        return if rest.contains(HOLE) {
            Some(path.to_string())
        } else {
            normal(rest).map(|path| format!("{ROOT}/{path}"))
        };
    }
    if path.starts_with('/') && !path.contains(HOLE) {
        normal(path).map(|path| format!("/{path}"))
    } else {
        Some(path.to_string())
    }
}

/// The folder a path stands in; nothing for one without a folder.
pub fn above(path: &str) -> Option<String> {
    path.trim_end_matches('/').rsplit_once('/').map(|(folder, _)| folder.to_string())
}

/// The places in the tree a path can mean, seen from the folder of the script and from the root. None when a part of it is
/// unknown or when it leads out of the tree.
pub(crate) fn places(path: &str, script: &str, root: &str) -> Option<Vec<String>> {
    if path.contains([HOLE, '*', '?', '\n']) || path.is_empty() {
        return None;
    }
    if let Some(path) = path.strip_prefix(ROOT) {
        return normal(path).map(|path| vec![path]);
    }
    if Path::new(path).is_absolute() || path.starts_with('/') {
        return from_root(path, root).map(|path| vec![path]);
    }
    let folder = script.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut places: Vec<String> =
        [format!("{folder}/{path}"), path.to_string()].iter().filter_map(|path| normal(path)).collect();
    places.dedup();
    (!places.is_empty()).then_some(places)
}

/// An absolute path as one from the root. On Windows a shell writes `/c/x` for `C:/x`.
fn from_root(path: &str, root: &str) -> Option<String> {
    let mut path = path.to_string();
    if cfg!(windows) {
        let sign = path.as_bytes();
        if sign.len() > 2 && sign[0] == b'/' && sign[1].is_ascii_alphabetic() && sign[2] == b'/' {
            path = format!("{}:{}", sign[1] as char, &path[2..]);
        }
    }
    let begin = path.get(..root.len())?;
    let same = if cfg!(windows) { begin.eq_ignore_ascii_case(root) } else { begin == root };
    let rest = path.get(root.len()..).filter(|rest| same && rest.starts_with('/'))?;
    normal(rest)
}

/// Whether a name fits a text that has holes in it, or the signs `*` and `?`. A text with nothing but holes fits none.
pub(crate) fn fits(pattern: &str, name: &str) -> bool {
    fn go(pattern: &[char], name: &[char]) -> bool {
        match (pattern.first(), name.first()) {
            (None, None) => true,
            (Some(&(HOLE | '*')), _) => {
                go(&pattern[1..], name) || !name.is_empty() && go(pattern, &name[1..])
            }
            (Some('?'), Some(_)) => go(&pattern[1..], &name[1..]),
            (Some(a), Some(b)) if a == b => go(&pattern[1..], &name[1..]),
            _ => false,
        }
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    pattern.iter().any(|sign| *sign != HOLE) && go(&pattern, &name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_seen_from_the_script_and_from_the_root() {
        let places = |path: &str| places(path, "tools/run.sh", "D:/work");
        assert_eq!(places("lib.sh").unwrap(), ["tools/lib.sh", "lib.sh"]);
        assert_eq!(places("../lib.sh").unwrap(), ["lib.sh"], "one step above the root there is nothing");
        assert_eq!(places(&format!("{ROOT}/a/../b.sh")).unwrap(), ["b.sh"]);
        assert_eq!(places(&format!("{ROOT}/{HOLE}/b.sh")), None);
        assert_eq!(places("/etc/profile"), None);
    }

    #[test]
    #[cfg(windows)]
    fn a_drive_is_written_in_two_ways() {
        assert_eq!(places("/d/Work/a.sh", "b.sh", "D:/work").unwrap(), ["a.sh"]);
        assert_eq!(places("D:/workshop/a.sh", "b.sh", "D:/work"), None);
    }

    #[test]
    fn a_text_with_holes_fits_what_it_can_become() {
        assert!(fits(&format!("build_{HOLE}"), "build_all"));
        assert!(!fits(&format!("build_{HOLE}"), "rebuild_all"));
        assert!(!fits(&HOLE.to_string(), "anything"));
    }
}
