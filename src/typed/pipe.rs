//! Run the line operations on the program's output. Keep the source position separate
//! so neither Forma's line numbers nor its descriptions can affect a later operation.

use super::{Given, Print, Program, Typed, Word, flags, matcher, paths};
use crate::find::{Found, Line, Place};
use crate::show::{Answer, Shown};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

mod select;
use select::Operation;

#[derive(Default)]
struct Row {
    file: Option<usize>,
    number: usize,
    text: String,
    // The filename and line number already supplied by Forma when it prints the result.
    prefix: usize,
    newline: bool,
}

impl Row {
    fn plain(text: String) -> Self {
        Self { text, newline: true, ..Self::default() }
    }
}

pub(super) struct Stream {
    files: Vec<PathBuf>,
    rows: Vec<Row>,
    notes: Vec<String>,
    ok: bool,
}

pub(super) struct Reader {
    action: Operation,
    files: Vec<Word>,
}

pub(super) fn reader(name: &str, words: &[Word]) -> Result<Option<Reader>> {
    select::parse(name, words)
}

impl Reader {
    pub(super) fn read(self, folder: &Path, unwanted: &AtomicBool) -> Result<Stream> {
        ensure!(!self.files.is_empty(), "no input file was given");
        ensure!(self.files.iter().all(|w| w.text() != "-"), "standard input is not available here");
        let mut notes = Vec::new();
        let files = paths(&self.files, folder, &mut notes)?;
        let mut rows: Vec<Row> = Vec::new();
        let separate = self.action.each_file();
        for (id, file) in files.iter().enumerate() {
            ensure!(!unwanted.load(Ordering::Relaxed), "nobody waits for the answer");
            ensure!(file.is_file(), "{} is not a regular file", file.display());
            let text = std::fs::read_to_string(file).with_context(|| file.display().to_string())?;
            let mut input = Vec::new();
            for (i, line) in text.split_inclusive('\n').enumerate() {
                let newline = line.ends_with('\n');
                let line = line.strip_suffix('\n').unwrap_or(line);
                let line = line.strip_suffix('\r').unwrap_or(line);
                if !separate
                    && i == 0
                    && let Some(last) = rows.last_mut().filter(|r| !r.newline)
                {
                    last.text += line;
                    last.newline = newline;
                } else {
                    input.push(Row { file: Some(id), number: i + 1, text: line.into(), newline, prefix: 0 });
                }
            }
            if separate {
                if files.len() > 1 && self.action.headers() {
                    if id > 0 {
                        rows.push(Row::plain(String::new()));
                    }
                    rows.push(Row::plain(format!("==> {} <==", relative(file, folder))));
                }
                self.action.apply(&mut input)?;
            }
            rows.extend(input);
        }
        if !separate {
            self.action.apply(&mut rows)?;
        }
        Ok(Stream { files, rows, ok: notes.is_empty(), notes })
    }
}

fn relative(file: &Path, folder: &Path) -> String {
    let path = file.strip_prefix(folder).unwrap_or(file).to_string_lossy();
    if cfg!(windows) { path.replace('\\', "/") } else { path.into_owned() }
}

impl Print {
    fn prefix(&self, name: &str, line: &Line) -> String {
        let mut prefix = String::new();
        let sign = if line.hit { ':' } else { '-' };
        if self.filename {
            prefix += name;
            prefix.push(sign);
        }
        if self.number {
            prefix += &line.number.to_string();
            prefix.push(sign);
        }
        prefix
    }
}

/// Use the same file selection and matching as an unpiped search, before any display budget.
pub(super) fn search(typed: Typed, folder: &Path, unwanted: &AtomicBool) -> Result<Stream> {
    let Typed { finder, place, only_files, print, mut notes } = typed;
    let counts = finder.count(&place, unwanted)?;
    notes.extend(counts.unread);
    // The order of explicit operands, including duplicates, matters to head and tail.
    let files: Vec<_> = if place.paths.iter().all(|p| p.is_file()) {
        place
            .paths
            .into_iter()
            .filter(|path| counts.files.binary_search_by(|c| c.path.cmp(path)).is_ok())
            .collect()
    } else {
        counts.files.into_iter().map(|file| file.path).collect()
    };
    let mut rows = Vec::new();
    for (id, file) in files.iter().enumerate() {
        ensure!(!unwanted.load(Ordering::Relaxed), "nobody waits for the answer");
        let name = relative(file, folder);
        if only_files {
            rows.push(Row::plain(name));
            continue;
        }
        let bytes = std::fs::read(file)?;
        let found = finder.lines(file, true, &bytes)?;
        ensure!(!found.binary, "{} is not text", file.display());
        let mut last = 0;
        for line in found.lines {
            if print.context && !rows.is_empty() && (last == 0 || line.number > last + 1) {
                rows.push(Row::plain("--".into()));
            }
            let prefix = print.prefix(&name, &line);
            last = line.number;
            rows.push(Row {
                file: Some(id),
                number: line.number,
                prefix: prefix.len(),
                text: prefix + &line.text,
                newline: true,
            });
        }
    }
    Ok(Stream { files, ok: !rows.is_empty() && notes.is_empty(), rows, notes })
}

