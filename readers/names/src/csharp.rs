//! C# to `flow`, for its constants, static functions and native imports.
use crate::flow::*;
use crate::lower::*;
use tree_sitter::Node as T;

#[derive(Default)]
pub struct Decls {
    /// Last part of a name to (full name, cell).
    by_last: HashMap<String, Vec<(String, u32)>>,
    open: Vec<(u32, String, String)>,
}
struct Cs<'a, 'b> {
    l: Low<'a>,
    d: &'b mut Decls,
    scope: Vec<String>,
}

impl Decls {
    fn add(&mut self, full: String, cell: u32) {
        self.by_last.entry(full.rsplit('.').next().unwrap().to_string()).or_default().push((full, cell));
    }
    fn look(&self, text: &str, scope: &str) -> Vec<u32> {
        let Some(l) = self.by_last.get(text.rsplit('.').next().unwrap()) else { return vec![] };
        let mut s = scope;
        loop {
            let full = if s.is_empty() { text.to_string() } else { format!("{s}.{text}") };
            let hit: Vec<u32> = l.iter().filter(|d| d.0 == full).map(|d| d.1).collect();
            if !hit.is_empty() {
                return hit;
            }
            match s.rfind('.') {
                Some(i) => s = &s[..i],
                None if !s.is_empty() => s = "",
                None => break,
            }
        }
        // Reached through a using: a single declaration can be meant, or it isn't known.
        if !text.contains('.') {
            return vec![];
        }
        let end = format!(".{text}");
        let hit: Vec<_> = l.iter().filter(|d| d.0.ends_with(&end)).collect();
        if hit.iter().all(|d| d.0 == hit[0].0) { hit.iter().map(|d| d.1).collect() } else { vec![] }
    }
    pub fn functions(&self, flow: &Flow, name: &str) -> Vec<FnId> {
        self.look(name, "")
            .iter()
            .flat_map(|c| flow.value(*c))
            .filter_map(|v| if let V::Fn(c) = v { Some(flow.closures[*c as usize].0) } else { None })
            .collect()
    }
    pub fn resolve(&mut self, flow: &mut Flow) {
        let nowhere = flow.cell_with(&[V::Unk]);
        for (n, text, scope) in std::mem::take(&mut self.open) {
            let l = self.look(&text, &scope);
            flow.names[n as usize] = if l.is_empty() { vec![nowhere] } else { l };
        }
    }
}

