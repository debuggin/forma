//! Tells from the syntax of Lua what is certain: who calls a local function, or a function of a module through its table or
//! its require. Everything else that is called is named as not settled: Lua has no types.
//!
//! Its own arguments are the programs that run Lua code, each as `folder,folder[:folder,folder]`: where its require looks,
//! in this order, and after the colon other folders whose files run in it. Without them no require is settled.

use anyhow::{Context, Result};
use forma_lines::{Asked, Lines, escape, hand_over};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Parser};

/// Stands for whichever field a computed key names.
const ANY: &str = "\0any";

/// What a name or a field can hold, as far as the syntax says it.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Function(usize),
    Table(usize),
    Module(String),
    Name(usize),               // what another local variable holds
    Field(Box<Value>, String), // a field of it
    Unknown,
}

struct Function {
    id: String,
    first: usize,
    last: usize,
    name: String,
    head: String,
    literal: bool,
    around: Option<usize>,
}

#[derive(Default)]
struct Table {
    fields: BTreeMap<String, Vec<(Value, usize)>>,
    name: String,
}

struct Variable {
    values: Vec<Value>,
    open: bool,
}

struct Place {
    from: Option<usize>,
    line: usize,
}

#[derive(Default)]
struct File {
    path: String,
    functions: Vec<Function>,
    tables: Vec<Table>,
    variables: Vec<Variable>,
    /// Every return at the file's own level.
    returns: Vec<Value>,
    calls: Vec<(Place, Value, String)>,  // where, what, the name as written
    names: Vec<(Place, Value)>,          // taken as a value
    reads: Vec<(Place, Value, bool)>,    // a field read or written
    stores: Vec<(Value, String, Value)>, // a field that is set
    requires: BTreeSet<String>,
    /// The fields of other files' tables that this one sets.
    foreign: HashSet<(usize, usize, String)>,
    sha256: String,
    globals: Vec<(Place, String)>,
    texts: Vec<(Place, String)>,
    broken: bool,
}

struct Walk<'a> {
    text: &'a str,
    file: File,
    scopes: Vec<HashMap<&'a str, usize>>,
    around: Vec<usize>,
}

