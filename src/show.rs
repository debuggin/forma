//! Makes the answer: the hits as lines, each under its file and its function. A function that has them all, or few
//! that have, comes whole.

use crate::calls::{OPENING, TREES, callers, calls, tied};
use crate::facts::{Language, Written};
use crate::find::{Counted, Counts, Finder, Found, Place};
use crate::holders::{Holder, at, known, language};
use anyhow::{Result, bail};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// So many characters are shown as lines; what is beyond is counted for each file. An agent's program cuts off or puts
/// away an answer that is much longer.
pub const LONGEST: usize = 30_000;
/// Functions come whole when there are no more of them, and no more lines in all of them together.
const FEW: usize = 3;
const FEW_LINES: usize = 120;
/// Of a longer line only the part around the hit is shown.
const LONG_LINE: usize = 400;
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
    /// So many characters are shown as lines.
    pub longest: usize,
    /// When the call began that this is asked in.
    pub since: Instant,
}

/// One file as it was read for the answer.
struct Shown {
    file: PathBuf,
    /// As the answer names it.
    path: String,
    found: Found,
    text: String,
    holders: Arc<Vec<Holder>>,
}

impl Question {
    /// Nobody waiting any more is told by `unwanted`.
    pub fn answer(&self, unwanted: &AtomicBool) -> Result<String> {
        let mut counts = self.finder.count(&self.place, unwanted)?;
        self.show(&mut counts, unwanted)
    }

    fn show(&self, counts: &mut Counts, unwanted: &AtomicBool) -> Result<String> {
        let root = self.place.root();
        let mut lines = String::new();
        if !self.only_files {
            self.lines(&mut lines, counts, &root, unwanted)?;
        }
        let hits: usize = counts.files.iter().map(|file| file.hits).sum();
        let mut out = String::new();
        if hits == 0 {
            write!(out, "No hits in {}", number(counts.searched, "file"))?;
        } else {
            let files = number(counts.files.len(), "file");
            write!(out, "{} in {files}, from {}", number(hits, "hit"), slashes(&root))?;
        }
        out.push('\n');
        if crate::calls::discover(&self.place.paths, Some(&counts.files)) {
            out += "Forma has begun reading this project. Callers will follow as the files are read.\n";
        }
        if let Some(projects) = TREES.get().filter(|p| p.open().iter().any(|t| !t.missing.is_empty())) {
            let mut told = std::collections::BTreeSet::new();
            for file in &counts.files {
                if let Some(language) = Language::of(&file.path) {
                    let notice = projects.notice(&file.path, Some(language));
                    told.extend(notice.lines().map(str::to_owned));
                }
            }
            for notice in told {
                writeln!(out, "{notice}")?;
            }
        }
        if hits > 0 && self.only_files {
            list(&mut out, &counts.files, &root);
        }
        out += &lines;
        if !counts.unread.is_empty() {
            writeln!(out, "Not read:")?;
            for unread in counts.unread.iter().take(MOST_FILES) {
                writeln!(out, "{unread}")?;
            }
            if let Some(more) = counts.unread.len().checked_sub(MOST_FILES + 1) {
                writeln!(out, "and {} more", more + 1)?;
            }
        }
        Ok(out)
    }

