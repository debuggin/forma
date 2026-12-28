//! What a change has touched and who depends on it without being touched: where an overlooked place would be.

use super::answer::{Location, Place, innermost, word};
use super::graph::{Graph, Kind, Lines, Why};
use super::states::Told;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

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
    /// The last old line of each part, and how many more lines there are up to it since the change.
    parts: Vec<(usize, isize)>,
}

impl Change {
    /// Where an old line that is still there stands now.
    fn now(&self, line: usize) -> usize {
        let part = self.parts.iter().rev().find(|(end, _)| *end < line);
        part.map_or(line, |(_, more)| line.saturating_add_signed(*more))
    }
}

/// The changed files before and after the change, by their path.
#[derive(Default)]
pub struct Both {
    /// The SHA-256 of each.
    pub was: HashMap<String, String>,
    pub now: HashMap<String, String>,
    /// The names of the functions and types a change is in, by the text alone.
    pub names: HashMap<String, BTreeSet<String>>,
}

/// In which state of a file a fact on it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum State {
    Now,
    Was,
    /// Neither: as it was for a while between.
    Between,
}

/// What a change has changed of what is known, each with the state it is known in.
#[derive(Default)]
pub(super) struct Changed {
    pub functions: BTreeMap<u32, State>,
    pub things: BTreeMap<u32, State>,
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
                    file.clone_from(&before);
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
                if let Some(file) = file.as_ref().filter(|file| files.get(*file).is_none_or(|it| !it.is_gone))
                {
                    let change = files.entry(file.clone()).or_default();
                    if is_put_in {
                        change.after.insert(after);
                    }
                    let so_far = change.parts.last().map_or(0, |(_, more)| *more);
                    let end = if is_put_in { after } else { was + old - 1 };
                    change.parts.push((end, so_far + new as isize - old as isize));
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
                    change.old.insert(was);
                    if !change.is_gone {
                        change.new.insert(line);
                        change.taken.push(text[1..].to_string());
                    }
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
    /// In which state of its file a fact was read.
    fn state(&self, file: u32, told: Told, both: &Both) -> State {
        let path = &self.files[file as usize];
        let Some(read) = self.states.state(file, told) else { return State::Now };
        match (both.now.get(path), both.was.get(path)) {
            (Some(now), _) if now == read => State::Now,
            (_, Some(was)) if was == read => State::Was,
            (None, None) => State::Now,
            _ => State::Between,
        }
    }

    /// The changed files that are known only as they were for a while between. There only names can tell what was changed.
    pub(super) fn between(&self, changes: &BTreeMap<String, Change>, both: &Both) -> Vec<String> {
        let is_between = |path: &&String| {
            let Some(file) = self.number(Path::new(path)) else { return false };
            let functions = self.in_file.get(&file).into_iter().flatten();
            let things = self.things_in.get(&file).into_iter().flatten();
            let mut told = functions
                .map(|id| self.functions[*id as usize].told)
                .chain(things.map(|id| self.things[id].told));
            told.any(|told| self.state(file, told, both) == State::Between)
        };
        changes.keys().filter(is_between).cloned().collect()
    }

    /// What these changes are in. A function or type that is known only from before is looked for by the old lines: it may
    /// be gone, have another signature, or stand in what no longer compiles.
    pub(super) fn changed(&self, changes: &BTreeMap<String, Change>, both: &Both) -> Changed {
        let mut changed = Changed::default();
        for (path, change) in changes {
            let Some(file) = self.number(Path::new(path)) else { continue };
            for state in [State::Now, State::Was, State::Between] {
                let is_named = |name: &str| both.names.get(path).is_some_and(|names| names.contains(name));
                let language = self.language(file);
                let declared = self.declared.get(&file).into_iter().flatten().copied();
                let here: Vec<Lines> = self
                    .written(file)
                    .chain(declared)
                    .filter(|one| self.state(file, one.told, both) == state)
                    .collect();
                let around = |lines: &BTreeSet<usize>| -> Vec<&Lines> {
                    lines.iter().filter_map(|line| innermost(&here, *line)).collect()
                };
                let found = match state {
                    State::Now => around(&change.new),
                    // A renamed file is gone too, and the diff has not a line of it.
                    State::Was if change.is_gone => here.iter().collect(),
                    State::Was => {
                        // Lines that came in between two others are in what holds both.
                        let between = change.after.iter().filter_map(|after| {
                            innermost(&here, *after).filter(|one| one.last as usize > *after)
                        });
                        around(&change.old).into_iter().chain(between).collect()
                    }
                    State::Between => here
                        .iter()
                        .filter(|one| is_named(word(language, &self.functions[one.function as usize].name)))
                        .collect(),
                };
                for one in found {
                    // As it is now counts more than as it was.
                    changed.functions.entry(one.function).or_insert(state);
                }
                let things = self.things_in.get(&file).into_iter().flatten().copied();
                let things = things.filter(|id| {
                    let it = &self.things[id];
                    self.state(file, it.told, both) == state
                        && match state {
                            State::Now => change.new.contains(&(it.line as usize)),
                            State::Was => change.old.contains(&(it.line as usize)),
                            State::Between => is_named(word(language, &it.name)),
                        }
                });
                changed.things.extend(things.map(|id| (id, state)));
            }
        }
        changed
    }

    /// Which functions, types and fields a diff in git's form has changed that are used where it has changed nothing.
    pub fn untouched(&self, diff: &str, both: &Both) -> String {
        let changes = changes(diff);
        self.untouched_by(&changes, &self.changed(&changes, both), both)
    }

    pub(super) fn untouched_by(
        &self,
        changes: &BTreeMap<String, Change>,
        changed: &Changed,
        both: &Both,
    ) -> String {
        // Where a use stands now, unless the change is in its line.
        let place = |source: u32, file: u32, line: u32, told: Told| {
            let Some(change) = changes.get(&self.files[file as usize]) else {
                return Some((source, file, line));
            };
            let at = line as usize;
            match self.state(file, told, both) {
                State::Now => (!change.new.contains(&at)).then_some((source, file, line)),
                State::Was => (!change.old.contains(&at)).then_some((source, file, change.now(at) as u32)),
                State::Between => Some((source, file, line)),
            }
        };
        // Who uses what is as it was may not fit any more, also when something else was changed there.
        let is_changed =
            |source: u32, state: State| state == State::Now && changed.functions.contains_key(&source);
        // The call and the function it stands in may have been read from different files or states.
        let here = |source: u32| {
            let mut at = self.location(source);
            let it = &self.functions[source as usize];
            if let Some(change) = changes.get(at.file)
                && self.state(it.file, it.told, both) == State::Was
            {
                at.first = change.now(at.first as usize) as u32;
                at.last = change.now(at.last as usize) as u32;
            }
            at
        };
        let mut out = String::new();
        let mut open = 0;
        let mut told: HashSet<(u32, u32)> = HashSet::new();
        for (function, state) in &changed.functions {
            let mut callers = self.callers(*function).to_vec();
            for base in self.over(*function) {
                callers.extend(self.callers(base).iter().filter(|edge| edge.kind == Kind::Virtual));
            }
            let places: BTreeSet<(u32, u32, u32)> = callers
                .iter()
                .filter(|edge| edge.source != *function && !is_changed(edge.source, *state))
                .filter_map(|edge| place(edge.source, edge.file, edge.line, edge.told))
                .collect();
            told.extend(places.iter().map(|(_, file, line)| (*file, *line)));
            let names = self.language(self.functions[*function as usize].file)
                == Some(super::Language::TypeScript)
                && callers.iter().any(|edge| edge.kind == Kind::Names);
            let how = if names { "used" } else { "called" };
            let name = self.location(*function).full();
            open += usize::from(self.tell(&mut out, &name, *state, how, places, here));
        }
        for (thing, state) in &changed.things {
            let uses = self.uses_of(*thing).iter().filter(|one| !is_changed(one.source, *state));
            let places = uses.filter_map(|one| place(one.source, one.file, one.line, one.told)).collect();
            let name = super::answer::last_two(&self.things[thing].name);
            open += usize::from(self.tell(&mut out, name, *state, "used", places, here));
        }
        out += &self.with_errors(changes, changed, &told);
        let there = changes.iter().filter(|(_, change)| !change.is_gone).map(|(file, _)| file.as_str());
        let mut silent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for file in there {
            if let Some(why) = self.silent(file) {
                silent.entry(why).or_default().push(file);
            }
        }
        for (why, files) in silent {
            writeln!(out, "{why}: {}", files.join(", ")).unwrap();
        }
        // The same one can be known as it was and as it is.
        let functions = changed.functions.keys().map(|id| {
            let it = &self.functions[*id as usize];
            (self.language(it.file), it.name.as_str())
        });
        let things = changed.things.keys().map(|id| (self.things[id].file, self.things[id].name.as_str()));
        let all = functions.collect::<BTreeSet<_>>().len() + things.collect::<BTreeSet<_>>().len();
        format!(
            "changed: {all} functions, types and fields; {open} of them are used where nothing is changed\n{out}"
        )
    }

    /// Where the names of what was changed stand in files that no compiler has ever read without an error.
    fn with_errors(
        &self,
        changes: &BTreeMap<String, Change>,
        changed: &Changed,
        told: &HashSet<(u32, u32)>,
    ) -> String {
        let names: HashSet<&str> = changed
            .functions
            .keys()
            .map(|id| {
                let it = &self.functions[*id as usize];
                word(self.language(it.file), &it.name)
            })
            .collect();
        let mut places = Vec::new();
        for unseen in &self.unseen {
            if unseen.why != Why::Errors || self.states.is_kept(unseen.file) {
                continue;
            }
            let Some(language) = self.language(unseen.file) else { continue };
            let path = &self.files[unseen.file as usize];
            for (line, text) in (1..).zip(unseen.text.lines()) {
                let is_touched =
                    || changes.get(path).is_some_and(|change| change.new.contains(&(line as usize)));
                let code = text.split(language.comment()).next().unwrap_or_default();
                let mut words = code.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                if let Some(name) = words.find(|word| names.contains(word))
                    && !told.contains(&(unseen.file, line))
                    && !is_touched()
                {
                    places.push(format!("{path}:{line} {name}"));
                }
            }
        }
        if places.is_empty() {
            return String::new();
        }
        places.sort();
        format!("not settled: the same names stand in files read only with errors: {}\n", places.join(", "))
    }

    /// The names under which changed functions are exported.
    pub(super) fn exports_in(&self, changed: &Changed) -> BTreeSet<&str> {
        changed.functions.keys().filter_map(|function| self.exported(*function)).collect()
    }

    /// Why no unit has read a changed file without an error.
    fn silent(&self, file: &str) -> Option<&'static str> {
        const NOBODY: Option<&str> = Some("not seen: changed, and no compiler has told of them");
        let Some(file) = self.files.iter().position(|known| known == file) else { return NOBODY };
        let file = file as u32;
        let mut here = self.unseen.iter().filter(|one| one.file == file).map(|one| one.why);
        if here.clone().any(|why| why == Why::Errors) {
            return Some("with errors for the compiler as it is now, so what is new there is not known");
        }
        if !self.reads.contains_key(&file) || here.any(|why| why == Why::NoReader) { NOBODY } else { None }
    }

