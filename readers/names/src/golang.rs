//! Go to `flow`. A name belongs to its package's folder; an import leads to a folder of the tree through its go.mod.
use crate::flow::*;
use crate::lower::*;
use tree_sitter::Node as T;

/// Everything declared in Go, by `<folder>::<name>`, and the modules of the tree.
#[derive(Default)]
pub struct Decls {
    cells: HashMap<String, u32>,
    /// (module path, folder)
    pub modules: Vec<(String, String)>,
    /// Library functions that are followed, by `<import path>.<name>`.
    known: HashMap<&'static str, u32>,
    open: Vec<(u32, String)>,
}

struct Go<'a, 'b> {
    l: Low<'a>,
    d: &'b mut Decls,
    folder: String,
    imports: HashMap<String, String>,
}

impl Decls {
    pub fn new(flow: &mut Flow, files: &std::collections::BTreeMap<String, String>) -> Self {
        let mut d = Decls::default();
        for (p, t) in files.iter().filter(|f| f.0 == "go.mod" || f.0.ends_with("/go.mod")) {
            if let Some(m) = t.lines().find_map(|l| l.strip_prefix("module ")) {
                d.modules.push((
                    m.trim().to_string(),
                    p.trim_end_matches("go.mod").trim_end_matches('/').to_string(),
                ));
            }
        }
        d.modules.sort_by_key(|m| std::cmp::Reverse(m.0.len()));
        for (n, b) in [
            ("fmt.Sprintf", Builtin::Format),
            ("path/filepath.Join", Builtin::Join),
            ("path.Join", Builtin::Join),
            ("path/filepath.ToSlash", Builtin::Same),
            ("path/filepath.FromSlash", Builtin::Same),
            ("path/filepath.Clean", Builtin::Same),
            ("strings.TrimSpace", Builtin::Same),
        ] {
            let c = flow.cell_with(&[V::Builtin(b)]);
            d.known.insert(n, c);
        }
        d
    }
    fn folder(&self, import: &str) -> Option<String> {
        self.modules.iter().find_map(|(m, f)| {
            let rest = import.strip_prefix(m.as_str())?;
            if !rest.is_empty() && !rest.starts_with('/') {
                return None;
            }
            Some(format!("{f}{rest}").trim_start_matches('/').to_string())
        })
    }
    /// The function `<folder>::<name>` or `<folder>::<Type>.<name>`.
    pub fn function(&self, flow: &Flow, name: &str) -> Option<FnId> {
        flow.value(*self.cells.get(name)?)
            .iter()
            .find_map(|v| if let V::Fn(c) = v { Some(flow.closures[*c as usize].0) } else { None })
    }
    pub fn resolve(&mut self, flow: &mut Flow) {
        let nowhere = flow.cell_with(&[V::Unk]);
        for (n, key) in std::mem::take(&mut self.open) {
            let c = self.cells.get(&key).or_else(|| self.known.get(key.as_str())).copied().unwrap_or(nowhere);
            flow.names[n as usize].push(c);
        }
    }
}

