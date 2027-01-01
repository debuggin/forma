//! Puts into few lines what a graph says of one function.

use super::common::{OTHER, of};
use super::graph::{Edge, Function, Graph, Kind, Lines as Rows, Open, Use, Way};
use super::language::Language;
use super::states::Told;
use super::words::{Code, Now, Sort, Sought, Stands};
use crate::holders::How;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher};
use std::path::Path;

/// By what the callers are sorted: tests last, then file, line and number of the function.
pub(super) type Place<'a> = (bool, &'a str, u32, u32);

/// Where one caller calls, and in which ways.
#[derive(Default)]
struct Calls {
    lines: BTreeSet<u32>,
    how: BTreeSet<&'static str>,
}

/// Who uses a function, as the compilers know it.
#[derive(Default)]
struct Users<'a> {
    callers: BTreeMap<Place<'a>, Calls>,
    /// Those that only store it, pass it or export it.
    takers: BTreeMap<Place<'a>, Calls>,
    /// Callers that are not ours.
    library: BTreeSet<&'a str>,
}

/// A function's extent belongs to its file. A call in a macro can be in another.
pub(super) struct Location<'a> {
    pub file: &'a str,
    pub first: u32,
    pub last: u32,
    name: String,
}

impl<'a> Location<'a> {
    fn label(&self) -> String {
        format!("{}-{} {}", self.first, self.last, self.name)
    }

    pub fn full(&self) -> String {
        if self.file.is_empty() { self.name.clone() } else { format!("{}:{}", self.file, self.label()) }
    }

    pub fn at(&self, file: &'a str, lines: &BTreeSet<u32>) -> (&'a str, String) {
        let sites = places(lines);
        if self.file.is_empty() {
            return (file, format!("{sites} {}", self.name));
        }
        let mut label = self.label();
        if self.file == file {
            write!(label, " @{sites}").unwrap();
        } else {
            write!(label, " @{file}:{sites}").unwrap();
        }
        (self.file, label)
    }
}

/// Lines of a file as it is now.
pub struct Lines {
    pub first: usize,
    pub last: usize,
    /// The SHA-256 of the file. Without it the facts are taken to be on this state.
    pub state: Option<String>,
    /// What the text itself calls the function or type in them. That is all there is to go by when the file was read only
    /// in another state, whose lines are others.
    pub name: Option<String>,
}

impl Lines {
    fn are_of(&self, state: Option<&str>) -> bool {
        self.state.is_none() || state.is_none() || self.state.as_deref() == state
    }
}

/// The innermost that a line stands in.
pub(super) fn innermost(here: &[Rows], line: usize) -> Option<&Rows> {
    let around = here.iter().filter(|one| (one.first as usize..=one.last as usize).contains(&line));
    around.min_by_key(|one| one.last - one.first)
}

/// The one there is, if there are not several.
fn only(mut found: impl Iterator<Item = u32>) -> Option<u32> {
    found.next().filter(|_| found.next().is_none())
}

impl Graph {
    /// The function that is written in these lines of a file and ends with them.
    pub fn function_at(&self, file: &Path, lines: &Lines) -> Option<u32> {
        let file = self.number(file)?;
        let here = self.functions_in(file).into_iter();
        let here = here.filter(|id| !self.function(*id).flags.has("li"));
        let (now, before): (Vec<u32>, Vec<u32>) =
            here.partition(|id| lines.are_of(self.states.state(file, self.function(*id).told)));
        let ends_here = now.into_iter().filter(|id| {
            let it = self.function(*id);
            it.last as usize == lines.last && it.first as usize >= lines.first
        });
        let found = ends_here.min_by_key(|id| self.function(*id).first);
        found.or_else(|| {
            only(before.into_iter().filter(|id| {
                Some(word(self.language(file), self.function(*id).name))
                    == lines.name.as_deref().map(|name| word(self.language(file), name))
            }))
        })
    }

    /// The type that is written in these lines of a file.
    pub fn type_at(&self, file: &Path, lines: &Lines) -> Option<u32> {
        let file = self.number(file)?;
        let here = self.things_in(file).into_iter();
        let here = here.filter(|id| {
            let it = self.thing(*id);
            it.is_type && it.whole
        });
        let (now, before): (Vec<u32>, Vec<u32>) =
            here.partition(|id| lines.are_of(self.states.state(file, self.thing(*id).told)));
        let mut now = now.into_iter();
        now.find(|id| (lines.first..=lines.last).contains(&(self.thing(*id).line as usize))).or_else(|| {
            only(before.into_iter().filter(|id| {
                Some(word(None, self.thing(*id).name)) == lines.name.as_deref().map(|name| word(None, name))
            }))
        })
    }

    /// For each line the innermost function with a name that it stands in.
    pub fn functions_at(&self, file: &Path, lines: &[usize]) -> Vec<Option<u32>> {
        let here = self.number(file).map(|file| self.written(file).collect::<Vec<_>>()).unwrap_or_default();
        lines.iter().map(|line| innermost(&here, *line).map(|one| one.function)).collect()
    }

