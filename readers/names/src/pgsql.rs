//! What a statement for Postgres creates, reads and writes, from the parser's own tree. Columns are looked up as Postgres does it:
//! by the name a table has in the statement, from the innermost query outwards. The bodies of functions are read the same way.
use crate::sql::{Place, Text, Tok, tokens};
use forma_postgres as pg;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Schema {
    /// Table to its columns, in small letters; both as every statement of the code together makes them.
    pub tables: BTreeMap<String, BTreeSet<String>>,
    pub functions: BTreeSet<String>,
    /// A trigger's function to the tables it stands on.
    triggers: BTreeMap<String, BTreeSet<String>>,
    /// Tables that have more columns than their statements name.
    pub loose: BTreeSet<String>,
}

#[derive(Default, Debug)]
pub struct Read {
    /// (name, place); a function's name ends in `()`.
    pub offers: BTreeSet<(String, Place)>,
    /// (name, writes, place)
    pub uses: BTreeSet<(String, bool, Place)>,
    /// What stays unknown, with its place.
    pub open: BTreeSet<(String, Place)>,
    /// Tables that no statement of the code makes.
    pub strangers: BTreeSet<String>,
    /// Tables that are made or changed by a text put together at run time.
    pub loose: BTreeSet<String>,
}

#[derive(Clone, Debug)]
enum What {
    Table(String),
    /// A query, a function or a list of values: its columns, when they are known.
    Made(Option<BTreeSet<String>>),
}
#[derive(Default, Debug)]
struct Scope {
    tables: Vec<(String, What)>,
    with: Vec<(String, Option<BTreeSet<String>>)>,
}

const SYSTEM: [&str; 6] = ["ctid", "xmin", "xmax", "tableoid", "cmin", "cmax"];

struct Reader<'a> {
    schema: &'a Schema,
    text: &'a Text,
    /// Where the piece that is being parsed begins in the text, and the piece itself.
    base: usize,
    sql: String,
    /// Bytes put before the piece to make a bare expression a statement.
    ahead: usize,
    scopes: Vec<Scope>,
    /// Variables of the function around the statement, and the function's name.
    vars: BTreeSet<String>,
    function: Option<String>,
    out: Read,
}

fn text_of(v: &Value, k: &str) -> Option<String> {
    v.get(k)?.as_str().map(str::to_string)
}
fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map(|l| l.as_slice()).unwrap_or_default()
}
fn names(l: &[Value]) -> Vec<String> {
    l.iter().filter_map(|n| n.get("String").and_then(|s| text_of(s, "sval"))).collect()
}
fn at(v: &Value) -> Option<usize> {
    v.get("location").and_then(Value::as_u64).map(|n| n as usize)
}

/// The statements of a text: each with its tree, its beginning and its length.
fn statements(tree: &Value, whole: &str) -> Vec<(Value, usize, usize)> {
    list(tree, "stmts")
        .iter()
        .map(|s| {
            let from = s.get("stmt_location").and_then(Value::as_u64).unwrap_or(0) as usize;
            let len = s.get("stmt_len").and_then(Value::as_u64).map_or(whole.len() - from, |n| n as usize);
            (s.get("stmt").cloned().unwrap_or(Value::Null), from, len)
        })
        .collect()
}

/// Reads all statements of a text. The first error is given back when Postgres refuses it.
pub fn read(schema: &Schema, text: &Text) -> Result<Read, String> {
    let whole = text.whole().ok_or("not all of it is known")?;
    let tree = pg::parse(&whole)?;
    let mut r = Reader {
        schema,
        text,
        base: 0,
        sql: whole.clone(),
        ahead: 0,
        scopes: vec![],
        vars: BTreeSet::new(),
        function: None,
        out: Read::default(),
    };
    for (s, from, len) in statements(&tree, &whole) {
        r.statement(&s);
        r.body(&s, &whole, from, len);
    }
    Ok(r.out)
}

