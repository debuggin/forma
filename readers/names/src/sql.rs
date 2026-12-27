//! SQL written in the code, read by SQLite's own compiler: it is given the statement and the tables it asks for, and names every
//! table and column the statement reads or writes. Nothing is executed on real data.
use rusqlite::Connection;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub file: String,
    pub line: u32,
}
/// A text as it is written: its pieces with their places. `None` is a piece nobody knows beforehand.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Text(pub Vec<Option<(String, Place)>>);

impl Text {
    pub fn whole(&self) -> Option<String> {
        self.0.iter().map(|p| p.as_ref().map(|p| p.0.as_str())).collect()
    }
    /// What is known of it, with `...` where something is not.
    pub fn known(&self) -> String {
        self.0.iter().map(|p| p.as_ref().map_or("...", |p| p.0.as_str())).collect()
    }
    pub fn first(&self) -> Option<&Place> {
        self.0.iter().flatten().map(|p| &p.1).next()
    }
    pub fn at(&self, offset: usize) -> Option<&Place> {
        let mut n = 0;
        for p in self.0.iter().flatten() {
            n += p.0.len();
            if offset < n {
                return Some(&p.1);
            }
        }
        self.0.iter().flatten().last().map(|p| &p.1)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Word(String),
    Mark(char),
}
/// Words and marks with their offsets; comments and text values are left out. A quoted name is a word.
pub fn tokens(s: &str) -> Vec<(usize, Tok)> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    let until = |from: usize, q: u8| {
        let mut i = from;
        while i < b.len() {
            if b[i] == q {
                if b.get(i + 1) != Some(&q) {
                    break;
                }
                i += 1;
            }
            i += 1;
        }
        i.min(b.len())
    };
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => i = s[i..].find('\n').map_or(b.len(), |n| i + n),
            b'/' if b.get(i + 1) == Some(&b'*') => i = s[i..].find("*/").map_or(b.len(), |n| i + n + 2),
            b'\'' => i = until(i + 1, b'\'') + 1,
            q @ (b'"' | b'`' | b'[') => {
                let e = until(i + 1, if q == b'[' { b']' } else { q });
                out.push((i, Tok::Word(s[i + 1..e].to_string())));
                i = e + 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c >= 128 => {
                let e = s[i..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .map_or(b.len(), |n| i + n);
                out.push((i, Tok::Word(s[i..e].to_string())));
                i = e;
            }
            c if c.is_ascii_digit() => {
                i = s[i..].find(|c: char| !(c.is_alphanumeric() || c == '.')).map_or(b.len(), |n| i + n)
            }
            c => {
                out.push((i, Tok::Mark(c as char)));
                i += 1;
            }
        }
    }
    out
}
fn word(t: &[(usize, Tok)], i: usize) -> Option<&str> {
    match t.get(i) {
        Some((_, Tok::Word(w))) => Some(w),
        _ => None,
    }
}
fn is(t: &[(usize, Tok)], i: usize, w: &str) -> bool {
    word(t, i).is_some_and(|x| x.eq_ignore_ascii_case(w))
}

/// A table as a statement creates it.
#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub text: String,
    pub place: Place,
    pub columns: Vec<(String, Place)>,
    pub view: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Use {
    pub name: String,
    pub writes: bool,
    pub place: Place,
}
pub enum Read {
    /// What it reads and writes, the columns among them that no statement here makes, and the names of its results.
    Uses {
        uses: Vec<Use>,
        missing: Vec<String>,
        gives: Vec<String>,
    },
    /// Why the compiler refused it: the table it lacks, or its message.
    NoTable(String),
    No(String),
}

/// The statements of a text, each with its offset.
pub fn statements(s: &str) -> Vec<(usize, &str)> {
    let mut out = vec![];
    let mut from = 0;
    // A trigger's body holds statements of its own.
    let t = tokens(s);
    let mut deep = 0;
    let mut trigger = false;
    for (n, (i, k)) in t.iter().enumerate() {
        match k {
            Tok::Word(w) if w.eq_ignore_ascii_case("trigger") && n > 0 && !trigger => {
                trigger = t[..n]
                    .iter()
                    .rev()
                    .take(3)
                    .any(|x| matches!(&x.1, Tok::Word(w) if w.eq_ignore_ascii_case("create")))
            }
            Tok::Word(w)
                if trigger && (w.eq_ignore_ascii_case("begin") || w.eq_ignore_ascii_case("case")) =>
            {
                deep += 1
            }
            Tok::Word(w) if trigger && w.eq_ignore_ascii_case("end") => deep -= 1,
            Tok::Mark(';') if deep <= 0 => {
                out.push((from, &s[from..*i]));
                from = i + 1;
                trigger = false;
            }
            _ => {}
        }
    }
    out.push((from, &s[from..]));
    out.retain(|x| !tokens(x.1).is_empty());
    out
}

