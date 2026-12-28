//! Finds the places: a text pattern with ripgrep's own parts, a syntax pattern with those of ast-grep. Which files are
//! looked at, and what counts as a hit, is theirs; so the hits are the same as from the two programs.

use anyhow::{Context, Result, anyhow, bail};
use ast_grep_core::matcher::Pattern;
use ast_grep_core::tree_sitter::LanguageExt;
use ast_grep_language::{Language, SupportLang};
use grep_matcher::Matcher;
use grep_pcre2::{RegexMatcher as Pcre, RegexMatcherBuilder as PcreBuilder};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{
    BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkContextKind, SinkMatch,
};
use ignore::overrides::OverrideBuilder;
use ignore::types::TypesBuilder;
use ignore::{WalkBuilder, WalkState};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

/// Which files are looked at.
#[derive(Debug, Clone, Default)]
pub struct Place {
    /// Files and folders, each with its whole path.
    pub paths: Vec<PathBuf>,
    pub globs: Vec<String>,
    /// File types as ripgrep names them.
    pub types: Vec<String>,
    /// Types to leave out.
    pub not_types: Vec<String>,
    /// Also files whose names begin with a dot.
    pub hidden: bool,
    /// Also what git ignores.
    pub ignored: bool,
}

impl Place {
    /// The folder that holds all the paths. Globs and the paths of an answer start there.
    pub fn root(&self) -> PathBuf {
        let mut root = match self.paths.as_slice() {
            [one] if one.is_dir() => return one.clone(),
            [first, ..] => first.parent().unwrap_or(first).to_path_buf(),
            [] => return PathBuf::new(),
        };
        while !self.paths.iter().all(|path| path.starts_with(&root)) && root.pop() {}
        root
    }
}

/// How lines are searched for a text pattern.
#[derive(Debug, Clone, Default)]
pub struct Lines {
    pub ignore_case: bool,
    pub multiline: bool,
    pub before: usize,
    pub after: usize,
    /// The lines without a hit.
    pub invert: bool,
    /// Of a line only what fits.
    pub only_match: bool,
    /// So many lines of a file at most.
    pub most: Option<u64>,
    pub binary: Binary,
}

/// What becomes of a file that turns out to be no text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Binary {
    /// As ripgrep does: it is told of when the caller named it, else passed over.
    #[default]
    AsNamed,
    Told,
    PassedOver,
    /// It is searched like a text.
    Text,
}

/// One line of a file, without its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub number: usize,
    pub text: String,
    /// It belongs to a hit; else it only stands near one.
    pub hit: bool,
    /// How many hits begin in it.
    pub begins: usize,
    /// Where in the text the hit begins.
    pub at: usize,
}

/// What was found in one file.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub lines: Vec<Line>,
    /// Lines with a hit, or for a syntax pattern the pieces of code that match.
    pub hits: usize,
    /// It is no text, so its lines are not shown.
    pub binary: bool,
}

enum Text {
    Regex(RegexMatcher),
    /// For what the first cannot do: looking ahead and behind, and references back.
    Pcre(Pcre),
}

enum What {
    Text(Text, Lines),
    Syntax(Box<Pattern>, SupportLang),
}

/// What is looked for.
pub struct Finder(What);

/// A file with hits and how many.
#[derive(Debug, Clone)]
pub struct Counted {
    pub path: PathBuf,
    pub hits: usize,
    /// The caller named the file itself, not a folder that holds it.
    pub named: bool,
}

#[derive(Debug, Default)]
pub struct Counts {
    /// In the order of their paths.
    pub files: Vec<Counted>,
    /// How many files were looked at.
    pub searched: usize,
    /// What could not be read, and why.
    pub unread: Vec<String>,
}