    /// Writes the lines. What can no longer be read, since it has gone meanwhile, leaves the files and is named.
    fn lines(&self, out: &mut String, counts: &mut Counts, root: &Path, unwanted: &AtomicBool) -> Result<()> {
        let Counts { files, unread, .. } = counts;
        let mut room = self.limit.unwrap_or(usize::MAX);
        let mut shown = Vec::new();
        let mut size = 0;
        let mut next = 0;
        while next < files.len() && room > 0 && size < self.longest {
            if unwanted.load(Ordering::Relaxed) {
                bail!("nobody waits for the answer");
            }
            let some = &files[next..files.len().min(next + AT_ONCE)];
            let read = some.par_iter().map(|file| self.read(file, root));
            for file in read.collect::<Vec<Result<Shown>>>() {
                match file {
                    Ok(file) => {
                        let lines = file.found.lines.iter();
                        size += lines.map(|line| line.text.len().min(LONG_LINE) + 6).sum::<usize>();
                        shown.push(file);
                        next += 1;
                    }
                    Err(error) => {
                        let gone = files.remove(next);
                        unread.push(format!("{}: {error:#}", slashes(&gone.path)));
                    }
                }
            }
        }
        let all = next == files.len() && self.limit.is_none() && !self.finder.is_only_match();
        let whole = whole(&shown, all);
        // Of a few hits it is worth to know who uses what is made there.
        let few = all && shown.iter().map(|file| file.found.hits).sum::<usize>() <= FEW;
        let since = self.since;
        let (behind, callers) = callers_of(&shown, &whole, since);
        *out += &behind;
        // What is said of callers takes no room from the hits.
        let mut end = self.longest + behind.len();
        // What finds no room any more, with its hits.
        let mut rest: Vec<Counted> = Vec::new();
        for ((at, file), counted) in shown.iter().enumerate().zip(files.iter()) {
            let left = if room == 0 || out.len() >= end {
                file.found.hits
            } else {
                let told =
                    |holder: &Holder| callers.get(&(at, holder.first, holder.last)).map(String::as_str);
                let left = file.write(out, &whole, &told, &mut end, &mut room, since);
                if few {
                    file.tied(out, &whole, since);
                }
                left
            };
            if left > 0 {
                rest.push(Counted { hits: left, ..counted.clone() });
            }
        }
        rest.extend_from_slice(&files[next..]);
        if !rest.is_empty() {
            let hits = rest.iter().map(|file| file.hits).sum();
            writeln!(out, "Not shown: {} in {}", number(hits, "hit"), number(rest.len(), "file"))?;
            list(out, &rest, root);
        }
        Ok(())
    }

    fn read(&self, file: &Counted, root: &Path) -> Result<Shown> {
        let bytes = std::fs::read(&file.path)?;
        let found = self.finder.lines(&file.path, file.named, &bytes)?;
        let holders = language(&file.path).map(|lang| known(lang, &bytes)).unwrap_or_default();
        let path = file.path.strip_prefix(root).unwrap_or(&file.path);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Ok(Shown { file: file.path.clone(), path: slashes(path), found, text, holders })
    }
}

/// The functions that come whole, each with the number of its file: all that have hits, if they are few and short.
fn whole(files: &[Shown], all: bool) -> Vec<(usize, Holder)> {
    let mut whole: Vec<(usize, Holder)> = Vec::new();
    if !all {
        return whole;
    }
    for (i, file) in files.iter().enumerate() {
        for line in file.found.lines.iter().filter(|line| line.hit) {
            let Some(holder) = at(&file.holders, line.number).filter(|holder| holder.code) else { continue };
            if !whole.iter().any(|(at, known)| *at == i && known == holder) {
                whole.push((i, holder.clone()));
            }
            if whole.len() > FEW {
                return Vec::new();
            }
        }
    }
    let lines: usize = whole.iter().map(|(_, h)| h.last + 1 - h.from).sum();
    if lines > FEW_LINES { Vec::new() } else { whole }
}

/// By the number of the file and the lines of the function who calls it.
type Callers = HashMap<(usize, usize, usize), String>;

/// Who calls the functions with hits that don't come whole, and before that what of it is not known yet.
fn callers_of(files: &[Shown], whole: &[(usize, Holder)], since: Instant) -> (String, Callers) {
    let opening = OPENING.load(Ordering::Relaxed) && TREES.get().is_none();
    let mut keys = Vec::new();
    let mut asked = Vec::new();
    for (i, file) in files.iter().enumerate() {
        for line in file.found.lines.iter().filter(|line| line.hit) {
            let Some(holder) = at(&file.holders, line.number).filter(|holder| holder.function) else {
                continue;
            };
            if opening && Language::of(&file.file).is_some() {
                let notice = "Callers in configured projects will be shown as soon as the projects open.\n";
                return (notice.into(), Callers::new());
            }
            let key = (i, holder.first, holder.last);
            if keys.last() == Some(&key) || whole.iter().any(|(at, whole)| *at == i && whole == holder) {
                continue;
            }
            keys.push(key);
            asked.push(Written {
                file: &file.file,
                first: holder.first,
                last: holder.last,
                name: &holder.name,
            });
        }
    }
    if asked.is_empty() {
        return Default::default();
    }
    let (behind, told) = callers(&asked, since);
    (behind, keys.into_iter().zip(told).filter_map(|(key, told)| Some((key, told?))).collect())
}

impl Shown {
    /// Who uses by name what is made in the lines with hits, for those that no whole function has told of.
    fn tied(&self, out: &mut String, whole: &[(usize, Holder)], since: Instant) {
        let hits = self.found.lines.iter().filter(|line| line.hit).map(|line| line.number);
        let told = |line: &usize| {
            at(&self.holders, *line).is_some_and(|holder| whole.iter().any(|(_, whole)| whole == holder))
        };
        let lines: Vec<usize> = hits.filter(|line| !told(line)).collect();
        if let Some(tied) = (!lines.is_empty()).then(|| tied(&self.file, &lines, since)).flatten() {
            writeln!(out, "{}", tied.trim_end()).unwrap();
        }
    }