impl<'a> Walk<'a> {
    fn say(&self, n: Node) -> &'a str {
        &self.text[n.byte_range()]
    }
    fn line(n: Node) -> usize {
        n.start_position().row + 1
    }
    fn place(&self, n: Node) -> Place {
        Place { from: self.around.last().copied(), line: Self::line(n) }
    }

    fn declare(&mut self, name: &'a str, values: Vec<Value>, open: bool) -> usize {
        self.file.variables.push(Variable { values, open });
        let at = self.file.variables.len() - 1;
        self.scopes.last_mut().expect("a scope is always open").insert(name, at);
        at
    }
    fn find(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn text_of(&self, n: Node<'a>) -> Option<String> {
        let (start, end) = (n.child_by_field_name("start")?, n.child_by_field_name("end")?);
        let inner = &self.text[start.end_byte()..end.start_byte()];
        if self.say(n).starts_with('[') {
            return Some(
                inner.strip_prefix("\r\n").or(inner.strip_prefix('\n')).unwrap_or(inner).to_string(),
            );
        }
        let mut out: Vec<u8> = vec![];
        let b = inner.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] != b'\\' {
                out.push(b[i]);
                i += 1;
                continue;
            }
            i += 1;
            match b.get(i)? {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'a' => out.push(7),
                b'b' => out.push(8),
                b'f' => out.push(12),
                b'v' => out.push(11),
                b'x' => {
                    out.push(u8::from_str_radix(inner.get(i + 1..i + 3)?, 16).ok()?);
                    i += 2
                }
                b'z' => {
                    while b.get(i + 1).is_some_and(|c| c.is_ascii_whitespace()) {
                        i += 1
                    }
                }
                b'u' => {
                    let end = inner[i..].find('}')? + i;
                    let c = u32::from_str_radix(&inner[i + 2..end], 16).ok().and_then(char::from_u32)?;
                    out.extend(c.to_string().as_bytes());
                    i = end;
                }
                c if c.is_ascii_digit() => {
                    let mut n = 0u32;
                    let mut k = 0;
                    while k < 3 && b.get(i + k).is_some_and(|c| c.is_ascii_digit()) {
                        n = n * 10 + u32::from(b[i + k] - b'0');
                        k += 1
                    }
                    out.push(n as u8);
                    i += k - 1;
                }
                c => out.push(*c),
            }
            i += 1;
        }
        Some(String::from_utf8_lossy(&out).into_owned())
    }

    fn children(n: Node<'a>) -> Vec<Node<'a>> {
        let mut c = n.walk();
        n.named_children(&mut c).filter(|n| n.kind() != "comment").collect()
    }

    fn function(&mut self, n: Node<'a>, name: Option<String>, method: bool) -> usize {
        let literal = name.is_none();
        let name = name.unwrap_or_else(|| "function".to_string());
        let at = self.file.functions.len();
        let end = n.child_by_field_name("body").map_or(n.end_byte(), |b| b.start_byte()).min(n.end_byte());
        let head = self.text[n.start_byte()..end]
            .lines()
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string();
        let id = if literal {
            format!("lua|lambda@{}:{}:{}", self.file.path, Self::line(n), n.start_position().column + 1)
        } else {
            format!("lua|{}|{name}", self.file.path)
        };
        self.file.functions.push(Function {
            id,
            first: Self::line(n),
            last: n.end_position().row + 1,
            name,
            head,
            literal,
            around: self.around.last().copied(),
        });
        self.around.push(at);
        self.scopes.push(HashMap::new());
        if method {
            self.declare("self", vec![], true);
        }
        if let Some(p) = n.child_by_field_name("parameters") {
            for one in Self::children(p) {
                let one = if one.kind() == "identifier" {
                    Some(one)
                } else {
                    Self::children(one).into_iter().find(|c| c.kind() == "identifier")
                };
                if let Some(one) = one {
                    self.declare(self.say(one), vec![], true);
                }
            }
        }
        if let Some(body) = n.child_by_field_name("body") {
            self.block(body);
        }
        self.scopes.pop();
        self.around.pop();
        at
    }

    fn block(&mut self, n: Node<'a>) {
        for c in Self::children(n) {
            self.statement(c);
        }
    }
    fn scoped(&mut self, n: Node<'a>) {
        self.scopes.push(HashMap::new());
        self.block(n);
        self.scopes.pop();
    }

    fn list(&mut self, n: Option<Node<'a>>, names: &[Option<String>]) -> Vec<Value> {
        let Some(n) = n else { return vec![] };
        Self::children(n)
            .into_iter()
            .enumerate()
            .map(|(i, e)| self.value(e, names.get(i).cloned().flatten()))
            .collect()
    }

    fn statement(&mut self, n: Node<'a>) {
        if n.is_error() || n.is_missing() {
            self.file.broken = true;
            return;
        }
        match n.kind() {
            "variable_declaration" => {
                let inner = Self::children(n);
                let (names, values) = match inner.first() {
                    Some(a) if a.kind() == "assignment_statement" => {
                        let parts = Self::children(*a);
                        (parts.first().copied(), parts.get(1).copied())
                    }
                    other => (other.copied(), None),
                };
                let names: Vec<Node> = names
                    .map(|l| Self::children(l).into_iter().filter(|c| c.kind() == "identifier").collect())
                    .unwrap_or_default();
                let words: Vec<Option<String>> =
                    names.iter().map(|n| Some(self.say(*n).to_string())).collect();
                let given = values.map_or(0, |v| Self::children(v).len());
                let found = self.list(values, &words);
                for (i, name) in names.iter().enumerate() {
                    let v = match found.get(i) {
                        Some(v) => vec![v.clone()],
                        None if given > 0 => vec![Value::Unknown], // the further results of a call
                        None => vec![],
                    };
                    self.declare(self.say(*name), v, false);
                }
            }
            "assignment_statement" => {
                let parts = Self::children(n);
                let (Some(targets), values) = (parts.first().copied(), parts.get(1).copied()) else { return };
                let targets = Self::children(targets);
                let words: Vec<Option<String>> = targets.iter().map(|t| Some(self.path_of(*t))).collect();
                let found = self.list(values, &words);
                for (i, t) in targets.iter().enumerate() {
                    let v = found.get(i).cloned().unwrap_or(Value::Unknown);
                    self.store(*t, v);
                }
            }
            "function_declaration" => {
                let Some(name) = n.child_by_field_name("name") else { return };
                let own = n.child(0).is_some_and(|c| c.kind() == "local");
                if own {
                    let word = self.say(name);
                    let v = self.declare(word, vec![], false);
                    let f = self.function(n, Some(word.to_string()), false);
                    self.file.variables[v].values.push(Value::Function(f));
                } else {
                    let f =
                        self.function(n, Some(self.path_of(name)), name.kind() == "method_index_expression");
                    self.store(name, Value::Function(f));
                }
            }
            "return_statement" => {
                let values: Vec<Value> = Self::children(n)
                    .into_iter()
                    .flat_map(|l| if l.kind() == "expression_list" { Self::children(l) } else { vec![l] })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|e| self.value(e, None))
                    .collect();
                if self.around.is_empty() {
                    self.file.returns.push(values.into_iter().next().unwrap_or(Value::Unknown));
                }
            }
            "do_statement" => {
                if let Some(b) = n.child_by_field_name("body") {
                    self.scoped(b)
                }
            }
            "while_statement" => {
                if let Some(c) = n.child_by_field_name("condition") {
                    self.value(c, None);
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.scoped(b)
                }
            }
            "repeat_statement" => {
                self.scopes.push(HashMap::new());
                if let Some(b) = n.child_by_field_name("body") {
                    self.block(b)
                }
                if let Some(c) = n.child_by_field_name("condition") {
                    self.value(c, None);
                }
                self.scopes.pop();
            }
            "if_statement" | "elseif_statement" | "else_statement" => {
                for (i, c) in Self::children(n).into_iter().enumerate() {
                    match c.kind() {
                        "block" => self.scoped(c),
                        "elseif_statement" | "else_statement" => self.statement(c),
                        _ if i == 0 || c.kind() != "comment" => {
                            self.value(c, None);
                        }
                        _ => {}
                    }
                }
            }
            "for_statement" => {
                let clause = n.child_by_field_name("clause");
                let mut names = vec![];
                if let Some(c) = clause {
                    if c.kind() == "for_numeric_clause" {
                        for f in ["start", "end", "step"] {
                            if let Some(e) = c.child_by_field_name(f) {
                                self.value(e, None);
                            }
                        }
                        names.extend(c.child_by_field_name("name"));
                    } else {
                        for p in Self::children(c) {
                            if p.kind() == "expression_list" {
                                for e in Self::children(p) {
                                    self.value(e, None);
                                }
                            } else {
                                names.extend(Self::children(p))
                            }
                        }
                    }
                }
                self.scopes.push(HashMap::new());
                for name in names {
                    self.declare(self.say(name), vec![], true);
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.block(b)
                }
                self.scopes.pop();
            }
            "function_call" => {
                self.value(n, None);
            }
            "implicit_variable_declaration"
            | "goto_statement"
            | "label_statement"
            | "break_statement"
            | "empty_statement"
            | "hash_bang_line" => {}
            _ => {
                for c in Self::children(n) {
                    self.statement(c);
                }
            }
        }
    }

    /// `M.sub.name` as it is written, without spaces.
    fn path_of(&self, n: Node<'a>) -> String {
        self.say(n).split_whitespace().collect::<Vec<_>>().join("").chars().take(120).collect()
    }

    fn store(&mut self, t: Node<'a>, v: Value) {
        match t.kind() {
            "identifier" => {
                // What isn't found is a global of the program.
                if let Some(at) = self.find(self.say(t)) {
                    self.file.variables[at].values.push(v);
                }
            }
            "dot_index_expression" | "method_index_expression" | "bracket_index_expression" => {
                let Some(table) = t.child_by_field_name("table") else { return };
                let holder = self.value(table, None);
                let field = self.field_name(t);
                let Some(field) = field else {
                    let number = t.child_by_field_name("field").is_some_and(|k| match k.kind() {
                        "number" | "unary_expression" => true,
                        "binary_expression" => k
                            .child_by_field_name("operator")
                            .or(k.child(1))
                            .is_some_and(|o| self.say(o) != ".." && !matches!(self.say(o), "or" | "and")),
                        _ => false,
                    });
                    if !number {
                        self.file.stores.push((holder, ANY.to_string(), Value::Unknown));
                    }
                    return;
                };
                let p = self.place(t);
                self.file.reads.push((p, Value::Field(Box::new(holder.clone()), field.clone()), true));
                self.file.stores.push((holder, field, v));
            }
            _ => {
                self.value(t, None);
            }
        }
    }

    fn field_name(&mut self, n: Node<'a>) -> Option<String> {
        if n.kind() == "bracket_index_expression" {
            let f = n.child_by_field_name("field")?;
            if f.kind() == "string" {
                return self.text_of(f);
            }
            self.value(f, None);
            return None;
        }
        n.child_by_field_name("field").or(n.child_by_field_name("method")).map(|f| self.say(f).to_string())
    }

    /// What an expression holds; everything called or named in it is noted on the way.
    fn value(&mut self, n: Node<'a>, name: Option<String>) -> Value {
        if n.is_error() || n.is_missing() {
            self.file.broken = true;
            return Value::Unknown;
        }
        match n.kind() {
            "identifier" => {
                let word = self.say(n);
                match self.find(word) {
                    Some(at) => {
                        let p = self.place(n);
                        self.file.names.push((p, Value::Name(at)));
                        Value::Name(at)
                    }
                    None => Value::Unknown,
                }
            }
            "function_definition" => {
                let f = self.function(n, name, false);
                if self.file.functions[f].literal {
                    let p = self.place(n);
                    self.file.names.push((p, Value::Function(f)));
                }
                Value::Function(f)
            }
            "table_constructor" => {
                let at = self.file.tables.len();
                self.file
                    .tables
                    .push(Table { fields: BTreeMap::new(), name: name.clone().unwrap_or_default() });
                for f in Self::children(n) {
                    if f.kind() != "field" {
                        continue;
                    }
                    let key = f.child_by_field_name("name");
                    let word = match key {
                        Some(k)
                            if k.kind() == "identifier" && !f.child(0).is_some_and(|c| c.kind() == "[") =>
                        {
                            Some(self.say(k).to_string())
                        }
                        Some(k) if k.kind() == "string" => self.text_of(k),
                        Some(k) => {
                            self.value(k, None);
                            None
                        }
                        None => None,
                    };
                    let Some(v) = f.child_by_field_name("value") else { continue };
                    let long = word.as_ref().map(|w| match &name {
                        Some(n) if !n.is_empty() => format!("{n}.{w}"),
                        _ => w.clone(),
                    });
                    let line = Self::line(f);
                    let held = self.value(v, long);
                    if let Some(w) = word {
                        self.file.tables[at].fields.entry(w).or_default().push((held, line));
                    }
                }
                Value::Table(at)
            }
            "dot_index_expression" | "bracket_index_expression" => {
                let Some(table) = n.child_by_field_name("table") else { return Value::Unknown };
                let holder = self.value(table, None);
                let Some(field) = self.field_name(n) else { return Value::Unknown };
                if holder == Value::Unknown {
                    return Value::Unknown;
                }
                let v = Value::Field(Box::new(holder), field);
                let place = n.child_by_field_name("field").unwrap_or(n);
                let (p, q) = (self.place(place), self.place(place));
                self.file.reads.push((p, v.clone(), false));
                self.file.names.push((q, v.clone()));
                v
            }
            "parenthesized_expression" => {
                Self::children(n).first().map_or(Value::Unknown, |e| self.value(*e, name))
            }
            "function_call" => self.call(n),
            "string" => {
                if let Some(text) = self.text_of(n) {
                    let place = self.place(n);
                    self.file.texts.push((place, text));
                }
                Value::Unknown
            }
            _ => {
                for c in Self::children(n) {
                    self.value(c, None);
                }
                Value::Unknown
            }
        }
    }

    fn call(&mut self, n: Node<'a>) -> Value {
        let (Some(what), given) = (n.child_by_field_name("name"), n.child_by_field_name("arguments")) else {
            return Value::Unknown;
        };
        let (target, word, at) = match what.kind() {
            "identifier" => (
                self.find(self.say(what)).map_or(Value::Unknown, Value::Name),
                self.say(what).to_string(),
                what,
            ),
            "dot_index_expression" | "method_index_expression" | "bracket_index_expression" => {
                let table = what.child_by_field_name("table");
                let holder = table.map_or(Value::Unknown, |t| self.value(t, None));
                let field = self.field_name(what);
                let at =
                    what.child_by_field_name("field").or(what.child_by_field_name("method")).unwrap_or(what);
                match field {
                    Some(f) if holder != Value::Unknown => (Value::Field(Box::new(holder), f.clone()), f, at),
                    Some(f) => (Value::Unknown, f, at),
                    None => (Value::Unknown, "a value".to_string(), what),
                }
            }
            "parenthesized_expression" | "function_call" => {
                (self.value(what, None), "a value".to_string(), what)
            }
            _ => {
                self.value(what, None);
                (Value::Unknown, "a value".to_string(), what)
            }
        };
        let args: Vec<Node> = given
            .map(|g| if g.kind() == "arguments" { Self::children(g) } else { vec![g] })
            .unwrap_or_default();
        let place = self.place(at);
        let global = self.root_global(what);
        // require("name") and setmetatable(table, ...) of the language itself.
        let mut result = Value::Unknown;
        if word == "require"
            && global.as_deref() == Some("require")
            && args.len() == 1
            && args[0].kind() == "string"
            && let Some(name) = self.text_of(args[0])
        {
            self.file.requires.insert(name.clone());
            result = Value::Module(name)
        }
        let found: Vec<Value> = args.iter().map(|a| self.value(*a, None)).collect();
        if global.as_deref() == Some("setmetatable") {
            result = found.first().cloned().unwrap_or(Value::Unknown)
        }
        if let Some(g) = global {
            let p = self.place(at);
            self.file.globals.push((p, g))
        } else {
            self.file.calls.push((place, target, word));
        }
        result
    }

    /// `runner.fs.read` when `runner` is no variable of this file: what a program gives its scripts.
    fn root_global(&self, n: Node<'a>) -> Option<String> {
        match n.kind() {
            "identifier" => self.find(self.say(n)).is_none().then(|| self.say(n).to_string()),
            "dot_index_expression" | "method_index_expression" => Some(format!(
                "{}.{}",
                self.root_global(n.child_by_field_name("table")?)?,
                self.say(n.child_by_field_name("field").or(n.child_by_field_name("method"))?)
            )),
            _ => None,
        }
    }
}