    /// The lines of the functions with a name that are written in a file.
    pub(super) fn written(&self, file: u32) -> impl Iterator<Item = Rows> {
        self.functions_in(file).into_iter().filter_map(|id| {
            let it = self.function(id);
            let rows = Rows { function: id, first: it.first, last: it.last, told: it.told };
            (!it.flags.has("li")).then_some(rows)
        })
    }

    /// All functions of this name; the types and namespaces it stands in may be left out from the left.
    pub fn named(&self, name: &str) -> Vec<u32> {
        let ends = |whole: &str| {
            let before = whole.strip_suffix(name);
            before.is_some_and(|before| before.is_empty() || before.ends_with([':', '.']))
        };
        let [mut found, _] = self.all_named();
        found.retain(|id| {
            let it = self.function(*id);
            ends(it.name) && !it.flags.has("li")
        });
        found
    }

    pub(super) fn number(&self, file: &Path) -> Option<u32> {
        let file = file.strip_prefix(&self.root).unwrap_or(file).to_string_lossy().replace('\\', "/");
        self.number_of(&file)
    }

    pub(super) fn code(&self, file: u32) -> Option<Code> {
        Code::of(Path::new(self.path(file)))
    }

    /// The field, property or value that is written in these lines and has this name.
    pub(super) fn value_at(&self, file: &Path, lines: &Lines) -> Option<u32> {
        let number = self.number(file)?;
        let name = word(self.language(number), lines.name.as_deref()?);
        let here = self.things_in(number).into_iter();
        only(here.filter(|id| {
            let it = self.thing(*id);
            !it.is_type
                && it.whole
                && (lines.first..=lines.last).contains(&(it.line as usize))
                && lines.are_of(self.states.state(number, it.told))
                && word(self.language(number), it.name) == name
        }))
    }

    /// The bare names of a function and of a type, as they are written where they are used.
    pub(super) fn word_of_function(&self, function: u32) -> &str {
        let it = self.function(function);
        word(self.language(it.file), it.name)
    }

    pub(super) fn word_of_thing(&self, thing: u32) -> &str {
        let it = self.thing(thing);
        word(self.language(it.file), it.name)
    }

    /// Whether a compiler has told of a type of this name.
    pub(super) fn has_type(&self, language: Option<Language>, name: &str) -> bool {
        let mut of_name = self.words.types.of(name);
        of_name.any(|id| self.language(self.thing(id).file) == language && self.word_of_thing(id) == name)
    }

    /// Whose name is to be sought for a function. `text` is what its own text calls it, with the type it stands in.
    pub(super) fn sought<'a>(&'a self, function: u32, text: Option<&'a str>) -> Option<Sought<'a>> {
        let it = self.function(function);
        let (sort, scope) = match self.language(it.file) {
            // Its key tells a type from a namespace: c:@N@harbour@S@Ship@F@fare.
            Some(Language::Cpp) => {
                let key = self.key(function).split("@F").next().unwrap_or_default();
                let mut parts = key.rsplit('@');
                let (last, kind) = (parts.next(), parts.next().unwrap_or_default());
                match last {
                    Some(name) if name == self.word_of_function(function) => (Sort::Type, None),
                    last if kind.starts_with(['S', 'U']) => (Sort::Method, last),
                    last => (Sort::Function, last.filter(|_| kind == "N")),
                }
            }
            language => sort(language, text.unwrap_or(it.name), text.is_some()),
        };
        let own = (self.path(it.file), it.first, it.last);
        Some(Sought { code: self.code(it.file)?, name: self.word_of_function(function), sort, scope, own })
    }

    /// The files in which a function was used before they changed. What they hold now is not read yet.
    pub(super) fn used_before(&self, function: u32, now: &Now) -> BTreeSet<&str> {
        let old = self.uses(function).into_iter().filter(|(edge, _)| !now.is_now(self, edge.file, edge.told));
        old.map(|(edge, _)| self.path(edge.file)).collect()
    }

    /// Who calls it, what it calls, how far a change reaches, and what of that is not known.
    pub fn answer(&self, function: u32, text: Option<&str>, now: &Now) -> String {
        let mut out = self.called_by(function, text, now, false);
        self.calls(&mut out, function);
        self.reaches(&mut out, function);
        self.left_out(&mut out, &self.function(function));
        out
    }