impl Schema {
    /// Takes over what a text makes. Texts are given in the order in which they run.
    pub fn learn(&mut self, text: &Text) {
        let Some(whole) = text.whole() else { return };
        let Ok(tree) = pg::parse(&whole) else { return };
        for (s, _, _) in statements(&tree, &whole) {
            self.statement(&s);
        }
    }
    fn table(&mut self, name: &str) -> &mut BTreeSet<String> {
        self.tables.entry(name.to_string()).or_default()
    }
    fn statement(&mut self, s: &Value) {
        let Some((kind, v)) = s.as_object().and_then(|o| o.iter().next()) else { return };
        let rel = |v: &Value, k: &str| v.get(k).and_then(|r| text_of(r, "relname"));
        match kind.as_str() {
            "CreateStmt" => {
                if let Some(t) = rel(v, "relation") {
                    let cols: Vec<String> = list(v, "tableElts")
                        .iter()
                        .filter_map(|e| e.get("ColumnDef").and_then(|c| text_of(c, "colname")))
                        .collect();
                    let more = list(v, "tableElts").iter().any(|e| e.get("TableLikeClause").is_some())
                        || ["inhRelations", "partbound", "ofTypename"].iter().any(|k| v.get(k).is_some());
                    if more {
                        self.loose.insert(t.clone());
                    }
                    self.table(&t).extend(cols);
                }
            }
            "AlterTableStmt" => {
                if let Some(t) = rel(v, "relation") {
                    let cols: Vec<String> = list(v, "cmds")
                        .iter()
                        .filter_map(|c| {
                            c.get("AlterTableCmd")?
                                .get("def")?
                                .get("ColumnDef")
                                .and_then(|c| text_of(c, "colname"))
                        })
                        .collect();
                    if !cols.is_empty() {
                        self.table(&t).extend(cols);
                    }
                }
            }
            "RenameStmt" => {
                let (Some(t), Some(new)) = (rel(v, "relation"), text_of(v, "newname")) else { return };
                match text_of(v, "renameType").as_deref() {
                    Some("OBJECT_COLUMN") => {
                        self.table(&t).insert(new);
                    }
                    Some("OBJECT_TABLE" | "OBJECT_VIEW") => {
                        let old = self.tables.get(&t).cloned().unwrap_or_default();
                        self.table(&new).extend(old);
                        // From here on both names stand for the columns that either is given.
                        self.loose.extend([t, new]);
                    }
                    _ => {}
                }
            }
            "ViewStmt" | "CreateTableAsStmt" => {
                let t = if kind == "ViewStmt" {
                    rel(v, "view")
                } else {
                    v.get("into").and_then(|i| rel(i, "rel"))
                };
                if let (Some(t), Some(q)) = (t, v.get("query")) {
                    let given = names(list(v, "aliases"));
                    let empty = Text(vec![]);
                    let mut r = Reader {
                        schema: self,
                        text: &empty,
                        base: 0,
                        sql: String::new(),
                        ahead: 0,
                        scopes: vec![Scope::default()],
                        vars: BTreeSet::new(),
                        function: None,
                        out: Read::default(),
                    };
                    let cols = r.columns(q);
                    if cols.is_none() && given.is_empty() {
                        self.loose.insert(t.clone());
                    }
                    let cols = cols.unwrap_or_default();
                    self.table(&t).extend(if given.is_empty() { cols } else { given.into_iter().collect() });
                }
            }
            "CreateFunctionStmt" => {
                if let Some(n) = names(list(v, "funcname")).pop() {
                    self.functions.insert(n);
                }
            }
            "CreateTrigStmt" => {
                if let (Some(t), Some(f)) = (rel(v, "relation"), names(list(v, "funcname")).pop()) {
                    self.triggers.entry(f).or_default().insert(t);
                }
            }
            _ => {}
        }
    }
}