/// The folders where a program's require looks, and other folders whose files run in it.
type Program = (Vec<String>, Vec<String>);

struct All {
    asked: Asked,
    programs: Vec<Program>,
    parser: Parser,
    files: Vec<File>,
    at: HashMap<String, usize>,
    /// What a require of a file finds: one file for all programs it runs in, or else it isn't settled.
    found: HashMap<(usize, String), BTreeSet<usize>>,
}

#[derive(Clone, PartialEq, Debug)]
enum Held {
    Function(usize, usize),
    Table(usize, usize),
    Nothing,
}

type Foreign = HashSet<(usize, usize, String)>;

impl All {
    /// The files a require of this name looks at, one list for each program the file runs in.
    fn places(&self, path: &str, name: &str) -> Vec<Vec<String>> {
        let inside = |folder: &String| {
            folder == "." || path.strip_prefix(folder.as_str()).is_some_and(|rest| rest.starts_with('/'))
        };
        let runs = self.programs.iter().filter(|(roots, more)| roots.iter().chain(more).any(inside));
        let file = format!("{}.lua", name.replace('.', "/"));
        runs.map(|(roots, _)| {
            roots
                .iter()
                .map(|root| if root == "." { file.clone() } else { format!("{root}/{file}") })
                .collect()
        })
        .collect()
    }

