//! Which values can reach a place. Every language is lowered to the few expressions and statements below; one solver follows
//! strings, tables and functions through variables, fields, parameters and returns until nothing new arrives. A call is read
//! with its own arguments, so a helper that is given two paths does not mix them. What cannot be followed is `Unk`, never a guess.
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

/// Numbers and short texts of our own are hashed here, by the millions: no need for a hash that withstands an attacker.
#[derive(Default, Clone, Copy)]
pub struct Quick(u64);
impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, b: &[u8]) {
        for c in b.chunks(8) {
            let mut w = [0; 8];
            w[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(w));
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n.into());
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into());
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}
pub type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Quick>>;
pub type HashSet<K> = std::collections::HashSet<K, BuildHasherDefault<Quick>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Site {
    pub file: u32,
    pub line: u32,
}

pub type E = u32;
pub type FnId = u32;
pub type Sym = u32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum V {
    Unk,
    /// A value that is known and carries nothing we follow: a number, a truth value, nil.
    Other,
    Str(u32),
    Tab(u32),
    Fn(u32),
    Builtin(Builtin),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Builtin {
    /// Gives its first argument back.
    Same,
    Require,
    Format,
    Gsub,
    Insert,
    Unpack,
    SetMeta,
    Pcall,
    /// Joins paths with a slash.
    Join,
    /// Its result is a string nobody can know beforehand.
    Opaque,
    /// Makes every field of a table a global of the scripts.
    Install,
    /// Declares a function of another library: its library and its symbol.
    Native,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Piece {
    Lit(Sym, Site),
    Root,
    Hole,
}

pub enum Item {
    Pos(E),
    Named(Sym, Site, E),
    Keyed(E, E),
}

pub enum Node {
    Str(u32),
    Other,
    Unknown,
    Var(u16, u32),
    Name(u32),
    Get(E, E, Site),
    Call {
        f: E,
        me: Option<E>,
        args: Vec<E>,
        site: Site,
    },
    New {
        items: Vec<Item>,
        site: Site,
        ty: Option<Sym>,
    },
    Fun(FnId),
    Cat(Vec<E>),
    Any(Vec<E>),
    /// Read for what happens in it; its own value carries nothing.
    Seq(Vec<E>),
    Nth(E, usize),
}

pub enum Stmt {
    Set(u16, u32, E),
    SetName(u32, E),
    Put {
        base: E,
        key: E,
        val: E,
        site: Site,
    },
    Ret(Vec<E>),
    Do(E),
    /// The body is a function of (key, value); it is read once for each element, so what belongs together stays together.
    /// `items`: only the numbered ones, never the named fields of a record.
    Each {
        over: E,
        body: FnId,
        items: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Lua,
    Cpp,
    Go,
    Cs,
}

pub struct Fun {
    pub lang: Lang,
    pub site: Site,
    pub params: u32,
    pub slots: u32,
    pub vararg: Option<u32>,
    pub defaults: Vec<Option<E>>,
    pub body: Vec<Stmt>,
    pub is_loop: bool,
    /// Whether a text or a structure is written in it. One without, that nobody calls, has nothing to show.
    pub holds: bool,
}

pub type Set = Vec<V>;

struct Cell {
    set: Set,
    /// The readings that asked for it since it last changed.
    asked: Vec<u32>,
}

struct Frame {
    clo: u32,
    base: u32,
    rets: u32,
    ret_frame: u32,
    parent: u32,
    /// Stands in the queue; and was read at least once.
    waits: bool,
    read: bool,
    /// Stands for several calls that are not told apart, as does everything inside such a reading.
    merged: bool,
}

pub struct Tab {
    pub site: Site,
    pub ty: Option<Sym>,
    pub fields: BTreeMap<Sym, u32>,
    pub puts: BTreeMap<Sym, BTreeSet<(Site, Site, V)>>,
    pub meta: u32,
    pub shape: u32,
    /// Stands for the tables of several calls, so what it holds need not be in each of them.
    pub many: bool,
}

#[derive(Default)]
pub struct Seen {
    pub gets: HashSet<(Site, u32, Sym)>,
    pub calls: HashSet<(Site, u32)>,
    pub call_args: Vec<(Site, V, Vec<Set>)>,
    pub strings: HashSet<u32>,
    pub parts: HashSet<u32>,
    /// Keys of settings that were asked for: the text of the key, and the key it is, when there is one.
    pub settings: HashSet<(u32, Option<u32>)>,
    /// A setting asked for with a key nobody knows beforehand.
    pub open_settings: HashSet<Site>,
    pub open_gets: HashSet<(Site, Sym)>,
    pub open_calls: HashSet<(Site, Sym)>,
}

const RETS: usize = 4;
const MAX_STRINGS: usize = 24;
const NONE: u32 = u32::MAX;

/// How far different calls are told apart. Beyond a limit all further ones are read together and their texts count as unknown,
/// so a lower limit names more as not settled and never links what isn't so.
pub struct Limits {
    /// Readings of one function, and of a small one: a helper that joins paths is called from everywhere, each time for another.
    pub contexts: usize,
    pub small: usize,
    pub elements: usize,
    pub tables: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Limits { contexts: 40, small: 3000, elements: 150, tables: 8 }
    }
}

#[derive(Default)]
pub struct Interner {
    map: HashMap<Rc<str>, u32>,
    all: Vec<Rc<str>>,
}
impl Interner {
    pub fn id(&mut self, s: &str) -> Sym {
        if let Some(&i) = self.map.get(s) {
            return i;
        }
        let r: Rc<str> = s.into();
        self.all.push(r.clone());
        self.map.insert(r, self.all.len() as u32 - 1);
        self.all.len() as u32 - 1
    }
    pub fn get(&self, i: Sym) -> &str {
        &self.all[i as usize]
    }
}

#[derive(Default)]
pub struct Flow {
    pub limits: Limits,
    pub syms: Interner,
    pub nodes: Vec<Node>,
    pub funs: Vec<Fun>,
    pub strs: Vec<Vec<Piece>>,
    str_ids: HashMap<Vec<Piece>, u32>,
    /// Sentences, kept in case the text they are joined to is SQL.
    prose: HashMap<E, u32>,
    cells: Vec<Cell>,
    /// What a name stands for: the cells of everything it may be declared as.
    pub names: Vec<Vec<u32>>,
    pub closures: Vec<(FnId, u32)>,
    closure_ids: HashMap<(FnId, u32), u32>,
    frames: Vec<Frame>,
    frame_ids: HashMap<(u32, Vec<Set>), u32>,
    /// How often a function was read, and the one reading that stands for all calls beyond the limit.
    contexts: HashMap<FnId, usize>,
    shared: HashMap<u32, u32>,
    /// The closures that were read at all.
    called: HashSet<u32>,
    pub tabs: Vec<Tab>,
    tab_ids: HashMap<(E, u32), u32>,
    made: HashMap<E, (usize, Option<u32>)>,
    queue: std::collections::VecDeque<u32>,
    pub seen: Option<Seen>,
    /// Lua module name to the closure of its file.
    pub modules: HashMap<Sym, Vec<u32>>,
    pub methods: HashMap<(Sym, Sym), u32>,
    /// Types whose one value is the first thing they are made with, and what a registered function's type is called.
    pub function_field: Option<Sym>,
    /// A type whose values are script objects, with the member holding its name and the one holding its methods, and the two
    /// members of a method.
    pub object: Option<[Sym; 5]>,
    /// Functions put into a member of a structure, by the member's name: what a call through that member can reach when the
    /// structure itself comes from elsewhere.
    held: HashMap<Sym, u32>,
    pub root_functions: HashSet<FnId>,
    /// Functions that run a program, and the field of what they give back that holds its output.
    pub runs: HashMap<FnId, Sym>,
    /// Members of the host's tables that hold the folder of the checkout.
    pub root_fields: HashSet<Sym>,
    pub watch: HashSet<FnId>,
    /// Functions of the host that give scripts their globals; the engine calls them.
    pub starts: HashSet<FnId>,
    /// The scripts whose exported functions the host calls with a value of its own.
    pub handed: HashSet<u32>,
    pub star: Sym,
    /// Functions that read a setting, with the arguments that make its key.
    pub readers: HashMap<FnId, Vec<usize>>,
    /// The settings as tables: a dotted key to its table, and a table to its key.
    pub settings: HashMap<String, u32>,
    pub setting_of: HashMap<u32, String>,
    pub find_setting: Option<Rc<Find>>,
    /// The globals of the scripts, by name.
    pub globals: HashMap<Sym, u32>,
    pub installed: Vec<(Sym, u32)>,
    cur: u32,
    depth: u32,
    memo: HashMap<E, Rc<Vec<Set>>>,
}

/// Gives a setting's key as the schema writes it.
type Find = dyn Fn(&str) -> Option<String>;

/// Whether a text begins as an SQL statement does: its first two words. English writes the first with one capital.
pub fn is_sql(t: &str) -> bool {
    let mut t = t.trim_start();
    while let Some(r) = t.strip_prefix("--") {
        t = r.split_once('\n').map_or("", |x| x.1).trim_start();
    }
    let word = |t: &str| {
        t[..t.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(t.len())].to_string()
    };
    let w = word(t);
    let first = w.to_ascii_uppercase();
    if w != first && w != w.to_ascii_lowercase() || t.len() == w.len() {
        return false;
    }
    let rest = t[w.len()..].trim_start();
    let next = word(rest).to_ascii_uppercase();
    let next = next.as_str();
    match first.as_str() {
        "SELECT" => rest.len() < t.len() - w.len() || rest.starts_with(['*', '(', '\'', '"']),
        "WITH" => {
            next == "RECURSIVE"
                || rest[next.len()..].trim_start().to_ascii_uppercase().starts_with("AS")
                || rest[next.len()..].trim_start().starts_with('(')
        }
        "INSERT" => matches!(next, "INTO" | "OR"),
        "REPLACE" | "MERGE" => next == "INTO",
        "DELETE" => next == "FROM",
        "UPDATE" => !next.is_empty() && rest.to_ascii_uppercase().contains(" SET") || next == "OR",
        "CREATE" => matches!(
            next,
            "TABLE"
                | "TEMP"
                | "TEMPORARY"
                | "VIEW"
                | "INDEX"
                | "UNIQUE"
                | "VIRTUAL"
                | "TRIGGER"
                | "FUNCTION"
                | "PROCEDURE"
                | "OR"
                | "SCHEMA"
                | "TYPE"
                | "EXTENSION"
                | "SEQUENCE"
                | "ROLE"
                | "MATERIALIZED"
                | "UNLOGGED"
        ),
        "ALTER" | "DROP" => matches!(
            next,
            "TABLE"
                | "VIEW"
                | "INDEX"
                | "TRIGGER"
                | "FUNCTION"
                | "PROCEDURE"
                | "SCHEMA"
                | "TYPE"
                | "EXTENSION"
                | "SEQUENCE"
                | "ROLE"
                | "DATABASE"
                | "MATERIALIZED"
                | "DEFAULT"
        ),
        // Words any sentence may begin with.
        "TRUNCATE" | "GRANT" | "REVOKE" | "LOCK" | "CALL" | "COPY" => w == first && !next.is_empty(),
        "DO" => rest.starts_with('$'),
        _ => false,
    }
}

fn join(into: &mut Set, from: &[V]) -> bool {
    let mut any = false;
    for v in from {
        if let Err(at) = into.binary_search(v) {
            if into.len() >= MAX_STRINGS {
                // More than can be told apart: whatever else arrives is not known.
                if into[0] != V::Unk {
                    into.insert(0, V::Unk);
                    any = true;
                }
                continue;
            }
            into.insert(at, *v);
            any = true;
        }
    }
    any
}

impl Flow {
    pub fn new() -> Self {
        let mut f = Flow::default();
        f.star = f.syms.id("#*");
        f
    }
    pub fn node(&mut self, n: Node) -> E {
        self.nodes.push(n);
        self.nodes.len() as u32 - 1
    }
    /// A text written in the code. One with spaces is a sentence for people, no path, key or symbol, and is not followed;
    /// unless it is SQL, which its first word tells.
    pub fn lit(&mut self, text: &str, site: Site) -> E {
        let s = self.syms.id(text);
        let i = self.string(vec![Piece::Lit(s, site)]);
        if text.contains([' ', '\n']) && !is_sql(text) {
            let e = self.node(Node::Other);
            self.prose.insert(e, i);
            return e;
        }
        self.node(Node::Str(i))
    }
    /// A text over several lines, each line with its own place.
    pub fn lines(&mut self, text: &str, site: Site) -> E {
        if !text.contains('\n') || !is_sql(text) {
            return self.lit(text, site);
        }
        let mut p = vec![];
        for (n, l) in text.split_inclusive('\n').enumerate() {
            let s = self.syms.id(l);
            p.push(Piece::Lit(s, Site { file: site.file, line: site.line + n as u32 }));
        }
        let i = self.string(p);
        self.node(Node::Str(i))
    }
    /// Texts joined where they are written.
    pub fn holds(&self, from: usize) -> bool {
        self.nodes[from..].iter().any(|n| matches!(n, Node::Str(_) | Node::New { .. }))
    }
    pub fn concat(&mut self, parts: Vec<E>) -> E {
        let mut l = vec![];
        for p in parts {
            match &self.nodes[p as usize] {
                Node::Cat(q) => l.extend(q.clone()),
                _ => l.push(p),
            }
        }
        if l.iter().any(|p| self.prose.contains_key(p)) {
            let sql = matches!(&self.nodes[l[0] as usize], Node::Str(s) if self.text(*s).is_some_and(|t| is_sql(&t)));
            if !sql {
                l.push(0);
                *l.last_mut().unwrap() = self.node(Node::Unknown);
                let e = self.node(Node::Seq(l));
                let u = self.node(Node::Unknown);
                return self.node(Node::Any(vec![e, u]));
            }
            for p in &mut l {
                if let Some(&i) = self.prose.get(p) {
                    *p = self.node(Node::Str(i));
                }
            }
        }
        self.node(Node::Cat(l))
    }
    pub fn string(&mut self, p: Vec<Piece>) -> u32 {
        if let Some(&i) = self.str_ids.get(&p) {
            return i;
        }
        self.strs.push(p.clone());
        self.str_ids.insert(p, self.strs.len() as u32 - 1);
        self.strs.len() as u32 - 1
    }
    /// The whole text, if every part of it is known.
    pub fn text(&self, s: u32) -> Option<String> {
        let mut t = String::new();
        for p in &self.strs[s as usize] {
            match p {
                Piece::Lit(x, _) => t.push_str(self.syms.get(*x)),
                _ => return None,
            }
        }
        Some(t)
    }
    pub fn cell(&mut self) -> u32 {
        self.cells.push(Cell { set: vec![], asked: vec![] });
        self.cells.len() as u32 - 1
    }
    pub fn cell_with(&mut self, v: &[V]) -> u32 {
        let c = self.cell();
        self.add(c, v);
        c
    }
    pub fn value(&self, c: u32) -> &Set {
        &self.cells[c as usize].set
    }
    pub fn add(&mut self, c: u32, v: &[V]) {
        if join(&mut self.cells[c as usize].set, v) {
            self.touch(c);
        }
    }
    /// Whoever read this value reads again.
    fn touch(&mut self, c: u32) {
        for f in std::mem::take(&mut self.cells[c as usize].asked) {
            self.again(f);
        }
    }
    fn again(&mut self, f: u32) {
        if !std::mem::replace(&mut self.frames[f as usize].waits, true) {
            self.queue.push_back(f);
        }
    }
    pub fn global(&mut self, name: Sym) -> u32 {
        if let Some(&c) = self.globals.get(&name) {
            return c;
        }
        let c = self.cell();
        self.globals.insert(name, c);
        c
    }
    pub fn name(&mut self) -> u32 {
        self.names.push(vec![]);
        self.names.len() as u32 - 1
    }
    pub fn closure(&mut self, f: FnId, parent: u32) -> u32 {
        if let Some(&c) = self.closure_ids.get(&(f, parent)) {
            return c;
        }
        self.closures.push((f, parent));
        self.closure_ids.insert((f, parent), self.closures.len() as u32 - 1);
        self.closures.len() as u32 - 1
    }
    pub fn table(&mut self, site: Site, ty: Option<Sym>) -> u32 {
        let (meta, shape) = (self.cell(), self.cell());
        self.tabs.push(Tab {
            site,
            ty,
            fields: BTreeMap::new(),
            puts: BTreeMap::new(),
            meta,
            shape,
            many: false,
        });
        self.tabs.len() as u32 - 1
    }
    pub fn put(&mut self, t: u32, key: Sym, v: &[V], named: Site, site: Site) {
        let mut known = v.to_vec();
        if self.root_fields.contains(&key)
            && self.tabs[t as usize].ty.is_some()
            && !v.iter().any(|x| matches!(x, V::Fn(_) | V::Tab(_)))
        {
            let r = self.string(vec![Piece::Root]);
            known = vec![V::Str(r)];
        }
        if self.tabs[t as usize].many && !self.frames[self.cur as usize].merged {
            self.blur(&mut known);
        }
        let v = &known[..];
        if self.tabs[t as usize].ty.is_some() && v.iter().any(|x| self.is_cpp(*x) && matches!(x, V::Fn(_))) {
            let c = match self.held.get(&key) {
                Some(&c) => c,
                None => {
                    let c = self.cell();
                    self.held.insert(key, c);
                    c
                }
            };
            let f: Set = v.iter().copied().filter(|x| matches!(x, V::Fn(_))).collect();
            self.add(c, &f);
        }
        let c = match self.tabs[t as usize].fields.get(&key) {
            Some(&c) => c,
            None => {
                let c = self.cell();
                self.tabs[t as usize].fields.insert(key, c);
                let s = self.tabs[t as usize].shape;
                self.touch(s);
                c
            }
        };
        self.add(c, v);
        for x in v {
            self.tabs[t as usize].puts.entry(key).or_default().insert((named, site, *x));
        }
    }
    fn is_cpp(&self, v: V) -> bool {
        match v {
            V::Fn(c) => self.funs[self.closures[c as usize].0 as usize].lang == Lang::Cpp,
            V::Tab(t) => self.tabs[t as usize].ty.is_some(),
            _ => false,
        }
    }
    /// Values of many different calls are no longer told apart: a text or a registered function among them is not known.
    fn blur(&self, s: &mut Set) {
        let n = s.len();
        s.retain(|v| !matches!(v, V::Str(_)) && !self.is_cpp(*v));
        if s.len() < n {
            join(s, &[V::Unk]);
        }
    }
    fn read(&mut self, c: u32) -> Set {
        let l = &mut self.cells[c as usize].asked;
        if l.last() != Some(&self.cur) {
            l.push(self.cur);
        }
        self.cells[c as usize].set.clone()
    }
    /// The frame in which this closure is read with these arguments.
    fn frame(&mut self, clo: u32, mut args: Vec<Set>) -> u32 {
        if let Some(&f) = self.frame_ids.get(&(clo, args.clone())) {
            return f;
        }
        let known = self.funs[self.closures[clo as usize].0 as usize].is_loop;
        let n = self.contexts.entry(self.closures[clo as usize].0).or_insert(0);
        *n += 1;
        let f = &self.funs[self.closures[clo as usize].0 as usize];
        let small = f.body.len() <= 6 && !f.body.iter().any(|s| matches!(s, Stmt::Each { .. }));
        let most = match (known, small, f.lang) {
            (true, ..) => self.limits.elements,
            (_, true, _) => self.limits.small,
            _ => self.limits.contexts,
        };
        let mut merged = self.frames.get(self.closures[clo as usize].1 as usize).is_some_and(|p| p.merged);
        if *n > most {
            merged = true;
            // Too many different calls, or one that calls itself with ever more text: from here on all are read as one, and
            // since their texts are no longer told apart they count as unknown.
            let cpp = f.lang == Lang::Cpp;
            for a in &mut args {
                if cpp {
                    self.blur(a);
                } else if a.iter().any(|v| matches!(v, V::Str(_))) {
                    a.retain(|v| !matches!(v, V::Str(_)));
                    join(a, &[V::Unk]);
                }
            }
            if let Some(&f) = self.shared.get(&clo) {
                let (base, params) = (
                    self.frames[f as usize].base,
                    self.funs[self.closures[clo as usize].0 as usize].params as usize,
                );
                for (i, a) in args.iter().enumerate().take(params) {
                    self.add(base + i as u32, a);
                }
                return f;
            }
            self.shared.insert(clo, self.frames.len() as u32);
        }
        let (fun, parent) = self.closures[clo as usize];
        let (slots, params, vararg, is_loop) = {
            let f = &self.funs[fun as usize];
            (f.slots, f.params as usize, f.vararg, f.is_loop)
        };
        let base = self.cells.len() as u32;
        for _ in 0..slots {
            self.cell();
        }
        let rets = self.cells.len() as u32;
        for _ in 0..RETS {
            self.cell();
        }
        self.called.insert(clo);
        let id = self.frames.len() as u32;
        let ret_frame = if is_loop { self.frames[parent as usize].ret_frame } else { id };
        self.frames.push(Frame { clo, base, rets, ret_frame, parent, waits: false, read: false, merged });
        for (i, a) in args.iter().enumerate() {
            if i < params {
                self.add(base + i as u32, a);
            } else if let Some(v) = vararg {
                self.add(base + v, a);
            }
        }
        self.frame_ids.insert((clo, args), id);
        self.again(id);
        id
    }
    pub fn start(&mut self, clo: u32, args: Vec<Set>) -> u32 {
        self.frame(clo, args)
    }
    /// What a function gives back, over all its readings.
    pub fn returned_by(&self, clo: u32) -> Set {
        let mut out = vec![];
        for f in self.frames.iter().filter(|f| f.clo == clo) {
            join(&mut out, self.value(f.rets));
        }
        out
    }
    fn up(&self, mut n: u16) -> u32 {
        let mut f = self.cur;
        while n > 0 {
            f = self.frames[f as usize].parent;
            n -= 1;
        }
        f
    }

    /// The names a key may be, each with the place where it is written.
    fn keys(&mut self, k: &Set) -> (Vec<(Sym, Site)>, bool) {
        let mut out = vec![];
        let mut any = k.is_empty();
        for v in k {
            match v {
                V::Str(s) => match self.text(*s) {
                    Some(t) => {
                        let at = self.strs[*s as usize]
                            .iter()
                            .find_map(|p| if let Piece::Lit(_, at) = p { Some(*at) } else { None });
                        out.push((self.syms.id(&t), at.unwrap_or(Site { file: 0, line: 0 })));
                    }
                    None => any = true,
                },
                _ => any = true,
            }
        }
        (out, any)
    }
    fn get(&mut self, t: u32, key: Sym, depth: u32) -> Set {
        let shape = self.tabs[t as usize].shape;
        self.read(shape);
        let mut out = match self.tabs[t as usize].fields.get(&key) {
            Some(&c) => self.read(c),
            None => vec![],
        };
        if out.is_empty()
            && let Some(ty) = self.tabs[t as usize].ty
            && let Some(&c) = self.methods.get(&(ty, key))
        {
            out = self.read(c);
        }
        if out.is_empty()
            && let Some([ty, _, methods, name, function]) = self.object
            && self.tabs[t as usize].ty == Some(ty)
            && depth < 4
            && ![methods, name].contains(&key)
        {
            for l in self.get(t, methods, 9) {
                let V::Tab(l) = l else { continue };
                for (_, each) in self.elements(l) {
                    for m in each {
                        let V::Tab(m) = m else { continue };
                        let n = self.get(m, name, 9);
                        if self.keys(&n).0.iter().any(|k| k.0 == key) {
                            let f = self.get(m, function, 9);
                            join(&mut out, &f);
                        }
                    }
                }
            }
        }
        if out.is_empty() && depth < 4 {
            let m = self.read(self.tabs[t as usize].meta);
            for v in m {
                if let V::Tab(p) = v {
                    let g = self.get(p, key, depth + 1);
                    join(&mut out, &g);
                }
            }
        }
        out
    }
    fn elements(&mut self, t: u32) -> Vec<(Sym, Set)> {
        let shape = self.tabs[t as usize].shape;
        self.read(shape);
        let f: Vec<_> = self.tabs[t as usize].fields.iter().map(|(k, c)| (*k, *c)).collect();
        f.into_iter().map(|(k, c)| (k, self.read(c))).collect()
    }

    fn eval(&mut self, e: E) -> Set {
        // The node list never changes while values are followed.
        let node: *const Node = &self.nodes[e as usize];
        match unsafe { &*node } {
            Node::Str(s) => {
                if let Some(o) = &mut self.seen {
                    o.strings.insert(*s);
                }
                vec![V::Str(*s)]
            }
            Node::Other => vec![V::Other],
            Node::Unknown => vec![V::Unk],
            Node::Var(up, slot) => {
                let f = self.up(*up);
                self.read(self.frames[f as usize].base + slot)
            }
            Node::Name(n) => {
                let l = self.names[*n as usize].clone();
                let mut out = vec![];
                for c in l {
                    let s = self.read(c);
                    join(&mut out, &s);
                }
                out
            }
            Node::Fun(f) => {
                let c = self.closure(*f, self.cur);
                vec![V::Fn(c)]
            }
            Node::Any(l) => {
                let mut out = vec![];
                for x in l {
                    let s = self.eval(*x);
                    join(&mut out, &s);
                }
                out
            }
            Node::Seq(l) => {
                for x in l {
                    self.eval(*x);
                }
                vec![V::Other]
            }
            Node::Nth(c, n) => self.many(*c).get(*n).cloned().unwrap_or_default(),
            Node::Cat(parts) => self.cat(parts),
            Node::New { items, site, ty } => self.make(e, items, *site, *ty),
            Node::Get(b, k, site) => {
                let base = self.eval(*b);
                let key = self.eval(*k);
                self.index(&base, &key, *site)
            }
            Node::Call { .. } => self.many(e).first().cloned().unwrap_or_default(),
        }
    }
    /// All results of a call. It is read once in each reading of the function it stands in, however often its value is asked for.
    fn many(&mut self, e: E) -> Rc<Vec<Set>> {
        if let Some(r) = self.memo.get(&e) {
            return r.clone();
        }
        let node: *const Node = &self.nodes[e as usize];
        let r = match unsafe { &*node } {
            Node::Call { f, me, args, site } => self.call(e, *f, *me, args, *site),
            _ => vec![self.eval(e), vec![V::Other]],
        };
        let r = Rc::new(r);
        self.memo.insert(e, r.clone());
        r
    }
    fn cat(&mut self, parts: &[E]) -> Set {
        let mut all: Vec<Vec<Piece>> = vec![vec![]];
        for p in parts {
            let s = self.eval(*p);
            let mut opts: Vec<Vec<Piece>> = vec![];
            for v in &s {
                if let V::Str(i) = v {
                    if let Some(o) = &mut self.seen {
                        o.parts.insert(*i);
                    }
                    opts.push(self.strs[*i as usize].clone());
                } else {
                    let h = vec![Piece::Hole];
                    if !opts.contains(&h) {
                        opts.push(h);
                    }
                }
            }
            if opts.is_empty() {
                opts.push(vec![Piece::Hole]);
            }
            if all.len() * opts.len() > MAX_STRINGS {
                return vec![V::Unk];
            }
            all = all
                .iter()
                .flat_map(|a| opts.iter().map(move |o| [a.as_slice(), o.as_slice()].concat()))
                .collect();
        }
        let mut out = vec![];
        for mut a in all {
            a.dedup_by(|x, y| *x == Piece::Hole && *y == Piece::Hole);
            // A text that holds what is written in one place again and again grows in a loop: nobody knows it beforehand.
            let grows = a.len() > 6
                && a.iter()
                    .filter(|p| matches!(p, Piece::Lit(..)))
                    .any(|p| a.iter().filter(|q| *q == p).count() > 2);
            if grows || a.len() > 400 || a.iter().all(|p| *p == Piece::Hole) {
                join(&mut out, &[V::Unk]);
                continue;
            }
            let i = self.string(a);
            if let Some(o) = &mut self.seen {
                o.strings.insert(i);
            }
            join(&mut out, &[V::Str(i)]);
        }
        out
    }
    fn make(&mut self, e: E, items: &[Item], site: Site, ty: Option<Sym>) -> Set {
        let t = match self.tab_ids.get(&(e, self.cur)) {
            Some(&t) => t,
            None => {
                // One table for each reading, up to a limit; then one for all further readings, whose texts are unknown.
                let f = &self.funs[self.closures[self.frames[self.cur as usize].clo as usize].0 as usize];
                let most = match f.lang {
                    Lang::Cpp if f.body.len() <= 6 => self.limits.small,
                    Lang::Cpp => self.limits.elements,
                    _ => self.limits.tables,
                };
                let made = self.made.entry(e).or_insert((0, None));
                made.0 += 1;
                let t = match *made {
                    (n, Some(t)) if n > most => t,
                    (n, _) => {
                        let t = self.table(site, ty);
                        self.tabs[t as usize].many = n >= most || self.frames[self.cur as usize].merged;
                        self.made.insert(e, (n, Some(t)));
                        t
                    }
                };
                self.tab_ids.insert((e, self.cur), t);
                t
            }
        };
        let mut n = 0;
        for i in items {
            match i {
                Item::Pos(x) => {
                    n += 1;
                    let v = self.eval(*x);
                    let k = self.syms.id(&format!("#{n}"));
                    self.put(t, k, &v, site, site);
                }
                Item::Named(k, s, x) => {
                    let v = self.eval(*x);
                    self.put(t, *k, &v, *s, *s);
                }
                Item::Keyed(k, x) => {
                    let k = self.eval(*k);
                    let v = self.eval(*x);
                    self.store(&[V::Tab(t)], &k, &v, site);
                }
            }
        }
        vec![V::Tab(t)]
    }
    fn store(&mut self, base: &[V], key: &Set, val: &Set, site: Site) {
        let (keys, any) = self.keys(key);
        for b in base {
            if let V::Tab(t) = b {
                for (k, named) in &keys {
                    self.put(*t, *k, val, *named, site);
                }
                if any {
                    self.put(*t, self.star, val, site, site);
                }
            }
        }
    }
    fn index(&mut self, base: &Set, key: &Set, site: Site) -> Set {
        let (keys, any) = self.keys(key);
        let mut out = vec![];
        for b in base {
            match b {
                V::Tab(t) => {
                    for (k, _) in &keys {
                        let v = self.get(*t, *k, 0);
                        if let Some(o) = &mut self.seen {
                            o.gets.insert((site, *t, *k));
                        }
                        join(&mut out, &v);
                        let v = self.get(*t, self.star, 0);
                        join(&mut out, &v);
                    }
                    if any {
                        let star = self.star;
                        if let Some(o) = &mut self.seen {
                            o.gets.insert((site, *t, star));
                        }
                        for (k, v) in self.elements(*t) {
                            // Any item of a list may be meant. Which field of a record is, nobody knows:
                            // its texts and the host's functions are not handed on.
                            if self.syms.get(k).starts_with('#') {
                                join(&mut out, &v);
                            } else {
                                let mut v = v;
                                self.blur(&mut v);
                                join(&mut out, &v);
                            }
                        }
                    }
                }
                // A function held as a value answers for itself: `function.call`, `held.second`.
                V::Fn(_) => {
                    join(&mut out, &[*b]);
                }
                V::Str(_) => {
                    for (k, _) in &keys {
                        let b = match self.syms.get(*k) {
                            "gsub" => Builtin::Gsub,
                            "format" => Builtin::Format,
                            _ => Builtin::Opaque,
                        };
                        join(&mut out, &[V::Builtin(b)]);
                    }
                }
                V::Unk => {
                    join(&mut out, &[V::Unk]);
                }
                V::Other | V::Builtin(_) => {}
            }
        }
        if let Some(seen) = &mut self.seen
            && (base.is_empty() || base.contains(&V::Unk))
        {
            seen.open_gets.extend(keys.iter().map(|k| (site, k.0)));
        }
        out
    }
    /// Whether these are the words of the one command that says where the checkout is: git's `rev-parse --show-toplevel`.
    fn asks_root(&mut self, given: &Set, depth: u32) -> bool {
        for v in given {
            let V::Tab(t) = v else { continue };
            let items = self.elements(*t);
            let words: Vec<String> =
                items
                    .iter()
                    .map(|(_, v)| {
                        if let [V::Str(s)] = v[..] { self.text(s).unwrap_or_default() } else { String::new() }
                    })
                    .collect();
            if words == ["rev-parse", "--show-toplevel"] {
                return true;
            }
            if depth < 1 && items.iter().any(|(_, v)| self.asks_root(v, depth + 1)) {
                return true;
            }
        }
        false
    }
    fn call(&mut self, e: E, f: E, me: Option<E>, args: &[E], site: Site) -> Vec<Set> {
        let mut callee = self.eval(f);
        let mut a: Vec<Set> = vec![];
        if let Some(m) = me {
            let m = self.eval(m);
            a.push(m);
        }
        for (i, x) in args.iter().enumerate() {
            if i + 1 == args.len() && matches!(self.nodes[*x as usize], Node::Call { .. }) {
                let r = self.many(*x);
                a.push(r[0].clone());
                a.extend(r[1..].iter().take_while(|v| !v.is_empty()).cloned());
            } else {
                let v = self.eval(*x);
                a.push(v);
            }
        }
        if (callee.is_empty() || callee == [V::Unk])
            && let Node::Get(_, k, at) = &self.nodes[f as usize]
            && let Node::Str(k) = &self.nodes[*k as usize]
            && let Some(k) = self.text(*k)
        {
            let at = *at;
            let k = self.syms.id(&k);
            if let Some(o) = &mut self.seen {
                o.open_calls.insert((at, k));
            }
            if let Some(&c) = self.held.get(&k) {
                let h = self.read(c);
                join(&mut callee, &h);
            }
        }
        // A registered function is a small structure around the function itself.
        if let Some(field) = self.function_field {
            let held: Vec<u32> =
                callee.iter().filter_map(|v| if let V::Tab(t) = v { Some(*t) } else { None }).collect();
            for t in held {
                let g = self.get(t, field, 0);
                join(&mut callee, &g);
            }
        }
        let mut out: Vec<Set> = vec![vec![]; RETS];
        for c in callee.clone() {
            match c {
                V::Fn(clo) => {
                    let fun = self.closures[clo as usize].0;
                    if let Some(o) = &mut self.seen {
                        o.calls.insert((site, fun));
                        if self.watch.contains(&fun) {
                            o.call_args.push((site, c, a.clone()));
                        }
                    }
                    if let Some(which) = self.readers.get(&fun).cloned() {
                        // A script's call reaches the reader through its binding: the key is the script's own argument.
                        let keys = self.key_of(&which, &a);
                        if keys.is_empty()
                            && let Some(o) = &mut self.seen
                        {
                            o.open_settings.insert(site);
                        }
                        for k in keys {
                            let to = self
                                .text(k)
                                .and_then(|t| self.find_setting.clone().and_then(|f| f(&t)))
                                .and_then(|d| self.settings.get(&d).copied());
                            if let Some(t) = to {
                                join(&mut out[0], &[V::Tab(t)]);
                            } else {
                                join(&mut out[0], &[V::Unk]);
                            }
                            if let Some(o) = &mut self.seen {
                                o.settings.insert((k, to));
                            }
                        }
                        continue;
                    }
                    if self.root_functions.contains(&fun) {
                        let r = self.string(vec![Piece::Root]);
                        join(&mut out[0], &[V::Str(r)]);
                        continue;
                    }
                    if let Some(&field) = self.runs.get(&fun)
                        && a.first().is_some_and(|a| self.asks_root(a, 0))
                    {
                        let t = match self.tab_ids.get(&(e, self.cur)) {
                            Some(&t) => t,
                            None => {
                                let t = self.table(site, None);
                                self.tab_ids.insert((e, self.cur), t);
                                t
                            }
                        };
                        let r = self.string(vec![Piece::Root]);
                        self.put(t, field, &[V::Str(r)], site, site);
                        self.put(t, self.star, &[V::Unk], site, site);
                        join(&mut out[0], &[V::Tab(t)]);
                        continue;
                    }
                    let same = self.funs[fun as usize].lang
                        == self.funs[self.closures[self.frames[self.cur as usize].clo as usize].0 as usize]
                            .lang;
                    let given = if same {
                        a.clone()
                    } else {
                        // Another language's arguments arrive wrapped: what it does with them is not followed.
                        vec![vec![V::Unk]; self.funs[fun as usize].params as usize]
                    };
                    let fr = self.frame(clo, given);
                    self.enter(fr);
                    let rets = self.frames[fr as usize].rets;
                    for (n, o) in out.iter_mut().enumerate() {
                        let v = self.read(rets + n as u32);
                        join(o, &v);
                    }
                    if !same {
                        join(&mut out[0], &[V::Unk]);
                    }
                }
                V::Builtin(b) => self.builtin(b, e, &a, site, &mut out),
                V::Unk => {
                    for o in &mut out {
                        join(o, &[V::Unk]);
                    }
                }
                V::Tab(_) | V::Str(_) | V::Other => {}
            }
        }
        if callee.is_empty() {
            for o in &mut out {
                join(o, &[V::Unk]);
            }
        }
        out
    }
    /// The keys a reader is asked for: its arguments joined by dots.
    fn key_of(&mut self, which: &[usize], a: &[Set]) -> Vec<u32> {
        let mut all: Vec<Vec<Piece>> = vec![vec![]];
        for (n, i) in which.iter().enumerate() {
            let opts: Vec<Vec<Piece>> = a
                .get(*i)
                .map(|s| {
                    s.iter()
                        .filter_map(|v| {
                            if let V::Str(s) = v { Some(self.strs[*s as usize].clone()) } else { None }
                        })
                        .collect()
                })
                .unwrap_or_default();
            if n > 0 {
                let dot = self.syms.id(".");
                for p in &mut all {
                    if let Some(at) =
                        p.iter().rev().find_map(|x| if let Piece::Lit(_, at) = x { Some(*at) } else { None })
                    {
                        p.push(Piece::Lit(dot, at));
                    }
                }
            }
            all = all
                .iter()
                .flat_map(|x| opts.iter().map(move |o| [x.as_slice(), o.as_slice()].concat()))
                .collect();
            if all.len() > MAX_STRINGS {
                return vec![];
            }
        }
        all.into_iter().filter(|p| !p.is_empty()).map(|p| self.string(p)).collect()
    }
    fn builtin(&mut self, b: Builtin, e: E, a: &[Set], site: Site, out: &mut [Set]) {
        let first = a.first().cloned().unwrap_or_default();
        match b {
            Builtin::Same => {
                for (o, x) in out.iter_mut().zip(a) {
                    join(o, x);
                }
            }
            Builtin::Opaque => {
                join(&mut out[0], &[V::Unk]);
            }
            Builtin::Native => {
                if let Some(o) = &mut self.seen {
                    o.call_args.push((site, V::Builtin(b), a.to_vec()));
                }
            }
            Builtin::Install => {
                for s in a {
                    for t in s {
                        let V::Tab(t) = t else { continue };
                        for (k, v) in self.elements(*t) {
                            let c = self.global(k);
                            self.add(c, &v);
                            if !self.installed.contains(&(k, *t)) {
                                self.installed.push((k, *t));
                            }
                        }
                    }
                }
            }
            Builtin::Require => {
                for v in &first {
                    let t = if let V::Str(s) = v { self.text(*s) } else { None };
                    let clos = t
                        .map(|t| self.syms.id(&t))
                        .and_then(|k| self.modules.get(&k).cloned())
                        .unwrap_or_default();
                    if clos.len() != 1 {
                        join(&mut out[0], &[V::Unk]);
                    }
                    if let [c] = clos[..] {
                        let fr = self.frame(c, vec![]);
                        self.enter(fr);
                        let r = self.read(self.frames[fr as usize].rets);
                        join(&mut out[0], &r);
                    }
                }
            }
            Builtin::Format => {
                for v in &first {
                    let V::Str(s) = v else {
                        join(&mut out[0], &[V::Unk]);
                        continue;
                    };
                    let mut pieces = vec![];
                    let mut n = 0;
                    for p in self.strs[*s as usize].clone() {
                        let Piece::Lit(t, at) = p else {
                            pieces.push(p);
                            continue;
                        };
                        let t = self.syms.get(t).to_string();
                        let mut rest = t.as_str();
                        while let Some(i) = rest.find('%') {
                            if i > 0 {
                                let l = self.syms.id(&rest[..i]);
                                pieces.push(Piece::Lit(l, at));
                            }
                            let spec = rest[i + 1..]
                                .find(|c: char| c.is_ascii_alphabetic() || c == '%')
                                .map_or(rest.len(), |j| i + 1 + j + 1);
                            let code = &rest[i..spec];
                            if code == "%%" {
                                let l = self.syms.id("%");
                                pieces.push(Piece::Lit(l, at));
                            } else {
                                n += 1;
                                match a.get(n).map(|v| v.as_slice()) {
                                    Some([V::Str(x)]) if code == "%s" => {
                                        pieces.extend(self.strs[*x as usize].clone())
                                    }
                                    _ => pieces.push(Piece::Hole),
                                }
                            }
                            rest = &rest[spec..];
                        }
                        if !rest.is_empty() {
                            let l = self.syms.id(rest);
                            pieces.push(Piece::Lit(l, at));
                        }
                    }
                    let i = self.string(pieces);
                    if let Some(o) = &mut self.seen {
                        o.strings.insert(i);
                    }
                    join(&mut out[0], &[V::Str(i)]);
                }
            }
            Builtin::Gsub => {
                // Turning backslashes into slashes leaves a path what it was; any other replacement is not followed.
                let slashes = a.get(1).is_some_and(|p| matches!(p[..], [V::Str(s)] if self.text(s).is_some_and(|t| t == "\\" || t == "[/\\]" || t == "\\\\")))
                    && a.get(2).is_some_and(|p| matches!(p[..], [V::Str(s)] if self.text(s).is_some_and(|t| t == "/")));
                // Nor does taking the blanks and line ends around it away.
                let trims = a.get(1).is_some_and(|p| matches!(p[..], [V::Str(s)] if self.text(s).is_some_and(|t| ["^%s+", "^%s*", "%s+$", "%s*$", "[\r\n]+$", "[\n\r]+$", "\n$", "\n+$", "\r"].contains(&t.as_str()))))
                    && a.get(2).is_some_and(|p| matches!(p[..], [V::Str(s)] if self.text(s).is_some_and(|t| t.is_empty())));
                if slashes || trims {
                    join(&mut out[0], &first);
                } else {
                    join(&mut out[0], &[V::Unk]);
                }
            }
            Builtin::Insert => {
                if let Some(v) = a.last().filter(|_| a.len() > 1).cloned() {
                    let star = self.star;
                    for t in &first {
                        if let V::Tab(t) = t {
                            self.put(*t, star, &v, site, site);
                        }
                    }
                }
            }
            Builtin::Unpack => {
                for t in &first {
                    if let V::Tab(t) = t {
                        for (k, v) in self.elements(*t) {
                            // Each item to its own place; one whose number isn't known may be any of them.
                            match self.syms.get(k).strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
                                Some(n) => {
                                    if let Some(o) = out.get_mut(n.wrapping_sub(1)) {
                                        join(o, &v);
                                    }
                                }
                                None if k == self.star => {
                                    for o in out.iter_mut() {
                                        join(o, &v);
                                    }
                                }
                                None => {}
                            }
                        }
                    }
                }
            }
            Builtin::SetMeta => {
                let index = self.syms.id("__index");
                for m in a.get(1).cloned().unwrap_or_default() {
                    if let V::Tab(m) = m {
                        let p = self.get(m, index, 0);
                        for t in &first {
                            if let V::Tab(t) = t {
                                let c = self.tabs[*t as usize].meta;
                                self.add(c, &p);
                            }
                        }
                    }
                }
                join(&mut out[0], &first);
            }
            Builtin::Pcall => {
                let cur_lang =
                    |s: &Self| s.funs[s.closures[s.frames[s.cur as usize].clo as usize].0 as usize].lang;
                join(&mut out[0], &[V::Other]);
                for f in &first {
                    if let V::Fn(clo) = f
                        && self.funs[self.closures[*clo as usize].0 as usize].lang == cur_lang(self)
                    {
                        let fr = self.frame(*clo, a[1..].to_vec());
                        self.enter(fr);
                        let rets = self.frames[fr as usize].rets;
                        for (n, o) in out.iter_mut().enumerate().take(RETS).skip(1) {
                            let v = self.read(rets + n as u32 - 1);
                            join(o, &v);
                        }
                    }
                }
                join(&mut out[1], &[V::Unk]);
            }
            Builtin::Join => {
                let slash = self.syms.id("/");
                let at = Site { file: site.file, line: site.line };
                let mut parts: Vec<E> = vec![];
                let _ = e;
                let mut all: Vec<Vec<Piece>> = vec![vec![]];
                for (n, s) in a.iter().enumerate() {
                    let mut opts: Vec<Vec<Piece>> = vec![];
                    for v in s {
                        if let V::Str(i) = v {
                            if let Some(o) = &mut self.seen {
                                o.parts.insert(*i);
                            }
                            opts.push(self.strs[*i as usize].clone());
                        } else {
                            opts.push(vec![Piece::Hole]);
                        }
                    }
                    if opts.is_empty() {
                        opts.push(vec![Piece::Hole]);
                    }
                    if n > 0 {
                        for o in &mut opts {
                            o.insert(0, Piece::Lit(slash, at));
                        }
                    }
                    if all.len() * opts.len() > MAX_STRINGS {
                        join(&mut out[0], &[V::Unk]);
                        return;
                    }
                    all = all
                        .iter()
                        .flat_map(|a| opts.iter().map(move |o| [a.as_slice(), o.as_slice()].concat()))
                        .collect();
                }
                parts.clear();
                for p in all {
                    let i = self.string(p);
                    if let Some(o) = &mut self.seen {
                        o.strings.insert(i);
                    }
                    join(&mut out[0], &[V::Str(i)]);
                }
            }
        }
    }

    /// A call met for the first time is read at once, so that what it gives back is there for the one who asked.
    fn enter(&mut self, f: u32) {
        if !self.frames[f as usize].read && self.depth < 400 && self.seen.is_none() {
            let cur = self.cur;
            self.depth += 1;
            self.run_frame(f);
            self.depth -= 1;
            self.cur = cur;
        }
    }
    fn run_frame(&mut self, f: u32) {
        let around = std::mem::take(&mut self.memo);
        self.read_frame(f);
        self.memo = around;
    }
    fn read_frame(&mut self, f: u32) {
        self.cur = f;
        self.frames[f as usize].read = true;
        self.frames[f as usize].waits = false;
        let clo = self.frames[f as usize].clo;
        let fun = self.closures[clo as usize].0 as usize;
        let body: *const Vec<Stmt> = &self.funs[fun].body;
        let defaults: *const Vec<Option<E>> = &self.funs[fun].defaults;
        for (i, d) in unsafe { &*defaults }.iter().enumerate() {
            let c = self.frames[f as usize].base + i as u32;
            if let Some(d) = d
                && self.cells[c as usize].set.is_empty()
            {
                let v = self.eval(*d);
                self.add(c, &v);
            }
        }
        for s in unsafe { &*body } {
            match s {
                Stmt::Set(up, slot, e) => {
                    let v = self.eval(*e);
                    let c = self.frames[self.up(*up) as usize].base + slot;
                    self.add(c, &v);
                }
                Stmt::SetName(n, e) => {
                    let v = self.eval(*e);
                    for c in self.names[*n as usize].clone() {
                        self.add(c, &v);
                    }
                }
                Stmt::Put { base, key, val, site } => {
                    let b = self.eval(*base);
                    let k = self.eval(*key);
                    let v = self.eval(*val);
                    self.store(&b, &k, &v, *site);
                }
                Stmt::Do(e) => {
                    self.eval(*e);
                }
                Stmt::Ret(l) => {
                    let rets = self.frames[self.frames[f as usize].ret_frame as usize].rets;
                    for (i, e) in l.iter().enumerate() {
                        let v = self.eval(*e);
                        self.add(rets + i.min(RETS - 1) as u32, &v);
                        if i + 1 == l.len() && matches!(self.nodes[*e as usize], Node::Call { .. }) {
                            let r = self.many(*e);
                            for n in 1..RETS.saturating_sub(i) {
                                self.add(rets + (i + n) as u32, &r[n]);
                            }
                        }
                    }
                }
                Stmt::Each { over, body, items } => {
                    let o = self.eval(*over);
                    let clo = self.closure(*body, f);
                    if o.is_empty() || o.contains(&V::Unk) {
                        let fr = self.frame(clo, vec![vec![V::Unk], vec![V::Unk]]);
                        self.enter(fr);
                    }
                    let many = self.contexts.get(body).is_some_and(|n| *n > self.limits.elements);
                    let mut rest: Set = vec![];
                    for v in o {
                        let V::Tab(t) = v else { continue };
                        for (k, vals) in self.elements(t) {
                            if *items && !self.syms.get(k).starts_with('#') {
                                continue;
                            }
                            if many {
                                join(&mut rest, &vals);
                                continue;
                            }
                            let name = self.syms.get(k).to_string();
                            let key = if name.starts_with('#') {
                                vec![V::Other]
                            } else {
                                let at = self.tabs[t as usize]
                                    .puts
                                    .get(&k)
                                    .and_then(|p| p.first())
                                    .map_or(self.tabs[t as usize].site, |p| p.0);
                                let s = self.string(vec![Piece::Lit(k, at)]);
                                vec![V::Str(s)]
                            };
                            for x in vals {
                                let fr = self.frame(clo, vec![key.clone(), vec![x]]);
                                self.enter(fr);
                            }
                        }
                    }
                    if !rest.is_empty() {
                        let fr = self.frame(clo, vec![vec![V::Unk], rest]);
                        self.enter(fr);
                    }
                }
            }
        }
    }

    fn settle(&mut self) {
        while let Some(f) = self.queue.pop_front() {
            // It may have been read since it was put here.
            if !self.frames[f as usize].waits {
                continue;
            }
            self.run_frame(f);
        }
    }
    /// Follows everything to its end. A function nobody calls is read once, with arguments nobody knows.
    /// `open`: also those of C++ that nothing followed here calls.
    pub fn solve(&mut self, open: bool, given: &[(Sym, u32)]) {
        loop {
            self.settle();
            let mut more = false;
            // The host calls a function that a script's file gives back, with a value a C++ function made.
            for (export, maker) in given {
                let made = self.frame(
                    *maker,
                    vec![vec![V::Unk]; self.funs[self.closures[*maker as usize].0 as usize].params as usize],
                );
                self.enter(made);
                // What it gives back when it fails never reaches a script.
                let args = vec![
                    self.value(self.frames[made as usize].rets)
                        .iter()
                        .copied()
                        .filter(|v| matches!(v, V::Tab(_)))
                        .collect::<Set>(),
                ];
                let files: Vec<u32> = self.handed.iter().copied().collect();
                for m in files {
                    let f = self.frame(m, vec![]);
                    for t in self.value(self.frames[f as usize].rets).clone() {
                        let V::Tab(t) = t else { continue };
                        let Some(&c) = self.tabs[t as usize].fields.get(export) else { continue };
                        for v in self.value(c).clone() {
                            if let V::Fn(c) = v {
                                let n = self.frames.len();
                                self.frame(c, args.clone());
                                more |= self.frames.len() > n;
                            }
                        }
                    }
                }
            }
            if more {
                continue;
            }
            for c in 0..self.closures.len() as u32 {
                if !self.called.contains(&c)
                    && self.funs[self.closures[c as usize].0 as usize].holds
                    && (open
                        || self.funs[self.closures[c as usize].0 as usize].lang != Lang::Cpp
                        || self.closures[c as usize].1 != NONE
                        || self.starts.contains(&self.closures[c as usize].0))
                {
                    let n = self.funs[self.closures[c as usize].0 as usize].params as usize;
                    self.frame(c, vec![vec![V::Unk]; n]);
                    more = true;
                }
            }
            if !more {
                break;
            }
        }
        // One more pass over the settled values, this time noting what is read and called where.
        self.seen = Some(Seen::default());
        for i in 0..self.frames.len() as u32 {
            self.run_frame(i);
        }
    }
    pub fn none() -> u32 {
        NONE
    }
}