    /// Who builds and uses a type, and where its fields are written and read; the type ends with the line `last`.
    pub fn answer_type(&self, id: u32, last: usize, now: &Now) -> String {
        let mut out = String::new();
        let it = self.thing(id);
        let code = self.code(it.file);
        let has_unread = code.is_some_and(|code| now.has_unread(code));
        let nowhere = if has_unread { "nowhere a compiler has read" } else { "nowhere" };
        let uses = self.uses_now(id, now);
        let of = |way: Way| uses.iter().filter(move |one| one.way == way);
        // Of most languages it is told only that a type is named, also where something of it is built.
        if of(Way::Builds).next().is_some() || self.language(it.file).is_some_and(Language::tells_who_builds)
        {
            self.used(&mut out, "built", nowhere, of(Way::Builds));
        }
        self.used(&mut out, "named", nowhere, of(Way::Names));
        // The name of a field after that of its type, when the field is written in the type itself.
        let inside = |field: &'_ str| -> Option<usize> {
            let rest = field.strip_prefix(it.name)?;
            let own = rest.trim_start_matches([':', '.']);
            (own.len() < rest.len() && parts(own).len() == 1).then_some(field.len() - own.len())
        };
        let mut fields = self.things_in(it.file);
        fields.retain(|field| {
            let field = self.thing(*field);
            (it.line as usize..=last).contains(&(field.line as usize))
                && !field.is_type
                && inside(field.name).is_some()
        });
        let name = |field: u32| {
            let whole = self.thing(field).name;
            &whole[inside(whole).unwrap_or_default()..]
        };
        for field in fields {
            writeln!(out, " {}: {}", name(field), self.written_and_read(field, now, nowhere)).unwrap();
        }
        let own = (self.path(it.file), it.line, last as u32);
        if let Some(code) = code {
            let told = uses.iter().map(|one| (self.path(one.file), one.line)).collect();
            let name = self.word_of_thing(id);
            let places = now.places(Sought { code, name, sort: Sort::Type, scope: None, own }, &told);
            if !places.is_empty() {
                writeln!(out, "{}", by_text(&places)).unwrap();
            }
        }
        out
    }

    /// Where a field, a property or a value is written and read.
    pub fn answer_value(&self, id: u32, now: &Now) -> String {
        let it = self.thing(id);
        let code = self.code(it.file);
        let has_unread = code.is_some_and(|code| now.has_unread(code));
        let nowhere = if has_unread { "nowhere a compiler has read" } else { "nowhere" };
        let mut out = format!("{}\n", self.written_and_read(id, now, nowhere));
        if let Some(code) = code {
            let uses = self.uses_now(id, now);
            let told = uses.iter().map(|one| (self.path(one.file), one.line)).collect();
            let own = (self.path(it.file), it.line, it.line);
            let name = self.word_of_thing(id);
            let places = now.places(Sought { code, name, sort: Sort::Other, scope: None, own }, &told);
            if !places.is_empty() {
                writeln!(out, "{}", by_text(&places)).unwrap();
            }
        }
        out
    }

    /// The uses that stand in files as they are now.
    fn uses_now(&self, thing: u32, now: &Now) -> Vec<Use> {
        let mut uses = self.uses_of(thing);
        uses.retain(|one| now.is_now(self, one.file, one.told));
        uses
    }

    fn written_and_read(&self, thing: u32, now: &Now, nowhere: &str) -> String {
        let uses = self.uses_now(thing, now);
        let at = |way: Way| {
            let of = uses.iter().filter(|one| one.way == way);
            let of = of.map(|one| (self.path(one.file), one.line));
            let of: BTreeSet<_> = of.collect();
            if of.is_empty() { nowhere.to_string() } else { format!("at {}", all_places(&of)) }
        };
        format!("written {}; read {}", at(Way::Writes), at(Way::Reads))
    }

    /// The functions of these uses, tests last.
    fn used<'a>(&'a self, out: &mut String, how: &str, nowhere: &str, uses: impl Iterator<Item = &'a Use>) {
        let mut users: BTreeMap<(bool, &str, u32), BTreeSet<u32>> = BTreeMap::new();
        for one in uses {
            let file = self.path(one.file);
            users.entry((is_test(file), file, one.source)).or_default().insert(one.line);
        }
        let tests = users.keys().filter(|(test, ..)| *test).count();
        match users.len() {
            0 => writeln!(out, "{how} {nowhere}").unwrap(),
            all => writeln!(out, "{how} in {}{}:", number(all, "function"), some(tests, ", ", " in tests"))
                .unwrap(),
        }
        let users = users.iter().map(|((_, file, id), lines)| self.location(*id).at(file, lines));
        by_file(out, users);
    }

    /// The name of a function that is not ours but calls ours, like a container that calls an allocator. It has no place.
    pub(super) fn of_others(&self, function: u32) -> Option<&str> {
        self.key(function).strip_prefix(OTHER)
    }

    /// All uses of a function that a compiler has told of, each with what makes it less than certain.
    fn uses(&self, function: u32) -> Vec<(Edge, &'static str)> {
        let mut edges: Vec<(Edge, &'static str)> =
            self.callers(function).into_iter().map(|edge| (edge, "")).collect();
        for base in self.over(function) {
            edges.extend(
                self.callers(base)
                    .into_iter()
                    .filter(|e| e.kind == Kind::Virtual)
                    .map(|edge| (edge, " (virtual)")),
            );
        }
        for declared in self.perhaps.get(&function).into_iter().flatten() {
            let which = " (or another program's function of this name)";
            edges.extend(self.callers(*declared).into_iter().map(|edge| (edge, which)));
        }
        for gone in self.before.get(&function).into_iter().flatten() {
            let which = " (calls one of this name that is not there any more)";
            edges.extend(self.callers(*gone).into_iter().map(|edge| (edge, which)));
        }
        edges
    }

    /// Who uses it, as far as a compiler has read the files they stand in as these are now.
    fn users(&self, function: u32, now: &Now) -> Users<'_> {
        let mut users = Users::default();
        // In a batch file it goes there and does not come back.
        let is_goto = self.language_of(function) == Some(Language::Batch);
        for (edge, how) in self.uses(function) {
            if let Some(name) = self.of_others(edge.source) {
                users.library.insert(name);
                continue;
            }
            if !now.is_now(self, edge.file, edge.told) {
                continue;
            }
            let of =
                if edge.kind == Kind::Names && !is_goto { &mut users.takers } else { &mut users.callers };
            let source = self.function(edge.source);
            let file = self.path(edge.file);
            let user = of.entry((is_test(file), file, source.first, edge.source)).or_default();
            user.lines.insert(edge.line);
            user.how.insert(match edge.kind {
                Kind::Names if is_goto => self.named_only(function),
                Kind::Lambda => " (it is written there)",
                Kind::Virtual if how.is_empty() => " (virtual)",
                _ if how.is_empty() && edge.told != Told::default() => " (as it last compiled)",
                _ => how,
            });
        }
        users
    }

    /// Who calls it, in a line or two: those nearest to it first, and tests last.
    pub fn callers_in_short(&self, function: u32, text: Option<&str>, now: &Now) -> String {
        self.called_by(function, text, now, true)
    }

    /// Those that use it, each with its lines. In short all stand on one line, and those nearest to it come first.
    fn list(&self, out: &mut String, how: &str, users: &BTreeMap<Place<'_>, Calls>, home: &str, short: bool) {
        // One that calls it in several files, as a macro can, counts once.
        let functions: BTreeSet<(bool, u32)> = users.keys().map(|(test, .., id)| (*test, *id)).collect();
        if functions.is_empty() {
            return;
        }
        let mut order: Vec<_> = users.iter().collect();
        // So many folders, and then the file itself, are the same.
        let near = |file: &str| home.split('/').zip(file.split('/')).take_while(|(a, b)| a == b).count();
        if short {
            order.sort_by_key(|((test, file, ..), _)| (*test, std::cmp::Reverse(near(file))));
        }
        let told = order.into_iter().map(|((_, file, _, id), Calls { lines, how })| {
            let (file, mut user) = self.location(*id).at(file, lines);
            user.extend(how.iter().copied());
            (if short && file == home { "line " } else { file }, user)
        });
        if short {
            let named = files(told).into_iter().map(|(file, all)| {
                format!("{file}{}{}", if file == "line " { "" } else { ":" }, all.join(", "))
            });
            writeln!(out, "{how} by {}: {}", functions.len(), named.collect::<Vec<_>>().join("; ")).unwrap();
        } else {
            let tests = functions.iter().filter(|(test, _)| *test).count();
            writeln!(out, "{how} by {}{}:", functions.len(), some(tests, ", ", " in tests")).unwrap();
            by_file(out, told);
        }
    }

    /// Who calls it and who only takes it, where that is not settled, and where its name stands in code that is not read.
    fn called_by(&self, function: u32, text: Option<&str>, now: &Now, short: bool) -> String {
        let it = self.function(function);
        let (word, language) = (self.word_of_function(function), self.language_of(function));
        let home = self.path(it.file);
        let Users { callers, takers, library } = self.users(function, now);

        let mut more = String::new();
        self.list(&mut more, "stored, passed or exported, not called,", &takers, home, short);
        // Of C++ nothing is told of what a library asks for; there a type is that of a pointer and not a method's name.
        let types = self.types(function);
        let for_others: BTreeSet<String> = match language {
            Some(Language::Cpp) | None => BTreeSet::new(),
            // There the type says no more than that it is a value.
            Some(Language::Python) => {
                types.iter().filter(|name| !name.contains(' ')).map(ToString::to_string).collect()
            }
            Some(_) => types.iter().map(ToString::to_string).collect(),
        };
        let place = |call: &Open| (self.path(call.file), call.line);
        let through = self.open(|pointer, what| pointer && types.contains(&what));
        let through: BTreeSet<(&str, u32)> = through.iter().map(place).collect();
        if !through.is_empty() {
            let how = match language {
                Some(Language::Python) => "it is also taken as a value, and may be the one that is called",
                _ => "may be called through a pointer of its type",
            };
            writeln!(more, " {how} at {}", all_places(&through)).unwrap();
        }
        if !for_others.is_empty() {
            let who = match language {
                Some(Language::Python) => "Python or code of others",
                _ => "code of others",
            };
            writeln!(more, " {who} may call it as {}", named(&for_others)).unwrap();
        }
        let is_named = |pointer: bool, what: &str| {
            !pointer && language.map_or(what == word, |language| language.same(what, word))
        };
        let mut open = self.open(is_named);
        open.retain(|call| self.language(call.file) == language);
        let open: BTreeSet<(&str, u32)> = open.iter().map(place).collect();
        if !open.is_empty() {
            let what = if language == Some(Language::Cpp) {
                "a template calls something"
            } else {
                "something is called that is"
            };
            writeln!(more, "not settled: {what} named {word} at {}", all_places(&open)).unwrap();
        }

        let mut told: HashSet<(&str, u32)> = callers
            .iter()
            .chain(&takers)
            .flat_map(|((_, file, ..), Calls { lines, .. })| lines.iter().map(|line| (*file, *line)))
            .collect();
        told.extend(open);
        let code = self.code(it.file);
        let places = self.sought(function, text).map_or(Vec::new(), |sought| now.places(sought, &told));

        let mut out = String::new();
        self.list(&mut out, "called", &callers, home, short);
        match (callers.is_empty(), library.is_empty()) {
            (true, false) => writeln!(out, "called by {}", others(&library)).unwrap(),
            (false, false) => writeln!(out, " also by {}", others(&library)).unwrap(),
            (false, true) => {}
            (true, true) => {
                let has_unread = code.is_some_and(|code| now.has_unread(code));
                out += match (has_unread, more.is_empty()) {
                    (false, true) => "called by nothing",
                    (false, false) => "called by nothing for certain",
                    (true, _) => "called by nothing a compiler has read",
                };
                let is_operator = self.sought(function, text).is_some_and(|sought| sought.is_operator());
                out += if has_unread && places.is_empty() && !is_operator { NOWHERE_ELSE } else { "\n" };
            }
        }
        out += &more;
        if !places.is_empty() {
            writeln!(out, "{}", by_text(&places)).unwrap();
        }
        out
    }

    fn calls(&self, out: &mut String, function: u32) {
        // Those of one line by their names, for the numbers are others after each reading.
        let it = self.function(function);
        let mut callees: BTreeMap<(u32, &str, u32), BTreeSet<Kind>> = BTreeMap::new();
        let (mut quiet, mut handed) = (BTreeSet::new(), BTreeSet::new());
        for edge in self.callees(function) {
            let target = self.function(edge.target);
            let own = target.flags.has("l")
                && target.file == it.file
                && (it.first..=it.last).contains(&target.first);
            if target.name.is_empty() || own {
                continue;
            }
            if target.flags.has("l") {
                handed.insert(edge.target);
                continue;
            }
            if edge.kind == Kind::Ends || target.flags.has("i=") || is_coroutine_part(target.name) {
                quiet.insert(edge.target);
                continue;
            }
            callees.entry((edge.line, target.name, edge.target)).or_default().insert(edge.kind);
        }
        // One line for each callee, in the order in which the code calls them.
        let mut seen: Vec<(u32, BTreeSet<Kind>)> = Vec::new();
        for ((_, _, target), kinds) in callees {
            match seen.iter_mut().find(|(known, _)| *known == target) {
                Some((_, known)) => known.extend(kinds),
                None => seen.push((target, kinds)),
            }
        }
        if self.language_of(function) == Some(Language::TypeScript) {
            let names: Vec<_> =
                seen.extract_if(.., |(_, kinds)| kinds.len() == 1 && kinds.contains(&Kind::Names)).collect();
            if !names.is_empty() {
                writeln!(out, "references {} without a call:", names.len()).unwrap();
                by_file(
                    out,
                    names.iter().map(|(id, _)| {
                        let location = self.location(*id);
                        (location.file, location.label())
                    }),
                );
            }
        }
        if !seen.is_empty() {
            writeln!(out, "calls {}:", seen.len()).unwrap();
        }
        let callees = seen.iter().map(|(target, kinds)| {
            let location = self.location(*target);
            let mut callee = location.label();
            let under = self.under(*target);
            if kinds.contains(&Kind::Virtual) && !under.is_empty() {
                let names = under.iter().map(|id| self.location(*id).full()).collect();
                write!(callee, " (or what overrides it: {})", named(&names)).unwrap();
            }
            if kinds.len() == 1 && kinds.contains(&Kind::Names) {
                callee.push_str(self.named_only(function));
            }
            (location.file, callee)
        });
        by_file(out, callees);
        if !handed.is_empty() {
            writeln!(out, " and {} that its callers hand it", number(handed.len(), "lambda")).unwrap();
        }
        if !quiet.is_empty() {
            writeln!(
                out,
                " and {} destructors, members the compiler makes or parts of coroutines",
                quiet.len()
            )
            .unwrap();
        }
        let mut told = BTreeSet::new();
        for call in self.open_of(function) {
            let reached: Vec<u32> = self.of_type(call.what).collect();
            let (language, pointer) = (self.language_of(function), call.pointer);
            let ours = match language {
                Some(Language::Cpp | Language::TypeScript) | None => true,
                // What a library's interface or function type leads to is ours only when a function of ours is told to fit.
                _ if pointer => !reached.is_empty(),
                _ => self.is_a_name(language, call.what),
            };
            if !ours || !told.insert((call.pointer, call.what)) {
                continue;
            }
            if !pointer {
                let why = unsettled(language);
                writeln!(out, " not settled: line {} calls {}, {why}", call.line, call.what).unwrap();
                continue;
            }
            let names: BTreeSet<String> = reached.iter().map(|id| self.location(*id).full()).collect();
            let what = if names.is_empty() {
                "what it holds is not known".to_string()
            } else {
                format!("it can hold {}", named(&names))
            };
            writeln!(out, " not settled: line {} calls through {}; {what}", call.line, call.what).unwrap();
        }
    }

    /// All functions that may behave differently when this one does: its callers, theirs, and so on.
    fn reaches(&self, out: &mut String, function: u32) {
        let mut seen: HashSet<u32> = HashSet::from([function]);
        let mut next = vec![function];
        while let Some(id) = next.pop() {
            let mut callers = Vec::new();
            self.each_call_of(id, |edge| callers.push(edge.source));
            for base in self.over(id) {
                self.each_call_of(base, |edge| {
                    callers.extend((edge.kind == Kind::Virtual).then_some(edge.source));
                });
            }
            for other in [&self.perhaps, &self.before].into_iter().filter_map(|all| all.get(&id)).flatten() {
                self.each_call_of(*other, |edge| callers.push(edge.source));
            }
            next.extend(callers.into_iter().filter(|caller| seen.insert(*caller)));
        }
        seen.remove(&function);
        let ours = seen.iter().filter(|id| !self.function(**id).name.is_empty());
        let mut parts: BTreeMap<String, usize> = BTreeMap::new();
        let (mut all, mut tests) = (0, 0);
        for id in ours {
            all += 1;
            let file = self.file_of(*id);
            if is_test(file) {
                tests += 1;
            } else {
                *parts.entry(part(file)).or_default() += 1;
            }
        }
        if all > 0 {
            let mut parts: Vec<(usize, String)> =
                parts.into_iter().map(|(name, count)| (count, name)).collect();
            parts.sort_unstable_by(|a, b| b.cmp(a));
            let mut list: Vec<String> = parts.iter().map(|(count, name)| format!("{name} {count}")).collect();
            if tests > 0 {
                list.push(format!("tests {tests}"));
            }
            writeln!(out, "a change reaches {}: {}", number(all, "function"), list.join(", ")).unwrap();
        }
    }

    fn left_out(&self, out: &mut String, it: &Function<'_>) {
        let parts = self.skipped.get(&it.file).into_iter().flatten();
        let parts: Vec<String> = parts
            .filter(|(first, last)| *first >= it.first && *last <= it.last)
            .map(|(first, last)| format!("{first}-{last}"))
            .collect();
        if !parts.is_empty() {
            writeln!(out, "not seen: lines {} of it are left out of this build", parts.join(", ")).unwrap();
        }
    }

    /// Said of a place that takes a function as a value and does not call it.
    fn named_only(&self, function: u32) -> &'static str {
        match self.language_of(function) {
            Some(Language::Cpp) | None => " (takes its address)",
            Some(Language::Batch) => " (goes there and does not come back)",
            Some(_) => " (names it without a call)",
        }
    }

    fn language_of(&self, function: u32) -> Option<Language> {
        self.language(self.function(function).file)
    }

    /// Whether any function of the language has this name.
    fn is_a_name(&self, language: Option<Language>, name: &str) -> bool {
        let is_it = |own: &str| language.map_or(own == name, |language| language.same(own, name));
        let mut of_name = self.words.functions.of(name);
        of_name.any(|id| self.language_of(id) == language && is_it(self.word_of_function(id)))
    }

    /// The name under which a function is exported from its library.
    pub(super) fn exported(&self, function: u32) -> Option<&str> {
        let it = self.function(function);
        it.flags.has("c").then(|| word(None, it.name))
    }

    /// Where the function is that is exported under this name.
    pub(super) fn export(&self, name: &str) -> Option<String> {
        let is_it = |id: &u32| self.exported(*id) == Some(name) && self.function(*id).flags.has("d");
        let id = self.words.exported.of(name).filter(is_it).min()?;
        Some(self.location(id).full())
    }

    /// A function by the line it begins in, with its name where a compiler has told of it.
    pub(super) fn place(&self, file: &str, line: u32) -> String {
        match self.functions_at(Path::new(file), &[line as usize])[..] {
            [Some(id)] => self.location(id).full(),
            _ => format!("{file}:{line}"),
        }
    }

    /// Keep each use of a registered name with the function it stands in, if known.
    pub(super) fn around(&self, file: &str, lines: &BTreeSet<u32>) -> String {
        let rows: Vec<usize> = lines.iter().map(|line| *line as usize).collect();
        let mut uses = BTreeMap::<_, BTreeSet<u32>>::new();
        for (id, line) in self.functions_at(Path::new(file), &rows).into_iter().zip(lines) {
            let first = id.map(|id| self.function(id).first);
            uses.entry((first, id)).or_default().insert(*line);
        }
        let labels = uses.iter().map(|((_, id), lines)| match id {
            Some(id) => self.location(*id).at(file, lines).1,
            None => places(lines),
        });
        labels.collect::<Vec<_>>().join(", ")
    }

    pub(super) fn location(&self, function: u32) -> Location<'_> {
        let it = self.function(function);
        Location { file: self.file_of(function), first: it.first, last: it.last, name: self.short(function) }
    }

    fn file_of(&self, function: u32) -> &str {
        self.path(self.function(function).file)
    }

    /// Everything it overrides, up to the first declaration.
    pub(super) fn over(&self, function: u32) -> BTreeSet<u32> {
        closure(|id| self.bases(id), function)
    }

    /// Everything that overrides it.
    fn under(&self, function: u32) -> BTreeSet<u32> {
        closure(|id| self.overriders(id), function)
    }

    /// The name with the type it stands in.
    pub fn short(&self, function: u32) -> String {
        let it = self.function(function);
        if it.name.is_empty() {
            return "outside any function".to_string();
        }
        if it.flags.has("l") {
            return "a lambda".to_string();
        }
        if self.language_of(function).is_some_and(Language::is_shell) {
            return it.name.to_string();
        }
        let name = it.name.replace("(anonymous namespace)::", "");
        last_two(&name).to_string()
    }
}