    /// Reads a file and all it requires; nothing when it isn't there.
    fn load(&mut self, path: &str) -> Result<Option<usize>> {
        if let Some(at) = self.at.get(path) {
            return Ok(Some(*at));
        }
        let Ok(bytes) = std::fs::read(format!("{}/{path}", self.asked.root)) else { return Ok(None) };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let tree = self.parser.parse(&text, None).context("the parser gives no tree")?;
        let broken = tree.root_node().has_error();
        let sha256 = forma_lines::sha256(&bytes);
        let file = File { path: path.to_string(), broken, sha256, ..File::default() };
        let mut walk = Walk { text: &text, file, scopes: vec![HashMap::new()], around: vec![] };
        walk.block(tree.root_node());
        let mut file = walk.file;
        // One name for several functions of a file: the place tells them apart.
        let mut seen: HashMap<String, usize> = HashMap::new();
        for one in &file.functions {
            *seen.entry(one.id.clone()).or_default() += 1;
        }
        for one in &mut file.functions {
            if seen[&one.id] > 1 {
                one.id = format!("{}@@{}", one.id, one.first);
            }
        }
        let at = self.files.len();
        self.at.insert(path.to_string(), at);
        let (requires, mut left) = (file.requires.clone(), std::mem::take(&mut file.stores));
        self.files.push(file);
        for name in requires {
            let mut found = BTreeSet::new();
            for places in self.places(path, &name) {
                for place in places {
                    if let Some(file) = self.load(&place)? {
                        found.insert(file);
                        break;
                    }
                }
            }
            self.found.insert((at, name), found);
        }
        // A table can itself be a field that is set, so this goes on until nothing more is found.
        loop {
            let before = left.len();
            let mut rest = vec![];
            for (holder, name, value) in left {
                match self.resolve(at, &holder, &Foreign::new(), 0) {
                    Held::Table(file, table) if file == at => {
                        self.files[at].tables[table].fields.entry(name).or_default().push((value, 0));
                    }
                    Held::Table(file, table) => {
                        self.files[at].foreign.insert((file, table, name));
                    }
                    _ => rest.push((holder, name, value)),
                }
            }
            left = rest;
            if left.len() == before {
                return Ok(Some(at));
            }
        }
    }

