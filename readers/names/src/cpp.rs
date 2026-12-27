//! C++ to `flow`, as far as tables for scripts, texts and settings need it. A name is looked up as the language does it: from
//! the innermost scope outwards, then through namespace aliases; one that fits several different declarations stays unknown.
use crate::flow::*;
use crate::lower::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::Node as T;

/// What a project's own interfaces are called; given with its settings, never known here.
#[derive(Default, Clone, serde::Deserialize)]
#[serde(default)]
pub struct Words {
    /// Types that are tables of the scripts.
    pub tables: Vec<String>,
    /// Methods that put (key, value) into a table: `table.set("name", value)`.
    pub set: Vec<String>,
    /// Methods whose table argument becomes the globals of the scripts.
    pub install: Vec<String>,
    /// Methods that make a script object of the type given first.
    pub new_object: Vec<String>,
    /// Types, functions and methods whose value is their first argument, or the object they are called on.
    pub transparent: Vec<String>,
    /// Members that lead from a held value to the value itself.
    pub through: Vec<String>,
    /// Methods that read a member of a document by its key.
    pub member: Vec<String>,
    /// The member of a registered function's type that holds the function.
    pub function_field: String,
    /// The type of a registered function.
    pub function_type: String,
    /// The type of a script object, its members for name and methods, and a method's members for name and function.
    pub object: Vec<String>,
    /// Functions the host calls in a script's file, each with what a C++ function gives back.
    pub calls: Vec<Handed>,
    /// C++ functions that give scripts the folder of the checkout.
    pub root_functions: Vec<String>,
    /// Members of tables given to scripts that hold it.
    pub root_fields: Vec<String>,
    /// Functions that run a program with the words they are given, each with the field of its result that holds the output.
    #[serde(default)]
    pub runs: BTreeMap<String, String>,
    /// What a table is called in C++ whose fields all become globals of the scripts, also when it is handed on out of sight.
    pub globals: Vec<String>,
}
#[derive(Clone, serde::Deserialize)]
pub struct Handed {
    pub export: String,
    pub with: String,
    pub name: String,
    /// Where the scripts are whose function is called so.
    pub files: Vec<String>,
}

#[derive(Default)]
pub struct Decls {
    /// Last part of a name to everything declared so: its full name, its file if only that file sees it, and its cell.
    by_last: HashMap<String, Vec<(String, Option<u32>, u32)>>,
    /// A structure's members in their order, by its last name; none when two structures of that name differ.
    pub layouts: HashMap<String, Option<Vec<String>>>,
    /// (file, alias) to the namespace it stands for.
    aliases: HashMap<(u32, String), String>,
    /// The files that a file includes, straight or through others: it sees what they keep to themselves.
    includes: HashMap<u32, HashSet<u32>>,
    /// Names still to be looked up once all files are read: name, text, scope, file.
    open: Vec<(u32, String, String, u32)>,
}

const PASS: [&str; 16] = [
    "move",
    "forward",
    "static_cast",
    "const_cast",
    "reinterpret_cast",
    "string_view",
    "string",
    "as_const",
    "ref",
    "cref",
    "to_array",
    "span",
    "optional",
    "make_optional",
    "bit_cast",
    "addressof",
];

fn last(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}
/// `a::b<c>::d` without its template arguments and spaces.
fn plain(name: &str) -> String {
    let mut out = String::new();
    let mut deep = 0;
    for c in name.chars() {
        match c {
            '<' => deep += 1,
            '>' => deep -= 1,
            c if deep == 0 && !c.is_whitespace() => out.push(c),
            _ => {}
        }
    }
    out.trim_start_matches("::").to_string()
}

