//! Lua to `flow`.
use crate::flow::*;
use crate::lower::*;
use tree_sitter::Node as T;

impl Low<'_> {
    fn lua_string(&mut self, n: T) -> E {
        let raw = self.t(n);
        let text = match n.child_by_field_name("content") {
            None => String::new(),
            Some(c) if raw.starts_with('[') => {
                let t = self.t(c);
                t.strip_prefix('\n').unwrap_or(t).to_string()
            }
            Some(c) => unescape(self.t(c)),
        };
        let mut s = self.site(n);
        if raw.starts_with('[') {
            // A long text begins on the next line when nothing stands behind its bracket.
            s.line += raw[raw.find('[').unwrap()..].trim_start_matches(['[', '=']).starts_with('\n') as u32;
            return self.flow.lines(&text, s);
        }
        self.flow.lit(&text, s)
    }
    fn lua_name(&mut self, n: T) -> E {
        let name = self.t(n);
        if let Some((up, slot)) = self.find(name) {
            return self.flow.node(Node::Var(up, slot));
        }
        let g = self.lua_global(name);
        self.flow.node(Node::Name(g))
    }
    fn lua_global(&mut self, name: &str) -> u32 {
        let k = self.flow.syms.id(name);
        let c = self.flow.global(k);
        let n = self.flow.name();
        self.flow.names[n as usize].push(c);
        n
    }
    fn lua_function(&mut self, n: T, name: String, me: bool) -> FnId {
        self.scopes.push(Scope::new());
        let mut params = 0;
        if me {
            self.declare("self");
            params += 1;
        }
        let mut vararg = None;
        if let Some(p) = n.child_by_field_name("parameters") {
            for c in named(p) {
                if c.kind() == "identifier" {
                    let t = self.t(c);
                    self.declare(t);
                    params += 1;
                } else if c.kind() == "vararg_expression" {
                    vararg = Some(self.declare("..."));
                }
            }
        }
        if let Some(b) = n.child_by_field_name("body") {
            self.lua_block(b);
        }
        self.lua_end(n, name, params, vararg, false)
    }
    fn lua_end(&mut self, n: T, _name: String, params: u32, vararg: Option<u32>, is_loop: bool) -> FnId {
        let s = self.scopes.pop().unwrap();
        let site = self.site(n);
        self.flow.funs.push(Fun {
            lang: Lang::Lua,
            site,
            params,
            slots: s.slots,
            vararg,
            defaults: vec![],
            body: s.body,
            is_loop,
            holds: true,
        });
        self.flow.funs.len() as u32 - 1
    }
    fn lua_exprs(&mut self, n: T) -> Vec<E> {
        named(n).into_iter().filter(|c| c.kind() != "comment").map(|c| self.lua_expr(c)).collect()
    }
    fn lua_expr(&mut self, n: T) -> E {
        match n.kind() {
            "string" => self.lua_string(n),
            "identifier" | "global" => self.lua_name(n),
            "vararg_expression" => match self.find("...") {
                Some((up, slot)) => self.flow.node(Node::Var(up, slot)),
                None => self.unknown(),
            },
            "number" | "nil" | "true" | "false" => self.other(),
            "parenthesized_expression" => match named(n).into_iter().find(|c| c.kind() != "comment") {
                Some(c) => self.lua_expr(c),
                None => self.other(),
            },
            "dot_index_expression" => {
                let b = self.lua_expr(n.child_by_field_name("table").unwrap());
                let f = n.child_by_field_name("field").unwrap();
                let name = self.t(f);
                self.field(b, name, f)
            }
            "bracket_index_expression" => {
                let b = self.lua_expr(n.child_by_field_name("table").unwrap());
                let k = self.lua_expr(n.child_by_field_name("field").unwrap());
                let s = self.site(n);
                self.flow.node(Node::Get(b, k, s))
            }
            "function_call" => {
                let f = n.child_by_field_name("name").unwrap();
                let args = n.child_by_field_name("arguments").map(|a| self.lua_exprs(a)).unwrap_or_default();
                let (f, me, site) = if f.kind() == "method_index_expression" {
                    let b = self.lua_expr(f.child_by_field_name("table").unwrap());
                    let m = f.child_by_field_name("method").unwrap();
                    let name = self.t(m);
                    (self.field(b, name, m), Some(b), self.site(m))
                } else {
                    let at = f.child_by_field_name("field").unwrap_or(f);
                    (self.lua_expr(f), None, self.site(at))
                };
                self.flow.node(Node::Call { f, me, args, site })
            }
            "function_definition" => {
                let name = format!("function@{}", n.start_position().row + 1);
                let f = self.lua_function(n, name, false);
                self.flow.node(Node::Fun(f))
            }
            "table_constructor" => {
                let mut items = vec![];
                for f in named(n) {
                    if f.kind() != "field" {
                        continue;
                    }
                    let Some(v) = f.child_by_field_name("value") else { continue };
                    let v = self.lua_expr(v);
                    items.push(match f.child_by_field_name("name") {
                        None => Item::Pos(v),
                        Some(k) if f.child(0).is_some_and(|c| c.kind() == "[") => {
                            Item::Keyed(self.lua_expr(k), v)
                        }
                        Some(k) => {
                            let s = self.t(k);
                            Item::Named(self.flow.syms.id(s), self.site(k), v)
                        }
                    });
                }
                let site = self.site(n);
                self.flow.node(Node::New { items, site, ty: None })
            }
            "binary_expression" => {
                let op = n
                    .child_by_field_name("operator")
                    .map(|o| self.t(o))
                    .unwrap_or_else(|| n.child(1).map_or("", |c| self.t(c)));
                let (l, r) =
                    (n.child_by_field_name("left").unwrap(), n.child_by_field_name("right").unwrap());
                let l = self.lua_expr(l);
                let r = self.lua_expr(r);
                match op {
                    ".." => self.flow.concat(vec![l, r]),
                    "or" => self.flow.node(Node::Any(vec![l, r])),
                    "and" => {
                        // Only the right side is ever a value we follow; the left one is read first.
                        self.stmt(Stmt::Do(l));
                        r
                    }
                    _ => self.seq(vec![l, r]),
                }
            }
            _ => {
                let l = self.lua_exprs(n);
                self.seq(l)
            }
        }
    }
    fn lua_assign(&mut self, target: T, e: E) {
        match target.kind() {
            "identifier" => {
                let name = self.t(target);
                if let Some((up, slot)) = self.find(name) {
                    self.stmt(Stmt::Set(up, slot, e));
                } else {
                    let g = self.lua_global(name);
                    self.stmt(Stmt::SetName(g, e));
                }
            }
            "dot_index_expression" | "bracket_index_expression" => {
                let base = self.lua_expr(target.child_by_field_name("table").unwrap());
                let f = target.child_by_field_name("field").unwrap();
                let key = if target.kind() == "dot_index_expression" {
                    let name = self.t(f);
                    self.key(name, f)
                } else {
                    self.lua_expr(f)
                };
                let site = self.site(target);
                self.stmt(Stmt::Put { base, key, val: e, site });
            }
            _ => {}
        }
    }
    fn lua_values(&mut self, values: Vec<T>, count: usize) -> Vec<E> {
        let mut out: Vec<E> = vec![];
        let n = values.len();
        for (i, v) in values.into_iter().enumerate() {
            let e = self.lua_expr(v);
            if i + 1 == n && count > n && matches!(self.flow.nodes[e as usize], Node::Call { .. }) {
                for k in 0..count - i {
                    out.push(self.flow.node(Node::Nth(e, k)));
                }
            } else {
                out.push(e);
            }
        }
        while out.len() < count {
            out.push(self.other());
        }
        out
    }
    pub fn lua_block(&mut self, n: T) {
        self.scopes.last_mut().unwrap().blocks.push(Default::default());
        for c in named(n) {
            self.lua_statement(c);
        }
        self.scopes.last_mut().unwrap().blocks.pop();
    }
    fn lua_statement(&mut self, n: T) {
        match n.kind() {
            "comment" | "hash_bang_line" | "implicit_variable_declaration" => {}
            "variable_declaration" => {
                let a = child(n, "assignment_statement");
                let holder = a.unwrap_or(n);
                let names: Vec<T> =
                    child(holder, "variable_list").map(|l| fields(l, "name")).unwrap_or_default();
                let values = a
                    .and_then(|a| child(a, "expression_list"))
                    .map(named)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| c.kind() != "comment")
                    .collect::<Vec<_>>();
                let has = !values.is_empty();
                let e = self.lua_values(values, names.len());
                for (v, e) in names.into_iter().zip(e) {
                    let name = self.t(v);
                    let slot = self.declare(name);
                    if has {
                        self.stmt(Stmt::Set(0, slot, e));
                    }
                }
            }
            "assignment_statement" => {
                let names: Vec<T> = child(n, "variable_list").map(|l| fields(l, "name")).unwrap_or_default();
                let values: Vec<T> = child(n, "expression_list")
                    .map(named)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| c.kind() != "comment")
                    .collect();
                let e = self.lua_values(values, names.len());
                for (v, e) in names.into_iter().zip(e) {
                    self.lua_assign(v, e);
                }
            }
            "function_declaration" => {
                let name = n.child_by_field_name("name").unwrap();
                let text = self.t(name).to_string();
                let local = n.child(0).is_some_and(|c| c.kind() == "local");
                let slot = local.then(|| self.declare(&text));
                let me = name.kind() == "method_index_expression";
                let f = self.lua_function(n, text, me);
                let e = self.flow.node(Node::Fun(f));
                if let Some(slot) = slot {
                    self.stmt(Stmt::Set(0, slot, e));
                } else if me {
                    let base = self.lua_expr(name.child_by_field_name("table").unwrap());
                    let m = name.child_by_field_name("method").unwrap();
                    let t = self.t(m);
                    let key = self.key(t, m);
                    let site = self.site(n);
                    self.stmt(Stmt::Put { base, key, val: e, site });
                } else {
                    self.lua_assign(name, e);
                }
            }
            "return_statement" => {
                let l = child(n, "expression_list").map(|l| self.lua_exprs(l)).unwrap_or_default();
                self.stmt(Stmt::Ret(l));
            }
            "function_call" => {
                let e = self.lua_expr(n);
                self.stmt(Stmt::Do(e));
            }
            "for_statement" => self.lua_for(n),
            "do_statement" | "else_statement" => {
                if let Some(b) = n.child_by_field_name("body") {
                    self.lua_block(b);
                }
            }
            "if_statement" | "elseif_statement" | "while_statement" | "repeat_statement" => {
                for f in ["condition", "consequence", "body"] {
                    for c in fields(n, f) {
                        if c.kind() == "block" {
                            self.lua_block(c);
                        } else {
                            let e = self.lua_expr(c);
                            self.stmt(Stmt::Do(e));
                        }
                    }
                }
                for c in fields(n, "alternative") {
                    self.lua_statement(c);
                }
            }
            "block" => self.lua_block(n),
            _ => {
                for c in named(n) {
                    self.lua_statement(c);
                }
            }
        }
    }
    fn lua_for(&mut self, n: T) {
        let (Some(clause), body) = (n.child_by_field_name("clause"), n.child_by_field_name("body")) else {
            return;
        };
        if clause.kind() == "for_numeric_clause" {
            for f in ["start", "end", "step"] {
                for c in fields(clause, f) {
                    let e = self.lua_expr(c);
                    self.stmt(Stmt::Do(e));
                }
            }
            self.scopes.last_mut().unwrap().blocks.push(Default::default());
            let name = clause.child_by_field_name("name").map(|c| self.t(c)).unwrap_or("");
            let slot = self.declare(name);
            let e = self.other();
            self.stmt(Stmt::Set(0, slot, e));
            if let Some(b) = body {
                self.lua_block(b);
            }
            self.scopes.last_mut().unwrap().blocks.pop();
            return;
        }
        let names: Vec<T> = child(clause, "variable_list").map(|l| fields(l, "name")).unwrap_or_default();
        let source = child(clause, "expression_list")
            .and_then(|l| named(l).into_iter().find(|c| c.kind() != "comment"));
        let mut over = None;
        let mut items = false;
        if let Some(s) = source {
            let f = s.child_by_field_name("name").map(|f| self.t(f)).unwrap_or("");
            let arg = s.child_by_field_name("arguments").and_then(|a| named(a).into_iter().next());
            if s.kind() == "function_call"
                && (f == "pairs" || f == "ipairs")
                && self.find(f).is_none()
                && let Some(arg) = arg
            {
                items = f == "ipairs";
                over = Some(self.lua_expr(arg));
            } else {
                let e = self.lua_expr(s);
                self.stmt(Stmt::Do(e));
            }
        }
        self.scopes.push(Scope::new());
        for v in &names {
            let name = self.t(*v);
            self.declare(name);
        }
        for _ in names.len()..2 {
            self.declare("");
        }
        if let Some(b) = body {
            self.lua_block(b);
        }
        let body = self.lua_end(
            n,
            format!("for@{}", n.start_position().row + 1),
            names.len().max(2) as u32,
            None,
            true,
        );
        let over = over.unwrap_or_else(|| self.unknown());
        self.stmt(Stmt::Each { over, body, items });
    }
}

