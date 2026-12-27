//! Tells from rustc's own trees who calls whom.
//!
//! cargo builds a crate as it always does and calls this program in the compiler's place (RUSTC_WORKSPACE_WRAPPER, as
//! clippy does). It runs the compiler, and then lets the same compiler with the same words print its trees. All targets of
//! a workspace are one unit. The trees are the compiler's own debugging output (-Zunpretty): their form belongs to a
//! version, so what is not found where it must be is an error and not left out.
//!
//! Its own arguments are handed on to cargo, as --all-features.

use anyhow::{Context, Result, bail};
use forma_lines::{Asked, Lines, escape, hand_over, sha256, whole};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How cargo hands on to this program, when it calls it in the compiler's place, where the trees and the units are.
const ROOT: &str = "FORMA_RUST_ROOT";
const BUILT: &str = "FORMA_RUST_BUILT";
const UNITS: &str = "FORMA_RUST_UNITS";

/// A tree printed by indentation: a line's children are the lines further in that follow it.
struct Tree<'a> {
    text: Vec<&'a str>,
    up: Vec<usize>,
    down: Vec<Vec<usize>>,
}

const TOP: usize = usize::MAX;

impl<'a> Tree<'a> {
    fn of(dump: &'a str) -> Self {
        let (mut text, mut up, mut down): (Vec<&str>, Vec<usize>, Vec<Vec<usize>>) = (vec![], vec![], vec![]);
        let mut open: Vec<(usize, usize)> = vec![];
        for line in dump.lines() {
            let inner = line.trim_start_matches(' ');
            if inner.is_empty() || matches!(inner.as_bytes()[0], b'}' | b')' | b']') {
                continue;
            }
            let depth = line.len() - inner.len();
            while open.last().is_some_and(|(d, _)| *d >= depth) {
                open.pop();
            }
            let at = text.len();
            up.push(open.last().map_or(TOP, |(_, i)| *i));
            if let Some((_, parent)) = open.last() {
                down[*parent].push(at);
            }
            text.push(inner.trim_end());
            down.push(vec![]);
            open.push((depth, at));
        }
        Tree { text, up, down }
    }
    fn child(&self, at: usize, begins: &str) -> Option<usize> {
        self.down[at].iter().copied().find(|c| self.text[*c].starts_with(begins))
    }
    fn value(&self, at: usize, begins: &str) -> Option<&'a str> {
        self.child(at, begins).map(|c| self.text[c][begins.len()..].trim_end_matches(','))
    }
    fn below(&self, at: usize) -> std::ops::Range<usize> {
        let mut end = at + 1;
        while end < self.text.len() && self.up[end] != TOP && self.up[end] >= at {
            end += 1;
        }
        at + 1..end
    }
}

struct Span<'a> {
    file: &'a str,
    first: (usize, usize),
    last: (usize, usize),
}

/// `src\lib.rs:67:28: 67:29 (#0)`
fn span(text: &str) -> Option<Span<'_>> {
    let text = &text[..text.find(" (#")?];
    let (front, end) = text.rsplit_once(": ")?;
    let (last, last_column) = end.split_once(':')?;
    let mut parts = front.rsplitn(3, ':');
    let column = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    Some(Span {
        file: parts.next()?,
        first: (line, column),
        last: (last.parse().ok()?, last_column.parse().ok()?),
    })
}

/// `DefId(0:53 ~ krate[1490]::machine::{impl#0}::new)`: is it of this crate, and its path without the hash.
fn definition(text: &str) -> Option<(bool, String)> {
    let inner = &text[text.find("DefId(")? + 6..];
    let (number, rest) = inner.split_once(" ~ ")?;
    let mut depth = 0;
    let end = rest
        .char_indices()
        .find(|(_, c)| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth < 0
        })?
        .0;
    let path = &rest[..end];
    let (open, close) = (path.find('[')?, path.find(']')?);
    Some((number.starts_with("0:"), format!("{}{}", &path[..open], &path[close + 1..])))
}

