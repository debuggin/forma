//! Give the places first. Spend the rest of the answer on whole definitions and their connections.

use crate::calls::{Connections, TREES, tied};
use crate::facts::{Language, NAMES, Written};
use crate::find::{Counted, Counts, Finder, Found, Line, Place};
use crate::holders::{Holder, at, is_in_type, known, language};
use anyhow::{Result, bail};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// An agent's program cuts off or puts away a longer answer. Count UTF-8 bytes so
/// the complete reply fits even for clients that measure bytes.
pub const LONGEST: usize = 30_000;
/// So many files are named with their counts; beyond that, folders.
const MOST_FILES: usize = 60;
/// So many files are read at once.
const AT_ONCE: usize = 32;

pub struct Question {
    pub finder: Finder,
    pub place: Place,
    /// Hits to show at most.
    pub limit: Option<usize>,
    /// Only the files with their counts.
    pub only_files: bool,
    /// When the call began that this is asked in.
    pub since: Instant,
}

/// One file as it was read for the answer.
pub(crate) struct Shown {
    pub file: PathBuf,
    pub found: Found,
    text: Arc<str>,
    holders: Arc<Vec<Holder>>,
}

impl Shown {
    pub fn new(file: PathBuf, text: impl Into<Arc<str>>, found: Found) -> Self {
        let text = text.into();
        let holders = language(&file).map(|lang| known(lang, text.as_bytes())).unwrap_or_default();
        Self { file, found, text, holders }
    }

    fn holder(&self, line: &Line) -> Option<&Holder> {
        at(&self.holders, line.number).filter(|h| h.code)
    }
}

impl Question {
    pub(crate) fn answer(&self, unwanted: &AtomicBool) -> Result<Answer> {
        let counts = self.finder.count(&self.place, unwanted)?;
        crate::calls::discover(&self.place.paths, Some(&counts.files));
        self.show(counts, unwanted)
    }

    fn show(&self, mut counts: Counts, unwanted: &AtomicBool) -> Result<Answer> {
        let root = self.place.root();
        let mut shown = Vec::new();
        if !self.only_files {
            let mut room = self.limit.unwrap_or(usize::MAX);
            let mut size = 0;
            let mut next = 0;
            while next < counts.files.len() && room > 0 && size < LONGEST {
                if unwanted.load(Ordering::Relaxed) {
                    bail!("nobody waits for the answer");
                }
                let some = &counts.files[next..counts.files.len().min(next + AT_ONCE)];
                let read = some.par_iter().map(|file| self.read(file));
                for file in read.collect::<Vec<_>>() {
                    match file {
                        Ok(mut file) => {
                            select(&mut file.found, &mut room, &mut size);
                            shown.push(file);
                            next += 1;
                            if room == 0 || size >= LONGEST {
                                break;
                            }
                        }
                        Err(error) => {
                            let gone = counts.files.remove(next);
                            counts.unread.push(format!("{}: {error:#}", slashes(&gone.path)));
                        }
                    }
                }
            }
        }
        let mut answer = Answer::new(counts, root);
        if self.only_files {
            list(&mut answer.start, &answer.files, &answer.root);
            answer.files.clear();
        } else {
            answer.lines(&shown, !self.finder.is_only_match(), self.since);
        }
        Ok(answer)
    }

    fn read(&self, file: &Counted) -> Result<Shown> {
        let bytes = std::fs::read(&file.path)?;
        let found = self.finder.lines(&file.path, file.named, &bytes)?;
        let text: Arc<str> = String::from_utf8_lossy(&bytes).as_ref().into();
        Ok(Shown::new(file.path.clone(), text, found))
    }
}

/// A limit counts hits, not the lines in a syntax match or its context.
fn select(found: &mut Found, room: &mut usize, size: &mut usize) {
    let mut keep = 0;
    for line in &found.lines {
        if *size >= LONGEST || line.begins > 0 && *room == 0 {
            break;
        }
        *room = room.saturating_sub(line.begins);
        *size += line.text.len() + line.number.ilog10() as usize + 3;
        keep += 1;
    }
    found.lines.truncate(keep);
}

/// End of a printed line, and how much of its file has been shown there.
struct Mark {
    end: usize,
    file: usize,
    hits: usize,
}

