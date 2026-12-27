//! Links what is tied by a registered name, as facts: one line for each place that offers a name and each that uses it.
mod cmake;
mod cpp;
mod csharp;
mod flow;
mod golang;
mod lower;
mod lua;
mod paths;
mod pg;
mod pgsql;
mod scripts;
mod settings;
mod sql;
mod stage;
mod tree;

use anyhow::{Context, Result, anyhow, bail};
use flow::*;
use sql::{Place, Text};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

/// What a project says about itself.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Project {
    leave_out: Vec<String>,
    scripts: cpp::Words,
    settings: Settings,
    /// Functions that look a native symbol up by its name.
    symbols: Vec<Asked>,
    files: Files,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Files {
    /// The folder images are built from.
    context: String,
    /// Settings whose value is a path of the checkout, or a list of them.
    settings: Vec<String>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Settings {
    schema: String,
    /// Folders of files that give the settings their values.
    values: Vec<String>,
    readers: Vec<Asked>,
}
/// A function that is asked for something by name, and which of its arguments make the name.
#[derive(serde::Deserialize, Clone)]
struct Asked {
    language: String,
    function: String,
    arguments: Vec<usize>,
}

/// The lines a reading gives, each once.
#[derive(Default)]
struct Lines(BTreeSet<String>);
impl Lines {
    fn add(&mut self, l: String) {
        self.0.insert(l);
    }
}

/// What one of the readings found, by the files' own names.
#[derive(Default)]
struct Found {
    lines: Lines,
    texts: BTreeSet<Text>,
    /// Texts of a script that begin at the checkout's folder, or hold it.
    paths: BTreeSet<Text>,
    /// Those of them that are pieces of a longer text.
    pieces: BTreeSet<Text>,
    /// A native symbol: its library when it is declared with one, and its name.
    symbols: Vec<(Option<Text>, Option<Text>, Place)>,
    /// The functions of the names file that are there.
    known: BTreeSet<String>,
}
/// A place stands for the function around it, or for the one that begins there: only the readers of the languages know its id.
fn at(p: &Place) -> String {
    format!("at:{}:{}", p.file, p.line)
}

fn main() -> std::process::ExitCode {
    forma_lines::ended(read())
}

fn read() -> Result<()> {
    let asked = forma_lines::Asked::read(std::env::args().skip(1))?;
    let mut all = String::new();
    for unit in &asked.units {
        all += &unit_of(&asked, unit).with_context(|| unit.clone())?;
    }
    forma_lines::hand_over(&asked.out, &all)?;
    // Everything is on the disk; giving a gigabyte of small pieces back one by one takes longer than the reading.
    std::process::exit(0)
}

/// One unit is a whole tree, by the file that says what is particular about its names.
fn unit_of(asked: &forma_lines::Asked, unit: &str) -> Result<String> {
    let own = std::fs::read(Path::new(&asked.root).join(unit))?;
    let project: Project = serde_json::from_slice(&own)?;
    let ours = |p: &str| !project.leave_out.iter().any(|l| p.starts_with(l));
    let tree = tree::Tree::read(Path::new(&asked.root), |p| ours(p) && wanted(p))?;
    let schema = match tree.texts.get(&project.settings.schema) {
        Some(t) => Some(
            settings::Schema::read(&project.settings.schema, t)
                .map_err(|e| anyhow!("{}: {e}", project.settings.schema))?,
        ),
        None if !project.settings.schema.is_empty() => bail!("there is no {}", project.settings.schema),
        None => None,
    };
    let mut found: Vec<Found> = std::thread::scope(|s| {
        // They share no values, so each is read by itself. Calls are read inside each other, as deep as the code calls.
        let l: Vec<_> = ["lua", "cpp", "go", "cs"]
            .into_iter()
            .map(|what| {
                let (tree, project, schema) = (&tree, &project, &schema);
                std::thread::Builder::new()
                    .name(what.into())
                    .stack_size(1 << 30)
                    .spawn_scoped(s, move || world(what, tree, project, schema.as_ref()))
                    .expect("a thread can be started")
            })
            .collect();
        l.into_iter().map(|t| t.join().expect("the reading ended by itself")).collect()
    });
    let mut lines = Lines::default();
    for f in &mut found {
        lines.0.append(&mut f.lines.0);
    }
    let w = &project.scripts;
    let named = project.settings.readers.iter().chain(&project.symbols).map(|r| &r.function);
    let named = named.chain(&w.root_functions).chain(w.runs.keys()).chain(w.calls.iter().map(|c| &c.with));
    for name in named.filter(|n| !found.iter().any(|f| f.known.contains(*n))) {
        let quoted = format!("\"{name}\"");
        let own = String::from_utf8_lossy(&own);
        let line = own.lines().position(|l| l.contains(&quoted)).map_or(1, |i| i as u32 + 1);
        let p = Place { file: unit.into(), line };
        lines.add(format!("U\t{}\t{unit}\t{line}\tno function {name}", at(&p)));
    }
    if let Some(s) = &schema {
        setting_offers(&s.0, &mut vec![], &mut lines);
        for (p, t) in tree.texts.iter().filter(|t| {
            project.settings.values.iter().any(|v| t.0.starts_with(v.as_str()))
                && *t.0 != project.settings.schema
        }) {
            let j = settings::parse(t).map_err(|e| anyhow!("{p}: {e}"))?;
            let mut l = vec![];
            settings::values(&j, &mut vec![], &mut l);
            for (k, line) in l {
                match s.find(&settings::dotted(&k)) {
                    Some(k) => lines.add(format!(
                        "G\tsetting\t{}\tuses\tat:{p}:{line}\t{p}\t{line}\twrites",
                        settings::dotted(&k)
                    )),
                    None => lines.add(format!(
                        "U\tat:{p}:{line}\t{p}\t{line}\tsetting absent {}",
                        settings::dotted(&k)
                    )),
                }
            }
        }
    }
    for f in &found {
        symbol_lines(&f.symbols, &mut lines);
    }
    file_lines(&tree, &project, &found, &mut lines)?;
    let pieces: BTreeSet<Text> = found.iter_mut().flat_map(|f| std::mem::take(&mut f.pieces)).collect();
    let texts: Vec<Text> =
        found.into_iter().flat_map(|f| f.texts).collect::<BTreeSet<_>>().into_iter().collect();
    let files: Vec<Text> = tree
        .texts
        .iter()
        .filter(|t| ending(t.0) == "sql")
        .map(|(p, t)| {
            Text(
                t.split_inclusive('\n')
                    .enumerate()
                    .map(|(n, l)| Some((l.to_string(), Place { file: p.clone(), line: n as u32 + 1 })))
                    .collect(),
            )
        })
        .collect();
    let texts = postgres_lines(&files, texts, &pieces, &mut lines);
    sql_lines(&texts, &pieces, &mut lines);
    let mut told = forma_lines::Lines::default();
    told.read(unit, &own);
    for (path, sum) in &tree.sums {
        told.say(&["H", path, sum]);
    }
    for l in &lines.0 {
        told.say(&l.split('\t').collect::<Vec<_>>());
    }
    Ok(told.end(unit, true))
}

fn ending(p: &str) -> &str {
    p.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map_or("", |x| x.1)
}
fn wanted(p: &str) -> bool {
    matches!(
        ending(p),
        "lua"
            | "cpp"
            | "cc"
            | "h"
            | "hpp"
            | "inc"
            | "go"
            | "mod"
            | "cs"
            | "json"
            | "jsonc"
            | "sql"
            | "cmake"
            | "sh"
            | "bat"
            | "cmd"
            | "Dockerfile"
            | "dockerignore"
    ) || p.ends_with("CMakeLists.txt")
        || p.ends_with("Dockerfile")
}

fn world(what: &str, tree: &tree::Tree, project: &Project, schema: Option<&settings::Schema>) -> Found {
    let w = &project.scripts;
    let host = |t: &str| {
        t.contains("lua_State") || w.tables.iter().chain(w.object.first()).any(|w| t.contains(w.as_str()))
    };
    let asked: Vec<&str> = project
        .settings
        .readers
        .iter()
        .chain(&project.symbols)
        .filter(|r| r.language == "cpp")
        .map(|r| r.function.as_str())
        .collect();
    // Of C++ only what can hold SQL or ask for a setting; the rest has nothing to say here.
    let says = |t: &str| {
        asked.iter().any(|a| t.contains(a))
            || ["SELECT ", "INSERT ", "UPDATE ", "DELETE ", "CREATE ", "ALTER ", "DROP "]
                .iter()
                .any(|v| t.contains(v))
    };
    let cpp = |p: &str| matches!(ending(p), "cpp" | "cc" | "h" | "hpp" | "inc");
    let files: Vec<&String> = tree
        .texts
        .iter()
        .filter(|(p, t)| match what {
            "lua" => ending(p) == "lua" || cpp(p) && host(t),
            "cpp" => cpp(p) && says(t),
            _ => ending(p) == what,
        })
        .map(|(p, _)| p)
        .collect();
    let mut out = Found::default();
    let mut flow = Flow::new();
    if let Some(s) = schema {
        setting_tables(&mut flow, &s.0, &mut vec![], &files);
        // The solver is given what it needs of the schema, and keeps it for as long as it runs.
        let known: BTreeSet<String> = flow.settings.keys().cloned().collect();
        let s = keys_of(&s.0);
        flow.find_setting =
            Some(Rc::new(move |t| s.find(t).map(|p| settings::dotted(&p)).filter(|d| known.contains(d))));
    }
    let parsed = parse(tree, &files);
    let mut d = cpp::Decls::new();
    let mut go = golang::Decls::new(&mut flow, &tree.texts);
    let mut cs = csharp::Decls::default();
    if what == "lua" {
        lua::builtins(&mut flow);
    }
    for (i, f) in files.iter().enumerate() {
        if cpp(f) {
            cpp::layouts(&mut d, &parsed[i].text, parsed[i].tree.root_node());
        }
    }
    let sources: Vec<_> = files
        .iter()
        .enumerate()
        .filter(|f| cpp(f.1))
        .map(|(i, f)| (i as u32, f.as_str(), parsed[i].tree.root_node(), parsed[i].text.as_str()))
        .collect();
    d.includes(&sources);
    if !w.function_field.is_empty() {
        flow.function_field = Some(flow.syms.id(&w.function_field));
    }
    if let [a, b, c, e, g] = &w.object[..] {
        flow.object = Some([a, b, c, e, g].map(|n| flow.syms.id(n)));
    }
    let mut outside = vec![];
    for (i, f) in files.iter().enumerate() {
        let (text, n, file) = (&parsed[i].text, parsed[i].tree.root_node(), i as u32);
        let id = match ending(f) {
            "lua" => lua::lower(&mut flow, file, f, text, n),
            "go" => golang::lower(&mut flow, &mut go, file, f, text, n),
            "cs" => csharp::lower(&mut flow, &mut cs, file, f, text, n),
            _ => cpp::lower(&mut flow, &mut d, w, file, f, text, n),
        };
        let c = flow.closure(id, Flow::none());
        if let Some(m) = f.strip_suffix(".lua") {
            let k = flow.syms.id(m.rsplit('/').next().unwrap());
            flow.modules.entry(k).or_default().push(c);
            if w.calls.iter().any(|w| w.files.iter().any(|p| f.starts_with(p.as_str()))) {
                flow.handed.insert(c);
            }
        }
        outside.push(c);
    }
    d.resolve(&mut flow);
    go.resolve(&mut flow);
    cs.resolve(&mut flow);
    let mut by_name = |flow: &Flow, r: &Asked| {
        let found = match r.language.as_str() {
            "cpp" => d.functions(flow, &r.function),
            "go" => go.function(flow, &r.function).into_iter().collect(),
            _ => cs.functions(flow, &r.function),
        };
        if !found.is_empty() {
            out.known.insert(r.function.clone());
        }
        found
    };
    for r in &project.settings.readers {
        for f in by_name(&flow, r) {
            flow.readers.insert(f, r.arguments.clone());
        }
    }
    let mut symbols: BTreeMap<FnId, usize> = BTreeMap::new();
    for r in &project.symbols {
        for f in by_name(&flow, r) {
            flow.watch.insert(f);
            symbols.insert(f, r.arguments[0]);
        }
    }
    flow.root_fields = w.root_fields.iter().map(|n| flow.syms.id(n)).collect();
    for n in &w.root_functions {
        for f in d.functions(&flow, n) {
            flow.root_functions.insert(f);
            out.known.insert(n.clone());
        }
    }
    for (n, field) in &w.runs {
        let field = flow.syms.id(field);
        for f in d.functions(&flow, n) {
            flow.runs.insert(f, field);
            out.known.insert(n.clone());
        }
    }
    for c in outside {
        flow.start(c, vec![]);
    }
    let given: Vec<(Sym, u32, &str)> = if what == "lua" {
        w.calls
            .iter()
            .filter_map(|c| Some((flow.syms.id(&c.export), d.function(&flow, &c.with)?, c.name.as_str())))
            .collect()
    } else {
        vec![]
    };
    let pairs: Vec<(Sym, u32)> = given.iter().map(|g| (g.0, g.1)).collect();
    out.known.extend(w.calls.iter().filter(|c| d.function(&flow, &c.with).is_some()).map(|c| c.with.clone()));
    flow.solve(true, &pairs);

    for (i, r) in parsed.iter().enumerate() {
        for (a, b) in &r.left {
            out.lines.add(format!("S\t{}\t{a}\t{b}", files[i]));
        }
    }
    let place = |s: Site| Place { file: files[s.file as usize].clone(), line: s.line };
    let text = |s: u32| {
        Text(
            flow.strs[s as usize]
                .iter()
                .map(|p| {
                    if let Piece::Lit(t, at) = p {
                        Some((
                            flow.syms.get(*t).to_string(),
                            if at.line == 0 { Place { file: String::new(), line: 0 } } else { place(*at) },
                        ))
                    } else {
                        None
                    }
                })
                .collect(),
        )
    };
    let seen = flow.seen.as_ref().expect("the values are settled");
    // The host's own C++ is read with the scripts and again by itself: its texts are taken once, from there.
    let mine = |t: &Text| what != "lua" || t.first().is_some_and(|p| ending(&p.file) == "lua");
    for s in seen
        .strings
        .iter()
        .map(|s| text(*s))
        .filter(|t| t.0.first().is_some_and(|p| p.as_ref().is_some_and(|p| is_sql(&p.0))) && mine(t))
    {
        out.texts.insert(s);
    }
    if what == "lua" {
        for s in seen.strings.iter().filter(|s| flow.strs[**s as usize].contains(&Piece::Root)) {
            // Its place is where the last of its names is written.
            let t = Text(
                flow.strs[*s as usize]
                    .iter()
                    .map(|p| match p {
                        Piece::Lit(t, at) => Some((flow.syms.get(*t).to_string(), place(*at))),
                        Piece::Root => {
                            Some((paths::ROOT.to_string(), Place { file: String::new(), line: 0 }))
                        }
                        Piece::Hole => None,
                    })
                    .collect(),
            );
            out.paths.insert(t);
        }
    }
    for s in seen.strings.intersection(&seen.parts) {
        out.pieces.insert(text(*s));
    }
    for (_, v, a) in &seen.call_args {
        let one = |s: Option<&Set>| {
            s.map(|s| {
                s.iter()
                    .filter_map(|v| if let V::Str(s) = v { Some(text(*s)) } else { None })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
        };
        let at = seen_at(v, &flow, &symbols);
        let site = seen
            .call_args
            .iter()
            .find(|c| std::ptr::eq(&c.2, a))
            .map(|c| place(c.0))
            .expect("it is one of them");
        let (library, names) = match at {
            None => (one(a.first()).into_iter().next(), one(a.get(1))),
            Some(i) => (None, one(a.get(i))),
        };
        let native = at.is_none();
        if names.is_empty() {
            out.symbols.push((library.clone(), None, site.clone()));
        }
        for n in names {
            // A declaration stands where it is; a name that is handed on stands where it is written.
            let p = if native {
                site.clone()
            } else {
                n.0.iter().flatten().last().map_or(site.clone(), |p| p.1.clone())
            };
            if mine(&n) {
                out.symbols.push((library.clone(), Some(n), p));
            }
        }
    }
    setting_uses(&flow, seen, &place, &text, &mine, what, &mut out);
    if what == "lua" {
        let mut roots: Vec<(String, u32)> = flow
            .installed
            .iter()
            .map(|i| (String::new(), i.1))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for (_, c, name) in &given {
            for v in flow.returned_by(*c) {
                if let V::Tab(t) = v {
                    roots.push((name.to_string(), t));
                }
            }
        }
        let registered = (!w.function_type.is_empty()).then(|| flow.syms.id(&w.function_type));
        let s = scripts::read(&flow, &roots, |f| ending(files[f as usize]) == "lua", registered);
        script_lines(&s, &place, &mut out);
    }
    std::mem::forget(flow);
    out
}

/// Which argument holds the symbol; nothing for a declaration, which gives library and symbol.
fn seen_at(v: &V, flow: &Flow, symbols: &BTreeMap<FnId, usize>) -> Option<usize> {
    match v {
        V::Fn(c) => symbols.get(&flow.closures[*c as usize].0).copied(),
        _ => None,
    }
}

fn script_lines(s: &scripts::Scripts, place: &impl Fn(Site) -> Place, out: &mut Found) {
    let whole = |s: Site| {
        let p = place(s);
        format!("{}\t{}\t{}", at(&p), p.file, p.line)
    };
    for o in &s.offers {
        let named = place(o.named);
        let function = o.function.map_or("-".to_string(), |f| at(&place(f)));
        out.lines.add(format!("G\tlua\t{}\toffers\t{function}\t{}\t{}", o.name, named.file, named.line));
    }
    for (n, site) in &s.uses {
        out.lines.add(format!("G\tlua\t{n}\tuses\t{}", whole(*site)));
    }
    for (what, set) in [("", &s.open), ("read ", &s.open_reads), ("absent ", &s.absent)] {
        for (n, site) in set {
            out.lines.add(format!("U\t{}\tlua {what}{n}", whole(*site)));
        }
    }
}

/// The settings once more as plain keys, for the solver of one thread.
fn keys_of(k: &settings::Key) -> settings::Schema {
    fn copy(k: &settings::Key) -> settings::Key {
        settings::Key { places: vec![], inner: k.inner.iter().map(|(n, k)| (n.clone(), copy(k))).collect() }
    }
    settings::Schema(copy(k))
}
fn setting_tables(flow: &mut Flow, k: &settings::Key, path: &mut Vec<String>, _files: &[&String]) -> u32 {
    let at = Site { file: 0, line: 0 };
    let t = flow.table(at, None);
    let name = settings::dotted(path);
    flow.setting_of.insert(t, name.clone());
    flow.settings.insert(name, t);
    for (n, inner) in &k.inner {
        path.push(n.clone());
        let i = setting_tables(flow, inner, path, _files);
        path.pop();
        let key = if n == "[]" { flow.star } else { flow.syms.id(n) };
        flow.put(t, key, &[V::Tab(i)], at, at);
    }
    t
}
fn setting_offers(k: &settings::Key, path: &mut Vec<String>, lines: &mut Lines) {
    for p in &k.places {
        lines.add(format!("G\tsetting\t{}\toffers\t-\t{}\t{}", settings::dotted(path), p.file, p.line));
    }
    for (n, inner) in &k.inner {
        path.push(n.clone());
        setting_offers(inner, path, lines);
        path.pop();
    }
}
fn setting_uses(
    flow: &Flow,
    seen: &Seen,
    place: &impl Fn(Site) -> Place,
    text: &impl Fn(u32) -> Text,
    mine: &impl Fn(&Text) -> bool,
    what: &str,
    out: &mut Found,
) {
    let mut l = std::mem::take(&mut out.lines);
    for (key, to) in &seen.settings {
        let t = text(*key);
        if !mine(&t) {
            continue;
        }
        let Some(p) = t.0.iter().flatten().rfind(|p| p.0 != ".").map(|p| p.1.clone()) else { continue };
        let owner = at(&p);
        match to {
            Some(tab) => {
                l.add(format!("G\tsetting\t{}\tuses\t{owner}\t{}\t{}", flow.setting_of[tab], p.file, p.line))
            }
            None if t.whole().is_some() => {
                l.add(format!("U\t{owner}\t{}\t{}\tsetting absent {}", p.file, p.line, clean(&t.known())))
            }
            None => l.add(format!("U\t{owner}\t{}\t{}\tsetting {}", p.file, p.line, clean(&t.known()))),
        }
    }
    for s in &seen.open_settings {
        let p = place(*s);
        if what != "lua" || ending(&p.file) == "lua" {
            l.add(format!("U\t{}\t{}\t{}\tsetting ...", at(&p), p.file, p.line));
        }
    }
    for (site, t, k) in &seen.gets {
        if let Some(name) = flow.setting_of.get(t) {
            let p = place(*site);
            if what == "lua" && ending(&p.file) != "lua" {
                continue;
            }
            let full = format!("{name}.{}", flow.syms.get(*k));
            if flow.settings.contains_key(&full) {
                l.add(format!("G\tsetting\t{full}\tuses\t{}\t{}\t{}", at(&p), p.file, p.line));
            }
        }
    }
    out.lines = l;
}

fn clean(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn symbol_lines(l: &[(Option<Text>, Option<Text>, Place)], lines: &mut Lines) {
    for (library, name, p) in l {
        let owner = at(p);
        let library = library.as_ref().map(|t| t.known()).unwrap_or_default();
        match name.as_ref().map(|n| (n.whole(), n.known())) {
            Some((Some(n), _)) => {
                lines.add(format!("G\tc\t{n}\tuses\t{owner}\t{}\t{}\t{library}", p.file, p.line))
            }
            Some((None, k)) => lines.add(format!("U\t{owner}\t{}\t{}\tc {}", p.file, p.line, clean(&k))),
            None => lines.add(format!("U\t{owner}\t{}\t{}\tc ...", p.file, p.line)),
        }
    }
}

/// The statements for Postgres: files of SQL, and texts of the code whose tables those files make. What is left is SQLite's.
fn postgres_lines(files: &[Text], texts: Vec<Text>, pieces: &BTreeSet<Text>, lines: &mut Lines) -> Vec<Text> {
    use rayon::prelude::*;
    if files.is_empty() {
        return texts;
    }
    let mut schema = pgsql::Schema::default();
    files.iter().for_each(|f| schema.learn(f));
    // Go speaks to Postgres unless a table says otherwise; any other language only when all its tables are there.
    let go = |t: &Text| t.first().is_some_and(|p| ending(&p.file) == "go");
    let mut own: Vec<&Text> = texts.iter().filter(|t| go(t)).collect();
    own.sort();
    own.iter().for_each(|t| schema.learn(t));
    let read: Vec<(Text, Option<Result<pgsql::Read, String>>)> = texts
        .into_par_iter()
        .map(|t| {
            let r = pgsql::read(&schema, &t);
            let mine = match &r {
                Ok(r) if go(&t) => {
                    r.strangers.is_empty()
                        || r.uses.iter().any(|u| !r.strangers.contains(u.0.split('.').next().unwrap_or("")))
                }
                Ok(r) => r.strangers.is_empty() && !r.uses.is_empty() && r.offers.is_empty(),
                Err(_) => go(&t),
            };
            if mine { (t, Some(r)) } else { (t, None) }
        })
        .collect();
    let whole: Vec<(&Text, Result<pgsql::Read, String>)> =
        files.par_iter().map(|f| (f, pgsql::read(&schema, f))).collect();
    let all = || whole.iter().map(|w| &w.1).chain(read.iter().filter_map(|r| r.1.as_ref())).flatten();
    let offered: BTreeSet<&str> = all().flat_map(|r| &r.offers).map(|o| o.0.as_str()).collect();
    let loose: BTreeSet<&str> =
        all().flat_map(|r| &r.loose).chain(&schema.loose).map(String::as_str).collect();
    // A column that no statement of the code gives its table, when all statements on the table are known.
    let absent: BTreeSet<String> = all()
        .flat_map(|r| &r.uses)
        .filter(|u| {
            let table = u.0.split('.').next().unwrap_or("");
            table != u.0
                && !offered.contains(u.0.as_str())
                && !loose.contains(table)
                && schema
                    .tables
                    .get(table)
                    .is_some_and(|c| !c.is_empty() && !c.contains(&u.0[table.len() + 1..]))
        })
        .map(|u| u.0.clone())
        .collect();
    let mut say = |t: &Text, r: &Result<pgsql::Read, String>| {
        let Some(first) = t.first() else { return };
        match r {
            Ok(r) => {
                for (n, p) in &r.offers {
                    lines.add(format!("G\tsql\t{n}\toffers\t{}\t{}\t{}", at(p), p.file, p.line));
                }
                for (n, w, p) in &r.uses {
                    lines.add(format!(
                        "G\tsql\t{n}\tuses\t{}\t{}\t{}\t{}",
                        at(p),
                        p.file,
                        p.line,
                        if *w { "writes" } else { "reads" }
                    ));
                    if absent.contains(n) {
                        lines.add(format!("U\t{}\t{}\t{}\tsql absent {n}", at(p), p.file, p.line));
                    }
                }
                for (n, p) in &r.open {
                    lines.add(format!("U\t{}\t{}\t{}\tsql {}", at(p), p.file, p.line, clean(n)));
                }
            }
            Err(_) if pieces.contains(t) => {}
            Err(_) if t.whole().is_none() => lines.add(format!(
                "U\t{}\t{}\t{}\tsql {}",
                at(first),
                first.file,
                first.line,
                clean(&t.known())
            )),
            Err(e) if e.contains("at end of input") || e.contains("unterminated") => lines.add(format!(
                "U\t{}\t{}\t{}\tsql {}...",
                at(first),
                first.file,
                first.line,
                clean(&t.known())
            )),
            Err(e) => lines.add(format!(
                "U\t{}\t{}\t{}\tsql refused {}: {}",
                at(first),
                first.file,
                first.line,
                clean(e),
                clean(&t.known())
            )),
        }
    };
    for (t, r) in &whole {
        say(t, r);
    }
    let mut left = vec![];
    for (t, r) in read {
        match r {
            Some(r) => say(&t, &r),
            None => left.push(t),
        }
    }
    left
}

fn file_lines(tree: &tree::Tree, project: &Project, found: &[Found], lines: &mut Lines) -> Result<()> {
    let leave = |p: &str| project.leave_out.iter().any(|l| p.starts_with(l.as_str()));
    let (mut n, left) = cmake::read(tree, leave);
    for f in left {
        lines.add(format!("S\t{f}\t1\t1"));
    }
    let context = &project.files.context;
    for (p, t) in tree.texts.iter().filter(|(p, _)| !leave(p)) {
        match ending(p) {
            "sh" => {
                for (a, b) in stage::shell(tree, p, t, &mut n) {
                    lines.add(format!("S\t{p}\t{a}\t{b}"));
                }
            }
            "bat" | "cmd" => stage::batch(tree, p, t, &mut n),
            // Beside an image's own file it counts from the image's context, by itself from the folder it stands in.
            "dockerignore" => stage::ignore(
                tree,
                p,
                t,
                if p.ends_with("/.dockerignore") || p == ".dockerignore" {
                    paths::folder(p)
                } else {
                    context
                },
                &mut n,
            ),
            _ if p.ends_with("Dockerfile") => stage::dockerfile(tree, p, t, context, &mut n),
            _ => {}
        }
    }
    for t in found.iter().flat_map(|f| &f.paths) {
        // What stands before the folder, as a sentence around a path does, makes it no path.
        let s: String =
            t.0.iter().map(|p| p.as_ref().map_or(paths::HOLE.to_string(), |p| p.0.clone())).collect();
        let Some(at) = t.0.iter().flatten().rfind(|p| p.1.line > 0 && p.0 != "/").map(|p| p.1.clone()) else {
            continue;
        };
        n.rooted(tree, &s, &at);
    }
    for (p, t) in tree.texts.iter().filter(|t| {
        project.settings.values.iter().any(|v| t.0.starts_with(v.as_str())) && *t.0 != project.settings.schema
    }) {
        let j = settings::parse(t).map_err(|e| anyhow!("{p}: {e}"))?;
        let mut l = vec![];
        settings::texts(&j, &mut vec![], 0, &mut l);
        for (k, line, v) in l {
            if project.files.settings.iter().any(|s| *s == settings::dotted(&k).replace("[]", "")) {
                n.rooted(tree, &format!("{}/{v}", paths::ROOT), &Place { file: p.clone(), line });
            }
        }
    }
    for (name, p) in n.uses.iter().filter(|u| u.0 != u.1.file) {
        lines.add(format!("G\tfile\t{name}\tuses\t{}\t{}\t{}", at(p), p.file, p.line));
        if tree.paths.contains(name) {
            lines.add(format!("G\tfile\t{name}\toffers\t-\t{name}\t1"));
        }
    }
    for (what, l) in [("", &n.open), ("absent ", &n.absent)] {
        for (name, p) in l {
            lines.add(format!("U\t{}\t{}\t{}\tfile {what}{}", at(p), p.file, p.line, clean(name)));
        }
    }
    Ok(())
}

fn sql_lines(texts: &[Text], pieces: &BTreeSet<Text>, lines: &mut Lines) {
    use rayon::prelude::*;
    let schema = sql::Schema::new(texts);
    for t in schema.tables.values().flatten() {
        lines.add(format!(
            "G\tsql\t{}\toffers\t{}\t{}\t{}",
            t.name,
            at(&t.place),
            t.place.file,
            t.place.line
        ));
        for (c, p) in &t.columns {
            lines.add(format!("G\tsql\t{}.{c}\toffers\t{}\t{}\t{}", t.name, at(p), p.file, p.line));
        }
    }
    let found: Vec<Vec<String>> = texts
        .par_iter()
        .map(|t| {
            let Some(p) = t.first() else { return vec![] };
            let Some(whole) = t.whole() else {
                return vec![format!("U\t{}\t{}\t{}\tsql {}", at(p), p.file, p.line, clean(&t.known()))];
            };
            let mut out = vec![];
            // A piece that is no statement by itself is told by the text it is part of.
            let piece = pieces.contains(t);
            for (offset, s) in sql::statements(&whole) {
                let made = sql::created(s);
                let query = sql::query_of(s);
                if made.is_some() && query.is_none() {
                    continue;
                }
                let from = query.unwrap_or(0);
                match schema.read(&s[from..], offset + from, t) {
                    sql::Read::Uses { uses: l, missing, gives } => {
                        if let Some(v) = &made {
                            for c in gives {
                                out.push(format!(
                                    "G\tsql\t{v}.{c}\toffers\t{}\t{}\t{}",
                                    at(p),
                                    p.file,
                                    p.line
                                ));
                            }
                        }
                        for m in missing {
                            out.push(format!("U\t{}\t{}\t{}\tsql absent {m}", at(p), p.file, p.line));
                        }
                        for u in l {
                            out.push(format!(
                                "G\tsql\t{}\tuses\t{}\t{}\t{}\t{}",
                                u.name,
                                at(&u.place),
                                u.place.file,
                                u.place.line,
                                if u.writes { "writes" } else { "reads" }
                            ));
                        }
                    }
                    sql::Read::NoTable(_) | sql::Read::No(_) if piece => {}
                    sql::Read::NoTable(n) => out.push(format!(
                        "U\t{}\t{}\t{}\tsql no table {n}: {}",
                        at(p),
                        p.file,
                        p.line,
                        clean(s)
                    )),
                    // It goes on at run time.
                    sql::Read::No(e)
                        if e.contains("incomplete input") || e.contains("unrecognized token") =>
                    {
                        out.push(format!("U\t{}\t{}\t{}\tsql {}...", at(p), p.file, p.line, clean(s)))
                    }
                    sql::Read::No(e) => out.push(format!(
                        "U\t{}\t{}\t{}\tsql refused {}: {}",
                        at(p),
                        p.file,
                        p.line,
                        clean(&e),
                        clean(s)
                    )),
                }
            }
            out
        })
        .collect();
    found.into_iter().flatten().for_each(|l| lines.add(l));
}

/// A file as it was read: its text, line for line, its tree, and the lines nothing was read from.
struct Read {
    text: String,
    tree: tree_sitter::Tree,
    left: Vec<(u32, u32)>,
}

fn parse(tree: &tree::Tree, files: &[&String]) -> Vec<Read> {
    use rayon::prelude::*;
    files
        .par_iter()
        .map(|f| {
            let mut p = tree_sitter::Parser::new();
            let l: tree_sitter::Language = match ending(f) {
                "lua" => tree_sitter_lua::LANGUAGE.into(),
                "go" => tree_sitter_go::LANGUAGE.into(),
                "cs" => tree_sitter_c_sharp::LANGUAGE.into(),
                _ => tree_sitter_cpp::LANGUAGE.into(),
            };
            let branches = !matches!(ending(f), "lua" | "go");
            p.set_language(&l).expect("the grammar fits the library");
            let mut read = |text: String, mut left: Vec<(u32, u32)>| {
                let tree = p.parse(&text, None).expect("a parse without a limit ends");
                lower::unread(tree.root_node(), &mut left);
                left.sort_unstable();
                Read { text, tree, left }
            };
            let lines = |r: &Read| r.left.iter().map(|(a, b)| b - a + 1).sum::<u32>();
            let whole = read(
                if branches && ending(f) != "cs" {
                    lower::plain_defaults(&tree.texts[*f])
                } else {
                    tree.texts[*f].clone()
                },
                vec![],
            );
            if !branches || whole.left.is_empty() || !whole.text.contains("#if") {
                return whole;
            }
            let (text, left) = lower::first_branches(&whole.text);
            let n = left.len();
            let one = read(text, left);
            // Taken when it mends what was broken, not merely moves it.
            if one.left.len() - n < whole.left.len() || lines(&one) < lines(&whole) { one } else { whole }
        })
        .collect()
}
