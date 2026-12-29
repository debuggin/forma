//! Where names stand in code of which no compiler has told as it is now: in files that no unit reads, or none that
//! compiles, in files that have changed since, in lines a build leaves out, and in languages without a reader. A name there
//! may be the function that is asked about or another one, so that is all an answer says of it.

use super::files::Seen;
use super::graph::Graph;
use super::language::Language;
use super::states::Told;
use crate::holders::{self, How, Lang, Use};
use aho_corasick::{AhoCorasick, MatchKind};
use ast_grep_language::SupportLang;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::Mutex;

/// Whose code a file has: of a language that has a reader, or of another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Code {
    Read(Language),
    Other(Lang),
}

impl Code {
    pub fn of(path: &Path) -> Option<Self> {
        if let Some(language) = Language::of(path) {
            return Some(Self::Read(language));
        }
        match holders::language(path)? {
            // Headers and parts of C++ have many endings.
            Lang::Known(SupportLang::C | SupportLang::Cpp) => Some(Self::Read(Language::Cpp)),
            lang => holders::has_functions(lang).then_some(Self::Other(lang)),
        }
    }

    fn is_shell(self) -> bool {
        matches!(self, Self::Read(language) if language.is_shell())
    }

    /// What begins a comment that goes up to the end of its line.
    fn comment(self) -> &'static str {
        match self {
            Self::Read(language) => language.comment(),
            Self::Other(Lang::CMake | Lang::Known(SupportLang::Ruby)) => "#",
            Self::Other(_) => "//",
        }
    }

    /// A name as it is compared with others.
    fn same(self, name: &str) -> String {
        match self {
            Self::Read(language) if language.same("a", "A") => name.to_ascii_lowercase(),
            _ => name.to_string(),
        }
    }
}

/// A name in the code of one language.
pub(super) type Name = (Code, String);

/// The names an answer is about, and how each can stand in the text around it: what cannot be meant need not be parsed.
#[derive(Default)]
pub(super) struct Names {
    /// Of each language that is asked about, whether files that are read count as well.
    codes: HashMap<Code, bool>,
    wanted: HashMap<Name, Wanted>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Wanted {
    /// No compiler has told of it, so that each file may have a use, also one that is read.
    everywhere: bool,
    /// After a dot or an arrow.
    of: bool,
    /// With neither a scope or an object before it nor a call after it.
    alone: bool,
}

impl Names {
    pub fn add(&mut self, sought: Sought, is_told: bool) {
        use Language::{Cpp, Go, Python, Rust, TypeScript};
        *self.codes.entry(sought.code).or_default() |= !is_told;
        if sought.is_operator() || sought.name.is_empty() {
            return;
        }
        let name = (sought.code, sought.code.same(sought.name));
        let wanted = self.wanted.entry(name).or_default();
        wanted.everywhere |= !is_told;
        let (of, alone) = match (sought.code, sought.sort) {
            (Code::Read(Cpp | Rust), Sort::Function) | (Code::Read(Cpp), Sort::Type) => (false, true),
            (Code::Read(Cpp | Go | Python | Rust | TypeScript), Sort::Method) => (true, false),
            _ => (true, true),
        };
        wanted.of |= of;
        wanted.alone |= alone;
    }
}

impl Wanted {
    fn can_stand(self, text: &[u8], at: &Range<usize>) -> bool {
        let before = text[..at.start].trim_ascii_end();
        let is_of = before.ends_with(b"->") || before.ends_with(b".") && !before.ends_with(b"..");
        let is_called = matches!(text[at.end..].trim_ascii_start().first(), Some(b'(' | b'<'));
        if is_of { self.of } else { self.alone || is_called || before.ends_with(b"::") }
    }
}

/// What a compiler has told of a file in the state it has now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Status {
    /// All but these lines, which the build leaves out.
    Read(Vec<(u32, u32)>),
    /// It found errors, so not all is told.
    Errors,
    Unread,
}

/// A file to look for names in.
struct Text {
    code: Code,
    file: String,
    /// Only lines within these count, unless a name is sought everywhere.
    left_out: Option<Vec<(u32, u32)>>,
    /// Code of Python in a script of another language.
    is_script: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub file: String,
    pub line: u32,
    pub used: Use,
}