impl Finder {
    pub fn text(pattern: &str, lines: Lines) -> Result<Self> {
        let mut regex = RegexMatcherBuilder::new();
        regex.multi_line(true).case_insensitive(lines.ignore_case);
        if lines.multiline {
            regex.dot_matches_new_line(false);
        } else {
            regex.line_terminator(Some(b'\n'));
        }
        regex.ban_byte(Some(0));
        let text = match regex.build(pattern) {
            Ok(regex) => Text::Regex(regex),
            Err(first) => {
                let mut pcre = PcreBuilder::new();
                pcre.multi_line(true)
                    .caseless(lines.ignore_case)
                    .utf(true)
                    .ucp(true)
                    .jit_if_available(true)
                    .max_jit_stack_size(Some(10 << 20));
                // Of two refusals the first is told, since it is about the syntax most patterns are in.
                Text::Pcre(pcre.build(pattern).map_err(|_| anyhow!("{first}"))?)
            }
        };
        Ok(Self(What::Text(text, lines)))
    }

    pub fn syntax(pattern: &str, language: &str) -> Result<Self> {
        let Ok(lang) = SupportLang::from_str(language) else {
            let known = SupportLang::all_langs().iter().map(|l| l.aliases()[0]);
            let known: Vec<&str> = known.collect();
            bail!("There is no language '{language}'. There are {}", known.join(", "));
        };
        let pattern = Pattern::try_new(pattern, lang)
            .with_context(|| format!("The pattern is no piece of {language} that stands by itself"))?;
        Ok(Self(What::Syntax(Box::new(pattern), lang)))
    }

    /// Whether it gives only the pieces of the lines that fit.
    pub fn is_only_match(&self) -> bool {
        matches!(&self.0, What::Text(_, lines) if lines.only_match)
    }

    /// Whether a syntax pattern itself could only be read with errors.
    pub fn has_error(&self) -> bool {
        matches!(&self.0, What::Syntax(pattern, _) if pattern.has_error())
    }