/// Follows after what a compiler knows when it has not read all files.
const NOWHERE_ELSE: &str = ", and its name stands nowhere in the rest\n";

/// Whether a function stands in a type, by its name. `is_text` says that this is what its own text calls it: there nothing
/// but types stands before it.
pub(super) fn sort(language: Option<Language>, name: &str, is_text: bool) -> (Sort, Option<&str>) {
    let begins = parts(name);
    let own = begins[begins.len() - 1];
    let scope = begins.iter().rev().nth(1).map(|begin| name[*begin..own].trim_end_matches([':', '.']));
    let sort = match (language, scope) {
        // What makes or ends a value has the name of its type.
        (Some(_), Some(scope)) if scope == name[own..].trim_start_matches('~') => return (Sort::Type, None),
        (Some(_), None) if is_text => Sort::Function,
        // There it can be a namespace as well.
        (Some(Language::Cpp), Some(_)) => Sort::Other,
        (Some(_), Some(_)) if is_text => Sort::Method,
        // The compiler puts the package before it.
        (Some(Language::Go), _) => {
            if begins.len() > 2 {
                Sort::Method
            } else {
                Sort::Function
            }
        }
        _ => Sort::Other,
    };
    (sort, scope)
}

/// Begins the line with the places of a name.
pub const NAMES: &str = "name also at, by the text alone: ";

