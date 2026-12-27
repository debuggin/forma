//! What a change has touched and who depends on it without being touched: where an overlooked place would be.

use super::graph::{Graph, Kind, Why};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// So many untouched places are given for one changed function, type or field.
const PLACES: usize = 6;

/// The lines a diff in git's form has changed, by file, counted as they are after the change.
fn changed(diff: &str) -> BTreeMap<String, BTreeSet<usize>> {
    let mut files: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let (mut file, mut line) = (None, 0);
    // How much of the old and the new text a part still has; only outside of a part do lines name files.
    let (mut old, mut new) = (0usize, 0usize);
    for text in diff.lines() {
        if old == 0 && new == 0 {
            if let Some(name) = text.strip_prefix("+++ ") {
                let name = name.split('\t').next().unwrap_or(name).trim_matches('"');
                file = (name != "/dev/null").then(|| name.strip_prefix("b/").unwrap_or(name).to_string());
            } else if let Some(part) = text.strip_prefix("@@ -") {
                let mut sides = part.split(' ');
                (_, old) = side(sides.next());
                (line, new) = side(sides.next().and_then(|side| side.strip_prefix('+')));
                // A part that only takes away names the line before.
                line += usize::from(new == 0);
            }
            continue;
        }
        let mark = |files: &mut BTreeMap<String, BTreeSet<usize>>| {
            if let Some(file) = &file {
                files.entry(file.clone()).or_default().insert(line);
            }
        };
        match text.bytes().next() {
            Some(b'+') => {
                mark(&mut files);
                line += 1;
                new = new.saturating_sub(1);
            }
            Some(b'-') => {
                mark(&mut files);
                old = old.saturating_sub(1);
            }
            Some(b'\\') => {}
            _ => {
                line += 1;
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
        let changed = changed(diff);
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
            let name = &self.things[thing].name;
            let name = name.rsplitn(3, "::").take(2).collect::<Vec<_>>();
            let name = name.into_iter().rev().collect::<Vec<_>>().join("::");
            open += usize::from(self.tell(
                &mut out,
                &name,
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

    /// Whether a unit has read this file without an error.
    fn tells_of(&self, file: &str) -> bool {
        let known = self.files.iter().position(|known| known == file).map(|at| at as u32);
        known.is_some_and(|file| {
            self.reads.contains_key(&file)
                && !self.unseen.iter().any(|one| one.file == file && one.why != Why::LeftOut)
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
        let found = changed(diff);
        assert_eq!(found, BTreeMap::from([("x.h".to_string(), BTreeSet::from([4, 21]))]));
    }
}