impl Reader<'_> {
    fn place(&self, offset: usize) -> Place {
        self.text
            .at(self.base + offset.saturating_sub(self.ahead))
            .cloned()
            .unwrap_or(Place { file: String::new(), line: 0 })
    }
    /// The place of a word from an offset on, for nodes that carry none of their own.
    fn word(&self, name: &str, from: usize) -> Place {
        let hit = tokens(self.sql.get(from..).unwrap_or(""))
            .into_iter()
            .find(|t| matches!(&t.1, Tok::Word(w) if w.eq_ignore_ascii_case(name)));
        self.place(from + hit.map_or(0, |h| h.0))
    }
    fn table(&mut self, name: &str, writes: bool, p: Place) {
        if name.starts_with("pg_") || p.file.is_empty() && p.line == 0 {
            return;
        }
        if !self.schema.tables.contains_key(name) {
            self.out.strangers.insert(name.to_string());
        }
        self.out.uses.insert((name.to_string(), writes, p));
    }
    fn column(&mut self, table: &str, name: &str, writes: bool, p: Place) {
        // Every table has these.
        if table.starts_with("pg_") || SYSTEM.contains(&name) {
            return;
        }
        self.out.uses.insert((format!("{table}.{name}"), writes, p));
    }
    /// A table named in the statement: its name there, and what it is.
    fn relation(&mut self, v: &Value, writes: bool) -> Option<(String, What)> {
        let name = text_of(v, "relname")?;
        let alias = v.get("alias").and_then(|a| text_of(a, "aliasname")).unwrap_or_else(|| name.clone());
        let schema = text_of(v, "schemaname");
        if schema.is_none()
            && let Some((_, c)) = self.scopes.iter().rev().flat_map(|s| s.with.iter()).find(|w| w.0 == name)
        {
            return Some((alias, What::Made(c.clone())));
        }
        if schema.as_deref().is_some_and(|s| s == "information_schema" || s == "pg_catalog")
            || name.starts_with("pg_")
        {
            return Some((alias, What::Made(None)));
        }
        let p = self.place(at(v).unwrap_or(0));
        self.table(&name, writes, p);
        Some((alias, What::Table(name)))
    }
    fn from(&mut self, v: &Value) {
        let Some((kind, n)) = v.as_object().and_then(|o| o.iter().next()) else { return };
        let alias = |n: &Value| n.get("alias").and_then(|a| text_of(a, "aliasname"));
        let given = |n: &Value| {
            n.get("alias")
                .map(|a| names(list(a, "colnames")))
                .filter(|l| !l.is_empty())
                .map(|l| l.into_iter().collect::<BTreeSet<_>>())
        };
        match kind.as_str() {
            "RangeVar" => {
                if let Some(t) = self.relation(n, false) {
                    self.scopes.last_mut().unwrap().tables.push(t);
                }
            }
            "JoinExpr" => {
                for k in ["larg", "rarg"] {
                    if let Some(x) = n.get(k) {
                        self.from(x);
                    }
                }
                // USING names a column of both sides.
                for c in names(list(n, "usingClause")) {
                    let l: Vec<String> = self
                        .scopes
                        .last()
                        .unwrap()
                        .tables
                        .iter()
                        .filter_map(|t| if let What::Table(t) = &t.1 { Some(t.clone()) } else { None })
                        .collect();
                    for t in l {
                        if self.schema.tables.get(&t).is_some_and(|s| s.contains(&c)) {
                            let p = self.word(&c, 0);
                            self.column(&t, &c, false, p);
                        }
                    }
                }
                if let Some(q) = n.get("quals") {
                    self.walk(q);
                }
            }
            "RangeSubselect" => {
                let q = n.get("subquery").cloned().unwrap_or(Value::Null);
                self.statement(&q);
                let cols = given(n).or_else(|| self.columns(&q));
                self.scopes.last_mut().unwrap().tables.push((alias(n).unwrap_or_default(), What::Made(cols)));
            }
            "RangeFunction" => {
                self.walk(&Value::Array(list(n, "functions").to_vec()));
                let mut cols = given(n);
                let defs: BTreeSet<String> = list(n, "coldeflist")
                    .iter()
                    .filter_map(|c| c.get("ColumnDef").and_then(|c| text_of(c, "colname")))
                    .collect();
                if !defs.is_empty() {
                    cols = Some(defs);
                }
                let mut a = alias(n).unwrap_or_default();
                if a.is_empty()
                    && let Some(f) = find(n, "FuncCall")
                {
                    a = names(list(f, "funcname")).pop().unwrap_or_default();
                }
                // Without names of its own its one column has the name of the function or the alias.
                if cols.is_none() && !a.is_empty() && list(n, "functions").len() == 1 {
                    cols = None;
                }
                self.scopes.last_mut().unwrap().tables.push((a, What::Made(cols)));
            }
            _ => self.walk(v),
        }
    }
    /// The names of a query's results, when all are known.
    fn columns(&mut self, q: &Value) -> Option<BTreeSet<String>> {
        let q = q.get("SelectStmt")?;
        if let Some(l) = q.get("larg") {
            return self.columns(&serde_json::json!({ "SelectStmt": l }));
        }
        if !list(q, "valuesLists").is_empty() {
            let n = list(&q["valuesLists"][0]["List"], "items").len();
            return Some((1..=n).map(|i| format!("column{i}")).collect());
        }
        let mut out = BTreeSet::new();
        for t in list(q, "targetList") {
            let r = t.get("ResTarget")?;
            if let Some(n) = text_of(r, "name") {
                out.insert(n);
                continue;
            }
            let v = r.get("val")?;
            if let Some(c) = v.get("ColumnRef") {
                let f = list(c, "fields");
                if let Some(n) =
                    names(f).pop().filter(|_| f.last().is_some_and(|l| l.get("String").is_some()))
                {
                    out.insert(n);
                    continue;
                }
                // `*`: what its tables hold.
                let q2 = names(f).pop();
                let mut l = vec![];
                collect(&Value::Array(list(q, "fromClause").to_vec()), &mut l);
                for (alias, rel) in l {
                    if q2.as_ref().is_none_or(|q| *q == alias) {
                        out.extend(self.schema.tables.get(&rel?)?.iter().cloned());
                    }
                }
                continue;
            }
            let v = v.get("TypeCast").and_then(|c| c.get("arg")).unwrap_or(v);
            let n = v
                .get("FuncCall")
                .and_then(|f| names(list(f, "funcname")).pop())
                .or_else(|| v.get("ColumnRef").and_then(|c| names(list(c, "fields")).pop()))
                .or_else(|| v.get("CoalesceExpr").map(|_| "coalesce".into()));
            out.insert(n.unwrap_or_else(|| "?column?".into()));
        }
        Some(out)
    }
    fn with(&mut self, v: &Value) {
        let Some(w) = v.get("withClause") else { return };
        let again = w.get("recursive").and_then(Value::as_bool).unwrap_or(false);
        for c in list(w, "ctes") {
            let Some(c) = c.get("CommonTableExpr") else { continue };
            let name = text_of(c, "ctename").unwrap_or_default();
            let q = c.get("ctequery").cloned().unwrap_or(Value::Null);
            let given = names(list(c, "aliascolnames"));
            let cols = if given.is_empty() { self.columns(&q) } else { Some(given.into_iter().collect()) };
            // One that changes rows gives back what it says under RETURNING.
            let cols = cols.or_else(|| {
                let s = q.as_object()?.values().next()?;
                let l: Option<BTreeSet<String>> = returning(s)
                    .iter()
                    .map(|t| {
                        let r = t.get("ResTarget")?;
                        text_of(r, "name")
                            .or_else(|| names(list(r.get("val")?.get("ColumnRef")?, "fields")).pop())
                    })
                    .collect();
                l
            });
            if again {
                self.scopes.last_mut().unwrap().with.push((name.clone(), cols.clone()));
            }
            self.statement(&q);
            self.scopes.last_mut().unwrap().with.push((name, cols));
        }
    }
    fn statement(&mut self, s: &Value) {
        let Some((kind, v)) = s.as_object().and_then(|o| o.iter().next()) else { return };
        let deep = self.scopes.len();
        self.scopes.push(Scope::default());
        let arr = |k: &str| Value::Array(list(v, k).to_vec());
        match kind.as_str() {
            "SelectStmt" => {
                self.with(v);
                for k in ["larg", "rarg"] {
                    if let Some(x) = v.get(k) {
                        self.statement(&serde_json::json!({ "SelectStmt": x }));
                    }
                }
                for f in list(v, "fromClause") {
                    self.from(f);
                }
                for k in ["targetList", "valuesLists", "distinctClause", "windowClause"] {
                    self.walk(&arr(k));
                }
                for k in ["whereClause", "havingClause", "limitCount", "limitOffset"] {
                    if let Some(x) = v.get(k) {
                        self.walk(x);
                    }
                }
                // A name given to a result is meant before a column of the same name.
                let given: BTreeSet<String> = list(v, "targetList")
                    .iter()
                    .filter_map(|t| t.get("ResTarget").and_then(|r| text_of(r, "name")))
                    .collect();
                for x in list(v, "sortClause").iter().chain(list(v, "groupClause")) {
                    let alone =
                        find(x, "ColumnRef").map(|c| names(list(c, "fields"))).filter(|n| n.len() == 1);
                    let bare =
                        x.get("SortBy").and_then(|s| s.get("node")).unwrap_or(x).get("ColumnRef").is_some();
                    if !(bare && alone.is_some_and(|n| given.contains(&n[0]))
                        || v.get("op").and_then(Value::as_str).is_some_and(|o| o != "SETOP_NONE"))
                    {
                        self.walk(x);
                    }
                }
            }
            "InsertStmt" => {
                self.with(v);
                let rel = v.get("relation").and_then(|r| self.relation(r, true));
                if let Some(q) = v.get("selectStmt") {
                    self.statement(q);
                }
                if let Some((alias, What::Table(t))) = rel {
                    let cols: Vec<(String, Option<usize>)> = list(v, "cols")
                        .iter()
                        .filter_map(|c| c.get("ResTarget"))
                        .filter_map(|c| Some((text_of(c, "name")?, at(c))))
                        .collect();
                    let here = self.place(v.get("relation").and_then(at).unwrap_or(0));
                    if cols.is_empty() {
                        for c in self.schema.tables.get(&t).cloned().unwrap_or_default() {
                            self.column(&t, &c, true, here.clone());
                        }
                    }
                    for (c, o) in cols {
                        let p = o.map_or(here.clone(), |o| self.place(o));
                        self.column(&t, &c, true, p);
                    }
                    self.scopes.last_mut().unwrap().tables.extend([
                        (alias, What::Table(t.clone())),
                        ("excluded".into(), What::Table(t.clone())),
                    ]);
                    if let Some(c) = v.get("onConflictClause") {
                        self.assign(&t, list(c, "targetList"));
                        if let Some(i) = c.get("infer") {
                            for e in list(i, "indexElems") {
                                if let Some(n) = e.get("IndexElem").and_then(|e| text_of(e, "name")) {
                                    let p = self.word(&n, at(c).unwrap_or(0));
                                    self.column(&t, &n, false, p);
                                }
                            }
                            if let Some(w) = i.get("whereClause") {
                                self.walk(w);
                            }
                        }
                        if let Some(w) = c.get("whereClause") {
                            self.alone(&t, w);
                        }
                    }
                    self.alone(&t, &Value::Array(returning(v)));
                }
            }
            "UpdateStmt" | "DeleteStmt" => {
                self.with(v);
                let rel = v.get("relation").and_then(|r| self.relation(r, true));
                if let Some(r) = rel.clone() {
                    self.scopes.last_mut().unwrap().tables.push(r);
                }
                for f in list(v, "fromClause").iter().chain(list(v, "usingClause")) {
                    self.from(f);
                }
                if let Some((_, What::Table(t))) = rel {
                    self.assign(&t, list(v, "targetList"));
                }
                if let Some(w) = v.get("whereClause") {
                    self.walk(w);
                }
                self.walk(&Value::Array(returning(v)));
            }
            "MergeStmt" => {
                self.with(v);
                let rel = v.get("relation").and_then(|r| self.relation(r, true));
                if let Some(r) = rel.clone() {
                    self.scopes.last_mut().unwrap().tables.push(r);
                }
                if let Some(s) = v.get("sourceRelation") {
                    self.from(s);
                }
                if let Some(j) = v.get("joinCondition") {
                    self.walk(j);
                }
                for w in list(v, "mergeWhenClauses").iter().filter_map(|w| w.get("MergeWhenClause")) {
                    if let Some((_, What::Table(t))) = &rel {
                        self.assign(t, list(w, "targetList"));
                    }
                    self.walk(&Value::Array(list(w, "values").to_vec()));
                    if let Some(c) = w.get("condition") {
                        self.walk(c);
                    }
                }
            }
            "CreateStmt" => {
                if let Some(t) = v.get("relation").and_then(|r| text_of(r, "relname")) {
                    let from = v.get("relation").and_then(at).unwrap_or(0);
                    let p = self.place(from);
                    self.out.offers.insert((t.clone(), p));
                    for e in list(v, "tableElts") {
                        if let Some(c) = e.get("ColumnDef") {
                            self.made(&t, c, from);
                        } else if let Some(c) = e.get("Constraint") {
                            self.constraint(&t, c, from);
                        }
                    }
                }
            }
            "AlterTableStmt" => {
                let from = v.get("relation").and_then(at).unwrap_or(0);
                if let Some((_, What::Table(t))) = v.get("relation").and_then(|r| self.relation(r, true)) {
                    self.scopes.last_mut().unwrap().tables.push((t.clone(), What::Table(t.clone())));
                    for c in list(v, "cmds").iter().filter_map(|c| c.get("AlterTableCmd")) {
                        let how = text_of(c, "subtype").unwrap_or_default();
                        if let Some(d) =
                            c.get("def").and_then(|d| d.get("ColumnDef")).filter(|_| how == "AT_AddColumn")
                        {
                            self.made(&t, d, from);
                        } else if let Some(d) = c.get("def").and_then(|d| d.get("Constraint")) {
                            self.constraint(&t, d, from);
                        } else if let Some(n) = text_of(c, "name").filter(|_| {
                            [
                                "AT_DropColumn",
                                "AT_AlterColumnType",
                                "AT_ColumnDefault",
                                "AT_SetNotNull",
                                "AT_DropNotNull",
                                "AT_SetStatistics",
                                "AT_SetStorage",
                                "AT_SetCompression",
                            ]
                            .contains(&how.as_str())
                        }) {
                            let p = self.word(&n, from);
                            self.column(&t, &n, true, p);
                            if let Some(d) = c.get("def") {
                                self.walk(d);
                            }
                        }
                    }
                }
            }
            "RenameStmt" => {
                let from = v.get("relation").and_then(at).unwrap_or(0);
                if let (Some((_, What::Table(t))), Some(new)) =
                    (v.get("relation").and_then(|r| self.relation(r, true)), text_of(v, "newname"))
                {
                    match text_of(v, "renameType").as_deref() {
                        Some("OBJECT_COLUMN") => {
                            if let Some(old) = text_of(v, "subname") {
                                let p = self.word(&old, from);
                                self.column(&t, &old, true, p);
                            }
                            let p = self.word(&new, from);
                            self.out.offers.insert((format!("{t}.{new}"), p));
                        }
                        Some("OBJECT_TABLE" | "OBJECT_VIEW") => {
                            let p = self.word(&new, from);
                            self.out.offers.insert((new, p));
                        }
                        _ => {}
                    }
                }
            }
            "IndexStmt" => {
                let from = v.get("relation").and_then(at).unwrap_or(0);
                if let Some((a, What::Table(t))) = v.get("relation").and_then(|r| self.relation(r, false)) {
                    self.scopes.last_mut().unwrap().tables.push((a, What::Table(t.clone())));
                    for e in list(v, "indexParams")
                        .iter()
                        .chain(list(v, "indexIncludingParams"))
                        .filter_map(|e| e.get("IndexElem"))
                    {
                        if let Some(n) = text_of(e, "name") {
                            let p = self.word(&n, from);
                            self.column(&t, &n, false, p);
                        } else if let Some(x) = e.get("expr") {
                            self.walk(x);
                        }
                    }
                    if let Some(w) = v.get("whereClause") {
                        self.walk(w);
                    }
                }
            }
            "ViewStmt" | "CreateTableAsStmt" => {
                let rel =
                    if kind == "ViewStmt" { v.get("view") } else { v.get("into").and_then(|i| i.get("rel")) };
                let q = v.get("query").cloned().unwrap_or(Value::Null);
                if let Some((t, r)) = rel.and_then(|r| Some((text_of(r, "relname")?, r))) {
                    let p = self.place(at(r).unwrap_or(0));
                    self.out.offers.insert((t.clone(), p.clone()));
                    for c in self.schema.tables.get(&t).cloned().unwrap_or_default() {
                        self.out.offers.insert((format!("{t}.{c}"), p.clone()));
                    }
                }
                self.statement(&q);
            }
            "DropStmt" => {
                let how = text_of(v, "removeType").unwrap_or_default();
                for o in list(v, "objects") {
                    if matches!(how.as_str(), "OBJECT_TABLE" | "OBJECT_VIEW" | "OBJECT_MATVIEW") {
                        if let Some(n) =
                            o.get("List").map(|l| names(list(l, "items"))).and_then(|mut l| l.pop())
                        {
                            let p = self.word(&n, 0);
                            self.table(&n, true, p);
                        }
                    } else if let Some(n) =
                        o.get("ObjectWithArgs").map(|l| names(list(l, "objname"))).and_then(|mut l| l.pop())
                    {
                        let p = self.word(&n, 0);
                        self.out.uses.insert((format!("{n}()"), true, p));
                    }
                }
            }
            "TruncateStmt" | "LockStmt" => {
                for r in list(v, "relations").iter().filter_map(|r| r.get("RangeVar")) {
                    self.relation(r, kind == "TruncateStmt");
                }
            }
            "CopyStmt" => {
                let to = v.get("is_from").and_then(Value::as_bool).unwrap_or(false);
                if let Some((_, What::Table(t))) = v.get("relation").and_then(|r| self.relation(r, to)) {
                    for c in names(list(v, "attlist")) {
                        let p = self.word(&c, 0);
                        self.column(&t, &c, to, p);
                    }
                }
                if let Some(q) = v.get("query") {
                    self.statement(q);
                }
            }
            "CreateFunctionStmt" => {
                if let Some(n) = names(list(v, "funcname")).pop() {
                    let p = self.word(&n, 0);
                    self.out.offers.insert((format!("{n}()"), p));
                }
            }
            "CreateTrigStmt" => {
                let from = v.get("relation").and_then(at).unwrap_or(0);
                if let Some((a, What::Table(t))) = v.get("relation").and_then(|r| self.relation(r, false)) {
                    for c in names(list(v, "columns")) {
                        let p = self.word(&c, 0);
                        self.column(&t, &c, false, p);
                    }
                    self.scopes.last_mut().unwrap().tables.extend([
                        (a, What::Table(t.clone())),
                        ("new".into(), What::Table(t.clone())),
                        ("old".into(), What::Table(t)),
                    ]);
                    if let Some(w) = v.get("whenClause") {
                        self.walk(w);
                    }
                }
                if let Some(f) = names(list(v, "funcname")).pop() {
                    let p = self.word(&f, from);
                    self.function(&f, p);
                }
            }
            "ExplainStmt" | "PrepareStmt" | "DeclareCursorStmt" => {
                if let Some(q) = v.get("query") {
                    self.statement(q);
                }
            }
            "CallStmt" => self.walk(v),
            // Rights, comments, settings and the like name no column that is read or written.
            _ => {}
        }
        self.scopes.truncate(deep);
    }
    /// A clause in which bare names mean the changed table alone.
    fn alone(&mut self, t: &str, v: &Value) {
        let old = std::mem::take(&mut self.scopes.last_mut().unwrap().tables);
        self.scopes.last_mut().unwrap().tables = vec![(t.to_string(), What::Table(t.to_string()))];
        for (a, w) in &old {
            if a != "excluded" && a != t {
                self.scopes.last_mut().unwrap().tables = vec![(a.clone(), w.clone())];
            }
        }
        let excluded =
            vec![Scope { tables: old.iter().filter(|o| o.0 == "excluded").cloned().collect(), with: vec![] }];
        let top = self.scopes.pop().unwrap();
        self.scopes.extend(excluded);
        self.scopes.push(top);
        self.walk(v);
        let mut top = self.scopes.pop().unwrap();
        self.scopes.pop();
        top.tables = old;
        self.scopes.push(top);
    }
    /// `SET column = value`
    fn assign(&mut self, t: &str, l: &[Value]) {
        for r in l.iter().filter_map(|r| r.get("ResTarget")) {
            if let Some(n) = text_of(r, "name") {
                let p = self.place(at(r).unwrap_or(0));
                self.column(t, &n, true, p);
            }
            if let Some(v) = r.get("val") {
                self.walk(v);
            }
        }
    }
    fn made(&mut self, t: &str, c: &Value, from: usize) {
        let Some(n) = text_of(c, "colname") else { return };
        let o = at(c).unwrap_or(from);
        let p = self.place(o);
        self.out.offers.insert((format!("{t}.{n}"), p));
        for k in list(c, "constraints").iter().filter_map(|k| k.get("Constraint")) {
            self.constraint(t, k, o);
        }
    }
    fn constraint(&mut self, t: &str, c: &Value, from: usize) {
        let from = at(c).unwrap_or(from);
        for k in ["keys", "fk_attrs"] {
            for n in names(list(c, k)) {
                let p = self.word(&n, from);
                self.column(t, &n, false, p);
            }
        }
        if let Some((_, What::Table(o))) = c.get("pktable").and_then(|r| self.relation(r, false)) {
            for n in names(list(c, "pk_attrs")) {
                let p = self.word(&n, c.get("pktable").and_then(at).unwrap_or(from));
                self.column(&o, &n, false, p);
            }
        }
        if let Some(x) = c.get("raw_expr") {
            self.scopes
                .push(Scope { tables: vec![(t.to_string(), What::Table(t.to_string()))], with: vec![] });
            self.walk(x);
            self.scopes.pop();
        }
    }
    fn function(&mut self, n: &str, p: Place) {
        if self.schema.functions.contains(n) {
            self.out.uses.insert((format!("{n}()"), false, p));
        }
    }
    /// Goes through an expression: every column in it, every query, every function of ours.
    fn walk(&mut self, v: &Value) {
        match v {
            Value::Array(l) => l.iter().for_each(|x| self.walk(x)),
            Value::Object(o) => {
                for (k, x) in o {
                    match k.as_str() {
                        "ColumnRef" => self.reference(x),
                        "SelectStmt" | "InsertStmt" | "UpdateStmt" | "DeleteStmt" => {
                            self.statement(&serde_json::json!({ k.as_str(): x }))
                        }
                        "FuncCall" | "funccall" => {
                            if let Some(n) = names(list(x, "funcname")).pop() {
                                let p = self.place(at(x).unwrap_or(0));
                                self.function(&n, p);
                            }
                            self.walk(x);
                        }
                        _ => self.walk(x),
                    }
                }
            }
            _ => {}
        }
    }
    fn reference(&mut self, c: &Value) {
        let f = list(c, "fields");
        let star = f.last().is_some_and(|l| l.get("A_Star").is_some());
        let mut n = names(f);
        let p = self.place(at(c).unwrap_or(0));
        if star {
            // All columns of one table, or of all.
            let l: Vec<String> = self
                .scopes
                .last()
                .map(|s| {
                    s.tables
                        .iter()
                        .filter(|t| n.last().is_none_or(|q| *q == t.0))
                        .filter_map(|t| if let What::Table(t) = &t.1 { Some(t.clone()) } else { None })
                        .collect()
                })
                .unwrap_or_default();
            for t in l {
                for col in self.schema.tables.get(&t).cloned().unwrap_or_default() {
                    self.column(&t, &col, false, p.clone());
                }
            }
            return;
        }
        let Some(col) = n.pop().filter(|c| !SYSTEM.contains(&c.as_str())) else { return };
        if let Some(q) = n.pop() {
            for s in self.scopes.iter().rev() {
                if let Some((_, w)) = s.tables.iter().find(|t| t.0 == q) {
                    if let What::Table(t) = w.clone() {
                        self.column(&t, &col, false, p);
                    }
                    return;
                }
            }
            if q == "new" || q == "old" {
                let l = self
                    .function
                    .as_ref()
                    .and_then(|f| self.schema.triggers.get(f))
                    .cloned()
                    .unwrap_or_default();
                if l.is_empty() {
                    self.out.open.insert((format!("{q}.{col}"), p));
                } else {
                    for t in l {
                        self.column(&t, &col, false, p.clone());
                    }
                }
            } else if !self.vars.contains(&q) && self.function.as_deref() != Some(q.as_str()) {
                // `(row).field`, or a name this reader doesn't know: it is said, not guessed.
                self.out.open.insert((format!("{q}.{col}"), p));
            }
            return;
        }
        for s in self.scopes.iter().rev() {
            let mut hit = vec![];
            let mut other = false;
            let mut unknown = vec![];
            for (alias, w) in &s.tables {
                match w {
                    What::Table(t) => match self.schema.tables.get(t) {
                        Some(cols) if cols.contains(&col) => hit.push(t.clone()),
                        // The whole row, by the table's own name.
                        _ if *alias == col => other = true,
                        Some(_) => {}
                        None => unknown.push(t.clone()),
                    },
                    What::Made(Some(cols)) => other |= cols.contains(&col) || *alias == col,
                    What::Made(None) => {
                        other |= *alias == col;
                        unknown.push(String::new());
                    }
                }
            }
            hit.dedup();
            match hit.len() {
                // The new row of an upsert and the table itself are one table.
                1 => {
                    if !other {
                        self.column(&hit[0], &col, false, p);
                    }
                    return;
                }
                0 if other => return,
                0 if unknown.is_empty() => {}
                0 if self.vars.contains(&col) => return,
                0 if unknown.len() == 1 && !unknown[0].is_empty() && s.tables.len() == 1 => {
                    self.column(&unknown[0], &col, false, p);
                    return;
                }
                0 if unknown.iter().all(String::is_empty) => return,
                _ => {
                    self.out.open.insert((col, p));
                    return;
                }
            }
        }
        if self.vars.contains(&col) {
            return;
        }
        // With one table in the whole statement no other can be meant, whether or not its columns are all known.
        let mut all: Vec<&What> = self.scopes.iter().flat_map(|s| s.tables.iter().map(|t| &t.1)).collect();
        all.dedup_by(|a, b| matches!((a, b), (What::Table(a), What::Table(b)) if a == b));
        if let [What::Table(t)] = all[..] {
            let t = t.clone();
            self.column(&t, &col, false, p);
        } else if !all.is_empty() {
            self.out.open.insert((col, p));
        }
    }

    /// The body of a function or of a DO block.
    fn body(&mut self, s: &Value, whole: &str, from: usize, len: usize) {
        let Some((kind, v)) = s.as_object().and_then(|o| o.iter().next()) else { return };
        if kind != "CreateFunctionStmt" && kind != "DoStmt" {
            return;
        }
        let opts = list(v, if kind == "DoStmt" { "args" } else { "options" });
        let opt = |n: &str| {
            opts.iter()
                .filter_map(|o| o.get("DefElem"))
                .find(|o| text_of(o, "defname").as_deref() == Some(n))
                .and_then(|o| o.get("arg"))
                .cloned()
        };
        let Some(body) = opt("as").and_then(|a| {
            a.get("List")
                .map(|l| names(list(l, "items")))
                .or_else(|| Some(names(&[a])))
                .and_then(|mut l| if l.is_empty() { None } else { Some(l.remove(0)) })
        }) else {
            return;
        };
        let language = opt("language")
            .and_then(|a| names(&[a]).pop())
            .unwrap_or_else(|| "plpgsql".into())
            .to_lowercase();
        let statement = &whole[from..(from + len).min(whole.len())];
        // Between dollar quotes the body stands as it is.
        let Some(start) = statement.find(&body).map(|i| i + from) else {
            let p = self.place(from);
            self.out.open.insert(("the body of a function".into(), p));
            return;
        };
        let name = names(list(v, "funcname")).pop();
        let mut vars: BTreeSet<String> = list(v, "parameters")
            .iter()
            .filter_map(|p| p.get("FunctionParameter").and_then(|p| text_of(p, "name")))
            .collect();
        let old = (std::mem::take(&mut self.sql), self.base);
        self.function = name;
        if language == "sql" {
            self.vars = vars;
            self.piece(&body, start, 0);
        } else if language == "plpgsql" {
            match pg::plpgsql(statement) {
                Ok(tree) => {
                    variables(&tree, &mut vars);
                    vars.extend(
                        ["found", "sqlstate", "sqlerrm", "tg_op", "tg_table_name", "tg_name"]
                            .map(String::from),
                    );
                    self.vars = vars;
                    // Line 1 is what follows the quote.
                    let lines: Vec<usize> =
                        std::iter::once(0).chain(body.match_indices('\n').map(|x| x.0 + 1)).collect();
                    let mut l = vec![];
                    expressions(&tree, 1, false, &mut l);
                    for (q, mode, line, dynamic) in l {
                        let after = lines.get(line.saturating_sub(1)).copied().unwrap_or(0);
                        let Some(i) = body[after..].find(&q).map(|i| i + after).or_else(|| body.find(&q))
                        else {
                            continue;
                        };
                        if dynamic {
                            self.run_as_text(&q, start + i);
                            continue;
                        }
                        self.piece(&q, start + i, mode);
                    }
                }
                Err(e) => {
                    let p = self.place(from);
                    self.out.open.insert((format!("a function's body: {e}"), p));
                }
            }
        }
        self.function = None;
        self.vars.clear();
        (self.sql, self.base) = old;
    }
    /// A text that is run: `EXECUTE 'statement'`, or a format of which only the schema is filled in when it runs. Any other is
    /// put together then, and what is known of it is said.
    fn run_as_text(&mut self, q: &str, at_text: usize) {
        let Some(place) = self.text.at(at_text).cloned() else { return };
        let whole = pg::parse(&format!("SELECT {q}")).ok().and_then(|tree| {
            let v = list(&tree, "stmts").first()?.get("stmt")?.get("SelectStmt")?;
            let v = list(v, "targetList").first()?.get("ResTarget")?.get("val")?.clone();
            let constant = |v: &Value| {
                v.get("A_Const").and_then(|c| Some((text_of(c.get("sval")?, "sval")?, at(c).unwrap_or(7))))
            };
            if let Some(c) = constant(&v) {
                return Some(c);
            }
            let f = v
                .get("FuncCall")
                .filter(|f| names(list(f, "funcname")).pop().as_deref() == Some("format"))?;
            let (t, o) = constant(list(f, "args").first()?)?;
            // `%I.` and `%1$I.` stand where a schema stands, and a table is named without it here.
            let mut out = String::new();
            let mut rest = t.as_str();
            while let Some(i) = rest.find('%') {
                out.push_str(&rest[..i]);
                let r =
                    rest[i + 1..].trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches('$');
                if let Some(r) = r.strip_prefix('%') {
                    out.push('%');
                    rest = r;
                } else {
                    rest = r.strip_prefix('I').filter(|r| r.starts_with('.'))?;
                    out.push_str("some_schema");
                }
            }
            Some((out + rest, o))
        });
        let read = whole.and_then(|(t, o)| {
            // The lines of the text are those of the code from where it is opened.
            let first = self.text.at(at_text + o.saturating_sub(7)).cloned()?;
            let text = Text(
                t.split_inclusive('\n')
                    .enumerate()
                    .map(|(n, l)| {
                        Some((l.to_string(), Place { file: first.file.clone(), line: first.line + n as u32 }))
                    })
                    .collect(),
            );
            read(self.schema, &text).ok()
        });
        match read {
            Some(r) => {
                self.out
                    .loose
                    .extend(r.offers.iter().map(|o| o.0.split('.').next().unwrap_or("").to_string()));
                self.out.offers.extend(r.offers);
                self.out.uses.extend(r.uses);
                self.out.open.extend(r.open);
                self.out.strangers.extend(r.strangers);
            }
            None => {
                self.out.open.insert((q.to_string(), place));
            }
        }
    }
    /// A statement or an expression of a function's body, which begins at this offset of the text.
    fn piece(&mut self, q: &str, at: usize, mode: u64) {
        // An expression becomes the one result of a query; an assignment's value begins after its sign.
        let (sql, base, ahead) = match mode {
            0 => (q.to_string(), at, 0),
            2 => (format!("SELECT {q}"), at, 7),
            _ => {
                let i = q.find(":=").map(|i| i + 2).or_else(|| q.find('=').map(|i| i + 1)).unwrap_or(0);
                (format!("SELECT {}", &q[i..]), at + i, 7)
            }
        };
        let Ok(tree) = pg::parse(&sql) else {
            if let Some(p) = self.text.at(at).cloned() {
                self.out.open.insert((q.to_string(), p));
            }
            return;
        };
        (self.sql, self.base, self.ahead) = (sql.clone(), base, ahead);
        for (s, _, _) in statements(&tree, &sql) {
            self.statement(&s);
        }
        self.ahead = 0;
    }
}