/// What of a `CREATE TABLE` or `CREATE VIEW` it creates, when it is one.
pub fn created(sql: &str) -> Option<String> {
    let t = tokens(sql);
    if !is(&t, 0, "create") {
        return None;
    }
    let mut i = 1;
    while ["temp", "temporary", "virtual", "or", "replace"].iter().any(|w| is(&t, i, w)) {
        i += 1;
    }
    if !is(&t, i, "table") && !is(&t, i, "view") {
        return None;
    }
    i += 1;
    if is(&t, i, "if") {
        i += 3;
    }
    if matches!(t.get(i + 1), Some((_, Tok::Mark('.')))) {
        i += 2;
    }
    word(&t, i).map(str::to_string)
}

/// Where the query of a `CREATE VIEW` or of a `CREATE TABLE ... AS` begins, when it is one.
pub fn query_of(sql: &str) -> Option<usize> {
    created(sql)?;
    let t = tokens(sql);
    let mut deep = 0;
    for (n, (_, k)) in t.iter().enumerate() {
        match k {
            Tok::Mark('(') => deep += 1,
            Tok::Mark(')') => deep -= 1,
            Tok::Word(w) if deep == 0 && w.eq_ignore_ascii_case("as") => return t.get(n + 1).map(|k| k.0),
            _ => {}
        }
    }
    None
}

type Seen = Arc<Mutex<Vec<(String, Option<String>, bool)>>>;

fn open() -> rusqlite::Result<(Connection, Seen)> {
    let c = Connection::open_in_memory()?;
    // What a table refers to is not needed to read a statement.
    c.execute_batch("PRAGMA foreign_keys=OFF")?;
    Ok((c, Seen::default()))
}

pub struct Schema {
    /// By the table's name in small letters.
    pub tables: BTreeMap<String, Vec<Table>>,
}

impl Schema {
    /// Reads the statements that create tables and asks SQLite which columns each has.
    pub fn new(texts: &[Text]) -> Schema {
        let mut tables: BTreeMap<String, Vec<Table>> = BTreeMap::new();
        for t in texts {
            let Some(whole) = t.whole() else { continue };
            for (offset, s) in statements(&whole) {
                let Some(name) = created(s) else { continue };
                let toks = tokens(s);
                let Some(at) = toks.iter().find(|k| k.1 == Tok::Word(name.clone())) else { continue };
                let Some(place) = t.at(offset + at.0).cloned() else { continue };
                let l = tables.entry(name.to_lowercase()).or_default();
                if l.iter().any(|x| x.place == place && x.text == s) {
                    continue;
                }
                l.push(Table {
                    name: name.clone(),
                    text: s.to_string(),
                    place: place.clone(),
                    columns: vec![],
                    view: query_of(s).is_some(),
                });
                let Ok((c, _)) = open() else { continue };
                // Only a table that stands by itself tells its columns; one made from a query is asked for when it is needed.
                if c.execute_batch(s).is_err() {
                    continue;
                }
                let cols: Vec<String> = c
                    .prepare(&format!("SELECT name FROM pragma_table_xinfo('{}')", name.replace('\'', "''")))
                    .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
                    .unwrap_or_default();
                l.last_mut().unwrap().columns = cols
                    .into_iter()
                    .map(|n| {
                        let at = toks
                            .iter()
                            .skip_while(|k| k.0 <= at.0)
                            .find(|k| matches!(&k.1, Tok::Word(w) if w.eq_ignore_ascii_case(&n)));
                        let p = at.and_then(|k| t.at(offset + k.0)).cloned().unwrap_or_else(|| place.clone());
                        (n, p)
                    })
                    .collect();
            }
        }
        Schema { tables }
    }

    /// The tables a statement may mean: those its own file makes first, then all others by the number of their columns.
    fn variants(&self, name: &str, file: &str) -> Vec<&Table> {
        let mut l: Vec<&Table> =
            self.tables.get(&name.to_lowercase()).map(|l| l.iter().collect()).unwrap_or_default();
        l.sort_by_key(|t| (t.place.file != file, std::cmp::Reverse(t.columns.len())));
        l.dedup_by(|a, b| a.text == b.text);
        l
    }