/// A place of a name that may be meant, and whether its file has another function of this name.
pub(super) struct Stands<'a> {
    pub place: &'a Place,
    pub has_own: bool,
}

/// What an answer is about, as far as it says how its name can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    /// In no type.
    Function,
    Method,
    /// Also what makes and ends one.
    Type,
    Other,
}

/// Whose name is sought.
#[derive(Clone, Copy)]
pub(super) struct Sought<'a> {
    pub code: Code,
    pub name: &'a str,
    pub sort: Sort,
    /// The type or namespace it is in, where that is known.
    pub scope: Option<&'a str>,
    /// The file and the lines it is written in.
    pub own: (&'a str, u32, u32),
}

impl Sought<'_> {
    /// Where it is used its name does not stand.
    pub fn is_operator(&self) -> bool {
        let sign = self.name.strip_prefix("operator");
        sign.is_some_and(|sign| !sign.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    }

    /// Whether a name that is used so can be this one, by the rules of its language.
    fn can_be(&self, used: &Use) -> bool {
        use Language::{Cpp, Go, Python, Rust, TypeScript};
        let is_scoped = used.scope.is_some();
        if used.how == How::Own {
            return false;
        }
        if used.how == How::Declared {
            // Without a type around it and without a scope it can still be in a namespace.
            return match self.sort {
                Sort::Function => used.scope.is_none() || used.scope.as_deref() == self.scope,
                Sort::Method => used.scope.as_deref() == self.scope,
                Sort::Type => false,
                Sort::Other => true,
            };
        }
        // An operator is used by its sign alone.
        if self.is_operator() {
            return false;
        }
        let is_member = matches!(used.how, How::CalledOf | How::Of);
        match (self.code, self.sort) {
            (Code::Read(Cpp), _) if used.scope.as_deref() == Some("std") => false,
            (Code::Read(Cpp | Rust), Sort::Function) => !is_member,
            (Code::Read(Cpp), Sort::Type) => !is_member,
            // A function or a method, and neither is one without a call.
            (Code::Read(Cpp), Sort::Other) if self.scope.is_some() => used.how != How::Of,
            // In its own type it is called without anything before it. What is not called needs the type.
            (Code::Read(Cpp), Sort::Method) => {
                is_scoped || used.how == How::CalledOf || used.how == How::Called && used.in_type
            }
            (Code::Read(Rust), Sort::Method) => used.how == How::CalledOf || is_scoped,
            (Code::Read(Go | Python | TypeScript), Sort::Method) => is_member,
            _ => true,
        }
    }
}

/// The files as they are in the moment of a question, beside a graph that was made before. Without it the graph is taken to
/// be of now.
#[derive(Default)]
pub struct Now {
    seen: Option<Seen>,
    /// The languages of which there is code that is not read.
    unread: HashSet<Code>,
    places: HashMap<Name, Vec<Place>>,
}

impl Now {
    /// The files that were seen, and where these names stand in code that is not read.
    pub(super) fn new(graph: &Graph, seen: Seen, built: &Path, names: &Names) -> Self {
        let codes = &names.codes;
        let mut now = Self::default();
        let mut texts = Vec::new();
        if codes.keys().any(|code| matches!(code, Code::Read(_))) {
            // What git ignores is code of others, or made by a build and told of by its compiler.
            for file in seen.names() {
                let path = Path::new(file);
                let is_script = Language::is_script(path) && codes.contains_key(&PYTHON);
                let code = Code::of(path);
                let everywhere = code.and_then(|code| codes.get(&code));
                if everywhere.is_none() && !is_script {
                    continue;
                }
                let text =
                    |code, left_out, is_script| Text { code, file: file.to_string(), left_out, is_script };
                if is_script {
                    texts.push(text(PYTHON, None, true));
                }
                let (Some(code), Some(everywhere)) = (code, everywhere) else { continue };
                let left_out = match graph.status(file, seen.state(file)) {
                    Status::Read(left_out) => Some(left_out),
                    Status::Errors | Status::Unread => None,
                };
                if left_out.as_ref().is_none_or(|lines| !lines.is_empty()) {
                    now.unread.insert(code);
                } else if !everywhere {
                    continue;
                }
                texts.push(text(code, left_out, false));
            }
        }
        // Of these nothing else is known, so that nobody has listed them.
        if codes.keys().any(|code| matches!(code, Code::Other(_))) {
            texts.extend(walk(&graph.root, |code| {
                matches!(code, Code::Other(_)) && codes.contains_key(&code)
            }));
        }
        now.seen = Some(seen);
        now.find(&texts, [&graph.root, built], names);
        now
    }