/// What could replace a group of lines if there is room. Ask for the full facts only then.
struct Detail {
    range: Range<usize>,
    file: usize,
    first: usize,
    last: usize,
    /// Who calls it, and where its name stands in code that is not read.
    brief: [String; 2],
    /// The brief says who calls a function.
    is_told: bool,
    /// There was no room for all of it.
    is_cut: bool,
    body: Option<String>,
}

impl Detail {
    fn len(&self) -> usize {
        self.brief.iter().map(String::len).sum()
    }
}

#[derive(Default)]
pub(crate) struct Answer {
    pub start: String,
    root: PathBuf,
    files: Vec<Counted>,
    text: String,
    marks: Vec<Mark>,
    details: Vec<Detail>,
    end: String,
    selected: bool,
    connections: Connections,
}

impl Answer {
    pub fn success(&self) -> bool {
        !self.start.starts_with("No hits") && self.end.is_empty()
    }

    pub fn plain(start: String) -> Self {
        Self { start, ..Self::default() }
    }

    pub fn new(counts: Counts, root: PathBuf) -> Self {
        let hits: usize = counts.files.iter().map(|file| file.hits).sum();
        let mut out = String::new();
        if hits == 0 {
            write!(out, "No hits in {}", number(counts.searched, "file")).unwrap();
        } else {
            let files = number(counts.files.len(), "file");
            write!(out, "{} in {files}, from {}", number(hits, "hit"), slashes(&root)).unwrap();
        }
        out.push('\n');
        if let Some(projects) = TREES.get().filter(|projects| projects.lacks()) {
            let mut told = std::collections::BTreeSet::new();
            for file in &counts.files {
                if let Some(language) = Language::of(&file.path) {
                    let notice = projects.notice(&file.path, Some(language));
                    told.extend(notice.lines().map(str::to_owned));
                }
            }
            for notice in told {
                writeln!(out, "{notice}").unwrap();
            }
        }
        let start = std::mem::take(&mut out);
        if !counts.unread.is_empty() {
            writeln!(out, "Not read:").unwrap();
            for unread in counts.unread.iter().take(MOST_FILES) {
                writeln!(out, "{unread}").unwrap();
            }
            if let Some(more) = counts.unread.len().checked_sub(MOST_FILES + 1) {
                writeln!(out, "and {} more", more + 1).unwrap();
            }
        }
        Self { start, root, files: counts.files, end: out, ..Self::default() }
    }

    /// A read or a pipe has already chosen its lines. It gets the same facts as a search.
    pub fn selected(shown: &[Shown], root: PathBuf, since: Instant) -> Self {
        let files = shown
            .iter()
            .map(|file| Counted { path: file.file.clone(), hits: file.found.hits, named: true })
            .collect();
        let mut answer = Self::new(Counts { files, ..Counts::default() }, root);
        answer.selected = true;
        let lines: usize = shown.iter().map(|file| file.found.hits).sum();
        answer.start = if shown.iter().all(|s| s.file.as_os_str().is_empty()) {
            String::new()
        } else {
            let notice = answer.start.split_once('\n').map_or("", |(_, rest)| rest);
            format!("{}, from {}\n{notice}", number(lines, "line"), slashes(&answer.root))
        };
        answer.lines(shown, false, since);
        answer
    }