/// The file as a function: what it returns is what `require` gives.
pub fn lower(flow: &mut Flow, file: u32, path: &str, text: &str, root: T) -> FnId {
    let mut l = Low { flow, file, text, scopes: vec![Scope::new()] };
    l.lua_block(root);
    l.lua_end(root, format!("outside:{path}"), 0, None, false)
}

pub fn builtins(flow: &mut Flow) {
    let at = Site { file: 0, line: 0 };
    use Builtin::*;
    for (name, b) in [
        ("tostring", Same),
        ("assert", Same),
        ("select", Same),
        ("require", Require),
        ("setmetatable", SetMeta),
        ("pcall", Pcall),
        ("xpcall", Pcall),
    ] {
        let k = flow.syms.id(name);
        let c = flow.global(k);
        flow.add(c, &[V::Builtin(b)]);
    }
    for (lib, l) in [
        ("string", vec![("format", Format), ("gsub", Gsub)]),
        ("table", vec![("insert", Insert), ("unpack", Unpack), ("concat", Opaque)]),
        // Lua's own as well: nothing a host has registered is reached through them.
        ("coroutine", vec![]),
        ("debug", vec![]),
        ("io", vec![]),
        ("math", vec![]),
        ("os", vec![]),
        ("utf8", vec![]),
    ] {
        let t = flow.table(at, None);
        for (n, b) in l {
            let k = flow.syms.id(n);
            flow.put(t, k, &[V::Builtin(b)], at, at);
        }
        let k = flow.syms.id(lib);
        let c = flow.global(k);
        flow.add(c, &[V::Tab(t)]);
    }
}