    /// Which table of the statement a column belongs to that none of the known ones has: the one its qualifier stands for, or
    /// the only one that is made elsewhere in the SELECT the column stands in, looked for from there outwards.
    fn stranger(
        sql: &str,
        column: &str,
        at: Option<usize>,
        strangers: &BTreeMap<String, BTreeSet<String>>,
    ) -> Option<(String, String)> {
        let toks = tokens(sql);
        let known = |i: usize| {
            word(&toks, i).and_then(|w| strangers.keys().find(|s| s.eq_ignore_ascii_case(w))).cloned()
        };
        if let Some((q, c)) = column.rsplit_once('.') {
            let q = q.rsplit('.').next().unwrap_or(q);
            return (0..toks.len())
                .find_map(|i| {
                    known(i).filter(|t| {
                        t.eq_ignore_ascii_case(q)
                            || is(&toks, i + 1, q)
                            || is(&toks, i + 1, "as") && is(&toks, i + 2, q)
                    })
                })
                .map(|t| (t, c.to_string()));
        }
        if strangers.len() == 1 {
            return Some((strangers.keys().next()?.clone(), column.to_string()));
        }
        let mut at = toks.iter().position(|t| Some(t.0) == at)?;
        loop {
            // The words of this SELECT alone: from its bracket to the end of it, without brackets inside, parted at UNION and the like.
            let parts = |i: usize| ["union", "intersect", "except"].iter().any(|w| is(&toks, i, w));
            let (mut deep, mut from) = (0, at);
            let mut open = None;
            while from > 0 {
                match toks[from - 1].1 {
                    Tok::Mark(')') => deep += 1,
                    Tok::Mark('(') if deep == 0 => {
                        open = Some(from - 1);
                        break;
                    }
                    Tok::Mark('(') => deep -= 1,
                    _ if deep == 0 && parts(from - 1) => break,
                    _ => {}
                }
                from -= 1;
            }
            let mut found = BTreeSet::new();
            let (mut deep, mut i) = (0, from);
            while i < toks.len() {
                match toks[i].1 {
                    Tok::Mark('(') => deep += 1,
                    Tok::Mark(')') if deep == 0 => break,
                    Tok::Mark(')') => deep -= 1,
                    _ if deep == 0 && parts(i) => break,
                    _ if deep == 0 => found.extend(known(i)),
                    _ => {}
                }
                i += 1;
            }
            match found.len() {
                1 => return Some((found.pop_first()?, column.to_string())),
                // Around it may stand the SELECT whose table is meant.
                0 => {
                    let mut o = open?;
                    while o > 0 && matches!(toks[o].1, Tok::Mark('(')) {
                        o -= 1;
                    }
                    at = o;
                }
                _ => return None,
            }
        }
    }