    /// Writes the file with its hits and returns how many of them found no room.
    /// `told` says of a function who calls it, and moves the `end` by the room this takes.
    fn write<'a>(
        &self,
        out: &mut String,
        whole: &[(usize, Holder)],
        told: &dyn Fn(&Holder) -> Option<&'a str>,
        end: &mut usize,
        room: &mut usize,
        since: Instant,
    ) -> usize {
        writeln!(out, "{}", self.path).unwrap();
        if self.found.binary {
            writeln!(out, " no text, but it has a hit").unwrap();
            return 0;
        }
        let text: Vec<&str> = self.text.lines().collect();
        let mut around = None;
        // The last line of what came whole.
        let mut done = 0;
        let mut last = 0;
        for line in &self.found.lines {
            if line.number <= done {
                continue;
            }
            if out.len() >= *end || line.begins > 0 && *room == 0 {
                let left = self.found.lines.iter().filter(|l| l.number >= line.number);
                return left.map(|l| l.begins).sum();
            }
            let holder = at(&self.holders, line.number);
            if holder != around {
                match holder {
                    Some(h) => write!(out, " in {} {}-{}", h.name, h.first, h.last),
                    None => write!(out, " outside"),
                }
                .unwrap();
                if let Some(callers) = holder.and_then(told) {
                    write!(out, ", {callers}").unwrap();
                    *end += callers.len() + 2;
                }
                out.push('\n');
                around = holder;
            } else if last > 0 && line.number > last + 1 && self.found.lines.iter().any(|l| !l.hit) {
                writeln!(out, "--").unwrap();
            }
            last = line.number;
            if let Some(holder) = holder
                && whole.iter().any(|(_, w)| w == holder)
            {
                for number in holder.from..=holder.last.min(text.len()) {
                    let hit = self.found.lines.iter().find(|l| l.hit && l.number == number);
                    let sign = if hit.is_some() { ':' } else { '-' };
                    let at = hit.map_or(0, |l| l.at);
                    writeln!(out, "{number}{sign}{}", cut(text[number - 1], at)).unwrap();
                }
                if let Some(calls) = calls(&self.file, holder.first, holder.last, since) {
                    writeln!(out, "{}", calls.trim_end()).unwrap();
                }
                done = holder.last;
                last = done;
                continue;
            }
            let sign = if line.hit { ':' } else { '-' };
            writeln!(out, "{}{sign}{}", line.number, cut(&line.text, line.at)).unwrap();
            *room = room.saturating_sub(line.begins);
        }
        0
    }
}

/// Of a long line the part with the hit, and how long it is.
fn cut(line: &str, at: usize) -> String {
    if line.len() <= LONG_LINE {
        return line.to_string();
    }
    let mut from = at.min(line.len()).saturating_sub(LONG_LINE / 4);
    while !line.is_char_boundary(from) {
        from -= 1;
    }
    let mut to = (from + LONG_LINE).min(line.len());
    while !line.is_char_boundary(to) {
        to -= 1;
    }
    format!("[{from}-{to} of {} characters] {}", line.len(), &line[from..to])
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
    fn a_file_that_goes_while_the_answer_is_made_is_named_and_the_others_come() {
        let folder = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> = ["a.txt", "b.txt"].map(|name| folder.path().join(name)).into();
        for file in &files {
            std::fs::write(file, "a word\n").unwrap();
        }
        let finder = Finder::text("word", Lines::default()).unwrap();
        let place = Place { paths: vec![folder.path().to_path_buf()], ..Place::default() };
        let question = Question {
            finder,
            place,
            limit: None,
            only_files: false,
            longest: LONGEST,
            since: Instant::now(),
        };
        let nobody = AtomicBool::new(false);
        let mut counts = question.finder.count(&question.place, &nobody).unwrap();
        // Between the counting and the reading an agent takes one away.
        std::fs::remove_file(&files[0]).unwrap();
        let answer = question.show(&mut counts, &nobody).unwrap();
        assert!(answer.starts_with("1 hit in 1 file, "), "{answer}");
        assert!(answer.contains("b.txt\n1:a word\n"), "{answer}");
        assert!(answer.contains("Not read:\n") && answer.contains("a.txt: "), "{answer}");
    }
}