impl Stream {
    pub(super) fn pipe(mut self, words: Vec<Word>) -> Result<Self> {
        let (program, args) = words.split_first().context("empty pipe")?;
        let name = program.text();
        if let Some(reader) = reader(&name, args)? {
            ensure!(
                reader.files.is_empty(),
                "the pipe | {name} takes its input from the previous command, not a file"
            );
            reader.action.apply(&mut self.rows)?;
            self.ok = true;
        } else if matches!(name.as_str(), "grep" | "egrep" | "fgrep" | "rg") {
            let program = if name == "rg" { Program::Ripgrep } else { Program::Grep };
            let mut given = flags(program, words.into_iter().skip(1))?;
            if name == "egrep" {
                given.set.insert("extended");
            }
            if name == "fgrep" {
                given.set.insert("fixed");
            }
            self.filter(program, given)?;
        } else {
            let stage = words.iter().map(Word::text).collect::<Vec<_>>().join(" ");
            bail!("the pipe | {stage} is not read here");
        }
        Ok(self)
    }

    fn filter(&mut self, program: Program, mut given: Given) -> Result<()> {
        let finder = matcher(program, &mut given, &mut self.notes)?;
        ensure!(given.others.is_empty(), "a grep pipe must read the previous lines, not another file");
        ensure!(
            !given.is("only files")
                && !given.is("deep")
                && !given.is("filename")
                && given
                    .taken
                    .iter()
                    .all(|(k, _)| matches!(*k, "pattern" | "most" | "before" | "after" | "around")),
            "file options on a grep pipe are not supported"
        );
        let print = Print::new(&given, false);
        let mut input = String::new();
        for line in &self.rows {
            input += &line.text;
            if line.newline {
                input.push('\n');
            }
        }
        let found = finder.lines(Path::new(""), true, input.as_bytes())?;
        self.ok = found.hits > 0;
        let mut rows = Vec::new();
        let mut last = 0;
        for line in found.lines {
            if print.context && last > 0 && line.number > last + 1 {
                rows.push(Row::plain("--".into()));
            }
            last = line.number;
            let old = &self.rows[line.number - 1];
            let prefix = print.prefix("", &line);
            let keep_prefix = prefix.is_empty() && line.text == old.text;
            rows.push(Row {
                file: old.file,
                number: old.number,
                text: prefix + &line.text,
                prefix: if keep_prefix { old.prefix } else { 0 },
                newline: true,
            });
        }
        self.rows = rows;
        Ok(())
    }

    pub(super) fn answer(self, since: Instant) -> Result<(Answer, bool)> {
        let root = Place { paths: self.files.clone(), ..Place::default() }.root();
        let mut shown: Vec<Shown> = Vec::new();
        let mut previous = None;
        for row in self.rows {
            if shown.is_empty() || row.file != previous {
                let path = row.file.map(|i| self.files[i].clone()).unwrap_or_default();
                let source = if row.file.is_some() && crate::holders::language(&path).is_some() {
                    std::fs::read_to_string(&path)?
                } else {
                    String::new()
                };
                shown.push(Shown::new(path, source, Found::default()));
                previous = row.file;
            }
            let found = &mut shown.last_mut().unwrap().found;
            let text = row.text.get(row.prefix..).unwrap_or(&row.text).to_owned();
            found.lines.push(Line { text, number: row.number, hit: true, begins: 1, at: 0 });
            found.hits += 1;
        }
        let mut answer = Answer::selected(&shown, root, since);
        for note in self.notes.into_iter().rev() {
            answer.start = note + "\n" + &answer.start;
        }
        Ok((answer, self.ok))
    }
}