/// Lines by their file, tests last; with it, whether the file has a function of the name itself.
type Files<'a> = BTreeMap<(bool, &'a str, bool), BTreeSet<u32>>;

/// Where a name stands that may be meant or not.
pub(super) fn by_text(places: &[Stands]) -> String {
    let mut hows: BTreeMap<How, Files> = BTreeMap::new();
    for Stands { place, has_own } in places {
        let files = hows.entry(place.used.how).or_default();
        let file = (is_test(&place.file), place.file.as_str(), *has_own);
        files.entry(file).or_default().insert(place.line);
    }
    let hows = hows.iter().map(|(how, files)| {
        let how = match how {
            How::Called => "called",
            How::CalledOf => "called as a member",
            How::Of => "a member",
            How::Declared => "declared",
            How::Named | How::Own => "named",
        };
        let files = files.iter().map(|((_, file, has_own), lines)| {
            format!("{file}:{}{}", self::places(lines), if *has_own { " (has its own)" } else { "" })
        });
        format!("{how} at {}", files.collect::<Vec<_>>().join(", "))
    });
    NAMES.to_string() + &hows.collect::<Vec<_>>().join("; ")
}

/// What is said of a function no compiler has told of: why, and where its name stands.
pub(super) fn untold(why: &str, places: &[Stands]) -> String {
    match (why, places) {
        ("", []) => "its name stands nowhere else in code\n".to_string(),
        ("", _) => by_text(places) + "\n",
        (_, []) => format!("{why}; its name stands nowhere else in code\n"),
        _ => format!("{why}\n{}\n", by_text(places)),
    }
}