impl<'a> Cs<'a, '_> {
    fn name(&mut self, text: &str) -> E {
        let n = self.l.flow.name();
        self.d.open.push((n, text.to_string(), self.scope.join(".")));
        self.l.flow.node(Node::Name(n))
    }
    fn exprs(&mut self, n: T<'a>) -> Vec<E> {
        named(n).into_iter().filter(|c| c.kind() != "comment").map(|c| self.expr(c)).collect()
    }
    fn args(&mut self, n: Option<T<'a>>) -> Vec<E> {
        n.map(|a| {
            named(a)
                .into_iter()
                .filter(|c| c.kind() == "argument")
                .filter_map(|c| named(c).into_iter().rfind(|x| x.kind() != "comment"))
                .map(|c| self.expr(c))
                .collect()
        })
        .unwrap_or_default()
    }
    /// `A.B.c` when it is only names and none of them is a variable here.
    fn dotted(&self, n: T<'a>) -> Option<String> {
        match n.kind() {
            "identifier" => self.l.find(self.l.t(n)).is_none().then(|| self.l.t(n).to_string()),
            "predefined_type" => Some(self.l.t(n).to_string()),
            "member_access_expression" | "qualified_name" => {
                let a = n.child_by_field_name("expression").or_else(|| n.child_by_field_name("qualifier"))?;
                let b = n.child_by_field_name("name")?;
                let b = if b.kind() == "generic_name" { named(b).into_iter().next()? } else { b };
                Some(format!("{}.{}", self.dotted(a)?, self.l.t(b)))
            }
            "alias_qualified_name" => Some(self.l.t(n).rsplit("::").next()?.to_string()),
            "generic_name" => Some(self.l.t(named(n).into_iter().next()?).to_string()),
            _ => None,
        }
    }
    fn expr(&mut self, n: T<'a>) -> E {
        match n.kind() {
            "string_literal" => {
                let t = self.l.t(n);
                let t = t.trim_end_matches("u8");
                let t = unescape(&t[1..t.len().max(2) - 1]);
                self.l.key(&t, n)
            }
            "verbatim_string_literal" => {
                let t = self.l.t(n).trim_start_matches('@');
                let t = t[1..t.len().max(2) - 1].replace("\"\"", "\"");
                let s = self.l.site(n);
                self.l.flow.lines(&t, s)
            }
            "raw_string_literal" => {
                let t = self.l.t(n).trim_end_matches("u8").trim_matches('"');
                let mut s = self.l.site(n);
                let t = match t.strip_prefix('\n') {
                    Some(t) => {
                        s.line += 1;
                        t
                    }
                    None => t,
                };
                self.l.flow.lines(t, s)
            }
            "interpolated_string_expression" => {
                let mut parts = vec![];
                for c in named(n) {
                    match c.kind() {
                        "string_content" => {
                            let t = unescape(self.l.t(c));
                            parts.push(self.l.key(&t, c));
                        }
                        "escape_sequence" => {
                            let t = unescape(self.l.t(c));
                            parts.push(self.l.key(&t, c));
                        }
                        "interpolation" => {
                            let mut l = self.exprs(c);
                            parts.push(if l.is_empty() { self.l.unknown() } else { l.remove(0) });
                        }
                        _ => {}
                    }
                }
                self.l.flow.concat(parts)
            }
            "identifier" => {
                let t = self.l.t(n);
                match self.l.find(t) {
                    Some((up, slot)) => self.l.flow.node(Node::Var(up, slot)),
                    None => self.name(t),
                }
            }
            "integer_literal" | "real_literal" | "character_literal" | "boolean_literal" | "null_literal" => {
                self.l.other()
            }
            "parenthesized_expression"
            | "cast_expression"
            | "await_expression"
            | "postfix_unary_expression"
            | "checked_expression" => {
                let mut l = self.exprs(n);
                l.pop().unwrap_or_else(|| self.l.other())
            }
            "member_access_expression" => {
                if let Some(d) = self.dotted(n) {
                    return self.name(&d);
                }
                let b = self.expr(n.child_by_field_name("expression").unwrap());
                let f = n.child_by_field_name("name").unwrap();
                let t = self.l.t(f);
                self.l.field(b, t, f)
            }
            "conditional_expression" => {
                let l: Vec<E> = ["consequence", "alternative"]
                    .iter()
                    .filter_map(|f| n.child_by_field_name(f))
                    .map(|c| self.expr(c))
                    .collect();
                self.l.flow.node(Node::Any(l))
            }
            "binary_expression" => {
                let l = self.expr(n.child_by_field_name("left").unwrap());
                let r = self.expr(n.child_by_field_name("right").unwrap());
                match n.child_by_field_name("operator").map(|o| self.l.t(o)) {
                    Some("+") => self.l.flow.concat(vec![l, r]),
                    Some("??") => self.l.flow.node(Node::Any(vec![l, r])),
                    _ => self.l.seq(vec![l, r]),
                }
            }
            "assignment_expression" => {
                let v = self.expr(n.child_by_field_name("right").unwrap());
                let t = n.child_by_field_name("left").unwrap();
                let plain = n.child_by_field_name("operator").is_none_or(|o| self.l.t(o) == "=");
                match self.l.find(self.l.t(t)) {
                    Some((up, slot)) if t.kind() == "identifier" => {
                        let v = if plain { v } else { self.l.unknown() };
                        self.l.stmt(Stmt::Set(up, slot, v));
                    }
                    _ => self.l.stmt(Stmt::Do(v)),
                }
                v
            }
            "lambda_expression" | "anonymous_method_expression" => {
                let name = format!("lambda@{}", n.start_position().row + 1);
                let f = self.function(n, name);
                self.l.flow.node(Node::Fun(f))
            }
            "invocation_expression" => {
                let f = n.child_by_field_name("function").unwrap();
                let args = self.args(n.child_by_field_name("arguments"));
                let site = self.l.site(n);
                let f = self.expr(f);
                self.l.flow.node(Node::Call { f, me: None, args, site })
            }
            "array_creation_expression"
            | "implicit_array_creation_expression"
            | "collection_expression"
            | "initializer_expression" => {
                let l = if n.kind().ends_with("creation_expression") {
                    child(n, "initializer_expression").map(|i| self.exprs(i)).unwrap_or_default()
                } else {
                    self.exprs(n)
                };
                let site = self.l.site(n);
                self.l.flow.node(Node::New { items: l.into_iter().map(Item::Pos).collect(), site, ty: None })
            }
            _ => {
                let l = self.exprs(n);
                self.l.seq(l)
            }
        }
    }
    fn function(&mut self, n: T<'a>, _name: String) -> FnId {
        let from = self.l.flow.nodes.len();
        self.l.scopes.push(Scope::new());
        let mut params = 0;
        if let Some(p) = n.child_by_field_name("parameters") {
            for c in named(p).into_iter().filter(|c| c.kind() == "parameter") {
                let t = c.child_by_field_name("name").map_or("", |x| self.l.t(x));
                self.l.declare(t);
                params += 1;
            }
            if p.kind() == "identifier" || p.kind() == "implicit_parameter" {
                let t = self.l.t(p);
                self.l.declare(t);
                params += 1;
            }
        }
        if let Some(b) = n.child_by_field_name("body") {
            if b.kind() == "block" {
                self.statement(b);
            } else {
                let b = if b.kind() == "arrow_expression_clause" {
                    named(b).into_iter().next().unwrap_or(b)
                } else {
                    b
                };
                let e = self.expr(b);
                self.l.stmt(Stmt::Ret(vec![e]));
            }
        }
        let s = self.l.scopes.pop().unwrap();
        let (site, holds) =
            (self.l.site(n.child_by_field_name("name").unwrap_or(n)), self.l.flow.holds(from));
        self.l.flow.funs.push(Fun {
            lang: Lang::Cs,
            site,
            params,
            slots: s.slots,
            vararg: None,
            defaults: vec![],
            body: s.body,
            is_loop: false,
            holds,
        });
        self.l.flow.funs.len() as u32 - 1
    }
    fn statement(&mut self, n: T<'a>) {
        match n.kind() {
            "comment" => {}
            "block" => {
                self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
                for c in named(n) {
                    self.statement(c);
                }
                self.l.scopes.last_mut().unwrap().blocks.pop();
            }
            "variable_declarator" => {
                let Some(name) = n.child_by_field_name("name") else { return };
                let v = named(n)
                    .into_iter()
                    .rfind(|c| {
                        c.id() != name.id() && c.kind() != "comment" && c.kind() != "bracketed_argument_list"
                    })
                    .map(|v| self.expr(v));
                let t = self.l.t(name);
                let slot = self.l.declare(t);
                if let Some(v) = v {
                    self.l.stmt(Stmt::Set(0, slot, v));
                }
            }
            "return_statement" => {
                let l = self.exprs(n);
                self.l.stmt(Stmt::Ret(l));
            }
            "local_function_statement" => {
                let t = n.child_by_field_name("name").map_or("", |x| self.l.t(x)).to_string();
                let slot = self.l.declare(&t);
                let f = self.function(n, t);
                let e = self.l.flow.node(Node::Fun(f));
                self.l.stmt(Stmt::Set(0, slot, e));
            }
            "foreach_statement" => {
                self.l.scopes.last_mut().unwrap().blocks.push(Default::default());
                if let Some(r) = n.child_by_field_name("right") {
                    let e = self.expr(r);
                    self.l.stmt(Stmt::Do(e));
                }
                if let Some(l) = n.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
                    let t = self.l.t(l);
                    let slot = self.l.declare(t);
                    let u = self.l.unknown();
                    self.l.stmt(Stmt::Set(0, slot, u));
                }
                if let Some(b) = n.child_by_field_name("body") {
                    self.statement(b);
                }
                self.l.scopes.last_mut().unwrap().blocks.pop();
            }
            k if k.ends_with("_expression") || k.ends_with("_literal") || k == "identifier" => {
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
    fn import(&mut self, n: T<'a>) {
        for l in named(n).into_iter().filter(|c| c.kind() == "attribute_list") {
            for a in named(l).into_iter().filter(|c| c.kind() == "attribute") {
                let Some(name) = a.child_by_field_name("name") else { continue };
                let t = self.l.t(name).rsplit('.').next().unwrap_or("").trim_end_matches("Attribute");
                if !matches!(t, "DllImport" | "LibraryImport") {
                    continue;
                }
                let args: Vec<T> = child(a, "attribute_argument_list")
                    .map(named)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| c.kind() == "attribute_argument")
                    .collect();
                let (mut library, mut symbol) = (None, None);
                for x in args {
                    let Some(v) = named(x).into_iter().rfind(|c| c.kind() != "comment") else { continue };
                    // `EntryPoint = "name"`: the grammar gives the name as a field or as the left side of an assignment.
                    let whole = self.l.t(x);
                    if let Some((k, _)) =
                        whole.split_once('=').filter(|k| k.0.trim().chars().all(char::is_alphanumeric))
                    {
                        if k.trim() == "EntryPoint" {
                            let v = if v.kind() == "assignment_expression" {
                                v.child_by_field_name("right").unwrap()
                            } else {
                                v
                            };
                            symbol = Some(self.expr(v));
                        }
                    } else {
                        library = Some(self.expr(v));
                    }
                }
                let (Some(library), Some(m)) = (library, n.child_by_field_name("name")) else { continue };
                let t = self.l.t(m);
                let symbol = symbol.unwrap_or_else(|| self.l.key(t, m));
                let site = self.l.site(m);
                let c = self.l.flow.cell_with(&[V::Builtin(Builtin::Native)]);
                let name = self.l.flow.name();
                self.l.flow.names[name as usize].push(c);
                let f = self.l.flow.node(Node::Name(name));
                let e = self.l.flow.node(Node::Call { f, me: None, args: vec![library, symbol], site });
                self.l.stmt(Stmt::Do(e));
            }
        }
    }
    fn full(&self, name: &str) -> String {
        if self.scope.is_empty() { name.to_string() } else { format!("{}.{name}", self.scope.join(".")) }
    }
    fn top(&mut self, n: T<'a>) {
        for c in named(n) {
            match c.kind() {
                "namespace_declaration"
                | "class_declaration"
                | "struct_declaration"
                | "record_declaration"
                | "interface_declaration" => {
                    let depth = self.scope.len();
                    if let Some(x) = c.child_by_field_name("name") {
                        self.scope.extend(self.l.t(x).split('.').map(str::to_string));
                    }
                    if let Some(b) = c.child_by_field_name("body") {
                        self.top(b);
                    }
                    self.scope.truncate(depth);
                }
                // It holds for the rest of the file.
                "file_scoped_namespace_declaration" => {
                    if let Some(x) = c.child_by_field_name("name") {
                        self.scope.extend(self.l.t(x).split('.').map(str::to_string));
                    }
                    self.top(c);
                }
                "method_declaration" => {
                    let Some(x) = c.child_by_field_name("name") else { continue };
                    let full = self.full(self.l.t(x));
                    self.import(c);
                    let f = self.function(c, full.clone());
                    let clo = self.l.flow.closure(f, Flow::none());
                    let cell = self.l.flow.cell_with(&[V::Fn(clo)]);
                    self.d.add(full, cell);
                }
                "constructor_declaration"
                | "destructor_declaration"
                | "operator_declaration"
                | "indexer_declaration" => {
                    let name = self.full(&format!("{}@{}", c.kind(), c.start_position().row + 1));
                    let f = self.function(c, name);
                    self.l.flow.closure(f, Flow::none());
                }
                "field_declaration" => {
                    for d in child(c, "variable_declaration")
                        .map(named)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|d| d.kind() == "variable_declarator")
                    {
                        let Some(x) = d.child_by_field_name("name") else { continue };
                        let Some(v) =
                            named(d).into_iter().rfind(|k| k.id() != x.id() && k.kind() != "comment")
                        else {
                            continue;
                        };
                        let v = self.expr(v);
                        self.global(x, v);
                    }
                }
                "property_declaration" => {
                    let Some(x) = c.child_by_field_name("name") else { continue };
                    if let Some(v) = c.child_by_field_name("value") {
                        let v = if v.kind() == "arrow_expression_clause" {
                            named(v).into_iter().next().unwrap_or(v)
                        } else {
                            v
                        };
                        let v = self.expr(v);
                        self.global(x, v);
                    }
                    if let Some(a) = c.child_by_field_name("accessors") {
                        self.l.scopes.push(Scope::new());
                        self.statement(a);
                        let s = self.l.scopes.pop().unwrap();
                        let site = self.l.site(c);
                        self.l.flow.funs.push(Fun {
                            lang: Lang::Cs,
                            site,
                            params: 0,
                            slots: s.slots,
                            vararg: None,
                            defaults: vec![],
                            body: s.body,
                            is_loop: false,
                            holds: true,
                        });
                        let f = self.l.flow.funs.len() as u32 - 1;
                        self.l.flow.closure(f, Flow::none());
                    }
                }
                "global_statement" => self.statement(c),
                "declaration_list" | "preproc_if" | "preproc_else" | "preproc_elif" | "preproc_region" => {
                    self.top(c)
                }
                _ => {}
            }
        }
    }
    fn global(&mut self, name: T, v: E) {
        let full = self.full(self.l.t(name));
        let cell = self.l.flow.cell();
        self.d.add(full, cell);
        let n = self.l.flow.name();
        self.l.flow.names[n as usize].push(cell);
        self.l.stmt(Stmt::SetName(n, v));
    }
}

pub fn lower(flow: &mut Flow, d: &mut Decls, file: u32, _path: &str, text: &str, root: T) -> FnId {
    let l = Low { flow, file, text, scopes: vec![Scope::new()] };
    let mut c = Cs { l, d, scope: vec![] };
    c.top(root);
    let s = c.l.scopes.pop().unwrap();
    c.l.flow.funs.push(Fun {
        lang: Lang::Cs,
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