    fn lines(&mut self, shown: &[Shown], expand: bool, since: Instant) {
        let (behind, callers, connections) = callers_of(shown, since);
        self.start += &behind;
        self.connections = connections;
        for (index, file) in shown.iter().enumerate() {
            let name = slashes(file.file.strip_prefix(&self.root).unwrap_or(&file.file));
            if file.found.binary {
                writeln!(self.text, "{name}\n no text, but it has a hit").unwrap();
                self.marks.push(Mark { end: self.text.len(), file: index, hits: file.found.hits });
                continue;
            }
            let lines = &file.found.lines;
            let mut source = Vec::new();
            let mut hits = 0;
            let mut first = 0;
            let mut outside = false;
            let mut untold = Vec::new();
            while first < lines.len() {
                if self.text.len() >= LONGEST {
                    return;
                }
                let holder = file.holder(&lines[first]);
                let mut next = first + 1;
                while next < lines.len() && file.holder(&lines[next]) == holder {
                    next += 1;
                }
                if first == 0 && !name.is_empty() {
                    writeln!(self.text, "{name}").unwrap();
                }
                let group = &lines[first..next];
                let mut body = None;
                let mut brief = [String::new(), String::new()];
                let mut is_told = false;
                let mut hint = String::new();
                if let Some(h) = holder {
                    writeln!(self.text, " in {} {}-{}", h.name, h.first, h.last).unwrap();
                    let hit = group.iter().any(|l| l.hit);
                    // An inner definition has its own hits and connections.
                    let separate = (first == 0 || lines[first - 1].number < h.from)
                        && (next == lines.len() || lines[next].number > h.last);
                    if source.is_empty() {
                        source.extend(file.text.lines());
                    }
                    if hit && expand && separate {
                        body = full(&source, h, group);
                    }
                    let summary = callers.get(&(index, h.first, h.last));
                    is_told = summary.is_some();
                    if let Some(summary) = summary {
                        let at = summary.find(NAMES).unwrap_or(summary.len());
                        brief = [summary[..at].to_string(), summary[at..].to_string()];
                    }
                    let complete = group
                        .iter()
                        .filter(|l| l.number >= h.first)
                        .map(|l| (l.number, Some(l.text.as_str())))
                        .eq((h.first..=h.last).map(|n| (n, source.get(n - 1).copied())));
                    if h.function && !complete {
                        hint = format!(
                            " searches: sed -n '{},{}p' -- '{}'\n",
                            h.first,
                            h.last,
                            slashes(&file.file).replace('\'', "'\\''")
                        );
                        brief[0] += &hint;
                    }
                    outside = true;
                } else {
                    if outside {
                        self.text += " outside\n";
                    }
                    untold.extend(group.iter().filter(|l| l.hit).map(|l| l.number));
                }
                let start = self.text.len();
                let mut last = 0;
                for line in group {
                    let sign = if line.hit { ':' } else { '-' };
                    if last != 0 && line.number > last + 1 && expand && group.iter().any(|l| !l.hit) {
                        self.text += "--\n";
                    }
                    if line.number == 0 {
                        writeln!(self.text, "{}", line.text).unwrap();
                    } else {
                        writeln!(self.text, "{}{sign}{}", line.number, line.text).unwrap();
                    }
                    hits += line.begins;
                    self.marks.push(Mark { end: self.text.len(), file: index, hits });
                    last = line.number;
                }
                if let Some(h) = holder {
                    if !expand {
                        body = Some(hint + &self.text[start..]);
                    }
                    self.details.push(Detail {
                        range: start..self.text.len(),
                        file: index,
                        first: h.first,
                        last: h.last,
                        brief,
                        is_told,
                        is_cut: false,
                        body,
                    });
                }
                first = next;
            }
            if !file.file.as_os_str().is_empty()
                && !untold.is_empty()
                && let Some(names) = tied(&file.file, &untold, since)
            {
                self.text += &names;
            }
        }
    }

    fn rest(&self, shown: usize) -> String {
        let (file, hits) = shown.checked_sub(1).map_or((0, 0), |n| {
            let mark = &self.marks[n];
            (mark.file, mark.hits)
        });
        let mut rest = self.files[file..].to_vec();
        if let Some(first) = rest.first_mut() {
            first.hits = first.hits.saturating_sub(hits);
            if first.hits == 0 {
                rest.remove(0);
            }
        }
        let mut out = String::new();
        if !rest.is_empty() {
            let hits = rest.iter().map(|file| file.hits).sum();
            let what = if self.selected { "line" } else { "hit" };
            writeln!(out, "Not shown: {} in {}", number(hits, what), number(rest.len(), "file")).unwrap();
            list(&mut out, &rest, &self.root);
        }
        out
    }

    /// Leave room for the exact account of what didn't fit, at a line boundary.
    fn fit(&mut self, room: usize) {
        let mut n = self.marks.len();
        loop {
            let rest = self.rest(n);
            let available = room.saturating_sub(self.start.len() + rest.len() + self.end.len());
            if self.text.len() <= available || n == 0 {
                self.end = rest + &self.end;
                break;
            }
            n = self.marks[..n].partition_point(|m| m.end <= available);
            self.text.truncate(n.checked_sub(1).map_or(0, |i| self.marks[i].end));
        }
    }

    fn len(&self) -> usize {
        self.start.len() + self.text.len() + self.end.len()
    }

    pub fn render(self, since: Instant) -> String {
        render(vec![self], since)
    }
}