/// Where the parts of a name begin, a type, a namespace or the name itself: after `::`, `.` or `:`. What stands in <> or
/// () is within one part.
fn parts(name: &str) -> Vec<usize> {
    let (mut depth, mut begins) = (0i32, vec![0]);
    let bytes = name.as_bytes();
    for (at, c) in name.char_indices() {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            ':' | '.' if depth == 0 && at > 0 && !matches!(bytes.get(at + 1), None | Some(b':' | b'.')) => {
                begins.push(at + 1);
            }
            _ => {}
        }
    }
    begins
}

/// The name with the type it stands in.
pub(super) fn last_two(name: &str) -> &str {
    let begins = parts(name);
    &name[begins[begins.len().saturating_sub(2)]..]
}

/// Why a call by a name alone has no target.
fn unsettled(language: Option<Language>) -> &'static str {
    match language {
        Some(Language::Cpp) | None => "which depends on the template's types",
        Some(Language::Lua | Language::Python | Language::TypeScript) => {
            "on a value that is only known when it runs"
        }
        Some(language) if language.is_shell() => "and which one that is shows only when it runs",
        Some(_) => "which the compiler has not understood",
    }
}

fn closure<I: Iterator<Item = u32>>(next: impl Fn(u32) -> I, from: u32) -> BTreeSet<u32> {
    let mut found = BTreeSet::new();
    let mut open = vec![from];
    while let Some(id) = open.pop() {
        open.extend(next(id).filter(|id| found.insert(*id)));
    }
    found
}