    /// What a value is, when nothing leaves a doubt. `foreign` are the fields other files set where this code runs.
    fn resolve(&self, file: usize, value: &Value, foreign: &Foreign, depth: usize) -> Held {
        if depth > 24 {
            return Held::Nothing;
        }
        let f = &self.files[file];
        match value {
            Value::Function(at) => Held::Function(file, *at),
            Value::Table(at) => Held::Table(file, *at),
            Value::Name(at) => match f.variables[*at].values.as_slice() {
                [one] if !f.variables[*at].open => self.resolve(file, one, foreign, depth + 1),
                _ => Held::Nothing,
            },
            Value::Module(name) => {
                let found = self.found.get(&(file, name.clone())).filter(|found| found.len() == 1);
                let Some(at) = found.and_then(|found| found.first()).copied() else { return Held::Nothing };
                match self.files[at].returns.as_slice() {
                    [one] => self.resolve(at, one, foreign, depth + 1),
                    _ => Held::Nothing,
                }
            }
            Value::Field(holder, name) => {
                let Held::Table(file, table) = self.resolve(file, holder, foreign, depth + 1) else {
                    return Held::Nothing;
                };
                let set_elsewhere = |name: &str| foreign.contains(&(file, table, name.to_string()));
                let fields = &self.files[file].tables[table].fields;
                if fields.contains_key(ANY) || set_elsewhere(name) || set_elsewhere(ANY) {
                    return Held::Nothing;
                }
                match fields.get(name).map(Vec::as_slice) {
                    Some([(one, _)]) => self.resolve(file, one, foreign, depth + 1),
                    _ => Held::Nothing,
                }
            }
            Value::Unknown => Held::Nothing,
        }
    }

