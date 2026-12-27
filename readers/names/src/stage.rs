//! Shell scripts, batch files, Dockerfiles and their ignore files: the paths they name, from the folder each one stands in.
use crate::lower::{all, child, named};
use crate::paths::*;
use crate::sql::Place;
use crate::tree::{Tree, normal};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node as T;

const MOST: usize = 12;

fn joined(parts: Vec<Vec<String>>) -> Vec<String> {
    let mut out = vec![String::new()];
    for p in parts {
        let p = if p.is_empty() { vec![HOLE.to_string()] } else { p };
        if out.len() * p.len() > MOST {
            return vec![HOLE.to_string()];
        }
        out = out.iter().flat_map(|a| p.iter().map(move |b| format!("{a}{b}"))).collect();
        if out.iter().any(|t| t.len() > 4096) {
            return vec![HOLE.to_string()];
        }
    }
    out
}

/// A shell text read in its place: a script of the tree, or a RUN line of an image.
struct Shell<'a> {
    tree: &'a Tree,
    text: &'a str,
    file: &'a str,
    /// The line of the file on which the text begins.
    from: u32,
    vars: BTreeMap<String, BTreeSet<String>>,
    cwd: Option<String>,
    /// In an image: what was copied to which place, the latest first.
    copied: &'a [(String, String)],
    script: bool,
    say: bool,
    out: &'a mut Named,
}

