//! Shell scripts, batch files, Dockerfiles and their ignore files: the paths they name, from the folder each one stands in.
use crate::lower::named;
use crate::paths::*;
use crate::sql::Place;
use crate::tree::{Tree, normal};
use forma_shell::values::{self, Values};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node as T;

/// A shell text read in its place: a script of the tree, or a RUN line of an image.
struct Shell<'a> {
    tree: &'a Tree,
    values: Values<'a>,
    /// The line of the file on which the text begins.
    from: u32,
    /// In an image: what was copied to which place, the latest first.
    copied: &'a [(String, String)],
    out: &'a mut Named,
}

impl Shell<'_> {
    fn place(&self, n: T) -> Place {
        Place { file: self.values.file.into(), line: self.from + n.start_position().row as u32 }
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
    fn say(&mut self, n: T) {
        let at = self.place(n);
        for t in self.values.eval(n) {
            // `--flag=path`
            let t = t.split_once('=').filter(|(k, _)| k.starts_with('-')).map_or(t.as_str(), |x| x.1);
            let Some(full) = self.values.full(t) else {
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
        self.values.take(n);
        match n.kind() {
            "variable_assignment" => n.child_by_field_name("value").into_iter().for_each(|v| {
                self.say(v);
                self.walk(v);
            }),
            "command" => {
                for c in named(n) {
                    if c.kind() != "variable_assignment" {
                        self.say(c);
                    }
                    self.walk(c);
                }
                self.values.moved(n);
            }
            "file_redirect" => n.child_by_field_name("destination").into_iter().for_each(|d| {
                self.say(d);
                self.walk(d);
            }),
            _ => named(n).into_iter().for_each(|c| self.walk(c)),
        }
    }
    fn read(&mut self, root: T) {
        // First what the variables may hold, then what is said with them.
        self.values.settle(root);
        self.walk(root);
    }
}

pub fn shell(tree: &Tree, file: &str, text: &str, out: &mut Named) -> Vec<(u32, u32)> {
    let t = values::parse(text);
    let values = Values { text, script: Some(file), file, vars: BTreeMap::new(), cwd: None };
    let mut s = Shell { tree, values, from: 1, copied: &[], out };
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
                let t = values::parse(&s.text);
                let held = stages.get(&now).cloned().unwrap_or_default();
                let vars = vars.iter().map(|(k, v)| (k.clone(), BTreeSet::from([v.clone()]))).collect();
                let values = Values { text: &s.text, script: None, file, vars, cwd: Some(cwd.clone()) };
                Shell { tree, values, from: s.line, copied: &held, out }.read(t.root_node());
            }
            _ => {}
        }
    }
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
