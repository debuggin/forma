//! Reads a search as one types it in a shell, for grep, git grep, ripgrep or ast-grep, and makes the question of it that these
//! programs would answer. Nothing is run. What would change the result and is not known here is refused by its name.

mod pipe;

use crate::find::{Binary, Finder, Lines, Place};
use crate::show::{Answer, Question};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// A search as it was typed.
struct Typed {
    pub finder: Finder,
    pub place: Place,
    print: Print,
    /// What the caller should know of it, a line for each.
    pub notes: Vec<String>,
}

/// A word of a command line. A sign that stood in quotes means itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Word {
    text: Vec<(char, bool)>,
}

impl Word {
    fn text(&self) -> String {
        self.text.iter().map(|(sign, _)| *sign).collect()
    }

    /// Whether a shell would put the names of files in its place.
    fn is_glob(&self) -> bool {
        self.text.iter().any(|(sign, quoted)| !quoted && matches!(sign, '*' | '?' | '[' | '{'))
    }
}

/// What a flag does to the answer.
#[derive(Clone, Copy)]
enum Does {
    /// Has no effect on a line sent down a pipe.
    Nothing,
    /// The same, and it has a value.
    NothingWith,
    Sets(&'static str),
    Takes(&'static str),
}
use Does::{Nothing, NothingWith, Sets, Takes};

type Flags = &'static [(&'static [&'static str], Does)];

const GREP: Flags = &[
    (&["-n", "--line-number"], Sets("number")),
    (&["-H", "--with-filename"], Sets("filename")),
    (&["-h", "--no-filename"], Sets("no filename")),
    (&["--color", "--colour"], Takes("color")),
    (&["-s", "--no-messages", "--line-buffered", "-U", "--binary"], Nothing),
    (&["-r", "-R", "--recursive", "--dereference-recursive"], Sets("deep")),
    (&["-G", "--basic-regexp"], Sets("basic")),
    (&["-E", "--extended-regexp"], Sets("extended")),
    (&["-F", "--fixed-strings"], Sets("fixed")),
    (&["-P", "--perl-regexp"], Sets("perl")),
    (&["-i", "-y", "--ignore-case"], Sets("ignore case")),
    (&["--no-ignore-case"], Sets("case")),
    (&["-l", "--files-with-matches"], Sets("only files")),
    (&["-c", "--count"], Sets("count")),
    (&["-q", "--quiet", "--silent"], Sets("quiet")),
    (&["-o", "--only-matching"], Sets("only match")),
    (&["-v", "--invert-match"], Sets("invert")),
    (&["-w", "--word-regexp"], Sets("word")),
    (&["-x", "--line-regexp"], Sets("line")),
    (&["-a", "--text"], Sets("text")),
    (&["-I"], Sets("no binary")),
    (&["-e", "--regexp"], Takes("pattern")),
    (&["-m", "--max-count"], Takes("most")),
    (&["-A", "--after-context"], Takes("after")),
    (&["-B", "--before-context"], Takes("before")),
    (&["-C", "--context"], Takes("around")),
    (&["--include"], Takes("glob")),
    (&["--exclude"], Takes("no file")),
    (&["--exclude-dir"], Takes("no folder")),
];

/// What git grep has beside the flags of grep.
const GIT_GREP: Flags = &[(&["--no-color"], Nothing), (&["--name-only"], Sets("only files"))];

const RIPGREP: Flags = &[
    (&["-n", "--line-number"], Sets("number")),
    (&["-N", "--no-line-number"], Sets("no number")),
    (&["-H", "--with-filename"], Sets("filename")),
    (&["-I", "--no-filename"], Sets("no filename")),
    (&["--no-heading", "--no-column", "--no-messages", "--no-config", "--line-buffered"], Nothing),
    (&["--color"], Takes("color")),
    (&["-j", "--threads"], NothingWith),
    (&["-F", "--fixed-strings"], Sets("fixed")),
    (&["-P", "--pcre2"], Sets("perl")),
    (&["-i", "--ignore-case"], Sets("ignore case")),
    (&["-s", "--case-sensitive"], Sets("case")),
    (&["-S", "--smart-case"], Sets("smart case")),
    (&["-l", "--files-with-matches"], Sets("only files")),
    (&["-c", "--count"], Sets("count")),
    (&["-q", "--quiet"], Sets("quiet")),
    (&["-o", "--only-matching"], Sets("only match")),
    (&["-v", "--invert-match"], Sets("invert")),
    (&["-w", "--word-regexp"], Sets("word")),
    (&["-x", "--line-regexp"], Sets("line")),
    (&["-a", "--text"], Sets("text")),
    (&["-U", "--multiline"], Sets("multiline")),
    (&["--multiline-dotall"], Sets("dot all")),
    (&["-.", "--hidden"], Sets("hidden")),
    (&["--no-ignore"], Sets("all")),
    (&["-u", "--unrestricted"], Sets("less")),
    (&["-e", "--regexp"], Takes("pattern")),
    (&["-m", "--max-count"], Takes("most")),
    (&["-A", "--after-context"], Takes("after")),
    (&["-B", "--before-context"], Takes("before")),
    (&["-C", "--context"], Takes("around")),
    (&["-g", "--glob"], Takes("glob")),
    (&["-t", "--type"], Takes("type")),
    (&["-T", "--type-not"], Takes("no type")),
];

const AST_GREP: Flags = &[
    (&["--color", "--heading"], NothingWith),
    (&["-p", "--pattern"], Takes("pattern")),
    (&["-l", "--lang"], Takes("language")),
    (&["--globs"], Takes("glob")),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Program {
    Grep,
    GitGrep,
    Ripgrep,
    AstGrep,
}

/// What the flags of a command came to.
#[derive(Default)]
struct Given {
    set: BTreeSet<&'static str>,
    /// How often ripgrep was told to pass over less.
    less: usize,
    taken: Vec<(&'static str, String)>,
    /// Neither a flag nor its value.
    others: Vec<Word>,
    /// So many of them stand before a --.
    before: Option<usize>,
}

impl Given {
    fn is(&self, name: &str) -> bool {
        self.set.contains(name)
    }

    fn all(&self, name: &str) -> Vec<String> {
        self.taken.iter().filter(|(known, _)| *known == name).map(|(_, value)| value.clone()).collect()
    }

    fn count(&self, name: &str) -> Result<Option<usize>> {
        let Some(last) = self.all(name).pop() else { return Ok(None) };
        last.parse().map(Some).with_context(|| format!("'{last}' is no number"))
    }
}

/// A pipeline, optionally conditional on the previous pipeline succeeding.
#[derive(Default)]
struct Command {
    text: String,
    then: bool,
    stages: Vec<Vec<Word>>,
}

pub(crate) fn answers(line: &str, folder: &Path, since: Instant, unwanted: &AtomicBool) -> Vec<Answer> {
    let commands = match split(line) {
        Ok(commands) => commands,
        Err(error) => return vec![Answer::plain(format!("$ {line}\nNot searched: {error:#}\n"))],
    };
    let mut folder = folder.to_path_buf();
    let mut success = true;
    let mut answers = Vec::new();
    for command in commands {
        let mut answer = if command.then && !success {
            Answer::plain("Skipped after && because the previous command failed.\n".into())
        } else {
            match pipeline(command.stages, &mut folder, since, unwanted) {
                Ok((answer, ok)) => {
                    success = ok;
                    answer
                }
                Err(error) => {
                    success = false;
                    Answer::plain(format!("Not searched: {error:#}\n"))
                }
            }
        };
        answer.start = format!("$ {}\n{}", command.text, answer.start);
        answers.push(answer);
    }
    answers
}

fn pipeline(
    stages: Vec<Vec<Word>>,
    folder: &mut PathBuf,
    since: Instant,
    unwanted: &AtomicBool,
) -> Result<(Answer, bool)> {
    let mut stages = stages.into_iter();
    let mut first = stages.next().context("There is no command")?.into_iter();
    let name = first.next().context("There is no command")?.text();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if name == "cd" {
        let path = first.next().context("cd needs a folder")?;
        if stages.len() != 0 || first.len() != 0 {
            bail!("cd takes one folder and no pipe");
        }
        let path = crate::tools::plain(&whole(&path, folder));
        if !path.is_dir() {
            bail!("There is no folder {}", path.display());
        }
        *folder = path;
        return Ok((Answer::plain(String::new()), true));
    }
    let stream = if let Some(reader) = pipe::reader(name, first.as_slice())? {
        reader.read(folder, unwanted)?
    } else {
        let typed = search(name, first.peekable(), folder)?;
        if stages.len() == 0 && !typed.print.quiet {
            let question = Question {
                finder: typed.finder,
                place: typed.place,
                limit: None,
                only_files: typed.print.names || typed.print.count,
                since,
            };
            let mut answer = question.answer(unwanted)?;
            let ok = answer.success() && typed.notes.is_empty();
            for note in typed.notes.into_iter().rev() {
                answer.start = note + "\n" + &answer.start;
            }
            return Ok((answer, ok));
        }
        pipe::search(typed, folder, unwanted)?
    };
    Ok(stages.try_fold(stream, |stream, words| stream.pipe(words))?.answer(since))
}

fn search(
    name: &str,
    mut words: std::iter::Peekable<impl Iterator<Item = Word>>,
    folder: &Path,
) -> Result<Typed> {
    let mut folder = folder.to_path_buf();
    let mut before = Vec::new();
    let program = match name {
        "grep" => Program::Grep,
        "egrep" => {
            before.push("extended");
            Program::Grep
        }
        "fgrep" => {
            before.push("fixed");
            Program::Grep
        }
        "rg" => Program::Ripgrep,
        "git" => {
            while let Some(word) = words.next_if(|word| word.text() != "grep") {
                match &*word.text() {
                    "--no-pager" => {}
                    "-C" => {
                        let to = words.next().context("the flag -C has no value")?;
                        folder = crate::tools::plain(&whole(&to, &folder));
                    }
                    other => bail!("'git {other}' is not read here, only git grep"),
                }
            }
            words.next().context("'git' alone is no search; git grep is one")?;
            Program::GitGrep
        }
        "ast-grep" | "sg" => {
            words.next_if(|word| word.text() == "run");
            if let Some(other) = words.next_if(|word| ["scan", "test", "new", "lsp"].contains(&&*word.text()))
            {
                bail!("'{name} {}' is not read here, only a pattern with -p", other.text());
            }
            Program::AstGrep
        }
        _ => bail!("'{name}' is not a supported search or file read"),
    };
    let mut given = flags(program, words)?;
    given.set.extend(before);
    match program {
        Program::AstGrep => syntax(&given, &folder),
        _ => text(program, given, &folder),
    }
}

/// Sorts the words behind the program into flags, their values, and others.
fn flags(program: Program, words: impl Iterator<Item = Word>) -> Result<Given> {
    let known = match program {
        Program::Grep | Program::GitGrep => GREP,
        Program::Ripgrep => RIPGREP,
        Program::AstGrep => AST_GREP,
    };
    let find = |flag: &str| {
        let own = if program == Program::GitGrep { GIT_GREP } else { &[] };
        let found = own.iter().chain(known).find(|(names, _)| names.contains(&flag)).map(|(_, does)| *does);
        found.with_context(|| format!("the flag {flag} is not read here, and could change what is found"))
    };
    let mut given = Given::default();
    let mut words = words;
    let mut are_flags = true;
    while let Some(word) = words.next() {
        let text = word.text();
        if !are_flags || !text.starts_with('-') || text == "-" {
            given.others.push(word);
            continue;
        }
        if text == "--" {
            are_flags = false;
            given.before = Some(given.others.len());
            continue;
        }
        let mut value = |flag: &str, own: Option<String>| {
            own.or_else(|| words.next().map(|word| word.text()))
                .with_context(|| format!("the flag {flag} has no value"))
        };
        if text.starts_with("--") {
            let (flag, own) = match text.split_once('=') {
                Some((flag, own)) => (flag, Some(own.to_string())),
                None => (&*text, None),
            };
            match find(flag)? {
                Nothing => {}
                NothingWith => drop(value(flag, own)?),
                Takes("color") => {
                    // In grep the optional argument must follow an equals sign.
                    let mode = if program == Program::Ripgrep {
                        value(flag, own)?
                    } else {
                        own.unwrap_or_else(|| "always".into())
                    };
                    if !matches!(mode.as_str(), "never" | "auto") {
                        bail!("{flag}={mode} cannot be passed on as plain text");
                    }
                }
                Sets("less") => given.less += 1,
                Sets(name) => drop(given.set.insert(name)),
                Takes(name) => given.taken.push((name, value(flag, own)?)),
            }
            continue;
        }
        let signs: Vec<char> = text.chars().skip(1).collect();
        if matches!(program, Program::Grep | Program::GitGrep) && signs.iter().all(char::is_ascii_digit) {
            given.taken.push(("around", signs.iter().collect()));
            continue;
        }
        for (at, sign) in signs.iter().enumerate() {
            let flag = format!("-{sign}");
            let rest: String = signs[at + 1..].iter().collect();
            let own = (!rest.is_empty()).then(|| rest.trim_start_matches('=').to_string());
            match find(&flag)? {
                Nothing => {}
                Sets("less") => given.less += 1,
                Sets(name) => drop(given.set.insert(name)),
                NothingWith => {
                    value(&flag, own)?;
                    break;
                }
                Takes(name) => {
                    given.taken.push((name, value(&flag, own)?));
                    break;
                }
            }
        }
    }
    Ok(given)
}

fn matcher(program: Program, given: &mut Given, notes: &mut Vec<String>) -> Result<Finder> {
    let mut patterns = given.all("pattern");
    if patterns.is_empty() {
        if given.others.is_empty() {
            bail!("there is no pattern");
        }
        patterns.push(given.others.remove(0).text());
    }
    // A pattern of several lines is one for each line.
    let patterns: Vec<String> = if given.is("multiline") {
        patterns
    } else {
        patterns.iter().flat_map(|one| one.split('\n')).map(String::from).collect()
    };
    let is_git = program == Program::GitGrep;
    let is_grep = program == Program::Grep || is_git;
    let mut regex = Vec::new();
    for pattern in &patterns {
        regex.push(match pattern {
            one if given.is("fixed") => literal(one),
            one if !is_grep || given.is("perl") => one.clone(),
            one => as_grep(one, given.is("extended"), notes),
        });
    }
    if regex.len() > 1 && !given.is("fixed") && regex.iter().any(|one| refers_back(one)) {
        bail!("several patterns, of which one refers back with \\1, are not read here");
    }
    let mut regex = match &regex[..] {
        [one] => one.clone(),
        all => all.iter().map(|one| format!("(?:{one})")).collect::<Vec<_>>().join("|"),
    };
    if given.is("word") {
        regex = format!(r"(?<!\w)(?:{regex})(?!\w)");
    }
    if given.is("line") {
        regex = format!("^(?:{regex})$");
    }
    if given.is("dot all") {
        regex = format!("(?s:{regex})");
    }
    let is_small = !patterns.iter().any(|one| one.chars().any(char::is_uppercase));
    let ignore_case = given.is("ignore case") || given.is("smart case") && is_small;
    let around = given.count("around")?;
    let lines = Lines {
        ignore_case: ignore_case && !given.is("case"),
        multiline: given.is("multiline"),
        before: given.count("before")?.or(around).unwrap_or(0),
        after: given.count("after")?.or(around).unwrap_or(0),
        invert: given.is("invert"),
        only_match: given.is("only match"),
        most: given.count("most")?.map(|most| most as u64),
        binary: match () {
            () if given.is("text") => Binary::Text,
            () if given.is("no binary") => Binary::PassedOver,
            () if is_grep || given.less > 2 => Binary::Told,
            () => Binary::AsNamed,
        },
    };
    Finder::text(&regex, lines)
}

/// Prefixes count as part of a line for a subsequent filter.
#[derive(Default)]
struct Print {
    number: bool,
    filename: bool,
    context: bool,
    names: bool,
    count: bool,
    quiet: bool,
    zeros: bool,
}

impl Print {
    fn new(program: Program, given: &Given, files: bool) -> Self {
        Self {
            names: given.is("only files"),
            quiet: given.is("quiet"),
            count: given.is("count"),
            zeros: program == Program::Grep,
            number: given.is("number") && !given.is("no number"),
            filename: (files || given.is("filename")) && !given.is("no filename"),
            context: given.taken.iter().any(|(key, _)| matches!(*key, "around" | "before" | "after")),
        }
    }
}

fn text(program: Program, mut given: Given, folder: &Path) -> Result<Typed> {
    let mut notes = Vec::new();
    let has_own = !given.all("pattern").is_empty();
    let finder = matcher(program, &mut given, &mut notes)?;
    let is_git = program == Program::GitGrep;
    let is_grep = program == Program::Grep || is_git;
    let mut globs = given.all("glob");
    if is_grep {
        globs.extend(given.all("no file").iter().map(|glob| format!("!{glob}")));
        let folders = given.all("no folder");
        globs.extend(folders.iter().map(|glob| format!("!{}/", glob.trim_end_matches('/'))));
        // What git keeps of itself is no text of anybody's.
        globs.push("!.git/".to_string());
    }
    if is_git {
        // What stands before the -- names a commit, when it is no path.
        let before =
            given.before.map_or(given.others.len(), |before| before.saturating_sub(usize::from(!has_own)));
        let is_path = |word: &&Word| word.text().contains(['*', '?', ':']) || whole(word, folder).exists();
        if let Some(other) = given.others.iter().take(before).find(|word| !is_path(word)) {
            bail!("'{}' is no path here; what a commit had is not searched", other.text());
        }
        let place = Place { paths: tracked(&given.others, folder)?, hidden: true, ..Place::default() };
        let print = Print::new(program, &given, true);
        return Ok(Typed { finder, place, print, notes });
    }
    if is_grep && !given.is("deep") && given.others.is_empty() {
        bail!("no file or folder is named; for a whole folder grep needs -r");
    }
    let mut paths = paths(&given.others, folder, &mut notes)?;
    if is_grep && !given.is("deep") {
        let folders: Vec<PathBuf> = paths.extract_if(.., |path| path.is_dir()).collect();
        let named: Vec<String> = folders.iter().map(|path| path.display().to_string()).collect();
        match named.is_empty() {
            true => {}
            false if paths.is_empty() => bail!("{} is a folder, for which grep needs -r", named.join(", ")),
            false => notes
                .push(format!("Passed over, for they are folders and there is no -r: {}", named.join(", "))),
        }
    }
    let place = Place {
        paths,
        globs,
        types: given.all("type"),
        not_types: given.all("no type"),
        hidden: is_grep || given.is("hidden") || given.less > 1,
        ignored: given.is("all") || given.less > 0,
    };
    let print = Print::new(program, &given, place.paths.len() != 1 || place.paths[0].is_dir());
    Ok(Typed { finder, place, print, notes })
}

fn syntax(given: &Given, folder: &Path) -> Result<Typed> {
    let mut notes = Vec::new();
    let pattern = given.all("pattern").pop().context("there is no pattern; ast-grep needs -p")?;
    let language =
        given.all("language").pop().context("there is no language; give it with -l, as in -l cpp")?;
    let paths = paths(&given.others, folder, &mut notes)?;
    let finder = Finder::syntax(&pattern, &language)?;
    if finder.has_error() {
        notes.push("The pattern is no whole piece of code in this language, so it may never fit".to_string());
    }
    let place = Place { paths, globs: given.all("glob"), ..Place::default() };
    Ok(Typed { finder, place, print: Print::default(), notes })
}

/// The files git keeps that fit these paths, as git itself finds them.
fn tracked(words: &[Word], folder: &Path) -> Result<Vec<PathBuf>> {
    let mut asked = vec!["ls-files".to_string(), "-z".to_string(), "--".to_string()];
    for word in words {
        let some = if word.is_glob() { expand(word, folder) } else { Vec::new() };
        if some.is_empty() {
            asked.push(word.text());
        }
        asked.extend(some.iter().map(|path| path.to_string_lossy().into_owned()));
    }
    let told = crate::calls::git(folder, &asked.iter().map(String::as_str).collect::<Vec<_>>())?;
    let files = told.split(|byte| *byte == 0).filter(|name| !name.is_empty());
    let files = files.map(|name| crate::tools::plain(&folder.join(&*String::from_utf8_lossy(name))));
    // One that is deleted and not yet committed is still kept.
    let files: Vec<PathBuf> = files.filter(|file| file.is_file()).collect();
    if files.is_empty() {
        bail!("git keeps no file here that fits {}", asked[3..].join(" "));
    }
    Ok(files)
}

/// The path a word means; what is no whole path counts from `folder`.
fn whole(word: &Word, folder: &Path) -> PathBuf {
    let text = word.text();
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match (text.strip_prefix("~/"), word.text.first()) {
        (Some(rest), Some((_, false))) => {
            home().map_or_else(|| folder.join(&text), |home| Path::new(&home).join(rest))
        }
        _ => folder.join(&text),
    }
}

/// The files and folders a command names, those a shell would put in the place of * among them. One that is not there is
/// told of; the others are searched, as the programs do.
fn paths(words: &[Word], folder: &Path, notes: &mut Vec<String>) -> Result<Vec<PathBuf>> {
    if words.is_empty() {
        return Ok(vec![folder.to_path_buf()]);
    }
    let mut found = Vec::new();
    for word in words {
        let text = word.text();
        let some = if word.is_glob() { expand(word, folder) } else { Vec::new() };
        if !some.is_empty() {
            found.extend(some);
            continue;
        }
        let path = crate::tools::plain(&whole(word, folder));
        if path.exists() {
            found.push(path);
        } else {
            notes.push(format!("There is no file or folder {text}"));
        }
    }
    if found.is_empty() {
        bail!("{}", notes.join("; "));
    }
    Ok(found)
}

/// The files and folders whose names fit, as a shell finds them.
fn expand(word: &Word, folder: &Path) -> Vec<PathBuf> {
    // A sign in quotes is written so that it means itself, and / so as Windows writes it, too.
    let mut pattern = String::new();
    for (sign, quoted) in &word.text {
        match sign {
            '\\' if cfg!(windows) => pattern.push('/'),
            '*' | '?' | '[' | ']' | '{' | '}' | '\\' if *quoted => pattern.extend(['[', *sign, ']']),
            _ => pattern.push(*sign),
        }
    }
    let mut open: Vec<PathBuf> = vec![folder.to_path_buf()];
    let parts = parts(&pattern);
    for (at, part) in parts.iter().enumerate() {
        let mut next = Vec::new();
        let is_plain = !part.contains(['*', '?', '[', '{']);
        // Set apart, so that a * does not stand for a name that begins with a dot.
        let is_hidden = part.starts_with(['.', '[', '{']);
        let Ok(fits) = globset::GlobBuilder::new(part).literal_separator(true).build() else {
            return Vec::new();
        };
        let fits = fits.compile_matcher();
        for here in open {
            if is_plain {
                let there = if at == 0 && pattern.starts_with('/') { PathBuf::from("/") } else { here };
                // A drive is a path of its own.
                next.push(if part.ends_with(':') {
                    PathBuf::from(format!("{part}/"))
                } else {
                    there.join(part)
                });
                continue;
            }
            let here = if at == 0 && pattern.starts_with('/') { PathBuf::from("/") } else { here };
            let names = here.read_dir().into_iter().flatten().flatten().map(|entry| entry.file_name());
            let names = names.filter(|name| {
                let name = name.to_string_lossy();
                fits.is_match(&*name) && (is_hidden || !name.starts_with('.'))
            });
            let mut names: Vec<_> = names.collect();
            names.sort();
            next.extend(names.into_iter().map(|name| here.join(name)));
        }
        open = next;
    }
    open.into_iter().map(|path| crate::tools::plain(&path)).filter(|path| path.exists()).collect()
}

/// The parts of a path; a / within {} parts nothing.
fn parts(pattern: &str) -> Vec<String> {
    let (mut parts, mut depth) = (vec![String::new()], 0);
    for sign in pattern.chars() {
        match sign {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if sign == '/' && depth <= 0 {
            parts.push(String::new());
        } else {
            parts.last_mut().expect("there is one").push(sign);
        }
    }
    parts.retain(|part| !part.is_empty());
    parts
}

/// Splits a command line into words as a shell does, those behind a pipe apart.
fn split(line: &str) -> Result<Vec<Command>> {
    let signs: Vec<char> = line.trim().chars().collect();
    let mut commands = Vec::new();
    let mut command = Command::default();
    let mut start = 0;
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut at = 0;
    let next = |at: usize| signs.get(at + 1).copied();
    while at < signs.len() {
        let sign = signs[at];
        let begun = word.is_some();
        let drive = word.as_ref().is_some_and(|w| w.text.get(1).is_some_and(|(c, _)| *c == ':'));
        let mut put = |sign: char, quoted: bool| word.get_or_insert_default().text.push((sign, quoted));
        match sign {
            '\'' => {
                let end =
                    signs[at + 1..].iter().position(|sign| *sign == '\'').context("a ' is not closed")?;
                word.get_or_insert_default()
                    .text
                    .extend(signs[at + 1..=at + end].iter().map(|sign| (*sign, true)));
                at += end + 1;
            }
            '"' => {
                word.get_or_insert_default();
                at += 1;
                loop {
                    let sign = *signs.get(at).ok_or_else(|| anyhow!("a \" is not closed"))?;
                    let text = &mut word.get_or_insert_default().text;
                    match (sign, next(at)) {
                        ('"', _) => break,
                        ('\\', Some(one @ ('"' | '\\' | '$' | '`'))) => {
                            text.push((one, true));
                            at += 1;
                        }
                        ('\\', Some('\n')) => at += 1,
                        ('$' | '`', _) => {
                            is_plain(sign, next(at))?;
                            text.push((sign, true));
                        }
                        _ => text.push((sign, true)),
                    }
                    at += 1;
                }
            }
            '\\' => {
                // A path of Windows is not meant to lose its signs.
                let is_path = drive || !begun && next(at) == Some('\\');
                match next(at) {
                    Some('\n') => at += 1,
                    Some(one) if is_path && one != '\'' => put('\\', true),
                    Some(one) => {
                        put(one, true);
                        at += 1;
                    }
                    None => bail!("the command ends with a \\"),
                }
            }
            '>' | '<' => {
                let from = word.take().map(|word| word.text()).unwrap_or_default();
                let rest: String = signs[at + 1..].iter().collect();
                let rest = rest.trim_start();
                // Where the program's complaints go makes no difference here.
                let end = rest.find([' ', '\n', '|', ';', ')']).unwrap_or(rest.len());
                if sign == '<' || from != "2" || !["&1", "/dev/null", "NUL", "nul"].contains(&&rest[..end]) {
                    bail!("a redirection ({sign}) is not read here; the answer comes back to you");
                }
                at = signs.len() - rest[end..].chars().count();
                continue;
            }
            '|' if !matches!(next(at), Some('|' | '&')) => {
                words.extend(word.take());
                if words.is_empty() {
                    bail!("missing command before |");
                }
                command.stages.push(std::mem::take(&mut words));
            }
            ';' | '\n' | '&' if sign != '&' || next(at) == Some('&') => {
                words.extend(word.take());
                if words.is_empty() {
                    if sign == '\n' {
                        at += 1;
                        continue;
                    }
                    bail!("missing command before {sign}");
                }
                command.stages.push(std::mem::take(&mut words));
                command.text = signs[start..at].iter().collect::<String>().trim().to_owned();
                commands.push(std::mem::take(&mut command));
                command.then = sign == '&';
                if command.then {
                    at += 1;
                }
                start = at + 1;
            }
            '|' | '&' | '(' | ')' => bail!("the shell operator {sign} is not read here"),
            '$' | '`' => {
                is_plain(sign, next(at))?;
                put(sign, false);
            }
            '#' if !begun => {
                while at < signs.len() && signs[at] != '\n' {
                    at += 1;
                }
                continue;
            }
            _ if sign.is_whitespace() => words.extend(word.take()),
            _ => put(sign, false),
        }
        at += 1;
    }
    words.extend(word);
    if words.is_empty() && (!command.stages.is_empty() || command.then) {
        bail!("missing command after | or &&");
    }
    if !words.is_empty() || commands.is_empty() {
        command.stages.push(words);
        command.text = signs[start..].iter().collect::<String>().trim().to_owned();
        commands.push(command);
    }
    Ok(commands)
}

/// Whether this $ or ` means itself; else a shell would put something in its place.
fn is_plain(sign: char, next: Option<char>) -> Result<()> {
    match (sign, next) {
        ('`', _) | ('$', Some('(')) => {
            bail!("a command within the command is not read here; write what it gives")
        }
        ('$', Some(one)) if one.is_alphanumeric() || "_{?!@*#".contains(one) => {
            bail!("a variable (${one}...) is not read here; write its value, or ' instead of \" around the $")
        }
        _ => Ok(()),
    }
}

fn literal(text: &str) -> String {
    let mut out = String::new();
    for sign in text.chars() {
        if sign.is_ascii_punctuation() && !matches!(sign, '<' | '>' | '_') {
            out.push('\\');
        }
        out.push(sign);
    }
    out
}

/// Whether a pattern has a \1 in it.
fn refers_back(pattern: &str) -> bool {
    let mut signs = pattern.chars();
    while let Some(sign) = signs.next() {
        if sign == '\\' && signs.next().is_some_and(|sign| sign.is_ascii_digit()) {
            return true;
        }
    }
    false
}

/// Writes a pattern of grep as ripgrep has it. Basic patterns have \| \( \{ \+ \? where extended ones have the bare
/// sign, and in [] a \ means itself.
fn as_grep(pattern: &str, extended: bool, notes: &mut Vec<String>) -> String {
    let signs: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    // Where an expression begins, a ^ is the beginning of the line and a * is a star.
    let mut begins = true;
    let mut at = 0;
    while at < signs.len() {
        let (mut sign, mut escaped) = (signs[at], false);
        if sign == '\\' && at + 1 < signs.len() {
            at += 1;
            (sign, escaped) = (signs[at], true);
        }
        let was = std::mem::take(&mut begins);
        let is_operator = escaped != extended;
        let ends = |at: usize| match signs[at + 1..] {
            [] => true,
            ['\\', '|' | ')', ..] => !extended,
            _ => false,
        };
        match sign {
            '(' | '|' if is_operator => {
                out.push(sign);
                begins = true;
            }
            ')' if is_operator => out.push(sign),
            '+' | '?' if is_operator && !was => out.push(sign),
            '*' if !escaped && !was => out.push(sign),
            '{' if is_operator && !was => match interval(&signs[at + 1..], extended) {
                Some((text, length)) => {
                    out += &text;
                    at += length;
                }
                None => out += r"\{",
            },
            '[' if !escaped => at += bracket(&signs[at..], &mut out),
            '^' if !escaped && (extended || was) => {
                out.push('^');
                begins = true;
            }
            '$' if !escaped && (extended || ends(at)) => out.push('$'),
            '.' if !escaped => out.push('.'),
            '<' if escaped => out += r"\b(?=\w)",
            '>' if escaped => out += r"\b(?<=\w)",
            '`' if escaped => out.push('^'),
            '\'' if escaped => out.push('$'),
            'w' | 'W' | 's' | 'S' | 'b' | 'B' | '1'..='9' if escaped => out.extend(['\\', sign]),
            _ => {
                if escaped && sign.is_ascii_alphabetic() {
                    notes.push(format!(
                        "For grep \\{sign} is the letter {sign}; rg and grep -P know it as more"
                    ));
                }
                out += &literal(&sign.to_string());
            }
        }
        at += 1;
    }
    out
}

/// How often something is repeated, written {2,3}, from behind the bracket: as a pattern, and its length.
fn interval(signs: &[char], extended: bool) -> Option<(String, usize)> {
    let end = signs.iter().position(|sign| !sign.is_ascii_digit() && *sign != ',')?;
    let inside: String = signs[..end].iter().collect();
    let closes = if extended { &['}'][..] } else { &['\\', '}'][..] };
    let is_one = signs[end..].starts_with(closes) && inside.contains(|sign: char| sign.is_ascii_digit());
    let from = if inside.starts_with(',') { "0" } else { "" };
    is_one.then(|| (format!("{{{from}{inside}}}"), end + closes.len()))
}

/// Writes a set of signs, from its [ on, and returns how many signs behind that belong to it.
fn bracket(signs: &[char], out: &mut String) -> usize {
    let begin = 1 + usize::from(signs.get(1) == Some(&'^'));
    let mut set = String::from(if begin == 2 { "[^" } else { "[" });
    let mut at = begin;
    while at < signs.len() {
        match signs[at] {
            ']' if at > begin => {
                *out += &set;
                out.push(']');
                return at;
            }
            '[' if signs.get(at + 1) == Some(&':') => {
                let rest: String = signs[at..].iter().collect();
                let Some(end) = rest.find(":]") else { break };
                set += &rest[..end + 2];
                at += rest[..end + 2].chars().count();
                continue;
            }
            sign @ ('\\' | '[' | ']' | '&' | '~') => set.extend(['\\', sign]),
            sign => set.push(sign),
        }
        at += 1;
    }
    // It is not closed, which grep refuses; the pattern then says so by itself.
    out.push('[');
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        split(line).unwrap().iter().flat_map(|c| &c.stages).flatten().map(Word::text).collect()
    }

    #[test]
    fn words_are_split_as_in_a_shell() {
        assert_eq!(
            words(r#"grep -n 'a b' "c \"d\" \.e$" f\ g"#),
            ["grep", "-n", "a b", r#"c "d" \.e$"#, "f g"]
        );
        assert_eq!(
            words(r"rg x C:\code\src 'C:\a b' src/libs"),
            ["rg", "x", r"C:\code\src", r"C:\a b", "src/libs"]
        );
        assert_eq!(words("rg '' src 2>/dev/null; "), ["rg", "", "src"]);
        assert_eq!(words("rg a src 2>&1 # why"), ["rg", "a", "src"]);
    }

    #[test]
    fn what_only_a_shell_can_do_is_named() {
        let refused = |line: &str| {
            answers(line, Path::new("."), Instant::now(), &AtomicBool::new(false)).pop().unwrap().start
        };
        assert!(refused("cat Cargo.toml | sort -u").contains("the pipe | sort"));
        assert!(refused("cd src; ls").contains("'ls' is not a supported"));
        assert!(refused("grep -rn \"$NAME\" src").contains("a variable ($N...)"));
        assert!(refused("grep -rn $(cat a) src").contains("a command within the command"));
        assert!(refused("grep -rn a src > out").contains("a redirection (>)"));
        assert!(refused("grep -rnz a src").contains("the flag -z is not read here"));
        assert!(refused("rg --files src").contains("the flag --files is not read here"));
        assert!(refused("ls src").contains("'ls' is not a supported"));
        assert!(refused("grep -rn 'a src").contains("a ' is not closed"));
    }

    #[test]
    fn a_pattern_of_grep_means_what_it_means_there() {
        let written = |pattern: &str, extended| as_grep(pattern, extended, &mut Vec::new());
        assert_eq!(written(r"a|b(c)+", false), r"a\|b\(c\)\+");
        assert_eq!(written(r"a\|b\(c\)\+", false), "a|b(c)+");
        assert_eq!(written(r"a|b(c)+\(", true), r"a|b(c)+\(");
        assert_eq!(written(r"*a^b$c$", false), r"\*a\^b\$c$");
        assert_eq!(written(r"[\w]x[^]a][[:alpha:]_]", false), r"[\\w]x[^\]a][[:alpha:]_]");
        assert_eq!(written(r"a\{2,3\}b{2}", false), r"a{2,3}b\{2\}");
        assert_eq!(written(r"a{2}b{c{,3}", true), r"a{2}b\{c{0,3}");
        let mut notes = Vec::new();
        assert_eq!((as_grep(r"\d\.", true, &mut notes).as_str(), notes.len()), (r"d\.", 1));
    }
}