impl Shell<'_> {
    fn t(&self, n: T) -> &str {
        &self.text[n.byte_range()]
    }
    fn place(&self, n: T) -> Place {
        Place { file: self.file.into(), line: self.from + n.start_position().row as u32 }
    }
    /// The path in the tree that an absolute path of the image was copied from.
    fn origin(&self, p: &str) -> Option<String> {
        let p = format!("/{}", normal(p)?);
        self.copied.iter().find_map(|(to, from)| {
            let rest = p.strip_prefix(to.trim_end_matches('/'))?;
            (rest.is_empty() || rest.starts_with('/'))
                .then(|| format!("{ROOT}/{}{rest}", from.trim_end_matches('/')))
        })
    }
    fn full(&self, t: &str) -> Option<String> {
        if t.starts_with(ROOT) || t.starts_with(HOLE) {
            return Some(t.to_string());
        }
        if t.starts_with('/') {
            return Some(t.to_string());
        }
        self.cwd.as_ref().map(|c| format!("{c}/{t}"))
    }
    fn eval(&self, n: T) -> Vec<String> {
        match n.kind() {
            "word" => vec![self.t(n).replace("\\\n", "").replace('\\', "")],
            "number" => vec![self.t(n).to_string()],
            "raw_string" => vec![self.t(n).trim_matches('\'').to_string()],
            "string" | "concatenation" | "command_name" => {
                let mut parts = vec![];
                let mut at = n.start_byte() + (n.kind() == "string") as usize;
                let end = n.end_byte() - (n.kind() == "string") as usize;
                for c in named(n) {
                    // The grammar leaves blanks between two pieces out.
                    if c.start_byte() > at {
                        parts.push(vec![self.text[at..c.start_byte()].to_string()]);
                    }
                    parts.push(if c.kind() == "string_content" {
                        vec![self.t(c).replace("\\\n", "").replace("\\\"", "\"")]
                    } else {
                        self.eval(c)
                    });
                    at = c.end_byte();
                }
                if at < end {
                    parts.push(vec![self.text[at..end].to_string()]);
                }
                joined(parts)
            }
            "simple_expansion" => self.var(self.t(n).trim_start_matches('$')),
            "expansion" => {
                let t = self.t(n);
                let inner = &t[2..t.len() - 1];
                let end = inner.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(inner.len());
                let (name, rest) = inner.split_at(end);
                let mut v = self.var(name);
                match rest {
                    "" => v,
                    r if r.starts_with(":-") || r.starts_with('-') => {
                        v.retain(|x| x != &HOLE.to_string());
                        // What it is when nobody gives another.
                        v.extend(named(n).into_iter().skip(1).flat_map(|c| self.eval(c)));
                        v.push(HOLE.to_string());
                        v
                    }
                    r if r.starts_with(":?") || r.starts_with('?') => v,
                    _ => vec![HOLE.to_string()],
                }
            }
            "command_substitution" => {
                let mut l = vec![];
                collect(n, "command", &mut l);
                let words: Vec<Vec<Vec<String>>> = l.iter().map(|c| self.words(*c)).collect();
                let name = |i: usize| {
                    words.get(i).and_then(|w| w.first()).and_then(|w| w.first()).map(String::as_str)
                };
                match (name(0), name(1), words.len()) {
                    (Some("cd"), Some("pwd"), 2) => {
                        let to = words[0]
                            .iter()
                            .skip(1)
                            .find(|w| !w.iter().any(|x| x.starts_with('-') || x.starts_with("CDPATH")));
                        to.map(|w| {
                            w.iter()
                                .map(|x| self.full(x).and_then(|x| tidy(&x)).unwrap_or(HOLE.to_string()))
                                .collect()
                        })
                        .unwrap_or(vec![HOLE.to_string()])
                    }
                    (Some("pwd"), None, 1) => vec![self.cwd.clone().unwrap_or(HOLE.to_string())],
                    (Some("dirname"), None, 1) => words[0]
                        .last()
                        .map(|w| {
                            w.iter()
                                .map(|x| {
                                    x.trim_end_matches('/')
                                        .rsplit_once('/')
                                        .map_or(HOLE.to_string(), |x| x.0.to_string())
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    (Some("realpath"), None, 1) => words[0]
                        .last()
                        .map(|w| {
                            w.iter()
                                .map(|x| self.full(x).and_then(|x| tidy(&x)).unwrap_or(HOLE.to_string()))
                                .collect()
                        })
                        .unwrap_or_default(),
                    (Some("git"), None, 1)
                        if words[0].len() == 3 && words[0][1..] == [["rev-parse"], ["--show-toplevel"]] =>
                    {
                        vec![ROOT.to_string()]
                    }
                    // The commands inside are read by themselves.
                    _ => vec![HOLE.to_string()],
                }
            }
            _ => vec![HOLE.to_string()],
        }
    }
    fn var(&self, name: &str) -> Vec<String> {
        if name == "0" && self.script || name == "BASH_SOURCE" {
            return vec![format!("{ROOT}/{}", self.file)];
        }
        self.vars.get(name).map(|v| v.iter().cloned().collect()).unwrap_or_else(|| vec![HOLE.to_string()])
    }
    fn words(&self, c: T) -> Vec<Vec<String>> {
        named(c)
            .into_iter()
            .filter(|x| {
                !matches!(
                    x.kind(),
                    "variable_assignment" | "file_redirect" | "heredoc_redirect" | "herestring_redirect"
                )
            })
            .map(|x| self.eval(x))
            .collect()
    }
    /// The variable that holds the folder of a new checkout: `git worktree add "$folder" commit`.
    fn checkout(&self, c: T, words: &[Vec<String>]) -> Option<String> {
        let is = |i: usize, t: &str| words.get(i).is_some_and(|w| w == &[t]);
        let add = (1..words.len()).find(|i| is(*i, "worktree") && is(i + 1, "add") && is(0, "git"))? + 2;
        let nodes: Vec<T> = named(c)
            .into_iter()
            .filter(|x| {
                !matches!(
                    x.kind(),
                    "variable_assignment" | "file_redirect" | "heredoc_redirect" | "herestring_redirect"
                )
            })
            .collect();
        let mut i = add;
        while words.get(i)?.iter().any(|w| w.starts_with('-')) {
            i += 1 + ["-b", "-B", "--reason"].iter().any(|f| is(i, f)) as usize;
        }
        let folder = self.t(*nodes.get(i)?).trim_matches('"').strip_prefix('$')?;
        let folder = folder.strip_prefix('{').and_then(|f| f.strip_suffix('}')).unwrap_or(folder);
        folder.chars().all(|c| c.is_alphanumeric() || c == '_').then(|| folder.to_string())
    }
    fn say(&mut self, n: T) {
        if !self.say {
            return;
        }
        let at = self.place(n);
        for t in self.eval(n) {
            // `--flag=path`
            let t = t.split_once('=').filter(|(k, _)| k.starts_with('-')).map_or(t.as_str(), |x| x.1);
            let Some(full) = self.full(t) else {
                if t.contains('/') && !t.contains(HOLE) && self.tree.paths.contains(t) {
                    self.out.open.insert((t.to_string(), at.clone()));
                }
                continue;
            };
            if t.starts_with(ROOT) {
                self.out.rooted(self.tree, t, &at);
                continue;
            }
            // From a folder of the checkout, or from a place of the image that holds a copy of it: only what is really there.
            let full = if full.starts_with('/') { self.origin(&full) } else { Some(full) };
            if let Some(p) = full
                .as_deref()
                .and_then(|f| f.strip_prefix(ROOT))
                .filter(|p| !p.contains([HOLE, ' ', '\n']))
                .and_then(normal)
                && self.tree.paths.contains(&p)
            {
                self.out.path(self.tree, &p, &at);
            }
        }
    }
    fn walk(&mut self, n: T) {
        match n.kind() {
            "variable_assignment" => {
                if let (Some(k), Some(v)) = (n.child_by_field_name("name"), n.child_by_field_name("value")) {
                    let vals = if all(n).iter().any(|c| c.kind() == "+=") {
                        vec![HOLE.to_string()]
                    } else {
                        self.eval(v)
                    };
                    let name = self.t(k).to_string();
                    let e = self.vars.entry(name).or_default();
                    e.extend(vals);
                    if e.len() > MOST {
                        *e = BTreeSet::from([HOLE.to_string()]);
                    }
                    self.say(v);
                    self.walk(v);
                }
            }
            "command" => {
                let w = self.words(n);
                if let Some(name) = self.checkout(n, &w) {
                    self.vars.insert(name, BTreeSet::from([ROOT.to_string()]));
                }
                for c in named(n) {
                    if c.kind() != "variable_assignment" {
                        self.say(c);
                    }
                    self.walk(c);
                }
                if w.first().is_some_and(|x| x == &["cd".to_string()]) && !inside(n) {
                    self.cwd = match w.get(1).map(Vec::as_slice) {
                        Some([one]) => self.full(one).and_then(|x| tidy(&x)),
                        _ => None,
                    };
                }
            }
            "file_redirect" => {
                if let Some(d) = n.child_by_field_name("destination") {
                    self.say(d);
                    self.walk(d);
                }
            }
            "for_statement" => {
                let name = n.child_by_field_name("variable").map(|v| self.t(v).to_string());
                let vals: Vec<String> =
                    n.children_by_field_name("value", &mut n.walk()).flat_map(|v| self.eval(v)).collect();
                if let Some(name) = name {
                    let e = self.vars.entry(name).or_default();
                    e.extend(vals);
                    if e.len() > MOST {
                        *e = BTreeSet::from([HOLE.to_string()]);
                    }
                }
                named(n).into_iter().for_each(|c| self.walk(c));
            }
            _ => named(n).into_iter().for_each(|c| self.walk(c)),
        }
    }
    fn read(&mut self, root: T) {
        // First what the variables may hold, then what is said with them.
        let cwd = self.cwd.clone();
        for say in [false, false, true] {
            self.cwd = cwd.clone();
            self.say = say;
            self.walk(root);
        }
    }
}

/// Whether what happens here ends with a subshell or a substitution.
fn inside(n: T) -> bool {
    let mut p = n.parent();
    while let Some(x) = p {
        if matches!(x.kind(), "command_substitution" | "subshell" | "pipeline" | "function_definition") {
            return true;
        }
        p = x.parent();
    }
    false
}
fn collect<'t>(n: T<'t>, kind: &str, out: &mut Vec<T<'t>>) {
    for c in named(n) {
        if c.kind() == kind {
            out.push(c);
        } else {
            collect(c, kind, out);
        }
    }
}
/// `root/a/..` as what it leads to.
fn tidy(p: &str) -> Option<String> {
    if let Some(r) = p.strip_prefix(ROOT) {
        return if r.contains(HOLE) { Some(p.to_string()) } else { normal(r).map(|n| format!("{ROOT}/{n}")) };
    }
    if p.starts_with('/') && !p.contains(HOLE) {
        normal(p).map(|n| format!("/{n}"))
    } else {
        Some(p.to_string())
    }
}

fn bash(text: &str) -> tree_sitter::Tree {
    let mut p = tree_sitter::Parser::new();
    p.set_language(&tree_sitter_bash::LANGUAGE.into()).expect("the grammar fits the library");
    p.parse(text, None).expect("a parse without a limit ends")
}

pub fn shell(tree: &Tree, file: &str, text: &str, out: &mut Named) -> Vec<(u32, u32)> {
    let t = bash(text);
    let mut s = Shell {
        tree,
        text,
        file,
        from: 1,
        vars: BTreeMap::new(),
        cwd: None,
        copied: &[],
        script: true,
        say: false,
        out,
    };
    s.read(t.root_node());
    let mut left = vec![];
    crate::lower::unread(t.root_node(), &mut left);
    left
}

/// A batch file. Its folder is `%~dp0`; what `set` gives a variable is followed, anything else is not known.
pub fn batch(tree: &Tree, file: &str, text: &str, out: &mut Named) {
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let mut line = String::new();
    let mut from = 0;
    for (n, l) in text.lines().enumerate() {
        if line.is_empty() {
            from = n as u32 + 1;
        }
        // A caret at the end joins the next line to it.
        if let Some(l) = l.strip_suffix('^') {
            line.push_str(l);
            continue;
        }
        line.push_str(l);
        let whole = std::mem::take(&mut line);
        let t = whole.trim_start().trim_start_matches('@');
        let low = t.to_ascii_lowercase();
        if low.starts_with("rem ") || low == "rem" || t.starts_with(':') {
            continue;
        }
        let at = Place { file: file.into(), line: from };
        let t = expand(t, file, &mut vars);
        let mut word = String::new();
        let mut quoted = false;
        let mut words = vec![];
        for c in t.chars() {
            match c {
                '"' => quoted = !quoted,
                c if !quoted && (c.is_whitespace() || "()&|<>,;=".contains(c)) => {
                    words.push(std::mem::take(&mut word))
                }
                c => word.push(c),
            }
        }
        words.push(word);
        for w in words.iter().filter(|w| !w.is_empty()) {
            out.rooted(tree, w, &at);
        }
        if let Some(i) = low.find("set ").filter(|i| *i == 0 || low[..*i].ends_with([' ', '(', '&'])) {
            let raw = expand(
                whole.trim_start().trim_start_matches('@').get(i + 4..).unwrap_or(""),
                file,
                &mut vars,
            );
            let raw = raw.trim().trim_start_matches('"');
            if let Some((k, v)) = raw.split_once('=').filter(|x| !x.0.starts_with('/')) {
                vars.insert(k.to_ascii_lowercase(), v.split('"').next().unwrap_or("").to_string());
            }
        }
    }
}
fn expand(t: &str, file: &str, vars: &mut BTreeMap<String, String>) -> String {
    let here = format!("{ROOT}/{}", folder(file));
    let here = format!("{}/", here.trim_end_matches('/'));
    let mut out = String::new();
    let mut rest = t;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix("~dp0") {
            out.push_str(&here);
            rest = r.trim_start_matches(['\\', '/']);
        } else if let Some(r) = rest.strip_prefix("~f0") {
            out.push_str(&format!("{ROOT}/{file}"));
            rest = r;
        } else if rest.starts_with(['*', '~']) || rest.starts_with(|c: char| c.is_ascii_digit()) {
            // An argument.
            out.push(HOLE);
            let n = rest.find(|c: char| c.is_ascii_digit() || c == '*').map_or(0, |n| n + 1);
            rest = &rest[n..];
        } else if let Some(r) = rest.strip_prefix('%') {
            // The variable of a loop.
            out.push(HOLE);
            let r = r.trim_start_matches('~');
            let n = r.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(r.len());
            rest = &r[n..];
        } else if let Some(e) = rest.find('%') {
            let (name, how) = rest[..e].split_once(':').unwrap_or((&rest[..e], ""));
            let v = vars.get(&name.to_ascii_lowercase()).cloned();
            match (v, how) {
                (Some(v), "" | "\\=/") => out.push_str(&v),
                (Some(v), "~0,-1") => out.push_str(&v[..v.char_indices().last().map_or(0, |x| x.0)]),
                _ => out.push(HOLE),
            }
            rest = &rest[e + 1..];
        }
    }
    out.push_str(rest);
    out
}

struct Step {
    word: String,
    text: String,
    line: u32,
}
/// The instructions of a Dockerfile, each with the line it begins on; a line end that is escaped, comments between and
/// here-documents belong to it.
fn steps(s: &str) -> Vec<Step> {
    let l: Vec<&str> = s.lines().collect();
    let mut out: Vec<Step> = vec![];
    let mut i = 0;
    while i < l.len() {
        let t = l[i].trim();
        if t.is_empty() || t.starts_with('#') {
            i += 1;
            continue;
        }
        let from = i;
        let mut text = String::new();
        loop {
            let t = l[i];
            let more = t.trim_end().ends_with('\\');
            let comment = i > from && t.trim_start().starts_with('#');
            text.push_str(if comment { "\\" } else { t });
            i += 1;
            if i >= l.len() || !(more || comment) {
                break;
            }
            text.push('\n');
        }
        // `<<EOF`: up to the line that holds only that word.
        let mut ends: Vec<String> = vec![];
        for (n, _) in text.match_indices("<<") {
            let w: String = text[n + 2..]
                .trim_start_matches(['-', '"', '\''])
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !w.is_empty() && !text[n + 2..].starts_with('<') {
                ends.push(w);
            }
        }
        for e in ends {
            while i < l.len() {
                text.push('\n');
                text.push_str(l[i]);
                i += 1;
                if l[i - 1].trim() == e {
                    break;
                }
            }
        }
        let t = text.trim_start();
        let n = t.find(char::is_whitespace).unwrap_or(t.len());
        out.push(Step { word: t[..n].to_ascii_uppercase(), text: t[n..].to_string(), line: from as u32 + 1 });
    }
    out
}

/// An image. `context` is the folder it is built from, as the project says.
pub fn dockerfile(tree: &Tree, file: &str, text: &str, context: &str, out: &mut Named) {
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let mut stages: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut now = String::new();
    let mut cwd = "/".to_string();
    let fill = |t: &str, vars: &BTreeMap<String, String>| -> String {
        let mut o = String::new();
        let mut r = t;
        while let Some(i) = r.find('$') {
            o.push_str(&r[..i]);
            r = &r[i + 1..];
            let (name, rest) = if let Some(b) = r.strip_prefix('{') {
                let e = b.find('}').unwrap_or(b.len());
                (&b[..e], b.get(e + 1..).unwrap_or(""))
            } else {
                r.split_at(r.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(r.len()))
            };
            match vars.get(name.split(':').next().unwrap_or("")) {
                Some(v) => o.push_str(v),
                None => o.push(HOLE),
            }
            r = rest;
        }
        o + r
    };
    let place = |line: u32| Place { file: file.into(), line };
    for s in steps(text) {
        match s.word.as_str() {
            "FROM" => {
                let w: Vec<String> =
                    s.text.split_whitespace().filter(|w| !w.starts_with("--")).map(str::to_string).collect();
                let base = w.first().map(|b| fill(b, &vars)).unwrap_or_default();
                now = w
                    .iter()
                    .position(|x| x.eq_ignore_ascii_case("as"))
                    .and_then(|i| w.get(i + 1))
                    .cloned()
                    .unwrap_or_else(|| stages.len().to_string());
                // It begins with everything the stage it is made from holds.
                let held = stages.get(&base).cloned().unwrap_or_default();
                stages.insert(now.clone(), held);
                cwd = "/".into();
            }
            "ARG" | "ENV" => {
                let t = s.text.replace("\\\n", " ");
                for w in t.split_whitespace() {
                    if let Some((k, v)) = w.split_once('=') {
                        let v = fill(v.trim_matches('"'), &vars);
                        vars.insert(k.to_string(), v);
                    }
                }
            }
            "WORKDIR" => {
                let t = fill(s.text.trim().trim_matches('"'), &vars);
                cwd = if t.starts_with('/') { t } else { format!("{cwd}/{t}") };
            }
            "COPY" | "ADD" => {
                // Each source keeps the line it stands on.
                let mut words: Vec<(String, u32)> = vec![];
                for (n, l) in s.text.lines().enumerate() {
                    let l =
                        l.trim().trim_end_matches('\\').trim().trim_start_matches('[').trim_end_matches(']');
                    words.extend(
                        l.split(|c: char| c.is_whitespace() || c == ',')
                            .filter(|w| !w.is_empty())
                            .map(|w| (fill(w.trim_matches('"'), &vars), s.line + n as u32)),
                    );
                    if l.contains("<<") {
                        break;
                    }
                }
                let stage = words.iter().find_map(|w| w.0.strip_prefix("--from=").map(str::to_string));
                words.retain(|w| !w.0.starts_with("--") && !w.0.contains("<<"));
                let Some((to, _)) = words.pop() else { continue };
                let to = if to.starts_with('/') { to } else { format!("{cwd}/{to}") };
                let mut add = vec![];
                for (w, line) in &words {
                    if w.contains("://") {
                        continue;
                    }
                    if let Some(st) = &stage {
                        // What another stage holds may come from the tree itself.
                        let from = format!("/{}", normal(w).unwrap_or_default());
                        for (at, origin) in stages.get(st).cloned().unwrap_or_default() {
                            if let Some(rest) = at
                                .strip_prefix(from.trim_end_matches('/'))
                                .filter(|r| r.is_empty() || r.starts_with('/'))
                            {
                                add.push((format!("{}{rest}", to.trim_end_matches('/')), origin));
                            } else if let Some(rest) =
                                from.strip_prefix(at.as_str()).filter(|r| r.starts_with('/'))
                            {
                                add.push((to.trim_end_matches('/').to_string(), format!("{origin}{rest}")));
                            }
                        }
                        continue;
                    }
                    let full = format!("{context}/{w}");
                    let Some(p) = normal(&full).filter(|p| !p.is_empty() && !p.contains(HOLE)) else {
                        out.open.insert((shown(w), place(*line)));
                        continue;
                    };
                    if p.contains(['*', '?']) {
                        out.pattern(tree, &p, &place(*line));
                        for f in tree.paths.iter().filter(|f| fits(&p, f)) {
                            add.push((
                                format!(
                                    "{}/{}",
                                    to.trim_end_matches('/'),
                                    f.rsplit('/').next().unwrap_or("")
                                ),
                                f.clone(),
                            ));
                        }
                        continue;
                    }
                    out.path(tree, &p, &place(*line));
                    // A folder's content goes into the target; a file goes into it under its own name when it ends in a slash.
                    let to = if !tree.folders.contains(&p) && (to.ends_with('/') || words.len() > 1) {
                        format!("{}/{}", to.trim_end_matches('/'), p.rsplit('/').next().unwrap_or(""))
                    } else {
                        to.clone()
                    };
                    add.push((to, p));
                }
                let l = stages.entry(now.clone()).or_default();
                for (to, from) in add {
                    l.insert(0, (format!("/{}", normal(&to).unwrap_or_default()), from));
                }
                // The most particular place answers first.
                l.sort_by_key(|x| std::cmp::Reverse(x.0.len()));
            }
            "RUN" | "ENTRYPOINT" | "CMD" => {
                let t = bash(&s.text);
                let held = stages.get(&now).cloned().unwrap_or_default();
                let v = vars.iter().map(|(k, v)| (k.clone(), BTreeSet::from([v.clone()]))).collect();
                Shell {
                    tree,
                    text: &s.text,
                    file,
                    from: s.line,
                    vars: v,
                    cwd: Some(cwd.clone()),
                    copied: &held,
                    script: false,
                    say: false,
                    out,
                }
                .read(t.root_node());
            }
            _ => {}
        }
    }
    let _ = child;
}

/// What an ignore file lets in or keeps out by its own name; a pattern over any folder names no file.
pub fn ignore(tree: &Tree, file: &str, text: &str, context: &str, out: &mut Named) {
    for (n, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let p = l.trim_start_matches('!');
        let at = Place { file: file.into(), line: n as u32 + 1 };
        let p = format!("{context}/{p}");
        match normal(&p) {
            Some(p) if p.starts_with("**") || !p.contains('/') && p.contains('*') => {}
            Some(p) if p.contains(['*', '?']) => out.pattern(tree, &p, &at),
            // A rule for something that isn't there now is no fault.
            Some(p) if tree.paths.contains(&p) || tree.folders.contains(&p) || made(tree, &p) => {
                out.path(tree, &p, &at)
            }
            _ => {}
        }
    }
}