/// One budget across the list. Short answers leave their share for longer ones.
/// Finish fitting all requested lines before including any extra source.
pub(crate) fn render(mut answers: Vec<Answer>, since: Instant) -> String {
    let without = |count: usize| {
        format!(
            "Not shown, for the answer is full: who calls {count} of the functions, or where else their names stand. Ask for fewer files or lines.\n"
        )
    };
    // Silence would say that nobody calls them. The room for the note is needed only when not all fits.
    let briefs = |answer: &Answer| answer.details.iter().map(Detail::len).sum::<usize>();
    let all: usize = answers.iter().map(|answer| answer.len() + briefs(answer)).sum();
    let told = answers.iter().flat_map(|answer| &answer.details).filter(|detail| detail.is_told).count();
    let mut room = if all > LONGEST && told > 0 { LONGEST - without(told).len() } else { LONGEST };
    let mut order: Vec<_> = (0..answers.len()).collect();
    order.sort_by_key(|&i| answers[i].len());
    for (at, &index) in order.iter().enumerate() {
        let share = room / (answers.len() - at);
        answers[index].fit(share);
        room = room.saturating_sub(answers[index].len());
    }
    // Never lose a requested place to an annotation, even in a large batch.
    for answer in &mut answers {
        answer.details.retain(|d| d.range.end <= answer.text.len());
    }
    // Who calls each function goes before where names stand, and the short before the long,
    // so that as many as possible are there.
    let mut details: Vec<_> = answers.iter_mut().flat_map(|answer| &mut answer.details).collect();
    for part in 0..2 {
        details.sort_by_key(|detail| detail.brief[part].len());
        for detail in &mut details {
            let len = detail.brief[part].len();
            if len <= room {
                room -= len;
            } else {
                // Names alone would look like all there is.
                detail.brief[part..].iter_mut().for_each(String::clear);
                detail.is_cut = detail.is_told;
            }
        }
    }
    let mut out = String::new();
    let mut untold = 0;
    for answer in answers {
        out += &answer.start;
        let mut last = 0;
        for detail in answer.details {
            out += &answer.text[last..detail.range.start];
            last = detail.range.start;
            let available = room + detail.range.len() + detail.len();
            if let Some(body) = detail.body.filter(|body| body.len() <= available) {
                let file = &answer.files[detail.file].path;
                let facts = answer.connections.calls(file, detail.first, detail.last, since);
                let facts = facts.unwrap_or_default();
                if body.len() + facts.len() <= available {
                    room = available - body.len() - facts.len();
                    out += &body;
                    out += &facts;
                    last = detail.range.end;
                    continue;
                }
            }
            untold += usize::from(detail.is_cut);
            out += &detail.brief.concat();
        }
        out += &answer.text[last..];
        out += &answer.end;
    }
    if untold > 0 {
        out += &without(untold);
    }
    // Even the command names, warnings or file list alone can exceed the client's room.
    if out.len() > LONGEST {
        let note = "Not shown: the rest of the answer. Ask for fewer files or lines.\n";
        let end = out.floor_char_boundary(LONGEST - note.len());
        out.truncate(out[..end].rfind('\n').map_or(0, |at| at + 1));
        out += note;
    }
    out
}

fn full(source: &[&str], holder: &Holder, group: &[Line]) -> Option<String> {
    let mut out = String::new();
    let mut hits = group.iter().filter(|l| l.hit).peekable();
    for number in holder.from..=holder.last {
        let sign = if hits.next_if(|l| l.number == number).is_some() { ':' } else { '-' };
        writeln!(out, "{number}{sign}{}", source.get(number - 1)?).unwrap();
        if out.len() > LONGEST {
            return None;
        }
    }
    Some(out)
}

/// By the number of the file and the lines of the function who calls it.
type Callers = HashMap<(usize, usize, usize), String>;

/// All that is known of the functions and types with hits, looked up in one pass, with the short form and the notice
/// about missing facts.
fn callers_of(files: &[Shown], since: Instant) -> (String, Callers, Connections) {
    let mut keys = Vec::new();
    let mut asked = Vec::new();
    for (i, file) in files.iter().enumerate() {
        for line in file.found.lines.iter().filter(|line| line.hit) {
            let Some(holder) = file.holder(line) else {
                continue;
            };
            let key = (i, holder.first, holder.last);
            if keys.last() == Some(&key) {
                continue;
            }
            keys.push(key);
            asked.push(Written {
                file: file.file.clone(),
                first: holder.first,
                last: holder.last,
                name: holder.name.clone(),
                is_function: holder.function,
                is_in_type: is_in_type(&file.holders, holder),
            });
        }
    }
    if asked.is_empty() {
        return Default::default();
    }
    let connections = Connections::new(asked, since);
    let (behind, told) = connections.callers();
    let callers = keys.into_iter().zip(told).filter_map(|(key, told)| Some((key, told?))).collect();
    (behind, callers, connections)
}