    /// A file with all that can be loaded for it.
    fn with_required(&self, at: usize) -> BTreeSet<usize> {
        let (mut all, mut open) = (BTreeSet::from([at]), vec![at]);
        while let Some(file) = open.pop() {
            for name in &self.files[file].requires {
                let found = self.found.get(&(file, name.clone())).into_iter().flatten().copied();
                open.extend(found.filter(|found| all.insert(*found)));
            }
        }
        all
    }

    fn tell(&self, at: usize) -> String {
        let f = &self.files[at];
        let path = f.path.as_str();
        let mut lines = Lines::default();
        let all = self.with_required(at);
        let foreign: Foreign =
            all.iter().flat_map(|file| self.files[*file].foreign.iter().cloned()).collect();
        let held = |value: &Value| self.resolve(at, value, &foreign, 0);
        for file in &all {
            let file = &self.files[*file];
            lines.say(&["H", &file.path, &file.sha256]);
            // A place where a module was looked for and not found: when a file comes there, this one is read anew.
            for places in file.requires.iter().flat_map(|name| self.places(&file.path, name)) {
                let missing = places.iter().take_while(|place| !self.at.contains_key(*place));
                missing.for_each(|place| lines.say(&["H", place, ""]));
            }
        }
        // The function with a name around a place.
        let named = |mut inner: Option<usize>| {
            while let Some(function) = inner {
                let one = &f.functions[function];
                if !one.literal {
                    return one.id.clone();
                }
                inner = one.around;
            }
            format!("outside:{path}")
        };
        for one in &f.functions {
            let flags = if one.literal { "dl" } else { "d" };
            let (first, last) = (one.first.to_string(), one.last.to_string());
            lines.say(&["F", &one.id, path, &first, &last, flags, &one.name, &one.head]);
        }
        for (place, text) in &f.texts {
            lines.say(&["L", &named(place.from), path, &place.line.to_string(), &escape(text)]);
        }
        for (place, value, word) in &f.calls {
            let (from, line) = (named(place.from), place.line.to_string());
            match held(value) {
                Held::Function(file, function) => {
                    let to = &self.files[file].functions[function].id;
                    lines.say(&["E", &from, to, "call", path, &line, "-"]);
                }
                _ => lines.say(&["U", &from, path, &line, word]),
            }
        }
        for (place, name) in &f.globals {
            let (from, line) = (named(place.from), place.line.to_string());
            lines.say(&["G", "lua", name, "uses", &from, path, &line]);
            lines.say(&["X", &from, path, &line, name.rsplit('.').next().unwrap_or(name)]);
        }
        for (place, value) in &f.names {
            if let Held::Function(file, function) = held(value) {
                let one = &self.files[file].functions[function];
                let kind =
                    if one.literal && matches!(value, Value::Function(_)) { "lambda" } else { "names" };
                lines.say(&["E", &named(place.from), &one.id, kind, path, &place.line.to_string(), "-"]);
            }
        }
        for (place, value, written) in &f.reads {
            let Value::Field(holder, name) = value else { continue };
            let Held::Table(file, table) = held(holder) else { continue };
            if matches!(held(value), Held::Function(..)) {
                continue;
            }
            let held = &self.files[file].tables[table];
            let Some((_, line)) = held.fields.get(name).and_then(|set| set.first()).filter(|set| set.1 > 0)
            else {
                continue;
            };
            let home = &self.files[file].path;
            let shown = if held.name.is_empty() { name.clone() } else { format!("{}.{name}", held.name) };
            let id = format!("lua|{home}|{shown}#{table}");
            if file == at {
                lines.say(&["N", &id, home, &line.to_string(), "field", &shown, "-"]);
            }
            let kind = if *written { "writes" } else { "reads" };
            lines.say(&["R", &named(place.from), &id, kind, path, &place.line.to_string()]);
        }
        lines.end(path, !f.broken)
    }
}

fn main() -> std::process::ExitCode {
    forma_lines::ended(run())
}

fn run() -> Result<()> {
    let asked = Asked::read(std::env::args().skip(1))?;
    let folders = |text: &str| -> Vec<String> {
        text.split(',').filter(|part| !part.is_empty()).map(String::from).collect()
    };
    let programs = asked.own.iter().map(|program| {
        let (roots, more) = program.split_once(':').unwrap_or((program, ""));
        (folders(roots), folders(more))
    });
    let programs = programs.collect();
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_lua::LANGUAGE.into())?;
    let (files, at, found) = (vec![], HashMap::new(), HashMap::new());
    let mut all = All { asked, programs, parser, files, at, found };
    let mut out = String::new();
    for unit in all.asked.units.clone() {
        let at = all.load(&unit)?.with_context(|| format!("{unit} is not there"))?;
        out += &all.tell(at);
    }
    hand_over(&all.asked.out, &out)
}