impl Decls {
    pub fn new() -> Self {
        let mut d = Decls::default();
        d.layouts.insert("luaL_Reg".into(), Some(vec!["name".into(), "func".into()]));
        d
    }
    fn add(&mut self, full: &str, only: Option<u32>, cell: u32) {
        self.by_last.entry(last(full).to_string()).or_default().push((full.to_string(), only, cell));
    }
    fn look(&self, text: &str, scope: &str, file: u32) -> Vec<u32> {
        let Some(l) = self.by_last.get(last(text)) else { return vec![] };
        let seen: Vec<_> = l
            .iter()
            .filter(|d| {
                d.1.is_none_or(|f| f == file || self.includes.get(&file).is_some_and(|l| l.contains(&f)))
            })
            .collect();
        let mut s = scope;
        loop {
            let full = if s.is_empty() { text.to_string() } else { format!("{s}::{text}") };
            let hit: Vec<u32> = seen.iter().filter(|d| d.0 == full).map(|d| d.2).collect();
            if !hit.is_empty() {
                return hit;
            }
            match s.rfind("::") {
                Some(i) => s = &s[..i],
                None if !s.is_empty() => s = "",
                None => break,
            }
        }
        if let Some((first, rest)) = text.split_once("::")
            && let Some(full) = self.aliases.get(&(file, first.to_string()))
        {
            return self.look(&format!("{full}::{rest}"), scope, file);
        }
        // Reached through a using-declaration: right only when a single declaration can be meant.
        let end = format!("::{text}");
        let hit: Vec<_> = seen.iter().filter(|d| d.0 == text || d.0.ends_with(&end)).collect();
        if hit.iter().all(|d| d.0 == hit[0].0) { hit.iter().map(|d| d.2).collect() } else { vec![] }
    }
    /// Which of these files include which, from the names in their own text.
    pub fn includes(&mut self, files: &[(u32, &str, T, &str)]) {
        fn named_in<'a>(n: T, text: &'a str, out: &mut Vec<&'a str>) {
            for c in named(n) {
                if c.kind() == "preproc_include" {
                    out.extend(
                        c.child_by_field_name("path")
                            .map(|p| text[p.byte_range()].trim_matches(['"', '<', '>'])),
                    );
                } else if c.kind().starts_with("preproc_") {
                    named_in(c, text, out);
                }
            }
        }
        let mut by_last: HashMap<&str, Vec<(u32, &str)>> = HashMap::new();
        for (i, f, ..) in files {
            by_last.entry(f.rsplit('/').next().unwrap_or(f)).or_default().push((*i, f));
        }
        let mut straight: HashMap<u32, Vec<u32>> = HashMap::new();
        for (i, f, root, text) in files {
            let mut l = vec![];
            named_in(*root, text, &mut l);
            for name in l {
                let beside =
                    f.rsplit_once('/').and_then(|(d, _)| crate::tree::normal(&format!("{d}/{name}")));
                let fits = by_last
                    .get(name.rsplit('/').next().unwrap_or(name))
                    .map(|l| l.as_slice())
                    .unwrap_or_default();
                let ends = format!("/{}", name.trim_start_matches("../"));
                let all: Vec<u32> = fits.iter().filter(|x| x.1.ends_with(&ends)).map(|x| x.0).collect();
                let hit = fits
                    .iter()
                    .find(|x| Some(x.1) == beside.as_deref())
                    .map(|x| x.0)
                    .or(if let [one] = all[..] { Some(one) } else { None });
                straight.entry(*i).or_default().extend(hit);
            }
        }
        for (i, ..) in files {
            let mut all = HashSet::new();
            let mut open = vec![*i];
            while let Some(f) = open.pop() {
                open.extend(straight.get(&f).into_iter().flatten().filter(|t| all.insert(**t)));
            }
            self.includes.insert(*i, all);
        }
    }
    /// Every function declared under this last name.
    pub fn functions(&self, flow: &Flow, name: &str) -> Vec<FnId> {
        let l = self.by_last.get(name).map(|l| l.as_slice()).unwrap_or_default();
        l.iter()
            .flat_map(|d| flow.value(d.2))
            .filter_map(|v| if let V::Fn(c) = v { Some(flow.closures[*c as usize].0) } else { None })
            .collect()
    }
    /// The one function declared under this last name.
    pub fn function(&self, flow: &Flow, name: &str) -> Option<u32> {
        let l = self.by_last.get(name)?;
        let f: Vec<u32> = l
            .iter()
            .flat_map(|d| flow.value(d.2))
            .filter_map(|v| if let V::Fn(c) = v { Some(*c) } else { None })
            .collect();
        if let [c] = f[..] { Some(c) } else { None }
    }
    pub fn resolve(&mut self, flow: &mut Flow) {
        // The same name is asked for again and again from the same scope.
        let nowhere = flow.cell_with(&[V::Unk]);
        let mut open = std::mem::take(&mut self.open);
        open.sort_unstable_by(|a, b| (a.3, &a.2, &a.1).cmp(&(b.3, &b.2, &b.1)));
        for l in open.chunk_by(|a, b| (a.3, &a.2, &a.1) == (b.3, &b.2, &b.1)) {
            let hit = self.look(&l[0].1, &l[0].2, l[0].3);
            let hit = if hit.is_empty() { vec![nowhere] } else { hit };
            l.iter().for_each(|n| flow.names[n.0 as usize] = hit.clone());
        }
    }
}

struct Cpp<'a, 'b> {
    l: Low<'a>,
    d: &'b mut Decls,
    w: &'b Words,
    scope: Vec<String>,
    /// An installing call was met in the function being read.
    starts: bool,
    /// The values on the stack of Lua's own C interface, as the function being read has put them there.
    stack: Vec<E>,
}

/// The members of every structure, before anything is lowered: `{"name", value}` is read with them.
pub fn layouts(d: &mut Decls, text: &str, n: T) {
    if matches!(n.kind(), "struct_specifier" | "class_specifier")
        && let (Some(name), Some(body)) = (n.child_by_field_name("name"), n.child_by_field_name("body"))
    {
        let mut m = vec![];
        for f in named(body) {
            if f.kind() == "field_declaration"
                && !all(f)
                    .iter()
                    .any(|c| c.kind() == "storage_class_specifier" && &text[c.byte_range()] == "static")
            {
                for x in fields(f, "declarator") {
                    let mut x = x;
                    while let Some(i) = x.child_by_field_name("declarator") {
                        x = i;
                    }
                    if x.kind() == "field_identifier" {
                        m.push(text[x.byte_range()].to_string());
                    }
                }
            }
        }
        let name = last(&plain(&text[name.byte_range()])).to_string();
        d.layouts
            .entry(name)
            .and_modify(|o| {
                if o.as_ref() != Some(&m) {
                    *o = None
                }
            })
            .or_insert(Some(m));
    }
    for c in named(n) {
        layouts(d, text, c);
    }
}

/// The type an initialiser list of this type holds: `std::array<X, 3>` gives X.
fn element(ty: &str) -> Option<&str> {
    let head = ty.split('<').next()?.trim();
    if ["array", "span", "initializer_list", "vector"].contains(&last(head)) {
        let inner = &ty[ty.find('<')? + 1..ty.rfind('>')?];
        let mut deep = 0;
        for (i, c) in inner.char_indices() {
            match c {
                '<' => deep += 1,
                '>' => deep -= 1,
                ',' if deep == 0 => return Some(inner[..i].trim()),
                _ => {}
            }
        }
        return Some(inner.trim());
    }
    None
}
fn bare(ty: &str) -> String {
    last(&plain(ty.trim_start_matches("const ").trim_end_matches(['&', '*', ' ']))).to_string()
}