/// The functions and types by their bare names, and the functions by those under which others find them in a library.
#[derive(Default)]
pub(super) struct Words {
    functions: Index,
    types: Index,
    exported: Index,
}

impl Words {
    pub fn of(graph: &Graph) -> Self {
        let [functions, types] = graph.all_named();
        let exported = functions.par_iter().filter_map(|id| Some((graph.exported(*id)?, *id)));
        Self {
            exported: Index::new(exported),
            functions: Index::new(functions.par_iter().map(|id| (graph.word_of_function(*id), *id))),
            types: Index::new(types.par_iter().map(|id| (graph.word_of_thing(*id), *id))),
        }
    }
}

/// Numbers by the hash of a name, sorted. Small and capital letters count as the same, since some languages take them so:
/// whoever finds one here looks at its name.
#[derive(Default)]
struct Index(Box<[(u32, u32)]>);

impl Index {
    fn new<'a>(all: impl ParallelIterator<Item = (&'a str, u32)>) -> Self {
        let mut all: Vec<(u32, u32)> = all.map(|(name, id)| (Self::hash(name), id)).collect();
        all.par_sort_unstable();
        Self(all.into())
    }

    fn hash(name: &str) -> u32 {
        let mut hasher = DefaultHasher::new();
        name.bytes().for_each(|one| hasher.write_u8(one.to_ascii_lowercase()));
        hasher.finish() as u32
    }

    fn of(&self, name: &str) -> impl Iterator<Item = u32> {
        of(&self.0, Self::hash(name), |one| one.0).iter().map(|one| one.1)
    }
}