    fn tell<'a>(
        &'a self,
        out: &mut String,
        name: &str,
        state: State,
        how: &str,
        places: BTreeSet<(u32, u32, u32)>,
        here: impl Fn(u32) -> Location<'a>,
    ) -> bool {
        if places.is_empty() {
            return false;
        }
        let name = match state {
            State::Now => name.to_string(),
            State::Was => format!("{name}, as it was before the change,"),
            State::Between => format!("{name}, as it was when it was last read,"),
        };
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
        // Those of one function stand together, tests last.
        let mut places: BTreeMap<Place<'_>, BTreeSet<u32>> = BTreeMap::new();
        for (source, file, line) in ours {
            let file = self.files[file as usize].as_str();
            let first = self.functions[source as usize].first;
            places.entry((super::answer::is_test(file), file, first, source)).or_default().insert(line);
        }
        let places = places.iter().map(|((_, file, _, source), lines)| here(*source).at(file, lines));
        super::answer::by_file(out, places);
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
        assert_eq!(gone.old, BTreeSet::from([1]));
        let change = found.remove("x.h").unwrap();
        assert_eq!((change.new, change.old), (BTreeSet::from([4, 21]), BTreeSet::from([4, 20, 21])));
        assert!(change.after.is_empty());
        assert_eq!(change.taken, ["two", "--- a", "- b"]);
        assert!(found.is_empty());
    }
}