    /// Counts the hits in all files of a place. It ends early when nobody waits for the answer any more.
    pub fn count(&self, place: &Place, unwanted: &AtomicBool) -> Result<Counts> {
        let walk = self.walk(place)?;
        let (sender, receiver) = mpsc::channel();
        let searched = AtomicUsize::new(0);
        walk.build_parallel().run(|| {
            let sender = sender.clone();
            let searched = &searched;
            let mut searcher = self.searcher();
            Box::new(move |entry| {
                if unwanted.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        drop(sender.send(Err(e.to_string())));
                        return WalkState::Continue;
                    }
                };
                let kind = entry.file_type();
                let named = entry.depth() == 0 && !entry.path().is_dir();
                if !named && !kind.is_some_and(|kind| kind.is_file()) {
                    return WalkState::Continue;
                }
                searched.fetch_add(1, Ordering::Relaxed);
                let counted = match self.count_file(&mut searcher, entry.path(), named) {
                    Ok(0) => return WalkState::Continue,
                    Ok(hits) => Ok(Counted { path: entry.into_path(), hits, named }),
                    Err(e) => Err(format!("{}: {e}", entry.path().display())),
                };
                drop(sender.send(counted));
                WalkState::Continue
            })
        });
        drop(sender);
        let mut counts = Counts { searched: searched.into_inner(), ..Counts::default() };
        for counted in receiver {
            match counted {
                Ok(file) => counts.files.push(file),
                Err(e) => counts.unread.push(e),
            }
        }
        counts.files.sort_by(|a, b| a.path.cmp(&b.path));
        counts.files.dedup_by(|a, b| a.path == b.path);
        counts.unread.sort();
        Ok(counts)
    }

    fn walk(&self, place: &Place) -> Result<WalkBuilder> {
        let [first, others @ ..] = place.paths.as_slice() else {
            bail!("path is missing");
        };
        let mut walk = WalkBuilder::new(first);
        for path in others {
            walk.add(path);
        }
        let root = place.root();
        let mut globs = OverrideBuilder::new(&root);
        for glob in &place.globs {
            globs.add(glob).with_context(|| format!("glob '{glob}'"))?;
        }
        walk.overrides(globs.build()?).current_dir(&root);
        let mut types = TypesBuilder::new();
        match &self.0 {
            What::Text(..) => {
                types.add_defaults();
                for name in &place.types {
                    types.select(name);
                }
                for name in &place.not_types {
                    types.negate(name);
                }
                walk.add_custom_ignore_filename(".rgignore");
            }
            What::Syntax(_, lang) => {
                for ending in endings(*lang) {
                    types.add("wanted", &format!("*.{ending}"))?;
                }
                types.select("wanted");
            }
        }
        walk.types(types.build()?).hidden(!place.hidden);
        if place.ignored {
            walk.standard_filters(false).hidden(!place.hidden);
        }
        Ok(walk)
    }

    fn searcher(&self) -> Searcher {
        let mut searcher = SearcherBuilder::new();
        if let What::Text(_, lines) = &self.0 {
            searcher.multi_line(lines.multiline).invert_match(lines.invert).max_matches(lines.most);
            if !lines.only_match {
                searcher.before_context(lines.before).after_context(lines.after);
            }
        }
        searcher.build()
    }

    fn count_file(&self, searcher: &mut Searcher, path: &Path, named: bool) -> Result<usize> {
        match &self.0 {
            What::Text(..) => {
                let mut taken = Taken { keep: false, ..Taken::default() };
                self.search(searcher, named, File::open(path)?, &mut taken)?;
                Ok(taken.found.hits)
            }
            What::Syntax(pattern, lang) => {
                // What is no UTF-8 is passed over, as ast-grep does.
                let Ok(text) = String::from_utf8(std::fs::read(path)?) else {
                    return Ok(0);
                };
                Ok(ranges(pattern, *lang, path, &text).len())
            }
        }
    }

    /// Finds the lines in a file that has been read.
    pub fn lines(&self, path: &Path, named: bool, bytes: &[u8]) -> Result<Found> {
        match &self.0 {
            What::Text(..) => {
                let mut taken = Taken { keep: true, ..Taken::default() };
                self.search(&mut self.searcher(), named, bytes, &mut taken)?;
                Ok(taken.found)
            }
            What::Syntax(pattern, lang) => {
                let text = String::from_utf8_lossy(bytes);
                let all: Vec<&str> = text.lines().collect();
                let ranges = ranges(pattern, *lang, path, &text);
                let mut found = Found { hits: ranges.len(), ..Found::default() };
                for (first, last, column) in ranges {
                    let from = found.lines.last().map_or(first, |line| first.max(line.number + 1));
                    for number in from..=last.min(all.len()) {
                        let at = if number == first { column } else { 0 };
                        let text = all[number - 1].to_string();
                        found.lines.push(Line { number, text, hit: true, begins: 0, at });
                    }
                    // It may stand in a line that an earlier one has brought.
                    if let Some(line) = found.lines.iter_mut().rev().find(|line| line.number == first) {
                        line.begins += 1;
                    }
                }
                Ok(found)
            }
        }
    }

    fn search(
        &self,
        searcher: &mut Searcher,
        named: bool,
        from: impl Read,
        taken: &mut Taken,
    ) -> io::Result<()> {
        let What::Text(_, lines) = &self.0 else { unreachable!("a syntax pattern is not searched by lines") };
        // ripgrep leaves a file that turns out to be no text, unless it was named itself.
        searcher.set_binary_detection(match lines.binary {
            Binary::Text => BinaryDetection::none(),
            Binary::Told => BinaryDetection::convert(0),
            Binary::AsNamed if named => BinaryDetection::convert(0),
            Binary::AsNamed | Binary::PassedOver => BinaryDetection::quit(0),
        });
        taken.only_match = lines.only_match && !lines.invert;
        match &self.0 {
            What::Text(Text::Regex(matcher), _) => {
                searcher.search_reader(matcher, from, Taking { matcher, taken })
            }
            What::Text(Text::Pcre(matcher), _) => {
                searcher.search_reader(matcher, from, Taking { matcher, taken })
            }
            What::Syntax(..) => unreachable!("a syntax pattern is not searched by lines"),
        }
    }
}

/// The endings of the files a language is looked for in. A header is C for ast-grep; most are C++, so they are looked
/// at for both. A page holds pieces in other languages.
fn endings(lang: SupportLang) -> Vec<&'static str> {
    let own = |lang: SupportLang| {
        let types = lang.file_types();
        let globs = types.definitions().iter().flat_map(|d| d.globs());
        globs.filter_map(|glob| glob.strip_prefix("*.")).map(|e| &*e.to_string().leak()).collect()
    };
    let mut endings: Vec<&'static str> = own(lang);
    if lang == SupportLang::Cpp {
        endings.push("h");
    }
    if holds(SupportLang::Html, lang) {
        endings.extend(own(SupportLang::Html));
    }
    endings
}