    /// The same for a tree of which nothing is known yet: no file of it is read.
    pub(super) fn of_unread(root: &Path, names: &Names) -> Self {
        let codes = &names.codes;
        let mut now = Self::default();
        now.find(&walk(root, |code| codes.contains_key(&code)), [root, root], names);
        now
    }

    /// What a build has made can stand only in the tree that was built, the second of these.
    fn find(&mut self, texts: &[Text], roots: [&Path; 2], names: &Names) {
        let mut wanted: HashMap<Code, Vec<(&Name, Wanted)>> = HashMap::new();
        for (name, one) in &names.wanted {
            wanted.entry(name.0).or_default().push((name, *one));
        }
        let finders: HashMap<Code, Finder> =
            wanted.into_iter().map(|(code, names)| (code, finder(code, names))).collect();
        let found: Vec<(bool, Vec<(&Name, Place)>)> =
            texts.par_iter().filter_map(|text| Some(places(text, roots, finders.get(&text.code)?))).collect();
        for (text, (is_code, found)) in texts.iter().zip(found) {
            if is_code && text.left_out.as_ref().is_none_or(|lines| !lines.is_empty()) {
                self.unread.insert(text.code);
            }
            for (name, place) in found {
                self.places.entry(name.clone()).or_default().push(place);
            }
        }
        for places in self.places.values_mut() {
            places.sort_by(|a, b| (&a.file, a.line, a.used.how).cmp(&(&b.file, b.line, b.used.how)));
        }
    }

    /// Whether what was told in this state of a file holds for the file as it is now.
    pub(super) fn is_now(&self, graph: &Graph, file: u32, told: Told) -> bool {
        let (Some(seen), Some(state)) = (&self.seen, graph.states.state(file, told)) else { return true };
        match graph.files.get(file as usize).map(|path| seen.state(path)) {
            // It is gone.
            Some(None) => false,
            // What another program holds has no state.
            Some(Some(now)) => now.is_empty() || now == state,
            None => true,
        }
    }

    pub(super) fn has_unread(&self, code: Code) -> bool {
        self.unread.contains(&code)
    }

    /// Where the name stands and can be the one that is sought, but for its own lines, and those a compiler has told of. Of
    /// two uses on one line the more telling one.
    pub(super) fn places(&self, sought: Sought, told: &HashSet<(&str, u32)>) -> Vec<Stands<'_>> {
        let (home, first, last) = sought.own;
        let all = self.places.get(&(sought.code, sought.code.same(sought.name))).into_iter().flatten();
        let all = all.filter(|one| !(one.file == home && (first..=last).contains(&one.line)));
        let own = all.clone().filter(|one| one.used.how == How::Own);
        let own: HashSet<&str> = own.map(|one| one.file.as_str()).collect();
        let mut found: Vec<Stands> = all
            .filter(|one| !told.contains(&(one.file.as_str(), one.line)) && sought.can_be(&one.used))
            .map(|place| Stands { place, has_own: own.contains(place.file.as_str()) })
            .collect();
        found.dedup_by(|a, b| a.place.file == b.place.file && a.place.line == b.place.line);
        found
    }
}

/// Finds the names of one language, that come in the same order, each with how it is sought.
type Finder<'a> = (AhoCorasick, Vec<(&'a Name, Wanted)>);

fn finder(code: Code, names: Vec<(&Name, Wanted)>) -> Finder<'_> {
    let mut build = AhoCorasick::builder();
    build.match_kind(MatchKind::Standard).ascii_case_insensitive(code.same("A") == "a");
    let words = names.iter().map(|((_, name), _)| name.as_str());
    (build.build(words).expect("they are few and short"), names)
}

const PYTHON: Code = Code::Read(Language::Python);