fn last_name(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The tree that is read, and the one that was built.
#[derive(Clone)]
struct Trees {
    root: String,
    built: String,
}

impl Trees {
    fn inside(&self, path: &Path) -> Option<String> {
        let path = whole(path).ok()?;
        let from = |tree: &str| Some(path.strip_prefix(tree)?.strip_prefix('/')?.to_string());
        from(&self.root).or_else(|| from(&self.built))
    }
}

struct Reader {
    trees: Trees,
    lines: Lines,
    files: HashMap<String, Option<(String, String)>>,
    functions: HashMap<String, String>,             // path -> file
    asked: HashMap<String, bool>,                   // functions a trait asks for
    impls: HashMap<String, String>,                 // path of an impl -> the type as it is written
    things: HashMap<String, String>,                // path -> id
    fields: HashMap<(String, String), Vec<String>>, // (type or variant path, variant index) -> ids of its fields
}

impl Reader {
    /// The file from the root and its text; nothing for one of others.
    fn file(&mut self, name: &str) -> Option<(String, String)> {
        let Reader { trees, files, .. } = self;
        files
            .entry(name.to_string())
            .or_insert_with(|| {
                let path = trees.inside(Path::new(name))?;
                Some((path, std::fs::read_to_string(name).ok()?))
            })
            .clone()
    }

    fn source(&mut self, s: &Span) -> String {
        let Some((_, text)) = self.file(s.file) else { return String::new() };
        let lines: Vec<&str> = text.split('\n').collect();
        let cut = |line: usize, column: usize| {
            lines.get(line - 1).map_or(0, |l| l.char_indices().nth(column - 1).map_or(l.len(), |(i, _)| i))
        };
        let (from, to) = (cut(s.first.0, s.first.1), cut(s.last.0, s.last.1));
        if s.first.0 == s.last.0 {
            return lines[s.first.0 - 1].get(from..to).unwrap_or("").to_string();
        }
        let mut out = lines[s.first.0 - 1][from..].to_string();
        for l in &lines[s.first.0..s.last.0 - 1] {
            out.push(' ');
            out.push_str(l.trim());
        }
        out.push(' ');
        out.push_str(lines[s.last.0 - 1][..to].trim());
        out
    }

    /// The name people know: the impl's number becomes the type it is for.
    fn shown(&self, path: &str) -> String {
        let mut out: Vec<&str> = vec![];
        let mut so_far = String::new();
        for part in path.split("::") {
            so_far = if so_far.is_empty() { part.to_string() } else { format!("{so_far}::{part}") };
            if part.starts_with("{impl#") {
                if let Some(t) = self.impls.get(&so_far) { out.push(t) } else { out.push(part) }
            } else {
                out.push(part.split('#').next().unwrap_or(part));
            }
        }
        out.join("::")
    }

    /// The function around a path: closures and constants in it are part of it.
    fn around(&self, path: &str, file: &str) -> String {
        let mut path = path;
        loop {
            if self.functions.contains_key(path) {
                return format!("rust|{path}");
            }
            match path.rsplit_once("::") {
                Some((up, last)) if last.starts_with('{') => path = up,
                _ => return format!("outside:{file}"),
            }
        }
    }

    fn declare(&mut self, t: &Tree) -> Result<()> {
        // First every impl's type, for the names.
        let owners: Vec<(usize, usize, String)> = (0..t.text.len())
            .filter(|i| t.up[*i] == TOP && t.text[*i].contains("=> OwnerNodes {"))
            .filter_map(|i| {
                let node = t.child(i, "node: ")?;
                let item = std::iter::once(node).chain(t.below(node)).find(|n| {
                    matches!(t.text[*n], "Item {" | "ImplItem {" | "TraitItem {" | "ForeignItem {")
                })?;
                Some((i, item, definition(t.text[i])?.1))
            })
            .collect();
        if owners.is_empty() {
            bail!("the compiler's tree has no items where they are looked for");
        }
        for (_, item, path) in &owners {
            let Some(kind) = t.child(*item, "kind: Impl") else { continue };
            let held = t
                .below(kind)
                .find(|n| t.text[*n].starts_with("self_ty: "))
                .context("an impl without its type")?;
            let s = t.value(held, "span: ").and_then(span).context("a type without its place")?;
            let written = self.source(&s);
            self.impls.insert(path.clone(), written);
        }
        for (top, item, path) in &owners {
            let place = t.value(*item, "span: ").with_context(|| format!("no place for {path}"))?;
            let Some(s) = span(place) else { continue };
            let Some((file, text)) = self.file(s.file) else { continue };
            let what = t.text[*item];
            let kind = t.child(*item, "kind: ").with_context(|| format!("no kind for {path}"))?;
            let kind_name = &t.text[kind][6..];
            if kind_name.starts_with("Fn") {
                let signature = t
                    .below(kind)
                    .find(|n| t.text[*n].ends_with("FnSig {"))
                    .and_then(|n| t.value(n, "span: "))
                    .and_then(span)
                    .with_context(|| format!("no signature for {path}"))?;
                let mut flags = String::new();
                let body = kind_name.starts_with("Fn {")
                    || what == "ImplItem {"
                    || t.below(kind).any(|n| t.text[n].starts_with("Provided("));
                if what != "ForeignItem {" && body {
                    flags.push('d')
                }
                if what == "TraitItem {" {
                    flags.push('v')
                }
                if t.below(*item).any(|n| t.text[n] == "GenericParam {" && t.child(n, "kind: Type").is_some())
                {
                    flags.push('t')
                }
                let above: Vec<&str> = text.split('\n').take(s.first.0 - 1).collect();
                let exported = above
                    .iter()
                    .rev()
                    .take_while(|l| l.trim_start().starts_with(['#', '/']) || l.trim().is_empty())
                    .any(|l| l.contains("no_mangle") || l.contains("export_name"));
                if exported {
                    flags.push('c')
                }
                if flags.is_empty() {
                    flags.push('-')
                }
                self.functions.insert(path.clone(), file.clone());
                self.asked.insert(path.clone(), what == "TraitItem {");
                // An attribute that writes the function anew leaves a span that ends in the attribute: what is written in the
                // body itself (#0, no macro's) says where the function ends.
                let last = t
                    .below(*top)
                    .filter_map(|n| t.text[n].find("span: ").map(|i| &t.text[n][i + 6..]))
                    .filter(|x| x.contains(" (#0)"))
                    .filter_map(span)
                    .filter(|x| x.file == s.file)
                    .map(|x| x.last.0)
                    .max()
                    .unwrap_or(0)
                    .max(s.last.0);
                let (id, name, sig) = (format!("rust|{path}"), self.shown(path), self.source(&signature));
                self.lines.say(&[
                    "F",
                    &id,
                    &file,
                    &s.first.0.to_string(),
                    &last.to_string(),
                    &flags,
                    &name,
                    &sig,
                ]);
                if exported {
                    self.lines.say(&["G", "c", last_name(path), "offers", &id, &file, &s.first.0.to_string()])
                }
                if what == "ForeignItem {" {
                    self.lines.say(&["G", "c", last_name(path), "uses", &id, &file, &s.first.0.to_string()])
                }
                continue;
            }
            let sort = ["Struct", "Enum", "Union", "Trait", "TyAlias", "Type"]
                .iter()
                .any(|k| kind_name.starts_with(k))
                .then_some("type")
                .or_else(|| kind_name.starts_with("Const").then_some("constant"))
                .or_else(|| kind_name.starts_with("Static").then_some("global"));
            if let Some(sort) = sort {
                self.thing(path, &file, s.first.0, sort);
            }
            // Variants and fields.
            let mut variant = 0;
            for n in t.below(kind) {
                if t.text[n] == "Variant {" {
                    if let (Some((_, p)), Some(vs)) =
                        (t.value(n, "def_id: ").and_then(definition), t.value(n, "span: ").and_then(span))
                    {
                        self.thing(&p, &file, vs.first.0, "constant");
                        variant += 1;
                    }
                } else if t.text[n] == "FieldDef {" {
                    let (_, p) =
                        t.value(n, "def_id: ").and_then(definition).context("a field without its name")?;
                    let fs = t.value(n, "span: ").and_then(span).context("a field without its place")?;
                    let id = self.thing(&p, &file, fs.first.0, "field");
                    let index = if variant > 0 { variant - 1 } else { 0 };
                    self.fields.entry((path.clone(), index.to_string())).or_default().push(id);
                }
            }
        }
        // Which function stands for which of a trait.
        for (_, item, path) in &owners {
            if t.text[*item] != "ImplItem {" || !self.functions.contains_key(path) {
                continue;
            }
            let Some(kind) = t.child(*item, "impl_kind: Trait") else { continue };
            let of = t
                .below(kind)
                .find(|n| t.text[*n].contains("DefId("))
                .and_then(|n| definition(t.text[n]))
                .with_context(|| format!("{path} is of a trait, but of which function isn't said"))?;
            let id = format!("rust|{path}");
            if of.0 {
                self.lines.say(&["O", &id, &format!("rust|{}", of.1)])
            } else {
                self.lines.say(&["i", &id, &of.1])
            }
        }
        Ok(())
    }

    fn thing(&mut self, path: &str, file: &str, line: usize, sort: &str) -> String {
        let id = format!("rust|{path}");
        self.things.insert(path.to_string(), id.clone());
        let name = self.shown(path);
        self.lines.say(&["N", &id, file, &line.to_string(), sort, &name, "-"]);
        id
    }

    /// Types, constants and strings, from the tree of names.
    fn uses(&mut self, t: &Tree) {
        let mut owner = String::new();
        for n in 0..t.text.len() {
            if t.up[n] == TOP {
                owner = definition(t.text[n]).map(|d| d.1).unwrap_or_default();
            }
            if t.text[n].ends_with("Path {") {
                let Some(res) = t.child(n, "res: Def(") else { continue };
                let whole_line: String =
                    std::iter::once(res).chain(t.below(res)).map(|i| t.text[i]).collect::<Vec<_>>().join(" ");
                let Some((_, path)) = definition(&whole_line) else { continue };
                let path = path.trim_end_matches("::{constructor#0}").to_string();
                let Some(s) = t.value(n, "span: ").and_then(span) else { continue };
                let Some((file, _)) = self.file(s.file) else { continue };
                let sort =
                    whole_line["res: Def(".len()..].split([',', '(']).next().unwrap_or("").trim().to_string();
                let kind = match sort.as_str() {
                    "Struct" | "Enum" | "Union" | "Trait" | "TyAlias" | "AssocTy" => "type",
                    "Const" | "AssocConst" | "Static" | "Variant" | "Ctor" => "reads",
                    _ => continue,
                };
                let from = self.around(&owner, &file);
                self.lines.say(&["r", &from, &format!("rust|{path}"), kind, &file, &s.last.0.to_string()]);
            } else if t.text[n].starts_with("node: Str(") {
                // The text as it stands between the quotes in the compiler's own writing.
                let Some(s) = t.value(t.up[n], "span: ").and_then(span) else { continue };
                let Some((file, _)) = self.file(s.file) else { continue };
                let given = t.text[n]["node: Str(".len()..].to_string()
                    + &t.below(n).map(|i| t.text[i]).collect::<Vec<_>>().join("");
                let (Some(a), Some(b)) = (given.find('"'), given.rfind('"')) else { continue };
                if a == b {
                    continue;
                }
                let from = self.around(&owner, &file);
                self.lines.say(&[
                    "L",
                    &from,
                    &file,
                    &s.first.0.to_string(),
                    &escape(&unquote(&given[a + 1..b])),
                ]);
            }
        }
    }

    /// Items a #[cfg] leaves out: nothing in them is in the compiler's tree.
    fn left_out(&mut self, t: &Tree, files: &[(String, String)]) {
        let mut seen: std::collections::HashSet<(String, usize)> = Default::default();
        for l in &t.text {
            if let Some(s) = l.find("span: ").and_then(|i| span(&l[i + 6..]))
                && let Some((file, _)) = self.file(s.file)
            {
                seen.insert((file, s.first.0));
            }
        }
        for (file, text) in files {
            let bare = blank(text);
            for (at, _) in bare.match_indices("#[cfg(") {
                let mut i = at;
                // Past this attribute and the ones after it.
                while bare[i..].starts_with('#') {
                    i = end_of(&bare, i + 1);
                    i += bare[i..].len() - bare[i..].trim_start().len();
                }
                let mut end = i;
                while let Some(c) = bare[end..].chars().next() {
                    match c {
                        ';' | ',' => {
                            end += 1;
                            break;
                        }
                        '}' | ')' | ']' => break,
                        '{' => {
                            end = end_of(&bare, end);
                            break;
                        }
                        '(' | '[' => end = end_of(&bare, end),
                        c => end += c.len_utf8(),
                    }
                }
                let line = |i: usize| bare[..i].matches('\n').count() + 1;
                if !(line(i)..=line(end)).any(|l| seen.contains(&(file.clone(), l))) {
                    self.lines.say(&["S", file, &line(at).to_string(), &line(end).to_string()]);
                }
            }
        }
    }

    /// Calls, from the tree in which the compiler has settled every one.
    fn calls(&mut self, t: &Tree) -> Result<()> {
        let mut owner = String::new();
        let mut count = 0;
        for n in 0..t.text.len() {
            if t.up[n] == TOP {
                if let Some((true, p)) =
                    t.text[n].starts_with("DefId(").then(|| definition(t.text[n])).flatten()
                {
                    owner = p
                }
                continue;
            }
            match t.text[n] {
                "Call {" => {
                    count += 1;
                    let ty = t.value(n, "ty: ").context("a call without a type")?;
                    let at = t.value(n, "fn_span: ").context("a call without a place")?;
                    let Some((file, line, word)) = self.spot(t, n, at) else { continue };
                    let from = self.around(&owner, &file);
                    if ty.starts_with("FnDef(") {
                        self.edge(&from, ty, "call", &file, line, &word)?;
                    } else {
                        self.lines.say(&["P", &from, &file, &line.to_string(), &plain(ty)]);
                        self.lines.say(&["X", &from, &file, &line.to_string(), &word]);
                    }
                }
                x if x.starts_with("ZstLiteral") => {
                    // A function named: called when it is the `fun` of a call, else its name is taken as a value.
                    let mut up = t.up[n];
                    let mut held = None;
                    while up != TOP
                        && matches!(
                            t.text[up],
                            "kind:" | "value:" | "source:" | "Expr {" | "Scope {" | "Use {"
                        )
                    {
                        if t.text[up] == "Expr {" && held.is_none() {
                            held = Some(up)
                        }
                        up = t.up[up];
                    }
                    if up != TOP && t.text[up] == "fun:" {
                        continue;
                    }
                    let Some(held) = held else { continue };
                    let ty = t.value(held, "ty: ").unwrap_or("");
                    if !ty.starts_with("FnDef(") {
                        continue;
                    }
                    let Some((file, line, word)) = self.spot(t, held, t.value(held, "span: ").unwrap_or(""))
                    else {
                        continue;
                    };
                    let from = self.around(&owner, &file);
                    self.edge(&from, ty, "names", &file, line, &word)?;
                }
                "ClosureExpr {" => {
                    let Some(e) = self.expression(t, n) else { continue };
                    let Some(s) = t.value(e, "span: ").and_then(span) else { continue };
                    let Some((file, _)) = self.file(s.file) else { continue };
                    let from = self.around(&owner, &file);
                    let id = format!("rust|lambda@{file}:{}:{}", s.first.0, s.first.1);
                    self.lines.say(&[
                        "F",
                        &id,
                        &file,
                        &s.first.0.to_string(),
                        &s.last.0.to_string(),
                        "dl",
                        "closure",
                        "closure",
                    ]);
                    self.lines.say(&["E", &from, &id, "lambda", &file, &s.first.0.to_string(), "-"]);
                }
                "NamedConst {" => {
                    let Some((_, path)) = t.value(n, "def_id: ").and_then(definition) else { continue };
                    let Some(s) = self.expression(t, n).and_then(|e| t.value(e, "span: ")).and_then(span)
                    else {
                        continue;
                    };
                    let Some((file, _)) = self.file(s.file) else { continue };
                    let from = self.around(&owner, &file);
                    self.lines.say(&[
                        "r",
                        &from,
                        &format!("rust|{path}"),
                        "reads",
                        &file,
                        &s.last.0.to_string(),
                    ]);
                }
                "Field {" => {
                    let (Some(index), Some(variant), Some(lhs)) =
                        (t.value(n, "name: "), t.value(n, "variant_index: "), t.child(n, "lhs:"))
                    else {
                        continue;
                    };
                    let Some(ty) = t.child(lhs, "Expr {").and_then(|e| t.value(e, "ty: ")) else { continue };
                    let Some(e) = self.expression(t, n) else { continue };
                    let Some(s) = t.value(e, "span: ").and_then(span) else { continue };
                    let written = self.written(t, e);
                    self.field(&owner, [ty, variant, index], written, (s.file, s.last.0));
                }
                "Adt {" => {
                    let Some(def) = t
                        .child(n, "adt_def:")
                        .and_then(|a| t.child(a, "AdtDef {"))
                        .and_then(|a| t.value(a, "did: "))
                        .and_then(definition)
                    else {
                        continue;
                    };
                    let variant = t.value(n, "variant_index: ").unwrap_or("0");
                    for f in &t.down[n] {
                        let Some(index) = t.text[*f].strip_prefix("field ") else { continue };
                        let Some(s) = t.child(*f, "Expr {").and_then(|e| t.value(e, "span: ")).and_then(span)
                        else {
                            continue;
                        };
                        let index = index.trim_end_matches(':');
                        self.field_of(&owner, [&def.1, variant, index], "writes", (s.file, s.first.0));
                    }
                }
                _ => {}
            }
        }
        if count == 0 {
            eprintln!("no call in the whole crate")
        }
        Ok(())
    }

    /// The expression a node is the kind of.
    fn expression(&self, t: &Tree, n: usize) -> Option<usize> {
        let mut up = t.up[n];
        while up != TOP {
            if t.text[up] == "Expr {" {
                return Some(up);
            }
            up = t.up[up];
        }
        None
    }

    fn written(&self, t: &Tree, e: usize) -> &'static str {
        let mut up = t.up[e];
        while up != TOP && matches!(t.text[up], "kind:" | "value:" | "Expr {" | "Scope {") {
            up = t.up[up];
        }
        if up != TOP
            && t.text[up] == "lhs:"
            && t.up[up] != TOP
            && matches!(t.text[t.up[up]], "Assign {" | "AssignOp {")
        {
            "writes"
        } else {
            "reads"
        }
    }

    /// A use of a field; `which` is the type as the compiler writes it, the number of the variant and that of the field.
    fn field(&mut self, owner: &str, which: [&str; 3], kind: &str, place: (&str, usize)) {
        let [ty, variant, index] = which;
        // A type of this crate is written by its path in it, without the crate's name.
        let bare = ty.split('<').next().unwrap_or(ty);
        let bare = bare.trim_start_matches("&'{erased} ").trim_start_matches("mut ");
        let krate = owner.split("::").next().unwrap_or_default();
        self.field_of(owner, [&format!("{krate}::{bare}"), variant, index], kind, place);
    }

    /// The same with the whole path of the type.
    fn field_of(&mut self, owner: &str, which: [&str; 3], kind: &str, (file, line): (&str, usize)) {
        let [holder, variant, index] = which;
        let Ok(index) = index.parse::<usize>() else { return };
        let fields = self.fields.get(&(holder.to_string(), variant.to_string()));
        let Some(id) = fields.and_then(|fields| fields.get(index)).cloned() else { return };
        let Some((file, _)) = self.file(file) else { return };
        let from = self.around(owner, &file);
        self.lines.say(&["R", &from, &id, kind, &file, &line.to_string()]);
    }

    /// Where a call stands in our code: its own place, or for one a macro of others wrote the place that macro is used at.
    fn spot(&mut self, t: &Tree, n: usize, at: &str) -> Option<(String, usize, String)> {
        let mut found = span(at).filter(|s| self.file(s.file).is_some());
        let mut up = t.up[n];
        while found.is_none() && up != TOP {
            if t.text[up] == "Expr {" {
                found = t.value(up, "span: ").and_then(span).filter(|s| self.file(s.file).is_some())
            }
            up = t.up[up];
        }
        let s = found?;
        let file = self.file(s.file)?.0;
        let text = self.source(&s);
        let head = text.split(['(', '{', ';']).next().unwrap_or("");
        let head = head.split("::<").next().unwrap_or(head);
        let word: String = head
            .chars()
            .rev()
            .skip_while(|c| !c.is_alphanumeric() && *c != '_')
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        Some((file, s.first.0, word))
    }

    fn edge(&mut self, from: &str, ty: &str, kind: &str, file: &str, line: usize, word: &str) -> Result<()> {
        let (own, path) = definition(ty).with_context(|| format!("a function without its name: {ty}"))?;
        let line = line.to_string();
        if own && self.functions.contains_key(&path) {
            let open = self.asked[&path];
            let id = format!("rust|{path}");
            self.lines.say(&[
                "E",
                from,
                &id,
                if open && kind == "call" { "virtual" } else { kind },
                file,
                &line,
                "-",
            ]);
            return Ok(());
        }
        // Of another crate; when that one is read too, the two are joined at the end.
        self.lines.say(&[
            "e",
            from,
            &format!("rust|{path}"),
            kind,
            file,
            &line,
            if word.is_empty() { last_name(&path) } else { word },
        ]);
        let mut parts = path.rsplit("::");
        let (name, holder) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if holder.starts_with(char::is_uppercase) || own {
            // Asked of a trait: which type answers is in the first of the values it is made with.
            let value = ty.split("value: [").nth(1).unwrap_or("");
            if matches!(name, "call" | "call_mut" | "call_once") && path.starts_with("core::ops::function") {
                let given: String = value.split([',', ']']).next().unwrap_or("").to_string();
                self.lines.say(&["P", from, file, &line, &plain(&given)]);
            } else {
                self.lines.say(&["P", from, file, &line, &path]);
            }
        }
        Ok(())
    }
}

