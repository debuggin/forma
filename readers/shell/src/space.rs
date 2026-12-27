//! What a script and everything it takes in define and call, in the order in which it runs, and which definition a call
//! means. Shell and PowerShell share this: both look a command up by its name when it runs.

use crate::path::{fits, places};
use forma_lines::{Lines, sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(crate) struct Function {
    pub file: String,
    pub first: usize,
    /// Two of one name can begin in one line.
    pub column: usize,
    pub last: usize,
    pub name: String,
    pub head: String,
    /// The function it is written in.
    pub around: Option<usize>,
    /// Which of its arguments it runs as a command.
    pub runs: BTreeSet<Which>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Which {
    At(usize),
    /// One of them, but how many were taken off before is not known.
    Any,
}

/// A word behind a command.
#[derive(Clone)]
pub(crate) enum Word {
    Text(String),
    /// All arguments of the function or script around it, from this one on.
    All(Which),
    One(Which),
    Unknown,
}

pub(crate) enum What {
    Defines(usize),
    /// A function that a module hands out.
    HandsOut(usize),
    Removes(String),
    Alias(String),
    /// The words are in the order of the parameters, or it is not known which parameter gets which.
    Calls(String, Vec<Word>, bool),
    Names(String),
    /// A command that is only known when it runs: how it is written, and the names it can have as far as they are known.
    Open(String, Word, Vec<String>),
    /// A script or module that is taken in and that nobody can find.
    Unclear(String),
    /// It is certain which function is meant.
    Means(usize, &'static str),
    /// A name that several functions have, or that belongs to a value nobody knows.
    Unsettled(String),
}

/// Where something stands.
#[derive(Clone, Default)]
pub(crate) struct At {
    /// The function whose code it is.
    pub from: Option<usize>,
    /// The function that has to run before it does. A script that a function takes in stands in none and waits for one.
    pub within: Option<usize>,
    /// The subshells and blocks around it: what one defines is gone after it.
    pub scopes: Vec<u32>,
    /// So many of them have to be around a definition too, for it is code of another process or module.
    pub wall: usize,
    /// The other process has got the functions that were exported.
    pub exported: bool,
    /// It is of a module, that has what the session has, and of a script only what was started in the session itself.
    pub module: bool,
    pub again: Option<u32>,
    /// It may not happen: it depends on a condition.
    pub maybe: bool,
    /// It happens at the end.
    pub late: bool,
    /// It is a text that is run, and not certain to be the one that is.
    pub soft: bool,
}

struct Item {
    what: What,
    at: At,
    file: String,
    line: usize,
}

enum Found {
    One(usize),
    Several,
    None,
}

pub(crate) struct Space<'a> {
    root: &'a str,
    language: &'static str,
    pub functions: Vec<Function>,
    known: HashMap<(String, usize, usize), usize>,
    items: Vec<Item>,
    /// The hash of every file that was looked for; empty for one that is not there.
    sums: BTreeMap<String, String>,
    broken: bool,
    pub exported: BTreeSet<String>,
    numbers: u32,
}

impl<'a> Space<'a> {
    pub fn new(root: &'a str, language: &'static str) -> Self {
        Self {
            root,
            language,
            functions: vec![],
            known: HashMap::new(),
            items: vec![],
            sums: BTreeMap::new(),
            broken: false,
            exported: BTreeSet::new(),
            numbers: 0,
        }
    }

    /// PowerShell does not tell capitals from small letters.
    pub fn key(&self, name: &str) -> String {
        if self.language == "ps" { name.to_lowercase() } else { name.to_string() }
    }

    pub fn number(&mut self) -> u32 {
        self.numbers += 1;
        self.numbers
    }

    /// The text of a file of the tree, with LF at the end of its lines.
    pub fn text(&mut self, path: &str) -> Option<String> {
        let Ok(bytes) = std::fs::read(format!("{}/{path}", self.root)) else {
            self.sums.insert(path.to_string(), String::new());
            return None;
        };
        self.sums.insert(path.to_string(), sha256(&bytes));
        let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
        Some(text.strip_prefix('\u{feff}').map(String::from).unwrap_or(text))
    }

    /// The one file that a path in a script means, with one of these endings. None when there is none, or when it depends on
    /// the folder the script is started in.
    pub fn file(&mut self, path: &str, script: &str, endings: &[&str]) -> Option<String> {
        let mut there = vec![];
        for place in places(path, script, self.root)? {
            for ending in endings {
                let name = place.rsplit('/').next().unwrap_or_default();
                let place = format!("{place}{}", ending.replace('*', name));
                if std::path::Path::new(&format!("{}/{place}", self.root)).is_file() {
                    there.push(place);
                    break;
                }
                self.sums.insert(place, String::new());
            }
        }
        (there.len() == 1).then(|| there.remove(0))
    }

    pub fn is_broken(&mut self) {
        self.broken = true;
    }

    pub fn function(&mut self, function: Function) -> usize {
        let key = (function.file.clone(), function.first, function.column);
        *self.known.entry(key).or_insert_with(|| {
            self.functions.push(function);
            self.functions.len() - 1
        })
    }

    pub fn say(&mut self, what: What, at: &At, file: &str, line: usize) {
        self.items.push(Item { what, at: at.clone(), file: file.to_string(), line });
    }

    /// What the script or module that began with this item defines outside of its functions.
    pub fn defined(&self, since: usize, scopes: &[u32]) -> Vec<usize> {
        let of = |item: &Item| match item.what {
            What::Defines(function) if item.at.within.is_none() && item.at.scopes == scopes => Some(function),
            _ => None,
        };
        self.items[since..].iter().filter_map(of).collect()
    }

    pub fn items(&self) -> usize {
        self.items.len()
    }

    fn is_visible(&self, item: &Item, from: &At, name: &str) -> bool {
        let depth = item.at.scopes.len();
        from.scopes.starts_with(&item.at.scopes)
            && (depth >= from.wall || from.exported && self.exported.contains(name))
    }

    fn holds(&self, function: usize, inner: Option<usize>) -> bool {
        std::iter::successors(inner, |inner| self.functions[*inner].around).any(|around| around == function)
    }

    /// Which function a name means at a place.
    fn find(&self, name: &str, place: usize, by_name: &HashMap<String, Vec<usize>>) -> Found {
        let at = &self.items[place].at;
        let name = self.key(name);
        let all = by_name.get(&name).map_or(&[][..], Vec::as_slice);
        let visible: Vec<usize> =
            all.iter().copied().filter(|i| self.is_visible(&self.items[*i], at, &name)).collect();
        let before =
            |i: &usize| *i < place || at.late || at.again.is_some() && self.items[*i].at.again == at.again;
        // Those that hold when this is reached: the last certain one and what may have come after it.
        let holding = |among: &dyn Fn(&Item) -> bool| -> Vec<usize> {
            let mut held = vec![];
            for i in visible.iter().filter(|i| among(&self.items[**i]) && before(i)) {
                if !self.items[*i].at.maybe {
                    held.clear();
                }
                held.push(*i);
            }
            held
        };
        let functions = |items: Vec<usize>| -> BTreeSet<usize> {
            let of = |i: usize| match self.items[i].what {
                What::Defines(function) | What::HandsOut(function) => Some(function),
                _ => None,
            };
            items.into_iter().filter_map(of).collect()
        };
        let one = |found: BTreeSet<usize>| match found.len() {
            0 => Found::None,
            1 => Found::One(*found.first().expect("it is one")),
            _ => Found::Several,
        };
        let own = |item: &Item| item.at.within.is_some_and(|outer| self.holds(outer, at.within));
        let found = functions(holding(&own));
        if !found.is_empty() {
            return one(found);
        }
        // Elsewhere in a function: it is there only when that function has run.
        let hidden = visible.iter().any(|i| {
            let item = &self.items[*i];
            item.at.within.is_some() && !own(item) && !matches!(item.what, What::Removes(_))
        });
        let mut top = if at.within.is_none() {
            functions(holding(&|item| item.at.within.is_none()))
        } else {
            functions(visible.iter().copied().filter(|i| self.items[*i].at.within.is_none()).collect())
        };
        // What the script has of its own comes before what a module gives it.
        let given = |function: &usize| {
            !visible.iter().any(|i| matches!(self.items[*i].what, What::Defines(own) if own == *function))
        };
        if top.iter().any(|function| !given(function)) {
            top.retain(|function| !given(function));
        }
        if hidden { Found::Several } else { one(top) }
    }

    /// The argument a function gets at a place, by the words behind its name.
    fn argument(words: &[Word], place: usize) -> Word {
        for (i, word) in words.iter().enumerate().take(place + 1) {
            match word {
                Word::All(Which::At(first)) => return Word::One(Which::At(first + place - i)),
                Word::All(Which::Any) => return Word::One(Which::Any),
                _ => {}
            }
        }
        words.get(place).cloned().unwrap_or(Word::Unknown)
    }

    /// A function that hands its arguments on to one that runs them runs them itself.
    fn hand_on(&mut self, by_name: &HashMap<String, Vec<usize>>) {
        for item in &self.items {
            if let (What::Open(_, Word::One(which) | Word::All(which), _), Some(function)) =
                (&item.what, item.at.from)
            {
                self.functions[function].runs.insert(*which);
            }
        }
        loop {
            let mut more = vec![];
            for (i, item) in self.items.iter().enumerate() {
                let (What::Calls(name, words, ordered), Some(from)) = (&item.what, item.at.from) else {
                    continue;
                };
                let Found::One(function) = self.find(name, i, by_name) else { continue };
                for which in &self.functions[function].runs {
                    let handed = match which {
                        Which::At(place) if *ordered => match Self::argument(words, *place) {
                            Word::One(which) => Some(which),
                            _ => None,
                        },
                        _ => words
                            .iter()
                            .any(|word| matches!(word, Word::One(_) | Word::All(_)))
                            .then_some(Which::Any),
                    };
                    more.extend(handed.map(|which| (from, which)));
                }
            }
            let before: usize = self.functions.iter().map(|function| function.runs.len()).sum();
            more.into_iter().for_each(|(function, which)| {
                self.functions[function].runs.insert(which);
            });
            // Each further argument could be one more; so many are more than anyone writes.
            let now: usize = self.functions.iter().map(|function| function.runs.len()).sum();
            if now == before || now > 8 * self.functions.len() {
                break;
            }
        }
    }

    fn ids(&self) -> Vec<String> {
        let mut count: HashMap<(&str, String), usize> = HashMap::new();
        for function in &self.functions {
            *count.entry((&function.file, self.key(&function.name))).or_default() += 1;
        }
        let id = |function: &Function| {
            let (file, name) = (&function.file, self.key(&function.name));
            let more = if count[&(file.as_str(), name.clone())] > 1 {
                format!("@@{file}:{}:{}", function.first, function.column)
            } else {
                String::new()
            };
            format!("{}|{file}|{name}{more}", self.language)
        };
        self.functions.iter().map(id).collect()
    }

    pub fn tell(mut self, unit: &str) -> String {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut aliases = BTreeSet::new();
        for (i, item) in self.items.iter().enumerate() {
            let name = match &item.what {
                What::Defines(function) | What::HandsOut(function) => &self.functions[*function].name,
                What::Removes(name) => name,
                What::Alias(name) => {
                    aliases.insert(self.key(name));
                    continue;
                }
                _ => continue,
            };
            by_name.entry(self.key(name)).or_default().push(i);
        }
        self.hand_on(&by_name);
        let ids = self.ids();
        let unclear: Vec<&Item> =
            self.items.iter().filter(|item| matches!(item.what, What::Unclear(_))).collect();
        let mut lines = Lines::default();
        for (file, sum) in &self.sums {
            lines.say(&["H", file, sum]);
        }
        for (function, id) in self.functions.iter().zip(&ids) {
            let (first, last) = (function.first.to_string(), function.last.to_string());
            lines.say(&["F", id, &function.file, &first, &last, "d", &function.name, &function.head]);
        }
        for (i, item) in self.items.iter().enumerate() {
            let from =
                item.at.from.map_or_else(|| format!("outside:{}", item.file), |from| ids[from].clone());
            let line = item.line.to_string();
            let mut edge =
                |to: usize, kind: &str| lines.say(&["E", &from, &ids[to], kind, &item.file, &line, "-"]);
            let is_unclear = || unclear.iter().any(|other| self.is_visible(other, &item.at, ""));
            let mut open: Vec<String> = vec![];
            match &item.what {
                What::Calls(name, words, ordered) => match self.find(name, i, &by_name) {
                    Found::One(function) => {
                        if item.at.soft {
                            open.push(self.functions[function].name.clone());
                        } else {
                            edge(function, "call");
                        }
                        for which in &self.functions[function].runs {
                            let (named, certain) = match which {
                                Which::At(place) if *ordered => (vec![Self::argument(words, *place)], true),
                                _ => (words.clone(), false),
                            };
                            for word in named {
                                match word {
                                    Word::Text(name) => match self.find(&name, i, &by_name) {
                                        Found::One(function) if certain && !item.at.soft => {
                                            edge(function, "names")
                                        }
                                        Found::None => {}
                                        _ => open.push(name),
                                    },
                                    // Who starts the script says it.
                                    Word::One(_) | Word::All(_) if item.at.from.is_none() => {
                                        open.extend(self.any(None, i, &by_name));
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    Found::Several => open.push(name.clone()),
                    Found::None
                        if aliases.contains(&self.key(name))
                            || is_unclear()
                            || item.at.module && by_name.contains_key(&self.key(name)) =>
                    {
                        open.push(name.clone())
                    }
                    Found::None => lines.say(&["X", &from, &item.file, &line, name]),
                },
                What::Names(name) => match self.find(name, i, &by_name) {
                    Found::One(function) => edge(function, "names"),
                    Found::Several => open.push(name.clone()),
                    Found::None => {}
                },
                What::Means(function, kind) => edge(*function, kind),
                What::Unsettled(name) | What::Unclear(name) => open.push(name.clone()),
                What::Open(shown, word, can) => {
                    open.push(shown.clone());
                    if matches!(word, Word::One(_) | Word::All(_)) && item.at.from.is_none() {
                        open.extend(self.any(None, i, &by_name));
                    }
                    for can in can {
                        open.extend(self.any(Some(can), i, &by_name));
                    }
                }
                What::Defines(_) | What::HandsOut(_) | What::Removes(_) | What::Alias(_) => {}
            }
            for name in open {
                lines.say(&["U", &from, &item.file, &line, &name]);
            }
        }
        lines.end(unit, !self.broken)
    }

    /// The functions whose names a text can become; without a text all, for a script that runs what it is started with.
    fn any(&self, text: Option<&str>, place: usize, by_name: &HashMap<String, Vec<usize>>) -> Vec<String> {
        let text = text.map(|text| self.key(text));
        let of = |i: &usize| match self.items[*i].what {
            What::Defines(function) | What::HandsOut(function)
                if self.is_visible(&self.items[*i], &self.items[place].at, "") =>
            {
                Some(self.functions[function].name.clone())
            }
            _ => None,
        };
        let names = by_name.iter().filter(|(name, _)| text.as_ref().is_none_or(|text| fits(text, name)));
        names.filter_map(|(_, items)| items.iter().find_map(of)).collect()
    }
}