/// What a changing statement gives back, in the forms the parser has for it.
fn returning(v: &Value) -> Vec<Value> {
    let l = list(v, "returningList");
    if l.is_empty() {
        v.get("returningClause").map(|c| list(c, "exprs").to_vec()).unwrap_or_default()
    } else {
        l.to_vec()
    }
}
fn find<'a>(v: &'a Value, kind: &str) -> Option<&'a Value> {
    match v {
        Value::Object(o) => o.get(kind).or_else(|| o.values().find_map(|x| find(x, kind))),
        Value::Array(l) => l.iter().find_map(|x| find(x, kind)),
        _ => None,
    }
}
/// The tables directly in a FROM: the name each has, and the table; nothing for one that is a query.
fn collect(v: &Value, out: &mut Vec<(String, Option<String>)>) {
    match v {
        Value::Array(l) => l.iter().for_each(|x| collect(x, out)),
        Value::Object(o) => {
            for (k, x) in o {
                match k.as_str() {
                    "RangeVar" => {
                        let n = text_of(x, "relname").unwrap_or_default();
                        out.push((
                            x.get("alias").and_then(|a| text_of(a, "aliasname")).unwrap_or_else(|| n.clone()),
                            Some(n),
                        ));
                    }
                    "JoinExpr" => {
                        for k in ["larg", "rarg"] {
                            if let Some(y) = x.get(k) {
                                collect(y, out);
                            }
                        }
                    }
                    _ => out.push((
                        x.get("alias").and_then(|a| text_of(a, "aliasname")).unwrap_or_default(),
                        None,
                    )),
                }
            }
        }
        _ => {}
    }
}
fn variables(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if k == "refname"
                    && let Some(n) = x.as_str()
                {
                    out.insert(n.to_string());
                }
                variables(x, out);
            }
        }
        Value::Array(l) => l.iter().for_each(|x| variables(x, out)),
        _ => {}
    }
}
/// Every piece of SQL in a function's tree: its text, how it is to be read, the line it stands on, and whether it is run as a text.
fn expressions(v: &Value, line: usize, dynamic: bool, out: &mut Vec<(String, u64, usize, bool)>) {
    match v {
        Value::Object(o) => {
            let line = o.get("lineno").and_then(Value::as_u64).map_or(line, |n| n as usize);
            for (k, x) in o {
                if k == "PLpgSQL_expr" {
                    if let Some(q) = text_of(x, "query") {
                        out.push((q, x.get("parseMode").and_then(Value::as_u64).unwrap_or(0), line, dynamic));
                    }
                } else if matches!(k.as_str(), "PLpgSQL_stmt_dynexecute" | "PLpgSQL_stmt_dynfors") {
                    // Only its text is run; what it is given with USING, and what stands in the loop, is read as it is.
                    let line = x.get("lineno").and_then(Value::as_u64).map_or(line, |n| n as usize);
                    for (k, y) in x.as_object().into_iter().flatten() {
                        expressions(y, line, k == "query", out);
                    }
                } else {
                    expressions(x, line, dynamic || k == "dynquery", out);
                }
            }
        }
        Value::Array(l) => l.iter().for_each(|x| expressions(x, line, dynamic, out)),
        _ => {}
    }
}