/// A type as people write it: without the binder around a function's type, and a closure without the compiler's numbers.
fn plain(ty: &str) -> String {
    if ty.starts_with("Closure(") {
        return "a closure".to_string();
    }
    let inner = ty
        .strip_prefix("Binder { value: ")
        .and_then(|t| t.rsplit_once(", bound_vars:"))
        .map_or(ty, |(t, _)| t);
    inner.to_string()
}

/// Comments, strings and characters as blanks, every byte in its place.
fn blank(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut wipe = |from: usize, to: usize| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' '
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        let from = i;
        if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1
            }
        } else if b[i..].starts_with(b"/*") {
            let mut deep = 0;
            while i < b.len() {
                if b[i..].starts_with(b"/*") {
                    deep += 1;
                    i += 2
                } else if b[i..].starts_with(b"*/") {
                    deep -= 1;
                    i += 2;
                    if deep == 0 {
                        break;
                    }
                } else {
                    i += 1
                }
            }
        } else if b[i] == b'r'
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'b')
            && b[i + 1..].iter().find(|c| **c != b'#') == Some(&b'"')
        {
            let marks = b[i + 1..].iter().take_while(|c| **c == b'#').count();
            let close = format!("\"{}", "#".repeat(marks));
            i = text[i + marks + 2..].find(&close).map_or(b.len(), |e| i + marks + 2 + e + close.len());
        } else if b[i] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 }
            }
            i += 1;
        } else if b[i] == b'\''
            && (b.get(i + 1) == Some(&b'\\') || text[i + 1..].chars().nth(1) == Some('\''))
        {
            i += 2;
            while i < b.len() && b[i] != b'\'' {
                i += 1
            }
            i += 1;
        } else {
            i += 1;
            continue;
        }
        i = i.min(b.len());
        wipe(from, i);
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Behind the bracket that closes the one at `at`.
fn end_of(text: &str, at: usize) -> usize {
    let mut deep = 0;
    for (i, c) in text[at..].char_indices() {
        match c {
            '(' | '[' | '{' => deep += 1,
            ')' | ']' | '}' => {
                deep -= 1;
                if deep == 0 {
                    return at + i + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

fn unquote(text: &str) -> String {
    let mut out = String::new();
    let mut it = text.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('u') => {
                let code: String = it.by_ref().skip(1).take_while(|c| *c != '}').collect();
                out.push(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

/// In the compiler's place: the words are the compiler and what it is told.
fn in_place(words: &[String]) -> Result<i32> {
    let compiler = &words[0];
    let given = &words[1..];
    // Of code that denies warnings, one that is being written would else have no trees: a warning is no error here.
    let lints = if given.iter().any(|word| word.starts_with("--cap-lints")) {
        None
    } else {
        Some("--cap-lints=warn")
    };
    let ended = Command::new(compiler).args(given).args(lints).status().with_context(|| compiler.clone())?;
    let code = ended.code().unwrap_or(1);
    let after = |word: &str| given.iter().position(|one| one == word).and_then(|at| given.get(at + 1));
    let Some(name) = after("--crate-name").filter(|name| *name != "___") else { return Ok(code) };
    let source = given.iter().find(|word| word.ends_with(".rs")).context("no source for the crate")?;
    let trees = Trees { root: std::env::var(ROOT)?, built: std::env::var(BUILT)? };
    let Some(main) = trees.inside(Path::new(source)) else { return Ok(code) };
    let sort = if given.iter().any(|word| word == "--test") { "-test" } else { "" };
    let to = PathBuf::from(std::env::var(UNITS)?)
        .join(format!("{name}-{}{sort}.tsv", &sha256(main.as_bytes())[..8]));
    let mut same: Vec<&String> = vec![];
    let mut rest = given.iter().peekable();
    while let Some(word) = rest.next() {
        // What it writes and how it speaks is another matter here.
        if ["--emit", "--error-format", "--json"].iter().any(|start| word.starts_with(start)) {
            if !word.contains('=') {
                rest.next();
            }
        } else if word == "-C" && rest.peek().is_some_and(|next| next.starts_with("incremental=")) {
            rest.next();
        } else {
            same.push(word);
        }
    }
    // Without the last step, in which other programs have a part, the source alone decides.
    let is_right = || {
        let mut run = Command::new(compiler);
        run.args(&same).args(lints).arg(format!("--emit=metadata={}", to.with_extension("rmeta").display()));
        run.stdout(Stdio::null()).stderr(Stdio::null()).status().map(|ended| ended.success())
    };
    if code != 0 && !is_right()? {
        let mut lines = Lines::default();
        lines.read(&main, &std::fs::read(source)?);
        hand_over(&to, &lines.end(&main, false))?;
        return Ok(code);
    }
    let print = |tree: &str| {
        let mut run = Command::new(compiler);
        run.args(&same).args(lints).arg(format!("-Zunpretty={tree}")).env("RUSTC_BOOTSTRAP", "1");
        run.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
    };
    let (names, typed) = (print("hir-tree")?, print("thir-tree")?);
    let typed = std::thread::spawn(move || typed.wait_with_output());
    let names = names.wait_with_output()?;
    let typed = typed.join().expect("the reading of the typed tree does not fail")?;
    for (told, tree) in [(&names, "names"), (&typed, "types")] {
        if !told.status.success() {
            bail!("the compiler doesn't print its tree of {tree}: {}", String::from_utf8_lossy(&told.stderr));
        }
    }
    let (names, typed) = (String::from_utf8(names.stdout)?, String::from_utf8(typed.stdout)?);
    let mut reader = Reader {
        trees: trees.clone(),
        lines: Lines::default(),
        files: HashMap::new(),
        functions: HashMap::new(),
        asked: HashMap::new(),
        impls: HashMap::new(),
        things: HashMap::new(),
        fields: HashMap::new(),
    };
    let tree = Tree::of(&names);
    reader.declare(&tree)?;
    reader.uses(&tree);
    reader.calls(&Tree::of(&typed))?;
    // Every file the compiler has read for this crate: it says them itself.
    let read = Command::new(compiler).args(&same).arg("--emit=dep-info=-").output()?;
    let read = String::from_utf8_lossy(&read.stdout).into_owned();
    let read = read.lines().filter_map(|line| line.strip_suffix(':').map(|file| file.replace("\\ ", " ")));
    let mut texts = vec![];
    for file in read.chain([source.clone()]) {
        if let Some(path) = trees.inside(Path::new(&file)) {
            let bytes = std::fs::read(&file)?;
            reader.lines.read(&path, &bytes);
            if path.ends_with(".rs") {
                texts.push((path, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    reader.left_out(&tree, &texts);
    hand_over(&to, &reader.lines.end(&main, true))?;
    Ok(code)
}

fn metadata(cargo: &str, manifest: &str, more: &[String]) -> Result<serde_json::Value> {
    let told = Command::new(cargo)
        .args(["metadata", "--offline", "--locked", "--format-version", "1", "--manifest-path", manifest])
        .args(more)
        .output()
        .with_context(|| format!("starting {cargo}"))?;
    if !told.status.success() {
        bail!("{}", first_error(&told.stderr));
    }
    Ok(serde_json::from_slice(&told.stdout)?)
}

/// Tells cargo of each crate that a build has fetched into the tree, and that therefore stands only in the one that was
/// built. Its [patch] does that without a change of the lock file.
fn elsewhere(cargo: &str, manifest: &str, asked: &Asked) -> Result<Vec<String>> {
    let mut words = BTreeSet::new();
    if asked.root == asked.built {
        return Ok(vec![]);
    }
    let told = metadata(cargo, manifest, &["--no-deps".into()])?;
    let crates = told["packages"].as_array().into_iter().flatten();
    for one in crates.flat_map(|one| one["dependencies"].as_array().into_iter().flatten()) {
        let (Some(name), Some(path)) = (one["name"].as_str(), one["path"].as_str()) else { continue };
        let path = path.replace('\\', "/");
        let Some(inner) = path.strip_prefix(&asked.root) else { continue };
        let there = format!("{}{inner}", asked.built);
        if !Path::new(&path).exists()
            && Path::new(&there).exists()
            && forma_lines::is_ignored(&asked.built, Path::new(&there))
        {
            // The path as cargo writes it in an address.
            let mut address = String::from(if path.starts_with('/') { "file://" } else { "file:///" });
            for byte in path.bytes() {
                match byte {
                    b'/' | b':' | b'-' | b'_' | b'.' | b'~' => address.push(byte.into()),
                    _ if byte.is_ascii_alphanumeric() => address.push(byte.into()),
                    _ if byte.is_ascii_graphic() && !b"\"#%<>?`{}\\^|".contains(&byte) => {
                        address.push(byte.into())
                    }
                    _ => address.push_str(&format!("%{byte:02X}")),
                }
            }
            words.insert(format!("--config=patch.{address:?}.{name}.path={there:?}"));
        }
    }
    Ok(words.into_iter().collect())
}

/// The crates of a workspace, and those beside it in the tree that it uses: a call into one of these is a link too, and a
/// change there can change what this one means.
fn beside(
    cargo: &str,
    manifest: &str,
    asked: &Asked,
    elsewhere: &[String],
) -> Result<BTreeMap<String, PathBuf>> {
    let told = metadata(cargo, manifest, elsewhere)?;
    let mut found = BTreeMap::new();
    for one in told["packages"].as_array().into_iter().flatten().filter(|one| one["source"].is_null()) {
        let folder = Path::new(one["manifest_path"].as_str().unwrap_or_default()).parent();
        let Some(folder) = folder.filter(|folder| asked.inside(folder).is_some()) else { continue };
        // What git ignores is code of others that a build has fetched.
        if forma_lines::is_ignored(&asked.root, folder) || forma_lines::is_ignored(&asked.built, folder) {
            continue;
        }
        for target in one["targets"].as_array().into_iter().flatten() {
            if let Some(name) = target["name"].as_str() {
                found.insert(name.replace('-', "_"), folder.to_path_buf());
            }
        }
    }
    Ok(found)
}

fn first_error(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let mut lines = said.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.clone().find(|line| line.starts_with("error")).or_else(|| lines.next());
    first.unwrap_or("cargo has failed and says nothing").to_string()
}

fn sources(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let files = ignore::WalkBuilder::new(folder).build().flatten().map(|entry| entry.into_path());
    files.filter(|path| path.extension().is_some_and(|end| end == "rs"))
}

fn read(asked: &Asked, unit: &str) -> Result<String> {
    let manifest = format!("{}/{unit}", asked.root);
    let folder = Path::new(&manifest).parent().context("a unit is a file in a folder")?;
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let elsewhere = elsewhere(&cargo, &manifest, asked)?;
    let beside = beside(&cargo, &manifest, asked, &elsewhere)?;
    // cargo calls the wrapper again only for what has changed, and knows a wrapper by its path: another reader is another
    // path, and the units of an earlier one are not looked at.
    let own = std::env::current_exe()?;
    let place = std::path::absolute(asked.out.parent().unwrap_or(Path::new(".")))?.join("rust");
    let units = place.join(&sha256(&std::fs::read(&own)?)[..12]).join(&sha256(unit.as_bytes())[..12]);
    std::fs::create_dir_all(&units)?;
    let wrapper = units.join(own.file_name().context("the reader has no name")?);
    if !wrapper.exists() {
        std::fs::copy(&own, &wrapper)?;
    }
    // Cargo compiles again what had errors. When it doesn't come to that, they say nothing of now.
    let told = || -> Result<Vec<(PathBuf, String)>> {
        let files = std::fs::read_dir(&units)?.map(|file| Ok(file?.path())).collect::<Result<Vec<_>>>()?;
        let files = files.into_iter().filter(|file| file.extension().is_some_and(|end| end == "tsv"));
        files.map(|file| Ok((file.clone(), std::fs::read_to_string(file)?))).collect()
    };
    for (file, _) in told()?.iter().filter(|(_, lines)| lines.ends_with("\terrors\n")) {
        std::fs::remove_file(file)?;
    }
    let mut check = Command::new(&cargo);
    check.args(["check", "--workspace", "--all-targets", "--offline", "--locked", "--quiet"]);
    check.arg("--manifest-path").arg(&manifest).args(&elsewhere).args(&asked.own).current_dir(folder);
    if std::env::var_os("CARGO_TARGET_DIR").is_none() {
        // Not that of the tree: whoever builds there would wait for this, and this for them.
        check.env("CARGO_TARGET_DIR", place.join("target"));
    }
    check.env("RUSTC_WORKSPACE_WRAPPER", &wrapper);
    let ended = check.env(ROOT, &asked.root).env(BUILT, &asked.built).env(UNITS, &units).output();
    let ended = ended.with_context(|| format!("starting {cargo}"))?;
    let mut all: Vec<String> = told()?.into_iter().map(|(_, lines)| lines).collect();
    // Code of ours that doesn't compile has its lines, with errors. When there are none, cargo stopped before it came to
    // our code, and what lies there is from an earlier time.
    if !ended.status.success() && !all.iter().any(|told| told.ends_with("\terrors\n")) {
        bail!("{}", first_error(&ended.stderr));
    }
    // A target that is gone leaves its lines behind; its main file is the name of its last line.
    all.retain(|told| {
        let main = told.trim_end().rsplit('\n').next().and_then(|last| last.split('\t').nth(1));
        main.is_some_and(|main| Path::new(&asked.root).join(main).exists())
    });
    let rows = || all.iter().flat_map(|told| told.lines()).map(|line| line.split('\t').collect::<Vec<_>>());
    let known: HashSet<&str> = rows().filter(|row| matches!(row[0], "F" | "N")).map(|row| row[1]).collect();
    let is_ours = |id: &str| {
        let krate = id.trim_start_matches("rust|").split("::").next().unwrap_or_default();
        known.contains(id)
            || beside.contains_key(krate)
                && !known.iter().any(|one| one.split("::").next() == id.split("::").next())
    };
    let mut lines = Lines::default();
    let (mut read, mut left_out) = (BTreeMap::<String, usize>::new(), BTreeMap::<Vec<&str>, usize>::new());
    for row in rows() {
        match row[..] {
            ["Z", ..] => {}
            ["e", from, to, kind, file, line, _] if is_ours(to) => {
                lines.say(&["E", from, to, kind, file, line, "-"])
            }
            ["e", from, _, _, file, line, word] => lines.say(&["X", from, file, line, word]),
            ["r", from, id, kind, file, line] if is_ours(id) => lines.say(&["R", from, id, kind, file, line]),
            ["r", ..] => {}
            ["i", id, of] if is_ours(&format!("rust|{of}")) => lines.say(&["O", id, &format!("rust|{of}")]),
            ["i", id, of] => lines.say(&["I", id, of]),
            ["S", ..] => *left_out.entry(row).or_default() += 1,
            ["H", file, _] => {
                *read.entry(file.to_string()).or_default() += 1;
                lines.say(&row);
            }
            _ => lines.say(&row),
        }
    }
    // A line one target leaves out, as a test, another may have.
    for (row, targets) in left_out {
        if read.get(row[1]) == Some(&targets) {
            lines.say(&row);
        }
    }
    lines.read(unit, &std::fs::read(&manifest)?);
    if let Ok(lock) = std::fs::read(folder.join("Cargo.lock")) {
        let path = unit.strip_suffix("Cargo.toml").unwrap_or_default().to_string() + "Cargo.lock";
        lines.read(&path, &lock);
    }
    // Every other source in its folder is one the build does not have; those of the crates beside it are read there.
    let folders: BTreeSet<&PathBuf> = beside.values().collect();
    for file in std::iter::once(folder).chain(folders.into_iter().map(PathBuf::as_path)).flat_map(sources) {
        let Some(path) = asked.inside(&file).filter(|path| !read.contains_key(path)) else { continue };
        let text = std::fs::read(&file)?;
        lines.read(&path, &text);
        if whole(&file)?.starts_with(&whole(folder)?) {
            let last = text.iter().filter(|byte| **byte == b'\n').count().max(1);
            lines.say(&["S", &path, "1", &last.to_string()]);
        }
    }
    let is_whole = all.iter().all(|told| told.ends_with("\twhole\n"));
    Ok(lines.end(unit, is_whole))
}

fn main() -> std::process::ExitCode {
    forma_lines::ended(run())
}

fn run() -> Result<()> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os(UNITS).is_some() {
        std::process::exit(in_place(&words)?);
    }
    let asked = Asked::read(words.into_iter())?;
    let mut out = String::new();
    for unit in &asked.units {
        out += &read(&asked, unit)?;
    }
    hand_over(&asked.out, &out)
}