impl<'a> Go<'a, '_> {
    fn name(&mut self, key: String) -> E {
        let n = self.l.flow.name();
        self.d.open.push((n, key));
        self.l.flow.node(Node::Name(n))
    }
    fn outside(&self, import: &str, name: &str) -> String {
        match self.d.folder(import) {
            Some(f) => format!("{f}::{name}"),
            None => format!("{import}.{name}"),
        }
    }
    fn exprs(&mut self, n: T<'a>) -> Vec<E> {
        named(n).into_iter().filter(|c| c.kind() != "comment").map(|c| self.expr(c)).collect()
    }
    fn type_name(&self, n: T<'a>) -> Option<String> {
        match n.kind() {
            "type_identifier" => Some(format!("{}::{}", self.folder, self.l.t(n))),
            "qualified_type" => {
                let (p, t) = (n.child_by_field_name("package")?, n.child_by_field_name("name")?);
                self.imports.get(self.l.t(p)).map(|i| self.outside(i, self.l.t(t)))
            }
            "pointer_type" | "parenthesized_type" => self.type_name(named(n).into_iter().next()?),
            "generic_type" => self.type_name(n.child_by_field_name("type")?),
            _ => None,
        }
    }
    fn literal(&mut self, body: T<'a>, ty: Option<String>, site: Site) -> E {
        let mut items = vec![];
        for e in named(body) {
            match e.kind() {
                "keyed_element" => {
                    let (Some(k), Some(v)) = (e.child_by_field_name("key"), e.child_by_field_name("value"))
                    else {
                        continue;
                    };
                    let v = self.element(v);
                    let k = named(k).into_iter().next().unwrap_or(k);
                    if k.kind() == "identifier" && ty.is_some() {
                        let t = self.l.t(k);
                        items.push(Item::Named(self.l.flow.syms.id(t), self.l.site(k), v));
                    } else {
                        items.push(Item::Keyed(self.expr(k), v));
                    }
                }
                "literal_element" | "literal_value" => {
                    let v = self.element(e);
                    items.push(Item::Pos(v));
                }
                "comment" => {}
                _ => {
                    let v = self.expr(e);
                    items.push(Item::Pos(v));
                }
            }
        }
        let ty = ty.map(|t| self.l.flow.syms.id(&t));
        self.l.flow.node(Node::New { items, site, ty })
    }
    fn element(&mut self, n: T<'a>) -> E {
        let site = self.l.site(n);
        match n.kind() {
            "literal_value" => self.literal(n, None, site),
            "literal_element" => match named(n).into_iter().find(|c| c.kind() != "comment") {
                Some(c) => self.element(c),
                None => self.l.other(),
            },
            _ => self.expr(n),
        }
    }
    fn expr(&mut self, n: T<'a>) -> E {
        match n.kind() {
            "interpreted_string_literal" => {
                let t = self.l.t(n);
                let t = unescape(&t[1..t.len().max(2) - 1]);
                self.l.key(&t, n)
            }
            "raw_string_literal" => {
                let t = self.l.t(n);
                let s = self.l.site(n);
                self.l.flow.lines(&t[1..t.len().max(2) - 1], s)
            }
            "identifier" => {
                let t = self.l.t(n);
                match self.l.find(t) {
                    Some((up, slot)) => self.l.flow.node(Node::Var(up, slot)),
                    None => self.name(format!("{}::{t}", self.folder)),
                }
            }
            "int_literal" | "float_literal" | "rune_literal" | "imaginary_literal" | "true" | "false"
            | "nil" | "iota" => self.l.other(),
            "parenthesized_expression" => {
                let mut l = self.exprs(n);
                l.pop().unwrap_or_else(|| self.l.other())
            }
            "unary_expression" => {
                let e = self.expr(n.child_by_field_name("operand").unwrap());
                if self.l.t(n).starts_with(['&', '*']) { e } else { self.l.seq(vec![e]) }
            }
            "selector_expression" => {
                let (o, f) =
                    (n.child_by_field_name("operand").unwrap(), n.child_by_field_name("field").unwrap());
                let name = self.l.t(f);
                if o.kind() == "identifier"
                    && self.l.find(self.l.t(o)).is_none()
                    && let Some(i) = self.imports.get(self.l.t(o)).cloned()
                {
                    let key = self.outside(&i, name);
                    return self.name(key);
                }
                let o = self.expr(o);
                self.l.field(o, name, f)
            }
            "index_expression" => {
                let o = self.expr(n.child_by_field_name("operand").unwrap());
                let k = self.expr(n.child_by_field_name("index").unwrap());
                let s = self.l.site(n);
                self.l.flow.node(Node::Get(o, k, s))
            }
            "slice_expression" | "type_assertion_expression" => {
                self.expr(n.child_by_field_name("operand").unwrap())
            }
            "type_conversion_expression" => self.expr(n.child_by_field_name("operand").unwrap()),
            "binary_expression" => {
                let l = self.expr(n.child_by_field_name("left").unwrap());
                let r = self.expr(n.child_by_field_name("right").unwrap());
                if n.child_by_field_name("operator").is_some_and(|o| self.l.t(o) == "+") {
                    return self.l.flow.concat(vec![l, r]);
                }
                self.l.seq(vec![l, r])
            }
            "composite_literal" => {
                let ty = n.child_by_field_name("type").and_then(|t| self.type_name(t));
                let site = self.l.site(n);
                self.literal(n.child_by_field_name("body").unwrap(), ty, site)
            }
            "func_literal" => {
                let f = self.function(n, None);
                self.l.flow.node(Node::Fun(f))
            }
            "call_expression" => {
                let f = n.child_by_field_name("function").unwrap();
                let args = n.child_by_field_name("arguments").map(|a| self.exprs(a)).unwrap_or_default();
                let site = self.l.site(f.child_by_field_name("field").unwrap_or(f));
                if f.kind() == "identifier" && self.l.find(self.l.t(f)).is_none() {
                    match self.l.t(f) {
                        // Only a conversion keeps the text.
                        "string" => return args.first().copied().unwrap_or_else(|| self.l.other()),
                        "append" => {
                            let list = args.first().copied().unwrap_or_else(|| self.l.other());
                            for v in args.iter().skip(1) {
                                let key = self.l.unknown();
                                self.l.stmt(Stmt::Put { base: list, key, val: *v, site });
                            }
                            return list;
                        }
                        _ => {}
                    }
                }
                let me = if f.kind() == "selector_expression" {
                    let o = f.child_by_field_name("operand").unwrap();
                    let package = o.kind() == "identifier"
                        && self.l.find(self.l.t(o)).is_none()
                        && self.imports.contains_key(self.l.t(o));
                    (!package).then(|| self.expr(o))
                } else {
                    None
                };
                let f = self.expr(f);
                self.l.flow.node(Node::Call { f, me, args, site })
            }
            _ => {
                let l = self.exprs(n);
                self.l.seq(l)
            }
        }
    }
    /// Whoever calls it: what a parameter is declared as has the methods of that type.
    fn of_type(&mut self, slot: u32, ty: Option<&str>, n: T<'a>) {
        // A type of ours has its folder in its name.
        let Some(ty) = ty.filter(|t| t.contains("::")) else { return };
        let (ty, site) = (Some(self.l.flow.syms.id(ty)), self.l.site(n));
        let one = self.l.flow.node(Node::New { items: vec![], site, ty });
        self.l.stmt(Stmt::Set(0, slot, one));
    }
    fn function(&mut self, n: T<'a>, receiver: Option<T<'a>>) -> FnId {
        let from = self.l.flow.nodes.len();
        self.l.scopes.push(Scope::new());
        let mut params = 0;
        let mut vararg = None;
        if let Some(r) = receiver {
            let p = child(r, "parameter_declaration").and_then(|p| p.child_by_field_name("name"));
            let t = p.map_or("", |p| self.l.t(p));
            let slot = self.l.declare(t);
            params += 1;
            let ty = child(r, "parameter_declaration").and_then(|p| p.child_by_field_name("type"));
            let ty = ty.and_then(|t| self.type_name(t));
            self.of_type(slot, ty.as_deref(), r);
        }
        if let Some(p) = n.child_by_field_name("parameters") {
            for c in named(p) {
                let names = fields(c, "name");
                if c.kind() == "variadic_parameter_declaration" {
                    let t = names.first().map_or("", |x| self.l.t(*x));
                    vararg = Some(self.l.declare(t));
                    continue;
                }
                if c.kind() != "parameter_declaration" {
                    continue;
                }
                let ty = c.child_by_field_name("type").and_then(|t| self.type_name(t));
                for x in &names {
                    let t = self.l.t(*x);
                    let slot = self.l.declare(t);
                    params += 1;
                    self.of_type(slot, ty.as_deref(), *x);
                }
                if names.is_empty() {
                    self.l.declare("");
                    params += 1;
                }
            }
        }
        // Named results are variables.
        if let Some(r) = n.child_by_field_name("result").filter(|r| r.kind() == "parameter_list") {
            for c in named(r) {
                for x in fields(c, "name") {
                    let t = self.l.t(x);
                    self.l.declare(t);
                }
            }
        }
        if let Some(b) = n.child_by_field_name("body") {
            self.block(b);
        }
        let site = self.l.site(n);
        self.end(params, vararg, site, false, from)
    }
    #[allow(clippy::too_many_arguments)]
    fn end(&mut self, params: u32, vararg: Option<u32>, site: Site, is_loop: bool, from: usize) -> FnId {
        let s = self.l.scopes.pop().unwrap();
        let holds = self.l.flow.holds(from);
        self.l.flow.funs.push(Fun {
            lang: Lang::Go,
            site,
            params,
            slots: s.slots,
            vararg,
            defaults: vec![],
            body: s.body,
            is_loop,
            holds,
        });
        self.l.flow.funs.len() as u32 - 1
    }
    fn block(&mut self, n: T<'a>) {
        self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
        for c in named(n) {
            self.statement(c);
        }
        self.l.scopes.last_mut().unwrap().blocks.pop();
    }
    fn values(&mut self, right: Vec<T<'a>>, count: usize) -> Vec<E> {
        let mut out: Vec<E> = right.into_iter().map(|r| self.expr(r)).collect();
        if out.len() == 1 && count > 1 {
            let e = out[0];
            out = (0..count).map(|i| if i == 0 { e } else { self.l.flow.node(Node::Nth(e, i)) }).collect();
        }
        out
    }
    fn listed(&self, n: Option<T<'a>>) -> Vec<T<'a>> {
        n.map(|l| if l.kind() == "expression_list" { named(l) } else { vec![l] }).unwrap_or_default()
    }
    fn assign(&mut self, target: T<'a>, e: E) {
        match target.kind() {
            "identifier" => {
                if let Some((up, slot)) = self.l.find(self.l.t(target)) {
                    self.l.stmt(Stmt::Set(up, slot, e));
                } else if self.l.t(target) != "_" {
                    let n = self.l.flow.name();
                    self.d.open.push((n, format!("{}::{}", self.folder, self.l.t(target))));
                    self.l.stmt(Stmt::SetName(n, e));
                }
            }
            "selector_expression" => {
                let base = self.expr(target.child_by_field_name("operand").unwrap());
                let f = target.child_by_field_name("field").unwrap();
                let t = self.l.t(f);
                let key = self.l.key(t, f);
                let site = self.l.site(target);
                self.l.stmt(Stmt::Put { base, key, val: e, site });
            }
            "index_expression" => {
                let base = self.expr(target.child_by_field_name("operand").unwrap());
                let key = self.expr(target.child_by_field_name("index").unwrap());
                let site = self.l.site(target);
                self.l.stmt(Stmt::Put { base, key, val: e, site });
            }
            _ => self.l.stmt(Stmt::Do(e)),
        }
    }
    fn statement(&mut self, n: T<'a>) {
        match n.kind() {
            "comment" => {}
            "short_var_declaration" => {
                let left = self.listed(n.child_by_field_name("left"));
                let right = self.listed(n.child_by_field_name("right"));
                let e = self.values(right, left.len());
                for (v, e) in left.into_iter().zip(e) {
                    let t = self.l.t(v);
                    // Declared anew only when this block has no such name yet.
                    let here = self.l.scopes.last().unwrap().blocks.last().unwrap().get(t).copied();
                    let slot = here.unwrap_or_else(|| self.l.declare(t));
                    self.l.stmt(Stmt::Set(0, slot, e));
                }
            }
            "var_spec" | "const_spec" => {
                let names: Vec<T> =
                    fields(n, "name").into_iter().filter(|c| c.kind() == "identifier").collect();
                let right = self.listed(n.child_by_field_name("value"));
                let has = !right.is_empty();
                let e = self.values(right, names.len());
                for (i, v) in names.into_iter().enumerate() {
                    let t = self.l.t(v);
                    let slot = self.l.declare(t);
                    if has && let Some(e) = e.get(i) {
                        self.l.stmt(Stmt::Set(0, slot, *e));
                    }
                }
            }
            "assignment_statement" => {
                let left = self.listed(n.child_by_field_name("left"));
                let right = self.listed(n.child_by_field_name("right"));
                let plain = n.child_by_field_name("operator").is_none_or(|o| self.l.t(o) == "=");
                let e = self.values(right, left.len());
                for (v, e) in left.into_iter().zip(e) {
                    let e = if plain {
                        e
                    } else {
                        self.l.stmt(Stmt::Do(e));
                        self.l.unknown()
                    };
                    self.assign(v, e);
                }
            }
            "return_statement" => {
                let l = self
                    .listed(named(n).into_iter().find(|c| c.kind() != "comment"))
                    .into_iter()
                    .map(|c| self.expr(c))
                    .collect();
                self.l.stmt(Stmt::Ret(l));
            }
            "for_statement" => {
                let Some(r) = child(n, "range_clause") else {
                    self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
                    for c in named(n) {
                        self.statement(c);
                    }
                    self.l.scopes.last_mut().unwrap().blocks.pop();
                    return;
                };
                let from = self.l.flow.nodes.len();
                let over = self.expr(r.child_by_field_name("right").unwrap());
                self.l.scopes.push(Scope::new());
                let left = self.listed(r.child_by_field_name("left"));
                for i in 0..2 {
                    let t = left.get(i).map_or("", |x| self.l.t(*x));
                    self.l.declare(t);
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.block(b);
                }
                let site = self.l.site(n);
                let body = self.end(2, None, site, true, from);
                self.l.stmt(Stmt::Each { over, body, items: false });
            }
            "block" => self.block(n),
            k if k.ends_with("_expression") || k.ends_with("_literal") || k == "identifier" => {
                let e = self.expr(n);
                self.l.stmt(Stmt::Do(e));
            }
            "if_statement"
            | "expression_switch_statement"
            | "type_switch_statement"
            | "select_statement"
            | "expression_case"
            | "default_case"
            | "communication_case"
            | "type_case" => {
                self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
                for c in named(n) {
                    self.statement(c);
                }
                self.l.scopes.last_mut().unwrap().blocks.pop();
            }
            _ => {
                for c in named(n) {
                    self.statement(c);
                }
            }
        }
    }
    fn top(&mut self, n: T<'a>) {
        for c in named(n) {
            match c.kind() {
                "import_declaration" => self.import(c),
                "function_declaration" | "method_declaration" => {
                    let name = c.child_by_field_name("name").unwrap();
                    let receiver = c.child_by_field_name("receiver");
                    let ty = receiver
                        .and_then(|r| child(r, "parameter_declaration"))
                        .and_then(|p| p.child_by_field_name("type"))
                        .and_then(|t| self.type_name(t));
                    let t = self.l.t(name);
                    let key = match &ty {
                        Some(ty) => format!("{ty}.{t}"),
                        None => format!("{}::{t}", self.folder),
                    };
                    let f = self.function(c, receiver);
                    let clo = self.l.flow.closure(f, Flow::none());
                    let cell = match self.d.cells.get(&key) {
                        // One for each system: whichever is built, it may be called.
                        Some(&c) => c,
                        None => self.l.flow.cell(),
                    };
                    self.l.flow.add(cell, &[V::Fn(clo)]);
                    self.d.cells.insert(key, cell);
                    if let Some(ty) = ty {
                        let k = (self.l.flow.syms.id(&ty), self.l.flow.syms.id(t));
                        self.l.flow.methods.insert(k, cell);
                    }
                }
                "const_declaration" | "var_declaration" => self.globals(c),
                _ => {}
            }
        }
    }
    fn globals(&mut self, n: T<'a>) {
        for c in named(n) {
            if !matches!(c.kind(), "const_spec" | "var_spec") {
                self.globals(c);
                continue;
            }
            let names: Vec<T> = fields(c, "name").into_iter().filter(|c| c.kind() == "identifier").collect();
            let right = self.listed(c.child_by_field_name("value"));
            let e = self.values(right, names.len());
            for (i, v) in names.into_iter().enumerate() {
                let key = format!("{}::{}", self.folder, self.l.t(v));
                let cell = self.l.flow.cell();
                self.d.cells.entry(key.clone()).or_insert(cell);
                if let Some(e) = e.get(i) {
                    let n = self.l.flow.name();
                    self.d.open.push((n, key));
                    self.l.stmt(Stmt::SetName(n, *e));
                }
            }
        }
    }
    fn import(&mut self, n: T<'a>) {
        for c in named(n) {
            if c.kind() != "import_spec" {
                self.import(c);
                continue;
            }
            let Some(p) = c.child_by_field_name("path") else { continue };
            let path = self.l.t(p).trim_matches(['"', '`']).to_string();
            let name = match c.child_by_field_name("name") {
                Some(n) => self.l.t(n).to_string(),
                None => {
                    let mut l = path.rsplit('/');
                    let last = l.next().unwrap_or("");
                    // A path that ends in a version is called by the part before it.
                    if last.len() > 1
                        && last.starts_with('v')
                        && last[1..].chars().all(|c| c.is_ascii_digit())
                    {
                        l.next().unwrap_or(last).to_string()
                    } else {
                        last.to_string()
                    }
                }
            };
            self.imports.insert(name, path);
        }
    }
}

pub fn lower(flow: &mut Flow, d: &mut Decls, file: u32, path: &str, text: &str, root: T) -> FnId {
    let folder = path.rsplit_once('/').map_or("", |x| x.0).to_string();
    let l = Low { flow, file, text, scopes: vec![Scope::new()] };
    let mut g = Go { l, d, folder, imports: HashMap::default() };
    g.top(root);
    g.end(0, None, Site { file, line: 1 }, false, 0)
}