/// The bare name, as it is written where it is called.
pub(super) fn word(language: Option<Language>, name: &str) -> &str {
    // A command is called by its whole name; a method of PowerShell has its class before it.
    match language {
        Some(Language::Shell | Language::Batch) => return name,
        Some(Language::PowerShell) => return name.rsplit('.').next().unwrap_or(name),
        _ => {}
    }
    // C# has a property's two functions as Name.get and Name.set; the word that is written is the property's.
    let property = name.strip_suffix(".get").or_else(|| name.strip_suffix(".set"));
    let name = property.filter(|_| language == Some(Language::CSharp)).unwrap_or(name);
    let last = *parts(name).last().expect("a name has a part");
    let last = name[last..].trim_start_matches('~');
    last.split(['<', '(']).next().unwrap_or(last)
}

fn is_coroutine_part(name: &str) -> bool {
    ["promise_type", "FinalAwaiter", "::await_ready", "::await_suspend", "::await_resume"]
        .iter()
        .any(|part| name.contains(part))
}

/// Names code that is not ours.
pub(super) fn others(names: &BTreeSet<&str>) -> String {
    format!("code of others: {}", names.iter().copied().collect::<Vec<_>>().join(", "))
}

pub(super) fn is_test(file: &str) -> bool {
    file.split('/').any(|part| {
        part == "tests"
            || part == "test"
            || part.starts_with("test_")
            || part.contains("_test.")
            || part.ends_with(".Tests")
            || part.ends_with("Tests.cs")
    })
}

/// The folder by which a place is counted.
fn part(file: &str) -> String {
    let parts: Vec<&str> = file.split('/').collect();
    let folder = parts[..parts.len().saturating_sub(1).min(3)].join("/");
    if folder.is_empty() { ".".to_string() } else { folder }
}

pub(super) fn places(lines: &BTreeSet<u32>) -> String {
    lines.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

/// All these places, tests last. A file stands once, with its lines.
pub(super) fn all_places<'a>(places: impl IntoIterator<Item = &'a (&'a str, u32)>) -> String {
    let mut lines: BTreeMap<(bool, &str), BTreeSet<u32>> = BTreeMap::new();
    for (file, line) in places {
        lines.entry((is_test(file), file)).or_default().insert(*line);
    }
    let named = lines.iter().map(|((_, file), lines)| format!("{file}:{}", self::places(lines)));
    named.collect::<Vec<_>>().join(", ")
}

/// What there is to say of each file, the files in the order in which they come first.
fn files<'a>(all: impl Iterator<Item = (&'a str, String)>) -> Vec<(&'a str, Vec<String>)> {
    let mut found: Vec<(&str, Vec<String>)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (file, one) in all {
        let at = *at.entry(file).or_insert(found.len());
        if at == found.len() {
            found.push((file, Vec::new()));
        }
        found[at].1.push(one);
    }
    found
}

/// A line for each file: the lines and names in it.
pub(super) fn by_file<'a>(out: &mut String, all: impl Iterator<Item = (&'a str, String)>) {
    for (file, all) in files(all) {
        writeln!(out, " {file}:{}", all.join(", ")).unwrap();
    }
}

pub(super) fn named(all: &BTreeSet<String>) -> String {
    all.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
}

pub(super) fn number(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

pub(super) fn some(count: usize, before: &str, after: &str) -> String {
    if count == 0 { String::new() } else { format!("{before}{count}{after}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_however_a_language_writes_it() {
        let index = Index::new(vec![("Load", 7), ("load", 3), ("Loads", 5)].into_par_iter());
        for name in ["Load", "load", "LOAD"] {
            assert_eq!(index.of(name).collect::<Vec<u32>>(), [3, 7], "{name}");
        }
        assert_eq!(index.of("Loa").count(), 0);
    }
}
