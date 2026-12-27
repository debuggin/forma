//! What a change has touched and who depends on it without being touched: where an overlooked place would be.

use super::graph::{Graph, Kind, Why};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// So many untouched places are given for one changed function, type or field.
const PLACES: usize = 6;

/// What a diff has done to one file.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Change {
    /// The changed lines as they are counted after the change, and before it.
    pub new: BTreeSet<usize>,
    pub old: BTreeSet<usize>,
    /// The lines after which new ones came in, as they are counted before the change.
    pub after: BTreeSet<usize>,
    /// The lines it has taken away.
    pub taken: Vec<String>,
    /// There is no file of this name any more.
    pub is_gone: bool,
}

/// What a diff in git's form has changed, by file.
pub(super) fn changes(diff: &str) -> BTreeMap<String, Change> {
    let mut files: BTreeMap<String, Change> = BTreeMap::new();
    let (mut file, mut before, mut line, mut was) = (None, None, 0, 0);
    // How much of the old and the new text a part still has; only outside of a part do lines name files.
    let (mut old, mut new) = (0usize, 0usize);
    for text in diff.lines() {
        if old == 0 && new == 0 {
            let named = |name: &str, side: &str| {
                let name = name.split('\t').next().unwrap_or(name).trim_matches('"');
                (name != "/dev/null").then(|| name.strip_prefix(side).unwrap_or(name).to_string())
            };
            if let Some(name) = text.strip_prefix("--- ") {
                before = named(name, "a/");
            } else if let Some(name) = text.strip_prefix("+++ ") {
                file = named(name, "b/");
                if let (None, Some(gone)) = (&file, &before) {
                    files.entry(gone.clone()).or_default().is_gone = true;
                }
            } else if let Some(name) = text.strip_prefix("rename from ") {
                files.entry(name.trim_matches('"').to_string()).or_default().is_gone = true;
            } else if let Some(part) = text.strip_prefix("@@ -") {
                let mut sides = part.split(' ');
                (was, old) = side(sides.next());
                let is_put_in = old == 0;
                let after = was;
                (line, new) = side(sides.next().and_then(|side| side.strip_prefix('+')));
                // A part that only takes away names the line before.
                line += usize::from(new == 0);
                if let (true, Some(file)) = (is_put_in, &file) {
                    files.entry(file.clone()).or_default().after.insert(after);
                }
            }
            continue;
        }
        let change = file.as_ref().map(|file| files.entry(file.clone()).or_default());
        match text.bytes().next() {
            Some(b'+') => {
                if let Some(change) = change {
                    change.new.insert(line);
                }
                line += 1;
                new = new.saturating_sub(1);
            }
            Some(b'-') => {
                if let Some(change) = change {
                    change.new.insert(line);
                    change.old.insert(was);
                    change.taken.push(text[1..].to_string());
                }
                was += 1;
                old = old.saturating_sub(1);
            }
            Some(b'\\') => {}
            _ => {
                line += 1;
                was += 1;
                old = old.saturating_sub(1);
                new = new.saturating_sub(1);
            }
        }
    }
    files
}

/// The first line and the number of lines of one side of a part.
fn side(text: Option<&str>) -> (usize, usize) {
    let (first, count) = text.map_or(("0", "0"), |text| text.split_once(',').unwrap_or((text, "1")));
    (first.parse().unwrap_or(0), count.parse().unwrap_or(0))
}