/// The files of these languages that git does not ignore.
fn walk(root: &Path, wanted: impl Fn(Code) -> bool + Sync) -> Vec<Text> {
    let found = Mutex::new(Vec::new());
    ignore::WalkBuilder::new(root).hidden(false).threads(8).build_parallel().run(|| {
        Box::new(|entry| {
            if let Ok(entry) = entry
                && entry.file_type().is_some_and(|kind| kind.is_file())
                && let Ok(file) = entry.path().strip_prefix(root)
            {
                let file = file.to_string_lossy().replace('\\', "/");
                let codes = [
                    Code::of(entry.path()).map(|code| (code, false)),
                    Language::is_script(entry.path()).then_some((PYTHON, true)),
                ];
                for (code, is_script) in codes.into_iter().flatten().filter(|(code, _)| wanted(*code)) {
                    let text = Text { code, file: file.clone(), left_out: None, is_script };
                    found.lock().unwrap_or_else(|broken| broken.into_inner()).push(text);
                }
            }
            ignore::WalkState::Continue
        })
    });
    found.into_inner().unwrap_or_else(|broken| broken.into_inner())
}

/// Whether a file has code of the language, and where the names stand in it, outside of comments and texts.
fn places<'a>(
    text: &Text,
    roots: [&Path; 2],
    (finder, names): &Finder<'a>,
) -> (bool, Vec<(&'a Name, Place)>) {
    let read = roots.iter().find_map(|root| std::fs::read(root.join(&text.file)).ok());
    let Some(bytes) = read else { return (false, Vec::new()) };
    if text.is_script && !bytes.windows(6).any(|word| word == b"python") {
        return (false, Vec::new());
    }
    let mut found: Vec<(Range<usize>, u32, &Name)> = Vec::new();
    let sign = text.code.comment().as_bytes();
    let (mut line, mut counted) = (1, 0);
    for one in finder.find_overlapping_iter(&bytes) {
        let ((name, wanted), at) = (names[one.pattern().as_usize()], one.range());
        let is_part = |byte: &u8| {
            byte.is_ascii_alphanumeric()
                || *byte == b'_'
                || !byte.is_ascii()
                || *byte == b'-' && text.code.is_shell()
        };
        if bytes[..at.start].last().is_some_and(is_part) || bytes.get(at.end).is_some_and(is_part) {
            continue;
        }
        // In a script nothing tells what it stands in.
        if !text.is_script && !wanted.can_stand(&bytes, &at) {
            continue;
        }
        // They come in the order in which they end.
        let from = at.start.max(counted);
        line += bytes[counted..from].iter().filter(|byte| **byte == b'\n').count() as u32;
        counted = from;
        let begin = bytes[..at.start].iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
        // Such a line is no code wherever it stands, and most words that are no names are in comments.
        if bytes[begin..at.start].trim_ascii_start().starts_with(sign) {
            continue;
        }
        let is_left_out = |lines: &Vec<(u32, u32)>| lines.iter().any(|(a, b)| (*a..=*b).contains(&line));
        if wanted.everywhere || text.left_out.as_ref().is_none_or(is_left_out) {
            found.push((at, line, name));
        }
    }
    if found.is_empty() {
        return (true, Vec::new());
    }
    found.sort_by_key(|(at, ..)| at.start);
    let hows = match holders::language(Path::new(&text.file)) {
        // The code of Python in a script is a text for the script.
        Some(lang) if !text.is_script && holders::has_grammar(lang) => {
            let at: Vec<Range<usize>> = found.iter().map(|(at, ..)| at.clone()).collect();
            holders::uses(lang, &bytes, &at)
        }
        _ => {
            let is_comment = |at: &Range<usize>| {
                let begin =
                    bytes[..at.start].iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
                bytes[begin..at.start].windows(sign.len()).any(|part| part == sign)
            };
            found
                .iter()
                .map(|(at, ..)| {
                    (!is_comment(at)).then_some(Use { how: How::Named, scope: None, in_type: true })
                })
                .collect()
        }
    };
    let place = |((_, line, name), how): ((_, u32, _), Option<Use>)| {
        Some((name, Place { file: text.file.clone(), line, used: how? }))
    };
    (true, found.into_iter().zip(hows).filter_map(place).collect())
}
