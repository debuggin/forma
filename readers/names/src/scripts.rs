//! The names under which C++ gives functions to scripts, and where scripts use them.
use crate::flow::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub struct Offer {
    pub name: String,
    /// Where the name is written, and where the function is.
    pub named: Site,
    /// Nothing when the function's own text could not be read.
    pub function: Option<Site>,
}
#[derive(Default)]
pub struct Scripts {
    pub offers: Vec<Offer>,
    /// (name, place)
    pub uses: BTreeSet<(String, Site)>,
    /// A name used on something whose values aren't all known, that is offered somewhere.
    pub open: BTreeSet<(String, Site)>,
    /// The same, where it is read and not called: mostly a field of a result that happens to have the name.
    pub open_reads: BTreeSet<(String, Site)>,
    /// A name read from a table of the host that has no such name.
    pub absent: BTreeSet<(String, Site)>,
}

/// `script`: whether a file is a script.
pub fn read(
    f: &Flow,
    roots: &[(String, u32)],
    script: impl Fn(u32) -> bool,
    registered: Option<Sym>,
) -> Scripts {
    let mut out = Scripts::default();
    let mut path: BTreeMap<u32, String> = BTreeMap::new();
    let mut names: BTreeMap<(u32, Sym), String> = BTreeMap::new();
    let mut leaves: BTreeSet<Sym> = BTreeSet::new();
    let mut by_fun: BTreeMap<FnId, BTreeSet<String>> = BTreeMap::new();
    let mut open: VecDeque<u32> = VecDeque::new();
    for (n, t) in roots {
        path.insert(*t, n.clone());
        open.push_back(*t);
    }
    let functions = |v: V| -> Vec<FnId> {
        match v {
            V::Fn(c) => vec![f.closures[c as usize].0],
            V::Tab(t) => f
                .function_field
                .and_then(|k| f.tabs[t as usize].fields.get(&k))
                .map(|c| {
                    f.value(*c)
                        .iter()
                        .filter_map(|v| if let V::Fn(c) = v { Some(f.closures[*c as usize].0) } else { None })
                        .collect()
                })
                .unwrap_or_default(),
            _ => vec![],
        }
    };
    let is_function = |v: V| {
        !functions(v).is_empty()
            || matches!(v, V::Tab(t) if registered.is_some() && f.tabs[t as usize].ty == registered)
    };
    let offer =
        |out: &mut Scripts, by_fun: &mut BTreeMap<FnId, BTreeSet<String>>, name: &str, named: Site, v: V| {
            let l = functions(v);
            if l.is_empty() && is_function(v) {
                out.offers.push(Offer { name: name.to_string(), named, function: None });
            }
            for fun in l {
                by_fun.entry(fun).or_default().insert(name.to_string());
                out.offers.push(Offer {
                    name: name.to_string(),
                    named,
                    function: Some(f.funs[fun as usize].site),
                });
            }
        };
    // Objects are reached through what functions give back, so every type of theirs is a root of its own.
    let text = |c: u32| f.value(c).iter().find_map(|v| if let V::Str(s) = v { f.text(*s) } else { None });
    if let Some([ty, tn, methods, mn, mf]) = f.object {
        for (i, t) in f.tabs.iter().enumerate() {
            if t.ty != Some(ty) {
                continue;
            }
            let Some(name) = t.fields.get(&tn).and_then(|c| text(*c)) else { continue };
            let held = t.fields.get(&methods).map(|c| f.value(*c).clone()).unwrap_or_default();
            for l in held {
                let V::Tab(l) = l else { continue };
                for c in f.tabs[l as usize].fields.values() {
                    for m in f.value(*c) {
                        let V::Tab(m) = m else { continue };
                        let m = &f.tabs[*m as usize];
                        let (Some(n), Some(g)) = (m.puts.get(&mn), m.fields.get(&mf)) else { continue };
                        for (_, _, n) in n {
                            let V::Str(s) = n else { continue };
                            let (Some(k), Some(Piece::Lit(sym, at))) =
                                (f.text(*s), f.strs[*s as usize].first().cloned())
                            else {
                                continue;
                            };
                            let full = format!("{name}:{k}");
                            names.insert((i as u32, sym), full.clone());
                            leaves.insert(sym);
                            for v in f.value(*g) {
                                offer(&mut out, &mut by_fun, &full, at, *v);
                            }
                        }
                    }
                }
            }
        }
    }
    // A table that stands for several has a name only where it hangs in one place.
    let mut places: BTreeMap<u32, BTreeSet<(u32, Sym)>> = BTreeMap::new();
    for (i, t) in f.tabs.iter().enumerate() {
        for (k, puts) in &t.puts {
            for (_, _, v) in puts {
                if let V::Tab(n) = v
                    && f.tabs[*n as usize].many
                {
                    places.entry(*n).or_default().insert((i as u32, *k));
                }
            }
        }
    }
    let several = |t: u32| places.get(&t).is_some_and(|p| p.len() > 1);
    while let Some(t) = open.pop_front() {
        let base = path[&t].clone();
        for (k, puts) in &f.tabs[t as usize].puts {
            let key = f.syms.get(*k);
            if key.starts_with('#') || *k == f.star {
                continue;
            }
            let full = if base.is_empty() { key.to_string() } else { format!("{base}.{key}") };
            names.insert((t, *k), full.clone());
            for (named, _, v) in puts {
                if is_function(*v) {
                    leaves.insert(*k);
                    offer(&mut out, &mut by_fun, &full, *named, *v);
                } else if let V::Tab(n) = v
                    && !path.contains_key(n)
                    && !several(*n)
                {
                    path.insert(*n, full.clone());
                    open.push_back(*n);
                }
            }
        }
    }
    let seen = f.seen.as_ref().expect("the values are settled");
    let offered: BTreeSet<&String> = out.offers.iter().map(|o| &o.name).collect();
    let known: BTreeSet<&String> = names.values().collect();
    let in_script = |s: &Site| script(s.file);
    let mut linked: BTreeSet<Site> = BTreeSet::new();
    let mut read: BTreeSet<(Site, Sym)> = BTreeSet::new();
    for (site, t, k) in seen.gets.iter().filter(|g| in_script(&g.0)) {
        if *k == f.star {
            // Which of them is meant is only known at run time.
            if let Some(p) = path.get(t).filter(|_| f.tabs[*t as usize].ty.is_some()) {
                out.open.insert((format!("{p}...."), *site));
            }
            continue;
        }
        if let Some(n) = names.get(&(*t, *k)) {
            read.insert((*site, *k));
            if offered.contains(n) {
                out.uses.insert((n.clone(), *site));
                linked.insert(*site);
            }
        } else if let Some(p) = path.get(t) {
            // Several tables may stand for one path, as when a host leaves its own out: absent is what none of them has.
            let n = format!("{p}.{}", f.syms.get(*k));
            let table = &f.tabs[*t as usize];
            if !known.contains(&n) && !table.many && !table.puts.contains_key(&f.star) {
                out.absent.insert((n, *site));
            }
        } else if f.tabs[*t as usize].many && several(*t) && f.tabs[*t as usize].ty.is_some() {
            out.open.insert((f.syms.get(*k).to_string(), *site));
        }
    }
    for (site, fun) in seen.calls.iter().filter(|c| in_script(&c.0)) {
        // Called under a name of the script's own: which registered name it is, is known when there is only one.
        if let Some(n) = by_fun.get(fun)
            && n.len() == 1
            && !linked.contains(site)
        {
            out.uses.insert((n.first().unwrap().clone(), *site));
        }
    }
    // What Lua has of its own is not every host's: whose one a script means depends on the program that runs it.
    const OWN: [&str; 24] = [
        "assert",
        "collectgarbage",
        "dofile",
        "error",
        "getmetatable",
        "ipairs",
        "load",
        "loadfile",
        "loadstring",
        "next",
        "pairs",
        "pcall",
        "print",
        "rawequal",
        "rawget",
        "rawlen",
        "rawset",
        "require",
        "select",
        "setmetatable",
        "tonumber",
        "tostring",
        "type",
        "xpcall",
    ];
    for u in out.uses.extract_if(.., |u| OWN.contains(&u.0.as_str())) {
        out.open.insert(u);
    }
    for (site, k) in seen.open_gets.iter().filter(|g| in_script(&g.0)) {
        if leaves.contains(k) && !read.contains(&(*site, *k)) {
            let to = if seen.open_calls.contains(&(*site, *k)) { &mut out.open } else { &mut out.open_reads };
            to.insert((f.syms.get(*k).to_string(), *site));
        }
    }
    out
}
