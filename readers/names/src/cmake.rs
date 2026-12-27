//! CMake, run without doing anything: every branch is taken, folders, included files, functions and loops are followed, and each
//! argument that is a path is named where it is written.
use crate::paths::*;
use crate::sql::Place;
use crate::tree::{Tree, normal};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[derive(Clone, Debug)]
struct Arg {
    text: String,
    quoted: bool,
    raw: bool,
    line: u32,
}
struct Command {
    name: String,
    args: Vec<Arg>,
}

/// A name, a bracket, arguments: words, quoted texts and bracket texts, parted by blanks. The whole grammar.
fn commands(s: &str) -> Vec<Command> {
    let b = s.as_bytes();
    let (mut i, mut line) = (0, 1u32);
    let mut out: Vec<Command> = vec![];
    let mut deep = 0;
    // `[=*[ text ]=*]`: its end, when one begins here.
    let bracket = |i: usize| -> Option<(usize, usize, usize)> {
        let n = b[i + 1..].iter().take_while(|c| **c == b'=').count();
        if b[i] != b'[' || b.get(i + 1 + n) != Some(&b'[') {
            return None;
        }
        let end = format!("]{}]", "=".repeat(n));
        let from = i + n + 2;
        let to = s[from..].find(&end)? + from;
        Some((from, to, to + end.len()))
    };
    while i < b.len() {
        match b[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            b'#' => {
                let to = match b.get(i + 1) {
                    Some(b'[') => bracket(i + 1).map(|x| x.2),
                    _ => None,
                }
                .unwrap_or_else(|| s[i..].find('\n').map_or(b.len(), |n| i + n));
                line += s[i..to].matches('\n').count() as u32;
                i = to;
            }
            b'(' => {
                deep += 1;
                if deep > 1
                    && let Some(c) = out.last_mut()
                {
                    c.args.push(Arg { text: "(".into(), quoted: false, raw: true, line });
                }
                i += 1;
            }
            b')' => {
                deep -= 1;
                if deep > 0
                    && let Some(c) = out.last_mut()
                {
                    c.args.push(Arg { text: ")".into(), quoted: false, raw: true, line });
                }
                i += 1;
            }
            _ if deep <= 0 => {
                let to = s[i..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .map_or(b.len(), |n| i + n)
                    .max(i + 1);
                if let Some(t) = s.get(i..to) {
                    out.push(Command { name: t.to_ascii_lowercase(), args: vec![] });
                }
                i = to;
                while !s.is_char_boundary(i) {
                    i += 1;
                }
            }
            b'"' => {
                let (from, at) = (i + 1, line);
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    line += (b[i] == b'\n') as u32;
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let text = s[from..i.min(b.len())].replace("\\\n", "");
                i += 1;
                if let Some(c) = out.last_mut() {
                    c.args.push(Arg { text, quoted: true, raw: false, line: at });
                }
            }
            b'[' if bracket(i).is_some() => {
                let (from, to, end) = bracket(i).unwrap();
                if let Some(c) = out.last_mut() {
                    c.args.push(Arg { text: s[from..to].to_string(), quoted: true, raw: true, line });
                }
                line += s[i..end].matches('\n').count() as u32;
                i = end;
            }
            _ => {
                let from = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !b"()#".contains(&b[i]) {
                    // A quoted stretch belongs to the word around it.
                    if b[i] == b'"' {
                        i += 1;
                        while i < b.len() && b[i] != b'"' {
                            i += 1;
                        }
                    }
                    i += if b[i.min(b.len() - 1)] == b'\\' { 2 } else { 1 };
                }
                i = i.min(b.len());
                while !s.is_char_boundary(i) {
                    i += 1;
                }
                if let Some(c) = out.last_mut() {
                    c.args.push(Arg { text: s[from..i].to_string(), quoted: false, raw: false, line });
                }
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Item {
    text: String,
    at: Place,
}
/// A variable: the lists it may hold, by the branches that set it.
type Var = Vec<Vec<Item>>;

const MOST: usize = 24;
const LONGEST: usize = 4096;

#[derive(Clone)]
struct Fun {
    params: Vec<String>,
    body: (Rc<Vec<Command>>, usize, usize),
    file: String,
    is_macro: bool,
}

struct Run<'a> {
    tree: &'a Tree,
    files: BTreeMap<String, Rc<Vec<Command>>>,
    scopes: Vec<BTreeMap<String, Var>>,
    funs: BTreeMap<String, Fun>,
    reached: BTreeSet<String>,
    /// The file being read, and how many conditions stand around the command.
    file: String,
    deep: u32,
    steps: usize,
    calls: u32,
    out: Named,
    left: BTreeSet<String>,
}

const LISTS: [&str; 8] = [
    "add_library",
    "add_executable",
    "target_sources",
    "set_source_files_properties",
    "configure_file",
    "add_custom_command",
    "add_custom_target",
    "install",
];
const WORDS: [&str; 24] = [
    "STATIC",
    "SHARED",
    "OBJECT",
    "MODULE",
    "INTERFACE",
    "PUBLIC",
    "PRIVATE",
    "IMPORTED",
    "ALIAS",
    "GLOBAL",
    "EXCLUDE_FROM_ALL",
    "WIN32",
    "PROPERTIES",
    "SYSTEM",
    "BEFORE",
    "AFTER",
    "COPYONLY",
    "COMMAND",
    "DEPENDS",
    "OUTPUT",
    "VERBATIM",
    "COMMENT",
    "TARGET",
    "FILES",
];

pub fn read(tree: &Tree, leave: impl Fn(&str) -> bool) -> (Named, Vec<String>) {
    let mut files = BTreeMap::new();
    for (p, t) in tree.texts.iter().filter(|(p, _)| p.ends_with(".cmake") || p.ends_with("CMakeLists.txt")) {
        if !leave(p) {
            files.insert(p.clone(), Rc::new(commands(t)));
        }
    }
    let mut r = Run {
        tree,
        files,
        scopes: vec![],
        funs: BTreeMap::new(),
        reached: BTreeSet::new(),
        file: String::new(),
        deep: 0,
        steps: 0,
        calls: 0,
        out: Named::default(),
        left: BTreeSet::new(),
    };
    let all: Vec<String> = r.files.keys().cloned().collect();
    let begins: Vec<String> = all
        .iter()
        .filter(|p| p.ends_with("CMakeLists.txt") && r.files[*p].iter().any(|c| c.name == "project"))
        .cloned()
        .collect();
    // First what is configured by itself. One that another reads is read there, where its folders have their right values.
    let mut each: Vec<(String, Named, BTreeSet<String>)> = vec![];
    for p in begins {
        r.start(&p);
        each.push((p, std::mem::take(&mut r.out), std::mem::take(&mut r.reached)));
    }
    let read: Vec<bool> = each
        .iter()
        .map(|(p, _, own)| !each.iter().any(|(q, _, l)| q != p && l.contains(p) && !own.contains(q)))
        .collect();
    for (_, n, l) in each.into_iter().zip(read).filter(|x| x.1).map(|x| x.0) {
        r.out.uses.extend(n.uses);
        r.out.open.extend(n.open);
        r.out.absent.extend(n.absent);
        r.reached.extend(l);
    }
    // Then what is left: scripts that are started with `cmake -P`, and files only another tool names.
    for p in all {
        if !r.reached.contains(&p) {
            r.start(&p);
        }
    }
    let left = r.left.into_iter().collect();
    (r.out, left)
}

impl Run<'_> {
    fn start(&mut self, p: &str) {
        self.steps = 0;
        self.deep = 0;
        self.funs.clear();
        let here = Item { text: format!("{ROOT}/{}", folder(p)), at: Place { file: p.to_string(), line: 1 } };
        let mut v: BTreeMap<String, Var> = BTreeMap::new();
        for n in ["CMAKE_SOURCE_DIR", "PROJECT_SOURCE_DIR", "CMAKE_CURRENT_SOURCE_DIR"] {
            // A script has no source folder: it is the one it is started in.
            let i = if p.ends_with("CMakeLists.txt") {
                here.clone()
            } else {
                Item { text: HOLE.to_string(), at: here.at.clone() }
            };
            v.insert(n.into(), vec![vec![i]]);
        }
        self.scopes = vec![v];
        self.run_file(p);
    }
    fn get(&self, name: &str) -> Option<&Var> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }
    fn set(&mut self, name: &str, v: Var, parent: bool) {
        let n = self.scopes.len() - 1;
        let to = if parent && n > 0 { n - 1 } else { n };
        // Set in a branch, it may as well keep what it was.
        let mut v = v;
        if self.deep > 0
            && let Some(old) = self.get(name)
        {
            for o in old.clone() {
                if !v.contains(&o) {
                    v.push(o);
                }
            }
        }
        if v.len() > MOST {
            v = vec![vec![Item { text: HOLE.to_string(), at: self.place(0) }]];
        }
        // A text that is written on and on in a loop is no path, however it ends.
        for i in v.iter_mut().flatten().filter(|i| i.text.len() > LONGEST) {
            i.text = HOLE.to_string();
        }
        if v.iter().any(|l| l.len() > LONGEST) {
            self.left.insert(self.file.clone());
            v = vec![vec![Item { text: HOLE.to_string(), at: self.place(0) }]];
        }
        self.scopes[to].insert(name.to_string(), v);
    }
    fn place(&self, line: u32) -> Place {
        Place { file: self.file.clone(), line }
    }
    fn unknown(&mut self, name: &str, line: u32) {
        let at = self.place(line);
        self.set(name, vec![vec![Item { text: HOLE.to_string(), at }]], false);
    }
    /// The texts one argument may be, each a list when it is written without quotes.
    fn expand(&self, a: &Arg) -> Vec<Vec<Item>> {
        let at = self.place(a.line);
        if a.raw {
            return vec![vec![Item { text: a.text.clone(), at }]];
        }
        // A list handed on as it is: its items keep the places where they are written.
        if let Some(n) = a
            .text
            .strip_prefix("${")
            .and_then(|t| t.strip_suffix('}'))
            .filter(|n| !n.contains(['$', '{', '}']))
        {
            return match self.get(n) {
                Some(v) if !a.quoted => v.clone(),
                Some(v) => v
                    .iter()
                    .map(|l| {
                        if l.len() == 1 {
                            l.clone()
                        } else {
                            vec![Item {
                                text: l.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join(";"),
                                at: at.clone(),
                            }]
                        }
                    })
                    .collect(),
                None => vec![
                    self.builtin(n)
                        .map(|t| vec![Item { text: t, at: at.clone() }])
                        .unwrap_or_else(|| vec![Item { text: HOLE.to_string(), at }]),
                ],
            };
        }
        let mut texts = self.texts(&a.text, 0);
        texts.truncate(MOST);
        texts
            .into_iter()
            .map(|t| {
                if a.quoted {
                    vec![Item { text: t, at: at.clone() }]
                } else {
                    t.split(';')
                        .filter(|x| !x.is_empty())
                        .map(|x| Item { text: x.to_string(), at: at.clone() })
                        .collect()
                }
            })
            .collect()
    }
    fn builtin(&self, n: &str) -> Option<String> {
        match n {
            "CMAKE_CURRENT_LIST_DIR" => Some(format!("{ROOT}/{}", folder(&self.file))),
            "CMAKE_CURRENT_LIST_FILE" => Some(format!("{ROOT}/{}", self.file)),
            _ => None,
        }
    }
    fn texts(&self, s: &str, deep: u32) -> Vec<String> {
        // The innermost reference first, as CMake does.
        let Some(end) = s.find('}') else { return vec![s.replace("\\;", ";").replace("\\\"", "\"")] };
        let Some(start) = s[..end].rfind("${").or_else(|| s[..end].rfind("$ENV{")) else {
            let (a, b) = s.split_at(end + 1);
            return self.texts(b, deep).into_iter().map(|t| format!("{a}{t}")).collect();
        };
        let env = s[start..].starts_with("$ENV{");
        let name = &s[start + if env { 5 } else { 2 }..end];
        let mut vals: Vec<String> = match self.get(name).filter(|_| !env) {
            Some(v) => {
                v.iter().map(|l| l.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join(";")).collect()
            }
            None => vec![self.builtin(name).filter(|_| !env).unwrap_or_else(|| HOLE.to_string())],
        };
        vals.truncate(MOST);
        let mut out = vec![];
        for v in vals {
            // What a value holds is not read again.
            let whole = format!("{}{}", &s[..start], v.replace("${", "\u{3}"));
            if deep > 30 {
                return vec![HOLE.to_string()];
            }
            if whole.len() > LONGEST {
                return vec![HOLE.to_string()];
            }
            for a in if whole.contains("${") {
                self.texts(&format!("{whole}{}", &s[end + 1..]), deep + 1)
            } else {
                self.texts(&s[end + 1..], deep + 1).into_iter().map(|t| format!("{whole}{t}")).collect()
            } {
                if !out.contains(&a) {
                    out.push(a);
                }
                if out.len() > MOST {
                    return out;
                }
            }
        }
        out
    }
    /// All arguments as one list, for each way the variables may stand; only the first few ways.
    fn lists(&self, args: &[Arg]) -> Vec<Item> {
        let mut out = vec![];
        for a in args {
            for l in self.expand(a) {
                for i in l {
                    if !out.contains(&i) {
                        out.push(i);
                    }
                }
            }
        }
        out
    }
    fn one(&self, a: Option<&Arg>) -> Vec<String> {
        a.map(|a| {
            self.expand(a)
                .into_iter()
                .map(|l| l.into_iter().map(|i| i.text).collect::<Vec<_>>().join(";"))
                .collect()
        })
        .unwrap_or_default()
    }
    fn absolute(&self, t: &str) -> String {
        if t.starts_with(ROOT) || t.starts_with(HOLE) || t.starts_with('/') || t.contains(':') {
            return t.to_string();
        }
        let here = self
            .get("CMAKE_CURRENT_SOURCE_DIR")
            .and_then(|v| v.first())
            .and_then(|l| l.first())
            .map_or(HOLE.to_string(), |i| i.text.clone());
        format!("{here}/{t}")
    }
    fn run_file(&mut self, p: &str) {
        let Some(c) = self.files.get(p).cloned() else { return };
        if self.calls > 60 {
            return;
        }
        self.reached.insert(p.to_string());
        let old = std::mem::replace(&mut self.file, p.to_string());
        self.calls += 1;
        self.run(&c, 0, c.len());
        self.calls -= 1;
        self.file = old;
    }
    fn end(c: &[Command], from: usize, open: &str, close: &str) -> usize {
        let mut deep = 0;
        for (i, k) in c.iter().enumerate().skip(from) {
            if k.name == open {
                deep += 1;
            } else if k.name == close {
                deep -= 1;
                if deep == 0 {
                    return i;
                }
            }
        }
        c.len()
    }
    fn run(&mut self, c: &Rc<Vec<Command>>, from: usize, to: usize) {
        let mut i = from;
        while i < to {
            self.steps += 1;
            if self.steps > 400_000 {
                self.left.insert(self.file.clone());
                return;
            }
            let k = &c[i];
            match k.name.as_str() {
                "function" | "macro" => {
                    let e = Self::end(
                        c,
                        i,
                        &k.name,
                        if k.name == "function" { "endfunction" } else { "endmacro" },
                    );
                    if let Some(n) = k.args.first() {
                        let f = Fun {
                            params: k.args[1..].iter().map(|a| a.text.clone()).collect(),
                            body: (c.clone(), i + 1, e),
                            file: self.file.clone(),
                            is_macro: k.name == "macro",
                        };
                        self.funs.insert(n.text.to_ascii_lowercase(), f);
                    }
                    i = e;
                }
                "if" => {
                    // To ask whether a file exists is no fault when it doesn't.
                    let absent = self.out.absent.clone();
                    self.named(k);
                    self.out.absent = absent;
                    // Whether a file of the tree exists is known: only the branch that is taken is read.
                    if let Some(yes) = self.exists(k)
                        && let Some((other, end)) = Self::branches(c, i)
                    {
                        let (a, b) = if yes {
                            (i + 1, other.unwrap_or(end))
                        } else {
                            (other.map_or(end, |o| o + 1), end)
                        };
                        self.run(c, a, b);
                        i = end;
                    } else {
                        self.deep += 1;
                    }
                }
                "endif" => self.deep = self.deep.saturating_sub(1),
                "foreach" => {
                    let e = Self::end(c, i, "foreach", "endforeach");
                    self.each(k, c, i + 1, e);
                    i = e;
                }
                "while" => self.deep += 1,
                "endwhile" => self.deep = self.deep.saturating_sub(1),
                _ => self.command(k),
            }
            i += 1;
        }
    }
    fn exists(&self, k: &Command) -> Option<bool> {
        let w: Vec<&Arg> = k.args.iter().collect();
        let (not, p) = match w[..] {
            [e, p] if e.text == "EXISTS" => (false, p),
            [n, e, p] if n.text == "NOT" && e.text == "EXISTS" => (true, p),
            _ => return None,
        };
        let l = self.expand(p);
        let [one] = &l[..] else { return None };
        let [one] = &one[..] else { return None };
        let p = one.text.strip_prefix(ROOT).filter(|p| !p.contains(HOLE)).and_then(normal)?;
        let there = self.tree.paths.contains(&p) || self.tree.folders.contains(&p);
        (there || !made(self.tree, &p)).then_some(there != not)
    }
    /// The `else` and the `endif` of an `if` without an `elseif`.
    fn branches(c: &[Command], from: usize) -> Option<(Option<usize>, usize)> {
        let mut other = None;
        let mut deep = 0;
        for (i, k) in c.iter().enumerate().skip(from) {
            match k.name.as_str() {
                "if" => deep += 1,
                "elseif" if deep == 1 => return None,
                "else" if deep == 1 => other = Some(i),
                "endif" => {
                    deep -= 1;
                    if deep == 0 {
                        return Some((other, i));
                    }
                }
                _ => {}
            }
        }
        None
    }
    fn each(&mut self, k: &Command, c: &Rc<Vec<Command>>, from: usize, to: usize) {
        let a = &k.args;
        let at = |w: &str| a.iter().position(|x| !x.quoted && x.text == w);
        let zip = at("ZIP_LISTS");
        let names: Vec<String> =
            a[..zip.map_or(1.min(a.len()), |z| z.saturating_sub(1))].iter().map(|x| x.text.clone()).collect();
        let mut rows: Vec<Vec<Item>> = vec![];
        if let Some(z) = zip {
            let cols: Vec<Vec<Item>> = a[z + 1..]
                .iter()
                .map(|x| self.get(&x.text).and_then(|v| v.first()).cloned().unwrap_or_default())
                .collect();
            for n in 0..cols.iter().map(Vec::len).max().unwrap_or(0) {
                rows.push(
                    cols.iter()
                        .map(|c| {
                            c.get(n).cloned().unwrap_or(Item { text: HOLE.to_string(), at: self.place(0) })
                        })
                        .collect(),
                );
            }
        } else if at("RANGE").is_some() {
            rows.push(vec![Item { text: HOLE.to_string(), at: self.place(0) }]);
        } else if at("IN").is_some() {
            let mut lists = false;
            for x in &a[2.min(a.len())..] {
                match x.text.as_str() {
                    "LISTS" if !x.quoted => lists = true,
                    "ITEMS" if !x.quoted => lists = false,
                    _ if lists => {
                        for n in self.one(Some(x)) {
                            for l in self.get(&n).cloned().unwrap_or_default() {
                                rows.extend(l.into_iter().map(|i| vec![i]));
                            }
                        }
                    }
                    _ => rows.extend(self.expand(x).into_iter().flatten().map(|i| vec![i])),
                }
            }
        } else {
            rows.extend(self.lists(&a[1.min(a.len())..]).into_iter().map(|i| vec![i]));
        }
        rows.dedup();
        for r in rows {
            for (n, v) in names.iter().zip(r) {
                let deep = std::mem::take(&mut self.deep);
                self.set(n, vec![vec![v]], false);
                self.deep = deep;
            }
            self.run(c, from, to);
        }
    }
    fn command(&mut self, k: &Command) {
        let a = &k.args;
        let line = a.first().map_or(0, |x| x.line);
        let first = self.one(a.first()).into_iter().next().unwrap_or_default();
        match k.name.as_str() {
            "set" => {
                let mut v = &a[1.min(a.len())..];
                let parent = v.last().is_some_and(|x| !x.quoted && x.text == "PARENT_SCOPE");
                if parent {
                    v = &v[..v.len() - 1];
                }
                if let Some(c) = v.iter().position(|x| !x.quoted && x.text == "CACHE") {
                    v = &v[..c];
                }
                if first.starts_with("ENV{") {
                    return;
                }
                let mut all: Var = vec![vec![]];
                for x in v {
                    let o = self.expand(x);
                    if o.is_empty() || all.len() * o.len() > MOST {
                        // Too many ways: one list of everything that may be in it.
                        let l = self.lists(v);
                        all = vec![l];
                        break;
                    }
                    all = all
                        .iter()
                        .flat_map(|l| o.iter().map(move |x| [l.as_slice(), x.as_slice()].concat()))
                        .collect();
                }
                self.set(&first, all, parent);
            }
            "unset" => {}
            "list" => {
                let name = self.one(a.get(1)).into_iter().next().unwrap_or_default();
                match first.as_str() {
                    "APPEND" | "PREPEND" | "INSERT" => {
                        let more = self.lists(&a[if first == "INSERT" { 3 } else { 2 }.min(a.len())..]);
                        let mut v = self.get(&name).cloned().unwrap_or_else(|| vec![vec![]]);
                        for l in &mut v {
                            for m in &more {
                                if !l.contains(m) {
                                    l.push(m.clone());
                                }
                            }
                        }
                        self.set(&name, v, false);
                    }
                    // What is taken out may still be named: the list itself is where it was named.
                    "FILTER" | "REMOVE_ITEM" | "REMOVE_DUPLICATES" | "SORT" | "REVERSE" | "REMOVE_AT"
                    | "TRANSFORM" => {
                        if first == "TRANSFORM" {
                            self.unknown(&name, line);
                        }
                    }
                    _ => {
                        if let Some(n) = a.last().map(|x| x.text.clone()) {
                            self.unknown(&n, line);
                        }
                    }
                }
            }
            "string" => {
                let last = a.len().saturating_sub(1);
                let out = match first.as_str() {
                    "APPEND" => {
                        let name = self.one(a.get(1)).into_iter().next().unwrap_or_default();
                        let more: Vec<String> = a[2.min(a.len())..]
                            .iter()
                            .map(|x| self.one(Some(x)).into_iter().next().unwrap_or_default())
                            .collect();
                        let old = self.one(Some(&Arg {
                            text: format!("${{{name}}}"),
                            quoted: true,
                            raw: false,
                            line,
                        }));
                        let at = self.place(line);
                        let v = old
                            .into_iter()
                            .map(|o| vec![Item { text: format!("{o}{}", more.concat()), at: at.clone() }])
                            .collect();
                        self.set(&name, v, false);
                        return;
                    }
                    "CONCAT" | "JSON" | "RANDOM" | "TIMESTAMP" | "UUID" => 1,
                    "JOIN" => 2,
                    "REPLACE" => 3,
                    "REGEX" => match a.get(1).map(|x| x.text.as_str()) {
                        Some("REPLACE") => 4,
                        _ => 3,
                    },
                    "FIND" | "SUBSTRING" | "TOLOWER" | "TOUPPER" | "STRIP" | "LENGTH"
                    | "MAKE_C_IDENTIFIER" | "GENEX_STRIP" | "CONFIGURE" | "HEX" | "REPEAT" => {
                        match first.as_str() {
                            "FIND" => 3,
                            "SUBSTRING" => 4,
                            "REPEAT" => 3,
                            _ => 2,
                        }
                    }
                    "PREPEND" => 1,
                    "COMPARE" | "ASCII" => last,
                    _ => 1,
                };
                if let Some(n) = self.one(a.get(out)).into_iter().next() {
                    self.unknown(&n, line);
                }
            }
            "get_filename_component" => {
                let how = a.get(2).map_or("", |x| x.text.as_str());
                let at = self.place(a.get(1).map_or(line, |x| x.line));
                let v: Var = self
                    .one(a.get(1))
                    .into_iter()
                    .map(|p| {
                        let p = match how {
                            "ABSOLUTE" | "REALPATH" => self.absolute(&p),
                            "DIRECTORY" | "PATH" => p
                                .trim_end_matches('/')
                                .rsplit_once('/')
                                .map_or(String::new(), |x| x.0.to_string()),
                            _ => HOLE.to_string(),
                        };
                        // `root/a/..` is what it leads to.
                        let p = match p.strip_prefix(ROOT) {
                            Some(r) if !r.contains(HOLE) => {
                                normal(r).map_or(HOLE.to_string(), |n| format!("{ROOT}/{n}"))
                            }
                            _ => p,
                        };
                        vec![Item { text: p, at: at.clone() }]
                    })
                    .collect();
                self.set(&first, v, false);
            }
            "file" => {
                let rest = &a[1.min(a.len())..];
                match first.as_str() {
                    "GLOB" | "GLOB_RECURSE" => {
                        let name = self.one(rest.first()).into_iter().next().unwrap_or_default();
                        let mut found = vec![];
                        let mut skip = false;
                        for x in &rest[1.min(rest.len())..] {
                            if skip
                                || !x.quoted
                                    && matches!(
                                        x.text.as_str(),
                                        "CONFIGURE_DEPENDS"
                                            | "RELATIVE"
                                            | "LIST_DIRECTORIES"
                                            | "FOLLOW_SYMLINKS"
                                    )
                            {
                                skip = !skip && matches!(x.text.as_str(), "RELATIVE" | "LIST_DIRECTORIES");
                                continue;
                            }
                            for l in self.expand(x) {
                                for i in l {
                                    let p = self.absolute(&i.text);
                                    let Some(p) =
                                        p.strip_prefix(ROOT).filter(|p| !p.contains(HOLE)).and_then(normal)
                                    else {
                                        self.out.open.insert((shown(&p), i.at));
                                        continue;
                                    };
                                    let p = if first == "GLOB_RECURSE" {
                                        p.rsplit_once('/')
                                            .map_or(format!("**/{p}"), |(d, n)| format!("{d}/**/{n}"))
                                    } else {
                                        p
                                    };
                                    for f in self.tree.paths.iter().filter(|f| fits(&p, f)) {
                                        found.push(Item { text: format!("{ROOT}/{f}"), at: i.at.clone() });
                                    }
                                }
                            }
                        }
                        for i in &found {
                            self.out.rooted(self.tree, &i.text, &i.at);
                        }
                        self.set(&name, vec![found], false);
                    }
                    "READ" | "STRINGS" | "SHA256" | "MD5" | "SIZE" | "TIMESTAMP" | "REAL_PATH" => {
                        self.named(k);
                        if let Some(n) = self.one(a.get(2)).into_iter().next() {
                            self.unknown(&n, line);
                        }
                    }
                    _ => self.named(k),
                }
            }
            "include" => {
                self.named(k);
                for p in self.one(a.first()) {
                    let mut hit =
                        p.strip_prefix(ROOT).and_then(normal).filter(|p| self.files.contains_key(p));
                    if hit.is_none() && !p.contains(['/', HOLE]) {
                        // A module, looked for where the module path says.
                        let places = self.get("CMAKE_MODULE_PATH").cloned().unwrap_or_default();
                        hit = places
                            .iter()
                            .flatten()
                            .filter_map(|d| normal(d.text.strip_prefix(ROOT)?))
                            .map(|d| format!("{d}/{p}.cmake"))
                            .find(|p| self.files.contains_key(p));
                        if let Some(h) = &hit {
                            let at = self.place(line);
                            self.out.path(self.tree, h, &at);
                        }
                    }
                    if let Some(h) = hit {
                        self.run_file(&h);
                    }
                }
            }
            "add_subdirectory" => {
                for x in self.expand(&a[0]).into_iter().flatten() {
                    let p = self.absolute(&x.text);
                    let Some(d) = p.strip_prefix(ROOT).filter(|p| !p.contains(HOLE)).and_then(normal) else {
                        self.out.open.insert((shown(&p), x.at));
                        continue;
                    };
                    let f = format!("{d}/CMakeLists.txt");
                    if self.files.contains_key(&f) {
                        self.out.path(self.tree, &f, &x.at);
                        let mut v = BTreeMap::new();
                        v.insert(
                            "CMAKE_CURRENT_SOURCE_DIR".to_string(),
                            vec![vec![Item { text: format!("{ROOT}/{d}"), at: x.at }]],
                        );
                        self.scopes.push(v);
                        let deep = std::mem::take(&mut self.deep);
                        self.run_file(&f);
                        self.deep = deep;
                        self.scopes.pop();
                    } else if !made(self.tree, &f) {
                        self.out.absent.insert((f, x.at));
                    }
                }
            }
            "return" | "else" | "elseif" | "endforeach" | "message" | "break" | "continue" => {}
            "execute_process"
            | "find_program"
            | "find_package"
            | "find_path"
            | "find_library"
            | "math"
            | "get_property"
            | "get_target_property"
            | "get_directory_property"
            | "cmake_path"
            | "cmake_host_system_information"
            | "try_compile"
            | "cmake_parse_arguments" => {
                self.named(k);
                // What they put into a variable is known only when they run.
                for (n, x) in a.iter().enumerate() {
                    let out = n == 0
                        && matches!(
                            k.name.as_str(),
                            "find_program"
                                | "find_path"
                                | "find_library"
                                | "get_property"
                                | "get_target_property"
                                | "get_directory_property"
                        )
                        || n > 0
                            && matches!(
                                a[n - 1].text.as_str(),
                                "OUTPUT_VARIABLE"
                                    | "RESULT_VARIABLE"
                                    | "ERROR_VARIABLE"
                                    | "RESULT"
                                    | "EXPR"
                                    | "OUTPUT_FILE"
                            )
                        || k.name == "cmake_path" && (n == a.len() - 1 || n == 1);
                    if out {
                        self.unknown(&x.text.clone(), x.line);
                    }
                }
            }
            _ => {
                if let Some(f) = self.funs.get(&k.name).cloned() {
                    self.call(k, &f);
                } else {
                    self.named(k);
                }
            }
        }
    }
    fn call(&mut self, k: &Command, f: &Fun) {
        self.named(k);
        if self.calls > 60 {
            return;
        }
        let mut given: Vec<Item> = vec![];
        for x in &k.args {
            given.extend(self.expand(x).into_iter().next().unwrap_or_default());
        }
        let mut v: BTreeMap<String, Var> = BTreeMap::new();
        for (n, p) in f.params.iter().enumerate() {
            v.insert(
                p.clone(),
                vec![vec![given.get(n).cloned().unwrap_or(Item { text: String::new(), at: self.place(0) })]],
            );
        }
        v.insert("ARGN".into(), vec![given.iter().skip(f.params.len()).cloned().collect()]);
        v.insert("ARGV".into(), vec![given]);
        let old = std::mem::replace(&mut self.file, f.file.clone());
        let deep = std::mem::take(&mut self.deep);
        self.calls += 1;
        self.scopes.push(v);
        self.run(&f.body.0.clone(), f.body.1, f.body.2);
        let s = self.scopes.pop().unwrap();
        if f.is_macro {
            // A macro's variables are its caller's.
            for (n, v) in s.into_iter().filter(|(n, _)| !f.params.contains(n) && n != "ARGN" && n != "ARGV") {
                self.set(&n, v, false);
            }
        }
        self.calls -= 1;
        self.deep = deep;
        self.file = old;
    }
    /// Names every argument that is a path: one from the root in any command, one from this folder where a command takes files.
    fn named(&mut self, k: &Command) {
        let files = LISTS.contains(&k.name.as_str());
        let folders = matches!(k.name.as_str(), "include_directories" | "target_include_directories");
        for (n, x) in k.args.iter().enumerate() {
            for i in self.expand(x).into_iter().flatten() {
                let t = generator(&i.text);
                if self.out.rooted(self.tree, t, &i.at)
                    || t.is_empty()
                    || t.contains([HOLE, ROOT, '$', '<', '=', ':', ' '])
                {
                    continue;
                }
                if n == 0 && k.name != "configure_file" && k.name != "add_custom_command"
                    || WORDS.contains(&t)
                    || t.starts_with(['/', '-'])
                {
                    continue;
                }
                let p = self.absolute(t);
                let Some(p) = p.strip_prefix(ROOT).filter(|p| !p.contains(HOLE)).and_then(normal) else {
                    continue;
                };
                if (files || k.name == "include") && self.tree.paths.contains(&p)
                    || folders && self.tree.folders.contains(&p)
                {
                    self.out.path(self.tree, &p, &i.at);
                } else if matches!(k.name.as_str(), "add_library" | "add_executable" | "target_sources")
                    && t.contains('.')
                {
                    self.out.absent.insert((p, i.at));
                }
            }
        }
    }
}

/// `$<BUILD_INTERFACE:path>` and `$<$<condition>:path>` stand for the path.
fn generator(t: &str) -> &str {
    let Some(r) = t.strip_prefix("$<").and_then(|r| r.strip_suffix('>')) else { return t };
    let mut deep = 0;
    for (i, c) in r.char_indices() {
        match c {
            '<' => deep += 1,
            '>' => deep -= 1,
            ':' if deep == 0 => return generator(&r[i + 1..]),
            _ => {}
        }
    }
    t
}
