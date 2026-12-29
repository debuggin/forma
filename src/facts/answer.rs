//! Puts into few lines what a graph says of one function.

use super::graph::{Edge, Function, Graph, Kind, Lines as Rows, NONE, Open, Use, Way, Why};
use super::language::Language;
use super::states::Told;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

/// By what the callers are sorted: tests last, then file, line and number of the function.
pub(super) type Place<'a> = (bool, &'a str, u32, u32);

/// Where one caller calls, and in which ways.
#[derive(Default)]
struct Calls {
    lines: BTreeSet<u32>,
    how: BTreeSet<&'static str>,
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
        let here = self.in_file.get(&file)?.iter().copied();
        let here = here.filter(|id| !self.functions[*id as usize].flags.contains(['l', 'i']));
        let (now, before): (Vec<u32>, Vec<u32>) =
            here.partition(|id| lines.are_of(self.states.state(file, self.functions[*id as usize].told)));
        let ends_here = now.into_iter().filter(|id| {
            let it = &self.functions[*id as usize];
            it.last as usize == lines.last && it.first as usize >= lines.first
        });
        let found = ends_here.min_by_key(|id| self.functions[*id as usize].first);
        found.or_else(|| {
            only(before.into_iter().filter(|id| {
                Some(word(self.language(file), &self.functions[*id as usize].name))
                    == lines.name.as_deref().map(|name| word(self.language(file), name))
            }))
        })
    }

    /// The type that is written in these lines of a file.
    pub fn type_at(&self, file: &Path, lines: &Lines) -> Option<u32> {
        let file = self.number(file)?;
        let here = self.things_in.get(&file)?.iter().copied();
        let here = here.filter(|id| self.things[id].is_type && self.things[id].whole);
        let (now, before): (Vec<u32>, Vec<u32>) =
            here.partition(|id| lines.are_of(self.states.state(file, self.things[id].told)));
        let mut now = now.into_iter();
        now.find(|id| (lines.first..=lines.last).contains(&(self.things[id].line as usize))).or_else(|| {
            only(before.into_iter().filter(|id| {
                Some(word(None, &self.things[id].name)) == lines.name.as_deref().map(|name| word(None, name))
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
        self.in_file.get(&file).into_iter().flatten().filter_map(|id| {
            let it = &self.functions[*id as usize];
            let rows = Rows { function: *id, first: it.first, last: it.last, told: it.told };
            (!it.flags.contains(['l', 'i'])).then_some(rows)
        })
    }

    /// All functions of this name; the types and namespaces it stands in may be left out from the left.
    pub fn named(&self, name: &str) -> Vec<u32> {
        let ends = |whole: &str| {
            let before = whole.strip_suffix(name);
            before.is_some_and(|before| before.is_empty() || before.ends_with([':', '.']))
        };
        let all = self.in_file.values().flatten().copied();
        let mut found: Vec<u32> = all
            .filter(|id| {
                let it = &self.functions[*id as usize];
                ends(&it.name) && !it.flags.contains(['l', 'i'])
            })
            .collect();
        found.sort_unstable();
        found
    }

    pub(super) fn number(&self, file: &Path) -> Option<u32> {
        let file = file.strip_prefix(&self.root).unwrap_or(file).to_string_lossy().replace('\\', "/");
        self.files.iter().position(|known| *known == file).map(|at| at as u32)
    }

    /// Who calls it, what it calls, how far a change reaches, and what of that is not known.
    pub fn answer(&self, function: u32) -> String {
        let mut out = String::new();
        let it = &self.functions[function as usize];
        self.called_by(&mut out, function);
        self.calls(&mut out, function);
        self.reaches(&mut out, function);
        self.not_known(&mut out, function, it);
        out
    }

    /// Who builds and uses a type, and where its fields are written and read; the type ends with the line `last`.
    pub fn answer_type(&self, id: u32, last: usize) -> String {
        let mut out = String::new();
        let it = &self.things[&id];
        let uses = self.uses_of(id);
        let of = |way: Way| uses.iter().filter(move |one| one.way == way);
        self.used(&mut out, "built", of(Way::Builds));
        self.used(&mut out, "named", of(Way::Names));
        // The name of a field after that of its type, when the field is written in the type itself.
        let inside = |field: &'_ str| -> Option<usize> {
            let rest = field.strip_prefix(it.name.as_str())?;
            let own = rest.trim_start_matches([':', '.']);
            (own.len() < rest.len() && parts(own).len() == 1).then_some(field.len() - own.len())
        };
        let fields = self.things_in[&it.file].iter().filter(|field| {
            let field = &self.things[field];
            (it.line as usize..=last).contains(&(field.line as usize))
                && !field.is_type
                && inside(&field.name).is_some()
        });
        let name = |field: &u32| {
            let whole = self.things[field].name.as_str();
            &whole[inside(whole).unwrap_or_default()..]
        };
        for (name, uses) in fields.map(|field| (name(field), self.uses_of(*field))) {
            let at = |way: Way| {
                let of = uses.iter().filter(|one| one.way == way);
                let of =
                    of.map(|one| (self.files[one.file as usize].as_str(), one.line)).collect::<BTreeSet<_>>();
                if of.is_empty() { "nowhere".to_string() } else { format!("at {}", all_places(&of)) }
            };
            writeln!(out, " {name}: written {}; read {}", at(Way::Writes), at(Way::Reads)).unwrap();
        }
        self.unseen_word(&mut out, word(None, &it.name), it.file, (it.line, last as u32), &HashSet::new());
        out
    }

    /// The functions of these uses, tests last.
    fn used<'a>(&'a self, out: &mut String, how: &str, uses: impl Iterator<Item = &'a Use>) {
        let mut users: BTreeMap<(bool, &str, u32), BTreeSet<u32>> = BTreeMap::new();
        for one in uses {
            let file = self.files[one.file as usize].as_str();
            users.entry((is_test(file), file, one.source)).or_default().insert(one.line);
        }
        let tests = users.keys().filter(|(test, ..)| *test).count();
        match users.len() {
            0 => writeln!(out, "{how} nowhere the compiler sees").unwrap(),
            all => writeln!(out, "{how} in {}{}:", number(all, "function"), some(tests, ", ", " in tests"))
                .unwrap(),
        }
        let users = users.iter().map(|((_, file, id), lines)| self.location(*id).at(file, lines));
        by_file(out, users);
    }

    /// The name of a function that is not ours but calls ours, like a container that calls an allocator. It has no place.
    pub(super) fn of_others(&self, function: u32) -> Option<&str> {
        self.keys[function as usize].strip_prefix("other:")
    }

    /// The callers of a function by their places, and the names of those that are not ours.
    fn callers_of(&self, function: u32, references: bool) -> (BTreeMap<Place<'_>, Calls>, BTreeSet<&str>) {
        let mut edges: Vec<(Edge, &'static str)> =
            self.callers(function).iter().map(|edge| (*edge, "")).collect();
        for base in self.over(function) {
            edges.extend(
                self.callers(base)
                    .iter()
                    .filter(|e| e.kind == Kind::Virtual)
                    .map(|edge| (*edge, " (virtual)")),
            );
        }
        for declared in self.perhaps.get(&function).into_iter().flatten() {
            let which = " (or another program's function of this name)";
            edges.extend(self.callers(*declared).iter().map(|edge| (*edge, which)));
        }
        for gone in self.before.get(&function).into_iter().flatten() {
            let which = " (calls one of this name that is not there any more)";
            edges.extend(self.callers(*gone).iter().map(|edge| (*edge, which)));
        }
        let mut callers: BTreeMap<Place<'_>, Calls> = BTreeMap::new();
        let mut library = BTreeSet::new();
        let separate = self.language_of(function) == Some(Language::TypeScript);
        for (edge, how) in &edges {
            if (separate && edge.kind == Kind::Names) != references {
                continue;
            }
            let source = &self.functions[edge.source as usize];
            if let Some(name) = self.of_others(edge.source) {
                library.insert(name);
                continue;
            }
            let file = self.files[edge.file as usize].as_str();
            let caller = callers.entry((is_test(file), file, source.first, edge.source)).or_default();
            caller.lines.insert(edge.line);
            caller.how.insert(match edge.kind {
                Kind::Names if !references => self.named_only(function),
                Kind::Lambda => " (it is written there)",
                Kind::Virtual if how.is_empty() => " (virtual)",
                _ if how.is_empty() && edge.told != Told::default() => " (as it last compiled)",
                _ => how,
            });
        }
        (callers, library)
    }

    /// Who calls it, in one line: those nearest to it first, and tests last. Nothing when no caller is known.
    pub fn callers_in_short(&self, function: u32) -> Option<String> {
        let mut calls = self.short_group(function, false);
        if self.language_of(function) == Some(Language::TypeScript)
            && let Some(names) = self.short_group(function, true)
        {
            calls = Some(calls.map_or_else(|| names.clone(), |calls| format!("{calls}; {names}")));
        }
        calls
    }

    fn short_group(&self, function: u32, references: bool) -> Option<String> {
        let (callers, _) = self.callers_of(function, references);
        // One that calls it in several files, as a macro can, counts once.
        let count = callers.keys().map(|(.., id)| *id).collect::<BTreeSet<_>>().len();
        let home = self.files.get(self.functions[function as usize].file as usize).map_or("", String::as_str);
        // So many folders, and then the file itself, are the same.
        let near = |file: &str| home.split('/').zip(file.split('/')).take_while(|(a, b)| a == b).count();
        let mut nearest: Vec<_> = callers.iter().collect();
        nearest.sort_by_key(|((test, file, ..), _)| (*test, std::cmp::Reverse(near(file))));
        let named = nearest.into_iter().map(|((_, file, _, id), calls)| {
            let (file, caller) = self.location(*id).at(file, &calls.lines);
            (if file == home { "line " } else { file }, caller)
        });
        let named: Vec<String> = files(named)
            .into_iter()
            .map(|(file, all)| format!("{file}{}{}", if file == "line " { "" } else { ":" }, all.join(", ")))
            .collect();
        let how = if references { "referenced" } else { "called" };
        (count > 0).then(|| format!("{how} by {count}: {}", named.join("; ")))
    }

    fn called_by(&self, out: &mut String, function: u32) {
        let (callers, library) = self.callers_of(function, false);
        let functions: BTreeSet<(bool, u32)> = callers.keys().map(|(test, _, _, id)| (*test, *id)).collect();
        let tests = functions.iter().filter(|(test, _)| *test).count();
        match functions.len() {
            0 => out.push_str("called by nothing the compiler sees\n"),
            _ => writeln!(out, "called by {}{}:", functions.len(), some(tests, ", ", " in tests")).unwrap(),
        }
        let callers = callers.iter().map(|((_, file, _, id), Calls { lines, how })| {
            let (file, mut caller) = self.location(*id).at(file, lines);
            caller.extend(how.iter().copied());
            (file, caller)
        });
        by_file(out, callers);
        if self.language_of(function) == Some(Language::TypeScript) {
            let (names, _) = self.callers_of(function, true);
            if !names.is_empty() {
                writeln!(out, "referenced by {} without a call:", names.len()).unwrap();
                by_file(
                    out,
                    names.iter().map(|((_, file, _, id), calls)| self.location(*id).at(file, &calls.lines)),
                );
            }
        }
        if !library.is_empty() {
            writeln!(out, " also by {}", others(&library)).unwrap();
        }
        // Of C++ nothing is told of what a library asks for; there a type is that of a pointer and not a method's name.
        let types = self.types.get(&function).map_or(&[][..], Vec::as_slice);
        let for_others: BTreeSet<String> = match self.language_of(function) {
            Some(Language::Cpp) | None => BTreeSet::new(),
            // There the type says no more than that it is a value.
            Some(Language::Python) => types.iter().filter(|name| !name.contains(' ')).cloned().collect(),
            Some(_) => types.iter().cloned().collect(),
        };
        let through: BTreeSet<(&str, u32)> = self
            .open
            .iter()
            .filter(|call| call.pointer && types.contains(&call.what))
            .map(|call| (self.files[call.file as usize].as_str(), call.line))
            .collect();
        if !through.is_empty() {
            let how = match self.language_of(function) {
                Some(Language::Python) => "it is also taken as a value, and may be the one that is called",
                _ => "may be called through a pointer of its type",
            };
            writeln!(out, " {how} at {}", all_places(&through)).unwrap();
        }
        if !for_others.is_empty() {
            let who = match self.language_of(function) {
                Some(Language::Python) => "Python or code of others",
                _ => "code of others",
            };
            writeln!(out, " {who} may call it as {}", named(&for_others)).unwrap();
        }
    }

    fn calls(&self, out: &mut String, function: u32) {
        // Those of one line by their names, for the numbers are others after each reading.
        let mut callees: BTreeMap<(u32, &str, u32), BTreeSet<Kind>> = BTreeMap::new();
        let (mut quiet, mut handed) = (BTreeSet::new(), BTreeSet::new());
        for edge in self.callees(function) {
            let target = &self.functions[edge.target as usize];
            let it = &self.functions[function as usize];
            let own = target.flags.contains('l')
                && target.file == it.file
                && (it.first..=it.last).contains(&target.first);
            if target.name.is_empty() || own {
                continue;
            }
            if target.flags.contains('l') {
                handed.insert(edge.target);
                continue;
            }
            if edge.kind == Kind::Ends || target.flags.contains(['i', '=']) || is_coroutine_part(&target.name)
            {
                quiet.insert(edge.target);
                continue;
            }
            callees.entry((edge.line, target.name.as_str(), edge.target)).or_default().insert(edge.kind);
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
        let here = self.open.partition_point(|call| call.source < function);
        let mut told = BTreeSet::new();
        for call in self.open[here..].iter().take_while(|call| call.source == function) {
            let reached = self.of_type.get(&call.what).map_or(&[][..], Vec::as_slice);
            let (language, pointer) = (self.language_of(function), call.pointer);
            let ours = match language {
                Some(Language::Cpp | Language::TypeScript) | None => true,
                // What a library's interface or function type leads to is ours only when a function of ours is told to fit.
                _ if pointer => !reached.is_empty(),
                _ => self.is_a_name(language, &call.what),
            };
            if !ours || !told.insert((call.pointer, &call.what)) {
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
            let mut callers: Vec<u32> = self.callers(id).iter().map(|edge| edge.source).collect();
            for base in self.over(id) {
                callers.extend(
                    self.callers(base).iter().filter(|e| e.kind == Kind::Virtual).map(|edge| edge.source),
                );
            }
            for declared in self.perhaps.get(&id).into_iter().flatten() {
                callers.extend(self.callers(*declared).iter().map(|edge| edge.source));
            }
            for gone in self.before.get(&id).into_iter().flatten() {
                callers.extend(self.callers(*gone).iter().map(|edge| edge.source));
            }
            next.extend(callers.into_iter().filter(|caller| seen.insert(*caller)));
        }
        seen.remove(&function);
        let ours = seen.iter().filter(|id| !self.functions[**id as usize].name.is_empty());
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

    fn not_known(&self, out: &mut String, function: u32, it: &Function) {
        let word = word(self.language(it.file), &it.name);
        let seen: HashSet<(u32, u32)> =
            self.callers(function).iter().map(|edge| (edge.file, edge.line)).collect();
        let language = self.language_of(function);
        let is_named = |call: &&Open| {
            !call.pointer
                && self.language(call.file) == language
                && language.map_or(call.what == word, |language| language.same(&call.what, word))
        };
        let templates: BTreeSet<(&str, u32)> = self
            .open
            .iter()
            .filter(is_named)
            .map(|call| (self.files[call.file as usize].as_str(), call.line))
            .collect();
        if !templates.is_empty() {
            let what = if language == Some(Language::Cpp) {
                "a template calls something"
            } else {
                "something is called that is"
            };
            writeln!(out, "not settled: {what} named {word} at {}", all_places(&templates)).unwrap();
        }
        self.unseen_word(out, word, it.file, (it.first, it.last), &seen);
        let parts = self.skipped.get(&it.file).into_iter().flatten();
        let parts: Vec<String> = parts
            .filter(|(first, last)| *first >= it.first && *last <= it.last)
            .map(|(first, last)| format!("{first}-{last}"))
            .collect();
        if !parts.is_empty() {
            writeln!(out, "not seen: lines {} of it are left out of this build", parts.join(", ")).unwrap();
        }
    }

    /// Where a name stands in text no reader has understood, but for the lines of its own and those that are known.
    fn unseen_word(
        &self,
        out: &mut String,
        word: &str,
        home: u32,
        lines: (u32, u32),
        seen: &HashSet<(u32, u32)>,
    ) {
        let own = |file: u32, line: u32| file == home && (lines.0..=lines.1).contains(&line);
        let mut texts: BTreeMap<Why, BTreeSet<(&str, u32)>> = BTreeMap::new();
        let Some(language) = self.language(home) else { return };
        for (why, file, line) in self.unseen_places(language, word) {
            if !own(file, line) && !seen.contains(&(file, line)) {
                texts.entry(why).or_default().insert((self.files[file as usize].as_str(), line));
            }
        }
        for (why, places) in texts {
            let why = match why {
                // Of some the turn has not come.
                Why::NoReader => "files that are not indexed",
                Why::Errors => "files read only with errors",
                Why::LeftOut => "lines this build leaves out",
                Why::InScript => "scripts of the shell with Python in them",
            };
            writeln!(out, "not seen: {word} also stands in {why}: {}", all_places(&places)).unwrap();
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
        self.language(self.functions[function as usize].file)
    }

    /// Whether any function of the language has this name.
    fn is_a_name(&self, language: Option<Language>, name: &str) -> bool {
        self.in_file
            .iter()
            .filter(|(file, _)| self.language(**file) == language)
            .flat_map(|(_, functions)| functions)
            .any(|id| {
                let own = word(language, &self.functions[*id as usize].name);
                language.map_or(own == name, |language| language.same(own, name))
            })
    }

    /// The name under which a function is exported from its library.
    pub(super) fn exported(&self, function: u32) -> Option<&str> {
        let it = &self.functions[function as usize];
        it.flags.contains('c').then(|| word(None, &it.name))
    }

    /// Where the function is that is exported under this name.
    pub(super) fn export(&self, name: &str) -> Option<String> {
        let mut all = (0..self.functions.len() as u32).filter(|id| self.exported(*id) == Some(name));
        let id = all.find(|id| self.functions[*id as usize].flags.contains('d'))?;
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
            let first = id.map(|id| self.functions[id as usize].first);
            uses.entry((first, id)).or_default().insert(*line);
        }
        let labels = uses.iter().map(|((_, id), lines)| match id {
            Some(id) => self.location(*id).at(file, lines).1,
            None => places(lines),
        });
        labels.collect::<Vec<_>>().join(", ")
    }

    pub(super) fn location(&self, function: u32) -> Location<'_> {
        let it = &self.functions[function as usize];
        Location { file: self.file_of(function), first: it.first, last: it.last, name: self.short(function) }
    }

    fn file_of(&self, function: u32) -> &str {
        let file = self.functions[function as usize].file;
        if file == NONE { "" } else { &self.files[file as usize] }
    }

    /// Everything it overrides, up to the first declaration.
    pub(super) fn over(&self, function: u32) -> BTreeSet<u32> {
        closure(&self.bases, function)
    }

    /// Everything that overrides it.
    fn under(&self, function: u32) -> BTreeSet<u32> {
        closure(&self.overriders, function)
    }

    /// The name with the type it stands in.
    pub fn short(&self, function: u32) -> String {
        let it = &self.functions[function as usize];
        if it.name.is_empty() {
            return "outside any function".to_string();
        }
        if it.flags.contains('l') {
            return "a lambda".to_string();
        }
        if self.language_of(function).is_some_and(Language::is_shell) {
            return it.name.clone();
        }
        let name = it.name.replace("(anonymous namespace)::", "");
        last_two(&name).to_string()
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

fn closure(next: &std::collections::HashMap<u32, Vec<u32>>, from: u32) -> BTreeSet<u32> {
    let mut found = BTreeSet::new();
    let mut open = vec![from];
    while let Some(id) = open.pop() {
        open.extend(next.get(&id).into_iter().flatten().filter(|id| found.insert(**id)));
    }
    found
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