fn holds(page: SupportLang, lang: SupportLang) -> bool {
    let inside = page.injectable_languages().unwrap_or_default();
    page != lang && inside.iter().any(|name| SupportLang::from_str(name).ok() == Some(lang))
}

/// The first and the last line of each piece of code that matches, and where in its first line it begins.
fn ranges(pattern: &Pattern, lang: SupportLang, path: &Path, text: &str) -> Vec<(usize, usize, usize)> {
    let fixed = pattern.fixed_string();
    if !fixed.is_empty() && !text.contains(&*fixed) {
        return Vec::new();
    }
    let range = |node: &ast_grep_core::Node<'_, ast_grep_core::tree_sitter::StrDoc<SupportLang>>| {
        let (start, end) = (node.start_pos(), node.end_pos());
        (start.line() + 1, end.line() + 1, start.byte_point().1)
    };
    let own = SupportLang::from_path(path);
    let page = own.filter(|own| holds(*own, lang));
    let mut found: Vec<_> = match page {
        None => {
            let code = lang.ast_grep(text);
            code.root().find_all(pattern).map(|m| range(m.get_node())).collect()
        }
        Some(page) => {
            let code = page.ast_grep(text);
            let pieces = code.get_injections(|name| SupportLang::from_str(name).ok());
            let pieces = pieces.iter().filter(|piece| *piece.lang() == lang);
            pieces
                .flat_map(|piece| {
                    piece.root().find_all(pattern).map(|m| range(m.get_node())).collect::<Vec<_>>()
                })
                .collect()
        }
    };
    found.sort_unstable();
    found
}

#[derive(Default)]
struct Taken {
    /// Without it hits are only counted.
    keep: bool,
    /// Of a line only what fits is kept.
    only_match: bool,
    found: Found,
    /// A sign that no text has was seen.
    odd: bool,
}

struct Taking<'a, M> {
    matcher: &'a M,
    taken: &'a mut Taken,
}

impl<M: Matcher> Sink for Taking<'_, M> {
    type Error = io::Error;

    fn matched(&mut self, searcher: &Searcher, hit: &SinkMatch<'_>) -> io::Result<bool> {
        if self.taken.odd && searcher.binary_detection().convert_byte().is_some() {
            self.taken.found.binary = true;
            self.taken.found.hits = self.taken.found.hits.max(1);
            return Ok(false);
        }
        let first = hit.line_number().unwrap_or(1) as usize;
        for (i, line) in hit.lines().enumerate() {
            self.taken.found.hits += 1;
            if self.taken.keep && self.taken.only_match {
                let lines = &mut self.taken.found.lines;
                let mut begins = 1;
                let piece = |found: grep_matcher::Match| {
                    let text = text(&line[found]);
                    if !text.is_empty() {
                        lines.push(Line { number: first + i, text, hit: true, begins, at: 0 });
                        begins = 0;
                    }
                    true
                };
                self.matcher.find_iter(line, piece).map_err(|error| io::Error::other(error.to_string()))?;
            } else if self.taken.keep {
                let at = self.matcher.find(line).ok().flatten().map_or(0, |found| found.start());
                self.taken.found.lines.push(Line {
                    number: first + i,
                    text: text(line),
                    hit: true,
                    begins: 1,
                    at,
                });
            }
        }
        Ok(true)
    }

    fn context(&mut self, _searcher: &Searcher, near: &SinkContext<'_>) -> io::Result<bool> {
        if self.taken.keep && *near.kind() != SinkContextKind::Other {
            let number = near.line_number().unwrap_or(1) as usize;
            let text = text(near.bytes());
            self.taken.found.lines.push(Line { number, text, hit: false, begins: 0, at: 0 });
        }
        Ok(true)
    }

    fn binary_data(&mut self, _searcher: &Searcher, _offset: u64) -> io::Result<bool> {
        self.taken.odd = true;
        Ok(true)
    }
}

fn text(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    String::from_utf8_lossy(line).into_owned()
}