impl Graph {
    /// Which functions, types and fields this diff has changed that are used where it has changed nothing.
    pub fn untouched(&self, diff: &str) -> String {
        let changed: BTreeMap<String, BTreeSet<usize>> = changes(diff)
            .into_iter()
            .filter(|(_, change)| !change.is_gone)
            .map(|(file, change)| (file, change.new))
            .collect();
        let mut functions = BTreeSet::new();
        let mut things = BTreeSet::new();
        for (file, lines) in &changed {
            let lines: Vec<usize> = lines.iter().copied().collect();
            functions.extend(self.functions_at(Path::new(file), &lines).into_iter().flatten());
            things.extend(self.things_at(Path::new(file), &lines));
        }
        let touched = |file: u32, line: u32| {
            changed.get(&self.files[file as usize]).is_some_and(|lines| lines.contains(&(line as usize)))
        };
        let mut out = String::new();
        let mut open = 0;
        for function in &functions {
            let mut callers = self.callers(*function).to_vec();
            for base in self.over(*function) {
                callers.extend(self.callers(base).iter().filter(|edge| edge.kind == Kind::Virtual));
            }
            let places = callers
                .iter()
                .filter(|edge| !functions.contains(&edge.source) && !touched(edge.file, edge.line));
            let places = places
                .filter(|edge| edge.source != *function)
                .map(|edge| (edge.source, edge.file, edge.line));
            open += usize::from(self.tell(&mut out, &self.short(*function), "called", places.collect()));
        }
        for thing in &things {
            let uses = self.uses_of(*thing).iter();
            let places = uses.filter(|one| !functions.contains(&one.source) && !touched(one.file, one.line));
            let name = super::answer::last_two(&self.things[thing].name);
            open += usize::from(self.tell(
                &mut out,
                name,
                "used",
                places.map(|one| (one.source, one.file, one.line)).collect(),
            ));
        }
        let unknown: BTreeSet<&str> =
            changed.keys().map(String::as_str).filter(|file| !self.tells_of(file)).collect();
        if !unknown.is_empty() {
            let first: Vec<&str> = unknown.iter().take(PLACES).copied().collect();
            let more = if unknown.len() > PLACES {
                format!(" and {} more", unknown.len() - PLACES)
            } else {
                String::new()
            };
            writeln!(out, "not seen: changed, and no compiler has told of them: {}{more}", first.join(", "))
                .unwrap();
        }
        let all = functions.len() + things.len();
        format!(
            "changed: {all} functions, types and fields; {open} of them are used where nothing is changed\n{out}"
        )
    }

    /// The names under which functions are exported that a diff has changed.
    pub(super) fn exports_in(&self, diff: &str) -> BTreeSet<&str> {
        let functions = changes(diff).into_iter().flat_map(|(file, change)| {
            let lines: Vec<usize> = change.new.into_iter().collect();
            self.functions_at(Path::new(&file), &lines)
        });
        functions.flatten().filter_map(|function| self.exported(function)).collect()
    }

    /// Whether a unit has read this file without an error.
    fn tells_of(&self, file: &str) -> bool {
        let known = self.files.iter().position(|known| known == file).map(|at| at as u32);
        known.is_some_and(|file| {
            self.reads.contains_key(&file)
                && !self
                    .unseen
                    .iter()
                    .any(|one| one.file == file && matches!(one.why, Why::NoReader | Why::Errors))
        })
    }

    fn tell(&self, out: &mut String, name: &str, how: &str, places: BTreeSet<(u32, u32, u32)>) -> bool {
        if places.is_empty() {
            return false;
        }
        let (ours, others): (Vec<_>, Vec<_>) =
            places.into_iter().partition(|(source, ..)| self.of_others(*source).is_none());
        let others: BTreeSet<&str> =
            others.iter().filter_map(|(source, ..)| self.of_others(*source)).collect();
        let sources: BTreeSet<u32> = ours.iter().map(|(source, ..)| *source).collect();
        if sources.is_empty() {
            writeln!(out, "{name} is {how} by {}", super::answer::others(&others)).unwrap();
            return true;
        }
        writeln!(out, "{name} is {how} by {} unchanged:", super::answer::number(sources.len(), "function"))
            .unwrap();
        let mut places: Vec<(bool, String)> = ours
            .into_iter()
            .map(|(source, file, line)| {
                let file = &self.files[file as usize];
                (super::answer::is_test(file), format!(" {file}:{line} {}", self.short(source)))
            })
            .collect();
        places.sort();
        for (_, place) in places.iter().take(PLACES) {
            writeln!(out, "{place}").unwrap();
        }
        if places.len() > PLACES {
            writeln!(out, " and {} more places", places.len() - PLACES).unwrap();
        }
        if !others.is_empty() {
            writeln!(out, " also by {}", super::answer::others(&others)).unwrap();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_counted_as_they_are_after_the_change() {
        let diff = "diff --git a/x.h b/x.h\n--- a/x.h\n+++ b/x.h\n@@ -3,4 +3,4 @@ struct X {\n one\n-two\n+two and\n three\n\n\
                    @@ -20,2 +20,0 @@\n---- a\n-- b\ndiff --git a/y b/y\n--- a/y\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n";
        let mut found = changes(diff);
        let gone = found.remove("y").unwrap();
        assert!(gone.is_gone && gone.new.is_empty());
        let change = found.remove("x.h").unwrap();
        assert_eq!((change.new, change.old), (BTreeSet::from([4, 21]), BTreeSet::from([4, 20, 21])));
        assert!(change.after.is_empty());
        assert_eq!(change.taken, ["two", "--- a", "- b"]);
        assert!(found.is_empty());
    }
}