impl<'a> Cpp<'a, '_> {
    fn full(&self, name: &str) -> String {
        let s = self.scope.join("::");
        if s.is_empty() { name.to_string() } else { format!("{s}::{name}") }
    }
    fn name(&mut self, text: &str) -> E {
        let n = self.l.flow.name();
        self.d.open.push((n, text.to_string(), self.scope.join("::"), self.l.file));
        self.l.flow.node(Node::Name(n))
    }
    fn exprs(&mut self, n: T) -> Vec<E> {
        named(n).into_iter().filter(|c| c.kind() != "comment").map(|c| self.expr(c)).collect()
    }
    fn string(&mut self, n: T) -> E {
        let mut parts = vec![];
        let list = if n.kind() == "concatenated_string" { named(n) } else { vec![n] };
        for c in list {
            match c.kind() {
                "string_literal" => {
                    let raw = self.l.t(c);
                    let from = raw.find('"').map_or(0, |i| i + 1);
                    let text = unescape(&raw[from..raw.len().saturating_sub(1).max(from)]);
                    parts.push(self.l.key(&text, c));
                }
                "raw_string_literal" => {
                    let raw = child(c, "raw_string_content").map(|x| self.l.t(x)).unwrap_or("");
                    let s = self.l.site(c);
                    parts.push(self.l.flow.lines(raw, s));
                }
                "comment" => {}
                _ => {
                    // A macro between two literals.
                    let t = self.l.t(c);
                    parts.push(self.name(t));
                }
            }
        }
        if parts.len() == 1 { parts[0] } else { self.l.flow.concat(parts) }
    }
    /// An initialiser list read as the type it initialises.
    fn list(&mut self, n: T, ty: Option<&str>) -> E {
        let mut kids: Vec<T> = named(n).into_iter().filter(|c| c.kind() != "comment").collect();
        let holds = ty.and_then(element).map(str::to_string);
        // The one member of a `std::array` is a plain array: braces inside its braces are that member's.
        let array = ty.is_some_and(|t| last(t.split('<').next().unwrap_or(t).trim()) == "array");
        if array && kids.len() == 1 && kids[0].kind() == "initializer_list" {
            kids = named(kids[0]).into_iter().filter(|c| c.kind() != "comment").collect();
        }
        let name = ty.filter(|_| holds.is_none()).map(bare);
        let order = name.as_ref().and_then(|t| self.d.layouts.get(t)).cloned().flatten();
        let mut items = vec![];
        for (i, k) in kids.into_iter().enumerate() {
            if k.kind() == "initializer_pair" {
                let (Some(d), Some(v)) =
                    (k.child_by_field_name("designator"), k.child_by_field_name("value"))
                else {
                    continue;
                };
                let v = self.expr(v);
                let t = self.l.t(d).trim_start_matches('.');
                items.push(Item::Named(self.l.flow.syms.id(t), self.l.site(d), v));
                continue;
            }
            let v =
                if k.kind() == "initializer_list" { self.list(k, holds.as_deref()) } else { self.expr(k) };
            match order.as_ref().and_then(|o| o.get(i)) {
                Some(m) => items.push(Item::Named(self.l.flow.syms.id(m), self.l.site(k), v)),
                None => items.push(Item::Pos(v)),
            }
        }
        self.made(items, self.l.site(n), name)
    }
    /// A structure is followed only when it can hold something: a text, a function, a table, or a value from elsewhere.
    fn made(&mut self, items: Vec<Item>, site: Site, ty: Option<String>) -> E {
        let table = ty.as_ref().is_some_and(|t| self.w.tables.contains(t));
        let nodes = &self.l.flow.nodes;
        let holds = items.iter().any(|i| match i {
            Item::Pos(e) | Item::Named(_, _, e) | Item::Keyed(_, e) => {
                !matches!(nodes[*e as usize], Node::Other | Node::Unknown)
            }
        });
        if !table && !holds {
            return self.l.unknown();
        }
        let ty = ty.map(|t| self.l.flow.syms.id(&t));
        self.l.flow.node(Node::New { items, site, ty })
    }
    fn passes(&self, name: &str) -> bool {
        let l = last(name);
        PASS.contains(&l) || self.w.transparent.iter().any(|t| t == l)
    }
    fn first_of(&mut self, mut args: Vec<E>) -> E {
        if args.is_empty() {
            return self.l.other();
        }
        let first = args.remove(0);
        for a in args {
            self.l.stmt(Stmt::Do(a));
        }
        first
    }
    fn fresh(&mut self, site: Site) -> E {
        let ty = Some(self.l.flow.syms.id("lua_table"));
        self.l.flow.node(Node::New { items: vec![], site, ty })
    }
    /// A value kept in a variable of its own, so that all who use it mean the same one.
    fn keep(&mut self, e: E) -> E {
        let slot = self.l.declare("");
        self.l.stmt(Stmt::Set(0, slot, e));
        self.l.flow.node(Node::Var(0, slot))
    }
    /// One call of Lua's C interface. A place on the stack that is held in a variable is taken for the value that lies there.
    fn classic(&mut self, name: &str, args: Vec<E>, texts: &[String], n: T) -> E {
        let site = self.l.site(n);
        let number = |i: usize| texts.get(i).and_then(|t| t.parse::<i64>().ok());
        let other = self.l.other();
        let at = |s: &Self, i: usize| -> E {
            match number(i) {
                Some(k) if k < 0 => {
                    s.stack.len().checked_sub(k.unsigned_abs() as usize).map_or(other, |j| s.stack[j])
                }
                Some(k) => s.stack.get(k as usize - (k > 0) as usize).copied().unwrap_or(other),
                None => args.get(i).copied().unwrap_or(other),
            }
        };
        let functions = |s: &mut Self, table: E, list: E| {
            // Every {name, function} of the list goes into the table.
            let table = s.keep(table);
            let Node::Var(_, slot) = s.l.flow.nodes[table as usize] else { return };
            s.l.scopes.push(Scope::new());
            s.l.declare("");
            let v = s.l.declare("");
            let base = s.l.flow.node(Node::Var(1, slot));
            let v = s.l.flow.node(Node::Var(0, v));
            let key = s.l.field(v, "name", n);
            let val = s.l.field(v, "func", n);
            s.l.stmt(Stmt::Put { base, key, val, site });
            let k = s.l.scopes.pop().unwrap();
            let f = Fun {
                lang: Lang::Cpp,
                site,
                params: 2,
                slots: k.slots,
                vararg: None,
                defaults: vec![],
                body: k.body,
                is_loop: true,
                holds: true,
            };
            s.l.flow.funs.push(f);
            let body = s.l.flow.funs.len() as u32 - 1;
            s.l.stmt(Stmt::Each { over: list, body, items: false });
        };
        match name {
            "lua_newtable" | "lua_createtable" | "luaL_newmetatable" | "luaL_newlib" | "luaL_newlibtable" => {
                let t = self.fresh(site);
                let t = self.keep(t);
                self.stack.push(t);
                if name == "luaL_newlib"
                    && let Some(l) = args.get(1)
                {
                    functions(self, t, *l);
                }
            }
            "luaL_setfuncs" => {
                let t = self.stack.last().copied().unwrap_or(other);
                if let Some(l) = args.get(1) {
                    functions(self, t, *l);
                }
            }
            "lua_pushcfunction" => self.stack.push(args.get(1).copied().unwrap_or(other)),
            "lua_pushcclosure" => {
                let k = number(2).unwrap_or(0).max(0) as usize;
                self.stack.truncate(self.stack.len().saturating_sub(k));
                self.stack.push(args.get(1).copied().unwrap_or(other));
            }
            "lua_pushvalue" => self.stack.push(at(self, 1)),
            "lua_getfield" => {
                let base = at(self, 1);
                let key = args.get(2).copied().unwrap_or(other);
                let e = self.l.flow.node(Node::Get(base, key, site));
                self.stack.push(e);
            }
            "lua_setfield" => {
                let base = at(self, 1);
                let val = self.stack.pop().unwrap_or(other);
                let key = args.get(2).copied().unwrap_or(other);
                self.l.stmt(Stmt::Put { base, key, val, site });
                if texts.get(1).is_some_and(|t| self.w.globals.contains(t)) {
                    self.global_field(key, val, site);
                }
            }
            "lua_setglobal" => {
                let val = self.stack.pop().unwrap_or(other);
                self.global_field(args.get(1).copied().unwrap_or(other), val, site);
            }
            "lua_rawset" | "lua_settable" => {
                let base = at(self, 1);
                let val = self.stack.pop().unwrap_or(other);
                let key = self.stack.pop().unwrap_or(other);
                self.l.stmt(Stmt::Put { base, key, val, site });
            }
            "lua_rawseti" | "lua_seti" => {
                let base = at(self, 1);
                let val = self.stack.pop().unwrap_or(other);
                let key = self.l.unknown();
                self.l.stmt(Stmt::Put { base, key, val, site });
            }
            "lua_pop" => {
                let k = number(1).unwrap_or(0).max(0) as usize;
                self.stack.truncate(self.stack.len().saturating_sub(k));
            }
            "lua_setmetatable" => {
                self.stack.pop();
            }
            // The place at the top is what lies there.
            "lua_gettop" => return self.stack.last().copied().unwrap_or(other),
            "lua_absindex" => return at(self, 1),
            _ if name.starts_with("lua_push")
                || name.starts_with("lua_get")
                || name.starts_with("lua_newuserdata")
                || name.starts_with("lua_rawget") =>
            {
                let e = if name.contains("string") || name.contains("literal") {
                    args.get(1).copied().unwrap_or(other)
                } else {
                    other
                };
                self.stack.push(e);
            }
            _ => {
                for a in args {
                    self.l.stmt(Stmt::Do(a));
                }
                return self.l.unknown();
            }
        }
        other
    }
    /// One global of the scripts.
    fn global_field(&mut self, key: E, val: E, site: Site) {
        let ty = Some(self.l.flow.syms.id("lua_table"));
        let t = self.l.flow.node(Node::New { items: vec![Item::Keyed(key, val)], site, ty });
        let e = self.install(vec![t], site);
        self.starts = true;
        self.l.stmt(Stmt::Do(e));
    }
    fn install(&mut self, args: Vec<E>, site: Site) -> E {
        let b = self.l.flow.name();
        let c = self.l.flow.cell_with(&[V::Builtin(Builtin::Install)]);
        self.l.flow.names[b as usize].push(c);
        let f = self.l.flow.node(Node::Name(b));
        self.l.flow.node(Node::Call { f, me: None, args, site })
    }
    fn method(&mut self, n: T, f: T, args: Vec<E>) -> E {
        let object = self.expr(f.child_by_field_name("argument").unwrap());
        let field = f.child_by_field_name("field").unwrap();
        let name = plain(self.l.t(field).trim_start_matches("template "));
        let has = |l: &Vec<String>| l.contains(&name);
        let site = self.l.site(n);
        if has(&self.w.set) && args.len() == 2 {
            self.l.stmt(Stmt::Put { base: object, key: args[0], val: args[1], site });
            if self.w.globals.iter().any(|g| g == self.l.t(f.child_by_field_name("argument").unwrap())) {
                self.starts = true;
                return self.install(vec![object], site);
            }
            return self.l.other();
        }
        if has(&self.w.install) {
            self.starts = true;
            return self.install(args, site);
        }
        if has(&self.w.new_object) {
            return self.first_of(args);
        }
        if has(&self.w.member) && !args.is_empty() {
            return self.l.flow.node(Node::Get(object, args[0], site));
        }
        if args.is_empty()
            && ["value", "get", "data", "c_str", "str", "string", "native", "view"].contains(&name.as_str())
            || self.passes(&name)
        {
            for a in args {
                self.l.stmt(Stmt::Do(a));
            }
            return object;
        }
        let f = self.l.field(object, &name, field);
        // The object isn't among the parameters, as they are declared.
        self.l.flow.node(Node::Call { f, me: None, args, site })
    }
    fn expr(&mut self, n: T) -> E {
        match n.kind() {
            "string_literal" | "raw_string_literal" | "concatenated_string" => self.string(n),
            "identifier" | "field_identifier" => {
                let t = self.l.t(n);
                match self.l.find(t) {
                    Some((up, slot)) => self.l.flow.node(Node::Var(up, slot)),
                    None => self.name(t),
                }
            }
            "qualified_identifier" | "template_function" => {
                let t = plain(self.l.t(n));
                self.name(&t)
            }
            "number_literal"
            | "true"
            | "false"
            | "null"
            | "nullptr"
            | "char_literal"
            | "user_defined_literal" => self.l.other(),
            "this" => self.l.unknown(),
            "parenthesized_expression" | "co_await_expression" | "parameter_pack_expansion" => {
                let mut l = self.exprs(n);
                l.pop().unwrap_or_else(|| self.l.other())
            }
            "pointer_expression" => self.expr(n.child_by_field_name("argument").unwrap()),
            "cast_expression" => match n.child_by_field_name("value") {
                Some(v) => self.expr(v),
                None => self.l.unknown(),
            },
            "unary_expression" => {
                let e = n.child_by_field_name("argument").map(|a| self.expr(a));
                match e {
                    Some(e) if self.l.t(n).starts_with('+') => e,
                    Some(e) => self.l.seq(vec![e]),
                    None => self.l.other(),
                }
            }
            "field_expression" => {
                let base = self.expr(n.child_by_field_name("argument").unwrap());
                let f = n.child_by_field_name("field").unwrap();
                let name = self.l.t(f);
                let g = self.l.field(base, name, f);
                if ["first", "second", "value"].contains(&name) || self.w.through.iter().any(|t| t == name) {
                    return self.l.flow.node(Node::Any(vec![g, base]));
                }
                g
            }
            "subscript_expression" => {
                let base = self.expr(n.child_by_field_name("argument").unwrap());
                let i = n.child_by_field_name("indices").and_then(|i| named(i).into_iter().next());
                let k = match i {
                    Some(i) if i.kind() == "number_literal" && self.l.t(i).parse::<u32>().is_ok() => {
                        let k = format!("#{}", self.l.t(i).parse::<u32>().unwrap() + 1);
                        self.l.key(&k, i)
                    }
                    Some(i) => self.expr(i),
                    None => self.l.unknown(),
                };
                let s = self.l.site(n);
                self.l.flow.node(Node::Get(base, k, s))
            }
            "conditional_expression" => {
                if let Some(c) = n.child_by_field_name("condition") {
                    let c = self.expr(c);
                    self.l.stmt(Stmt::Do(c));
                }
                let l = ["consequence", "alternative"]
                    .iter()
                    .filter_map(|f| n.child_by_field_name(f))
                    .map(|c| self.expr(c))
                    .collect();
                self.l.flow.node(Node::Any(l))
            }
            "binary_expression" => {
                let l = self.expr(n.child_by_field_name("left").unwrap());
                let r = self.expr(n.child_by_field_name("right").unwrap());
                if n.child_by_field_name("operator").is_some_and(|o| self.l.t(o) == "+") {
                    return self.l.flow.concat(vec![l, r]);
                }
                self.l.seq(vec![l, r])
            }
            "assignment_expression" => {
                let v = n.child_by_field_name("right").unwrap();
                let v = if v.kind() == "initializer_list" { self.list(v, None) } else { self.expr(v) };
                let t = n.child_by_field_name("left").unwrap();
                let site = self.l.site(n);
                match t.kind() {
                    "identifier" => {
                        if let Some((up, slot)) = self.l.find(self.l.t(t)) {
                            // `text += more` is no text we can name.
                            let plus = n.child_by_field_name("operator").is_some_and(|o| self.l.t(o) != "=");
                            let v = if plus { self.l.unknown() } else { v };
                            self.l.stmt(Stmt::Set(up, slot, v));
                        }
                    }
                    "field_expression" => {
                        let base = self.expr(t.child_by_field_name("argument").unwrap());
                        let f = t.child_by_field_name("field").unwrap();
                        let name = self.l.t(f);
                        let key = self.l.key(name, f);
                        self.l.stmt(Stmt::Put { base, key, val: v, site });
                    }
                    "subscript_expression" => {
                        let base = self.expr(t.child_by_field_name("argument").unwrap());
                        let key = self.l.unknown();
                        self.l.stmt(Stmt::Put { base, key, val: v, site });
                    }
                    _ => self.l.stmt(Stmt::Do(v)),
                }
                self.l.other()
            }
            "initializer_list" => self.list(n, None),
            "compound_literal_expression" => {
                let ty = n.child_by_field_name("type").map(|t| self.l.t(t).to_string()).unwrap_or_default();
                let v = n.child_by_field_name("value").unwrap();
                if self.passes(&plain(&ty)) {
                    let l = named(v)
                        .into_iter()
                        .filter(|c| c.kind() != "comment")
                        .map(|c| self.expr(c))
                        .collect();
                    return self.first_of(l);
                }
                self.list(v, Some(&ty))
            }
            "new_expression" => {
                let l = n.child_by_field_name("arguments").map(|a| self.exprs(a)).unwrap_or_default();
                self.l.seq(l)
            }
            "lambda_expression" => {
                let name = format!("lambda@{}", n.start_position().row + 1);
                let p = n.child_by_field_name("declarator").and_then(|d| d.child_by_field_name("parameters"));
                // What is caught with a new name is a variable of the function around it.
                if let Some(c) = n.child_by_field_name("captures") {
                    for i in named(c) {
                        if i.kind() == "lambda_capture_initializer"
                            && let (Some(l), Some(r)) =
                                (i.child_by_field_name("left"), i.child_by_field_name("right"))
                        {
                            let v = self.expr(r);
                            let name = self.l.t(l);
                            if self.l.find(name).is_none() {
                                let slot = self.l.declare(name);
                                self.l.stmt(Stmt::Set(0, slot, v));
                            }
                        }
                    }
                }
                let f = self.function(n, name, p, n.child_by_field_name("body"));
                self.l.flow.node(Node::Fun(f))
            }
            "call_expression" => {
                let f = n.child_by_field_name("function").unwrap();
                let a = n.child_by_field_name("arguments").unwrap();
                let args = self.exprs(a);
                match f.kind() {
                    "field_expression" => self.method(n, f, args),
                    "identifier" | "qualified_identifier" | "template_function" | "primitive_type" => {
                        let t = plain(self.l.t(f));
                        if (t.starts_with("lua_") || t.starts_with("luaL_")) && !args.is_empty() {
                            let texts: Vec<String> = named(a)
                                .into_iter()
                                .filter(|c| c.kind() != "comment")
                                .map(|c| self.l.t(c).to_string())
                                .collect();
                            return self.classic(&t, args, &texts, n);
                        }
                        if self.passes(&t) {
                            return self.first_of(args);
                        }
                        let e = self.expr(f);
                        let site = self.l.site(n);
                        self.l.flow.node(Node::Call { f: e, me: None, args, site })
                    }
                    _ => {
                        let e = self.expr(f);
                        let site = self.l.site(n);
                        self.l.flow.node(Node::Call { f: e, me: None, args, site })
                    }
                }
            }
            _ => {
                let l = self.exprs(n);
                self.l.seq(l)
            }
        }
    }
    fn declared(&self, mut d: T<'a>) -> Option<T<'a>> {
        loop {
            match d.kind() {
                "identifier"
                | "field_identifier"
                | "qualified_identifier"
                | "structured_binding_declarator" => return Some(d),
                _ => {
                    d = d.child_by_field_name("declarator").or_else(|| {
                        named(d)
                            .into_iter()
                            .find(|c| c.kind().contains("declarator") || c.kind() == "identifier")
                    })?
                }
            }
        }
    }
    fn function(&mut self, n: T, _name: String, params: Option<T>, body: Option<T>) -> FnId {
        let from = self.l.flow.nodes.len();
        let around = std::mem::take(&mut self.stack);
        self.l.scopes.push(Scope::new());
        let mut count = 0;
        let mut defaults = vec![];
        if let Some(p) = params {
            for c in named(p) {
                if !matches!(c.kind(), "parameter_declaration" | "optional_parameter_declaration") {
                    continue;
                }
                let name = c
                    .child_by_field_name("declarator")
                    .and_then(|d| self.declared(unsafe { std::mem::transmute::<T, T>(d) }))
                    .map(|d| self.l.t(d))
                    .unwrap_or("");
                self.l.declare(name);
                count += 1;
                let ty = c.child_by_field_name("type").map(|t| self.l.t(t).to_string());
                let v = c.child_by_field_name("default_value").map(|v| {
                    if v.kind() == "initializer_list" { self.list(v, ty.as_deref()) } else { self.expr(v) }
                });
                defaults.push(v);
            }
        }
        if let Some(b) = body {
            self.block(b);
        }
        self.stack = around;
        let s = self.l.scopes.pop().unwrap();
        let site = self.l.site(n);
        let f = Fun {
            lang: Lang::Cpp,
            site,
            params: count,
            slots: s.slots,
            vararg: None,
            defaults,
            body: s.body,
            is_loop: false,
            holds: self.l.flow.holds(from),
        };
        self.l.flow.funs.push(f);
        self.l.flow.funs.len() as u32 - 1
    }
    fn block(&mut self, n: T) {
        self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
        for c in named(n) {
            self.statement(c);
        }
        self.l.scopes.last_mut().unwrap().blocks.pop();
    }
    /// The value a declarator starts with, read as the declared type.
    fn initial(&mut self, ty: &str, d: T) -> Option<E> {
        let array = d.child_by_field_name("declarator").is_some_and(|x| x.kind() == "array_declarator")
            || d.kind() == "array_declarator";
        let ty = if array { format!("span<{ty}>") } else { ty.to_string() };
        let v = if d.kind() == "init_declarator" { d.child_by_field_name("value") } else { None };
        match v {
            Some(v) if v.kind() == "initializer_list" => {
                if self.passes(&plain(&ty)) && !array && named(v).len() == 1 {
                    let l = self.exprs(v);
                    return Some(self.first_of(l));
                }
                Some(self.list(v, Some(&ty)))
            }
            Some(v) if v.kind() == "argument_list" => {
                let l = self.exprs(v);
                if self.passes(&plain(&ty)) {
                    return Some(self.first_of(l));
                }
                let site = self.l.site(v);
                let items = l.into_iter().map(Item::Pos).collect();
                Some(self.made(items, site, Some(bare(&ty))))
            }
            Some(v) => Some(self.expr(v)),
            None if matches!(d.kind(), "identifier" | "array_declarator") => {
                let site = self.l.site(d);
                Some(self.made(vec![], site, Some(bare(&ty))))
            }
            None => None,
        }
    }
    fn declaration(&mut self, n: T) {
        let ty = n.child_by_field_name("type").map(|t| self.l.t(t).to_string()).unwrap_or_default();
        for d in fields(n, "declarator") {
            let e = self.initial(&ty, d);
            let Some(name) = self.declared(unsafe { std::mem::transmute::<T, T>(d) }) else { continue };
            if d.kind() == "function_declarator" {
                continue;
            }
            if name.kind() == "structured_binding_declarator" {
                for c in named(name) {
                    let t = self.l.t(c);
                    let slot = self.l.declare(t);
                    if let Some(e) = e {
                        let any = self.l.flow.node(Node::Any(vec![e]));
                        self.l.stmt(Stmt::Set(0, slot, any));
                    }
                }
                continue;
            }
            let t = self.l.t(name);
            let slot = self.l.declare(t);
            if let Some(e) = e {
                self.l.stmt(Stmt::Set(0, slot, e));
            }
        }
    }
    fn statement(&mut self, n: T) {
        match n.kind() {
            "comment"
            | "type_definition"
            | "using_declaration"
            | "alias_declaration"
            | "static_assert_declaration"
            | "break_statement"
            | "continue_statement"
            | "goto_statement" => {}
            "namespace_alias_definition" => self.alias(n),
            "declaration" => self.declaration(n),
            "expression_statement" => {
                for c in named(n) {
                    let e = self.expr(c);
                    self.l.stmt(Stmt::Do(e));
                }
            }
            "return_statement" | "co_return_statement" => {
                let v = named(n).into_iter().find(|c| c.kind() != "comment");
                if let Some(v) = v {
                    let e = if v.kind() == "initializer_list" { self.list(v, None) } else { self.expr(v) };
                    self.l.stmt(Stmt::Ret(vec![e]));
                }
            }
            "for_range_loop" => {
                self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
                if let Some(i) = n.child_by_field_name("initializer") {
                    self.statement(i);
                }
                let over = n
                    .child_by_field_name("right")
                    .map(|r| if r.kind() == "initializer_list" { self.list(r, None) } else { self.expr(r) });
                // Seen from the body, what lies on the stack is one scope further out.
                let around = std::mem::take(&mut self.stack);
                for e in &around {
                    let e = self.keep(*e);
                    let Node::Var(up, slot) = self.l.flow.nodes[e as usize] else { continue };
                    let e = self.l.flow.node(Node::Var(up + 1, slot));
                    self.stack.push(e);
                }
                self.l.scopes.push(Scope::new());
                self.l.declare("");
                let name = n
                    .child_by_field_name("declarator")
                    .and_then(|d| self.declared(unsafe { std::mem::transmute::<T, T>(d) }));
                match name {
                    Some(d) if d.kind() != "structured_binding_declarator" => {
                        let t = self.l.t(d);
                        self.l.declare(t);
                    }
                    _ => {
                        let whole = self.l.declare("");
                        if let Some(d) = name {
                            for (i, c) in named(d).into_iter().enumerate() {
                                let t = self.l.t(c);
                                let slot = self.l.declare(t);
                                let v = self.l.flow.node(Node::Var(0, whole));
                                let k = self.l.key(&format!("#{}", i + 1), c);
                                let site = self.l.site(c);
                                let e = self.l.flow.node(Node::Get(v, k, site));
                                self.l.stmt(Stmt::Set(0, slot, e));
                            }
                        }
                    }
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.statement(b);
                }
                self.stack = around;
                let s = self.l.scopes.pop().unwrap();
                let site = self.l.site(n);
                let f = Fun {
                    lang: Lang::Cpp,
                    site,
                    params: 2,
                    slots: s.slots,
                    vararg: None,
                    defaults: vec![],
                    body: s.body,
                    is_loop: true,
                    holds: true,
                };
                self.l.flow.funs.push(f);
                let body = self.l.flow.funs.len() as u32 - 1;
                let over = over.unwrap_or_else(|| self.l.unknown());
                self.l.stmt(Stmt::Each { over, body, items: false });
                self.l.scopes.last_mut().unwrap().blocks.pop();
            }
            "compound_statement" => self.block(n),
            k if k.ends_with("_expression")
                || k.ends_with("_literal")
                || matches!(k, "identifier" | "call_expression" | "condition_clause")
                    && k != "condition_clause" =>
            {
                let e = self.expr(n);
                self.l.stmt(Stmt::Do(e));
            }
            _ => {
                for c in named(n) {
                    self.statement(c);
                }
            }
        }
    }
    fn alias(&mut self, n: T) {
        let l = named(n);
        if let [name, to] = l[..] {
            self.d.aliases.insert((self.l.file, self.l.t(name).to_string()), plain(self.l.t(to)));
        }
    }
    /// Everything declared outside a function's body.
    fn top(&mut self, n: T, own: bool) {
        for c in named(n) {
            match c.kind() {
                "namespace_definition" => {
                    let name = c.child_by_field_name("name").map(|x| self.l.t(x).to_string());
                    let depth = self.scope.len();
                    let own = own || name.is_none();
                    self.scope.extend(name.iter().flat_map(|n| n.split("::")).map(|s| s.trim().to_string()));
                    if let Some(b) = c.child_by_field_name("body") {
                        self.top(b, own);
                    }
                    self.scope.truncate(depth);
                }
                "class_specifier" | "struct_specifier" | "union_specifier" => self.class(c, own),
                "namespace_alias_definition" => self.alias(c),
                "function_definition" => self.defined(c, own),
                "declaration" | "field_declaration" => {
                    if let Some(t) = c.child_by_field_name("type").filter(|t| {
                        matches!(t.kind(), "class_specifier" | "struct_specifier" | "union_specifier")
                    }) {
                        self.class(t, own);
                    }
                    self.global(c, own);
                }
                "enum_specifier" | "comment" | "type_definition" | "alias_declaration"
                | "using_declaration" => {}
                _ => self.top(c, own),
            }
        }
    }
    fn class(&mut self, c: T, own: bool) {
        let name = c.child_by_field_name("name").map(|x| plain(self.l.t(x)));
        if let Some(b) = c.child_by_field_name("body") {
            let depth = self.scope.len();
            self.scope.extend(name.iter().flat_map(|n| n.split("::")).map(str::to_string));
            self.top(b, own);
            self.scope.truncate(depth);
        }
    }
    fn is_static(&self, n: T) -> bool {
        all(n).iter().any(|c| c.kind() == "storage_class_specifier" && self.l.t(*c) == "static")
    }
    fn global(&mut self, n: T, own: bool) {
        let ty = n.child_by_field_name("type").map(|t| self.l.t(t).to_string()).unwrap_or_default();
        let member = n.kind() == "field_declaration";
        if member && !self.is_static(n) {
            return;
        }
        let mut l = fields(n, "declarator");
        if member
            && let Some(v) = n.child_by_field_name("default_value")
            && l.len() == 1
        {
            let d = l.remove(0);
            let array = d.kind() == "array_declarator";
            let ty = if array { format!("span<{ty}>") } else { ty.clone() };
            let e = if v.kind() == "initializer_list" { self.list(v, Some(&ty)) } else { self.expr(v) };
            self.declare_global(d, e, own);
        }
        for d in l {
            if self.declared(unsafe { std::mem::transmute::<T, T>(d) }).is_none()
                || d.kind() != "init_declarator"
            {
                continue;
            }
            // What a member of a class is given is read as the class sees it.
            let depth = self.scope.len();
            if let Some(name) = self.declared(unsafe { std::mem::transmute::<T, T>(d) }) {
                let name = plain(self.l.t(name));
                if let Some(i) = name.rfind("::") {
                    self.scope.extend(name[..i].split("::").map(str::to_string));
                }
            }
            let e = self.initial(&ty, d);
            self.scope.truncate(depth);
            if let Some(e) = e {
                self.declare_global(d, e, own || !member && self.is_static(n));
            }
        }
    }
    fn declare_global(&mut self, d: T, e: E, own: bool) {
        let Some(x) = self.declared(unsafe { std::mem::transmute::<T, T>(d) }) else { return };
        let full = self.full(&plain(self.l.t(x)));
        let cell = self.l.flow.cell();
        self.d.add(&full, own.then_some(self.l.file), cell);
        let n = self.l.flow.name();
        self.l.flow.names[n as usize].push(cell);
        self.l.stmt(Stmt::SetName(n, e));
    }
    fn defined(&mut self, n: T, own: bool) {
        let mut d = n.child_by_field_name("declarator");
        while let Some(x) = d {
            if x.kind() == "function_declarator" {
                break;
            }
            d = x
                .child_by_field_name("declarator")
                .or_else(|| named(x).into_iter().find(|c| c.kind().ends_with("declarator")));
        }
        let Some(d) = d else { return };
        let Some(name) = d.child_by_field_name("declarator") else { return };
        let text = plain(self.l.t(name));
        let full = self.full(&text);
        let own = own || self.is_static(n) && !self.in_class(n);
        // Inside the body the scope is the class the function belongs to.
        let depth = self.scope.len();
        if let Some(i) = text.rfind("::") {
            self.scope.extend(text[..i].split("::").map(str::to_string));
        }
        let f = self.function(
            n,
            full.clone(),
            d.child_by_field_name("parameters"),
            n.child_by_field_name("body"),
        );
        self.scope.truncate(depth);
        if std::mem::take(&mut self.starts) {
            self.l.flow.starts.insert(f);
        }
        // The function's own place is its name's line, not that of the text before it.
        self.l.flow.funs[f as usize].site = self.l.site(name);
        let c = self.l.flow.closure(f, Flow::none());
        let cell = self.l.flow.cell_with(&[V::Fn(c)]);
        self.d.add(&full, own.then_some(self.l.file), cell);
    }
    fn in_class(&self, n: T) -> bool {
        n.parent().is_some_and(|p| p.kind() == "field_declaration_list")
    }
}

pub fn lower(flow: &mut Flow, d: &mut Decls, w: &Words, file: u32, _path: &str, text: &str, root: T) -> FnId {
    let l = Low { flow, file, text, scopes: vec![Scope::new()] };
    let mut c = Cpp { l, d, w, scope: vec![], starts: false, stack: vec![] };
    c.top(root, false);
    let s = c.l.scopes.pop().unwrap();
    c.l.flow.funs.push(Fun {
        lang: Lang::Cpp,
        site: Site { file, line: 1 },
        params: 0,
        slots: s.slots,
        vararg: None,
        defaults: vec![],
        body: s.body,
        is_loop: false,
        holds: true,
    });
    c.l.flow.funs.len() as u32 - 1
}