/// The files with their counts, or the folders when there are too many.
fn list(out: &mut String, files: &[Counted], root: &Path) {
    let paths: Vec<(String, usize)> = files
        .iter()
        .map(|file| (slashes(file.path.strip_prefix(root).unwrap_or(&file.path)), file.hits))
        .collect();
    if paths.len() <= MOST_FILES {
        for (path, hits) in paths {
            writeln!(out, "{path}:{hits}").unwrap();
        }
        return;
    }
    // As deep into the folders as there is room for.
    let folders = |depth: usize| {
        let mut folders: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for (path, hits) in &paths {
            let parts: Vec<&str> = path.split('/').collect();
            let folder = parts[..parts.len() - 1].iter().take(depth);
            let folder: String = folder.map(|part| format!("{part}/")).collect();
            let count = folders.entry(folder).or_default();
            count.0 += hits;
            count.1 += 1;
        }
        folders
    };
    let mut best = folders(0);
    for depth in 1..32 {
        let deeper = folders(depth);
        if deeper.len() > MOST_FILES || deeper.len() == best.len() && depth > 8 {
            break;
        }
        best = deeper;
    }
    for (folder, (hits, count)) in best {
        let folder = if folder.is_empty() { "./" } else { &folder };
        writeln!(out, "{folder} {} in {}", number(hits, "hit"), number(count, "file")).unwrap();
    }
}

fn number(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

fn slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) { path.replace('\\', "/") } else { path.into_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::Lines;

    #[test]
    fn callers_that_do_not_fit_are_counted() {
        let detail = |at: usize, (brief, names): (usize, usize)| Detail {
            range: at..at + 5,
            file: 0,
            first: 1,
            last: 1,
            brief: ["x".repeat(brief) + "\n", "n".repeat(names) + "\n"],
            is_told: true,
            is_cut: false,
            body: None,
        };
        let answer = |briefs: [(usize, usize); 3]| {
            let details = (0..3).map(|at| detail(at * 5, briefs[at])).collect();
            let answer = Answer { text: "1:ab\n2:cd\n3:ef\n".into(), details, ..Answer::default() };
            answer.render(Instant::now())
        };
        let all = answer([(5, 1), (10, 2), (15, 3)]);
        assert!(all.len() == 15 + 33 + 9 && !all.contains("Not shown"), "{all}");
        // The long ones make room for the short one, wherever it stands, and names for callers.
        let some = answer([(LONGEST, 10), (20_000, LONGEST - 20_000), (10, 10)]);
        assert!(some.len() <= LONGEST);
        assert!(some.contains(&("x".repeat(20_000) + "\n2:cd\n")), "names took the room of callers");
        assert!(some.contains("xxxxxxxxxx\nnnnnnnnnnn\n3:ef\n"));
        let end = "Not shown, for the answer is full: who calls 2 of the functions, or where else their names stand. \
                   Ask for fewer files or lines.\n";
        assert!(some.ends_with(end), "{}", &some[some.len() - 200..]);
    }

    #[test]
    fn a_file_that_goes_while_the_answer_is_made_is_named_and_the_others_come() {
        let folder = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> = ["a.txt", "b.txt"].map(|name| folder.path().join(name)).into();
        for file in &files {
            std::fs::write(file, "a word\n").unwrap();
        }
        let finder = Finder::text("word", Lines::default()).unwrap();
        let place = Place { paths: vec![folder.path().to_path_buf()], ..Place::default() };
        let question = Question { finder, place, limit: None, only_files: false, since: Instant::now() };
        let nobody = AtomicBool::new(false);
        let counts = question.finder.count(&question.place, &nobody).unwrap();
        // Between the counting and the reading an agent takes one away.
        std::fs::remove_file(&files[0]).unwrap();
        let answer = question.show(counts, &nobody).unwrap().render(question.since);
        assert!(answer.starts_with("1 hit in 1 file, "), "{answer}");
        assert!(answer.contains("b.txt\n1:a word\n"), "{answer}");
        assert!(answer.contains("Not read:\n") && answer.contains("a.txt: "), "{answer}");
    }
}