    pub fn read(&self, sql: &str, offset: usize, text: &Text) -> Read {
        let file = text.first().map_or("", |p| p.file.as_str());
        let mut chosen: HashMap<String, usize> = HashMap::new();
        let mut order: Vec<(String, String)> = vec![];
        // Tables of a database that isn't made here, with the columns the statement asks of them.
        let mut strangers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        // Each round SQLite names one thing it lacks; it is given, and the statement tried again.
        let mut missing = vec![];
        let mut gives = vec![];
        'again: for _ in 0..400 {
            let Ok((c, seen)) = open() else { return Read::No("no connection".into()) };
            let mut attached = BTreeSet::new();
            for (schema, t) in &order {
                if !schema.is_empty()
                    && !schema.eq_ignore_ascii_case("main")
                    && !schema.eq_ignore_ascii_case("temp")
                    && attached.insert(schema.to_lowercase())
                {
                    let _ = c.execute_batch(&format!("ATTACH ':memory:' AS \"{schema}\""));
                }
                if let Some(cols) = strangers.get(t) {
                    let at = if attached.contains(&schema.to_lowercase()) {
                        format!("\"{schema}\".")
                    } else {
                        String::new()
                    };
                    let cols: Vec<String> = if cols.is_empty() {
                        vec!["\"no column\"".into()]
                    } else {
                        cols.iter().map(|c| format!("\"{c}\"")).collect()
                    };
                    let _ = c.execute_batch(&format!("CREATE TABLE {at}\"{t}\"({})", cols.join(",")));
                    continue;
                }
                let l = self.variants(t, file);
                let Some(v) = l.get(chosen.get(t).copied().unwrap_or(0)) else {
                    return Read::NoTable(t.clone());
                };
                if c.execute_batch(&v.text).is_err() && self.others(&c, v, 0).is_err() {
                    return Read::NoTable(t.clone());
                }
                if attached.contains(&schema.to_lowercase()) {
                    let cols: Vec<String> = v.columns.iter().map(|c| format!("\"{}\"", c.0)).collect();
                    let _ = c.execute_batch(&format!(
                        "CREATE TABLE IF NOT EXISTS \"{schema}\".\"{}\"({})",
                        v.name,
                        cols.join(",")
                    ));
                }
            }
            let s = seen.clone();
            c.authorizer(Some(move |a: AuthContext<'_>| {
                // What a trigger or a view of the table does isn't written in this statement.
                if a.accessor.is_none() {
                    let mut l = s.lock().unwrap();
                    match a.action {
                        AuthAction::Read { table_name, column_name } => {
                            l.push((table_name.into(), Some(column_name.into()), false))
                        }
                        AuthAction::Update { table_name, column_name } => {
                            l.push((table_name.into(), Some(column_name.into()), true))
                        }
                        AuthAction::Insert { table_name } | AuthAction::Delete { table_name } => {
                            l.push((table_name.into(), None, true))
                        }
                        _ => {}
                    }
                }
                Authorization::Allow
            }));
            let refused = loop {
                seen.lock().unwrap().clear();
                let (e, at) = match c.prepare(sql) {
                    Ok(q) => {
                        gives = q.column_names().into_iter().map(str::to_string).collect();
                        break None;
                    }
                    Err(rusqlite::Error::SqlInputError { msg, offset, .. }) => {
                        (msg, usize::try_from(offset).ok())
                    }
                    Err(e) => (e.to_string().split(" in ").next().unwrap_or("").to_string(), None),
                };
                // A function the program registers itself.
                if let Some(f) = e.strip_prefix("no such function: ")
                    && c.create_scalar_function(
                        f.trim(),
                        -1,
                        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                        |_| Ok(0),
                    )
                    .is_ok()
                {
                    continue;
                }
                break Some((e, at));
            };
            let Some((e, at)) = refused else {
                let seen = std::mem::take(&mut *seen.lock().unwrap());
                return Read::Uses { uses: self.places(sql, offset, text, seen, &strangers), missing, gives };
            };
            if let Some(t) = e.strip_prefix("no such table: ") {
                let t = t.trim();
                let (schema, t) = t.split_once('.').unwrap_or(("", t));
                if order.iter().any(|o| o.0 == schema && o.1.eq_ignore_ascii_case(t)) {
                    return Read::NoTable(t.to_string());
                }
                // A view answers for itself: its own query is read where it is made.
                if self.tables.get(&t.to_lowercase()).is_none_or(|l| l.iter().all(|t| t.view)) {
                    strangers.insert(t.to_string(), BTreeSet::new());
                }
                order.push((schema.to_string(), t.to_string()));
                continue;
            }
            if let Some(d) = e.strip_prefix("unknown database ") {
                let d = d.split_whitespace().next().unwrap_or("").to_string();
                let toks = tokens(sql);
                let t = toks.windows(3).find_map(|w| match w {
                    [(_, Tok::Word(a)), (_, Tok::Mark('.')), (_, Tok::Word(b))]
                        if a.eq_ignore_ascii_case(&d) =>
                    {
                        Some(b.clone())
                    }
                    _ => None,
                });
                if let Some(t) = t.filter(|t| !order.iter().any(|o| o.0 == d && &o.1 == t)) {
                    order.push((d, t));
                    continue;
                }
                return Read::No(e);
            }
            if let Some(col) = e
                .strip_prefix("no such column: ")
                .map(|c| c.split(" - ").next().unwrap_or(c).trim().trim_matches('"'))
                && let Some((t, c)) = Self::stranger(sql, col, at, &strangers)
                && strangers.get_mut(&t).is_some_and(|l| l.insert(c))
            {
                continue;
            }
            // An INSERT names its columns itself.
            if let Some((t, rest)) =
                e.strip_prefix("table ").and_then(|r| r.split_once(" has no column named "))
                && strangers.get_mut(t).is_some_and(|l| l.insert(rest.trim().to_string()))
            {
                continue;
            }
            // Another program's table of the same name may be meant: the next one is tried.
            for (_, t) in order.iter().rev() {
                let n = chosen.entry(t.clone()).or_insert(0);
                if *n + 1 < self.variants(t, file).len() {
                    *n += 1;
                    continue 'again;
                }
                *n = 0;
            }
            // None of the copies made here has the column: the table itself is made elsewhere, or the column is missing for real.
            if let Some(col) = e
                .strip_prefix("no such column: ")
                .map(|c| c.split(" - ").next().unwrap_or(c).trim().trim_matches('"'))
            {
                let all: BTreeMap<String, BTreeSet<String>> =
                    order.iter().map(|o| (o.1.clone(), BTreeSet::new())).collect();
                if let Some((t, c)) =
                    Self::stranger(sql, col, at, &all).filter(|t| !strangers.contains_key(&t.0))
                {
                    let mut l: BTreeSet<String> = self
                        .variants(&t, file)
                        .iter()
                        .flat_map(|v| v.columns.iter().map(|c| c.0.clone()))
                        .collect();
                    l.insert(c.clone());
                    missing.push(format!("{t}.{c}"));
                    strangers.insert(t, l);
                    continue;
                }
            }
            return Read::No(e);
        }
        Read::No("no end".into())
    }
    /// A view or a table made from a query needs what it is made from.
    fn others(&self, c: &Connection, t: &Table, deep: u32) -> Result<(), ()> {
        for _ in 0..50 {
            let Err(e) = c.execute_batch(&t.text) else { return Ok(()) };
            let e = e.to_string();
            let e = e.split(" in ").next().unwrap_or("");
            let Some(n) = e.strip_prefix("no such table: ").filter(|_| deep < 5) else { return Err(()) };
            let l = self.variants(n.trim().trim_start_matches("main."), &t.place.file);
            let v = l.first().ok_or(())?;
            self.others(c, v, deep + 1)?;
        }
        Err(())
    }

    /// Gives each table and column the place where the statement names it.
    fn places(
        &self,
        sql: &str,
        offset: usize,
        text: &Text,
        seen: Vec<(String, Option<String>, bool)>,
        strangers: &BTreeMap<String, BTreeSet<String>>,
    ) -> Vec<Use> {
        let toks = tokens(sql);
        let start = text.at(offset + toks.first().map_or(0, |t| t.0)).cloned();
        let find = |name: &str| {
            toks.iter()
                .find(|t| matches!(&t.1, Tok::Word(w) if w.eq_ignore_ascii_case(name)))
                .and_then(|t| text.at(offset + t.0))
                .cloned()
        };
        let real = |t: &str| {
            strangers.keys().find(|s| s.eq_ignore_ascii_case(t)).cloned().or_else(|| {
                self.tables.get(&t.to_lowercase()).and_then(|l| l.first()).map(|t| t.name.clone())
            })
        };
        let mut out = BTreeSet::new();
        for (table, column, writes) in seen {
            // SQLite's own tables, and a table expression's name, are nobody's.
            let Some(t) = real(&table) else { continue };
            let here = find(&table).or_else(|| start.clone());
            if let Some(place) = here.clone() {
                out.insert(Use { name: t.clone(), writes, place });
            }
            if let Some(c) = column.filter(|c| !c.is_empty()) {
                if let Some(place) = find(&c).or(here) {
                    out.insert(Use { name: format!("{t}.{c}"), writes, place });
                }
            } else if writes && let Some(l) = inserted(&toks, &table) {
                let all = self
                    .variants(&table, text.first().map_or("", |p| &p.file))
                    .first()
                    .map(|t| t.columns.clone())
                    .unwrap_or_default();
                if l.is_empty() {
                    for (c, _) in all.iter() {
                        if let Some(place) = here.clone() {
                            out.insert(Use { name: format!("{t}.{c}"), writes, place });
                        }
                    }
                }
                for (at, c) in l {
                    let c = all.iter().find(|x| x.0.eq_ignore_ascii_case(&c)).map_or(c, |x| x.0.clone());
                    if let Some(place) = text.at(offset + at).cloned() {
                        out.insert(Use { name: format!("{t}.{c}"), writes, place });
                    }
                }
            }
        }
        out.into_iter().collect()
    }
}

/// The columns an INSERT into this table names; none named means all. Nothing when it isn't one.
fn inserted(t: &[(usize, Tok)], table: &str) -> Option<Vec<(usize, String)>> {
    let mut i = (0..t.len()).find(|i| is(t, *i, "into"))? + 1;
    if matches!(t.get(i + 1), Some((_, Tok::Mark('.')))) {
        i += 2;
    }
    if !is(t, i, table) {
        return None;
    }
    i += 1;
    if is(t, i, "as") {
        i += 2;
    }
    let mut out = vec![];
    if matches!(t.get(i), Some((_, Tok::Mark('(')))) {
        i += 1;
        while let Some((at, k)) = t.get(i) {
            match k {
                Tok::Word(w) => out.push((*at, w.clone())),
                Tok::Mark(')') => break,
                _ => {}
            }
            i += 1;
        }
    }
    Some(out)
}
