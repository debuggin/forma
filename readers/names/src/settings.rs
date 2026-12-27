//! The settings a schema declares, by dotted key, and the files that give them values.
use crate::sql::Place;
use std::collections::BTreeMap;

pub enum J {
    Object(Vec<(String, u32, J)>),
    List(Vec<(u32, J)>),
    Text(String),
    Other,
}

/// JSON with comments and trailing commas, each member with its line.
pub fn parse(s: &str) -> Result<J, String> {
    let mut p = P { b: s.as_bytes(), i: 0, line: 1 };
    let v = p.value()?;
    p.space();
    if p.i < p.b.len() { Err(p.wrong("something after the end")) } else { Ok(v) }
}
struct P<'a> {
    b: &'a [u8],
    i: usize,
    line: u32,
}
impl P<'_> {
    fn wrong(&self, what: &str) -> String {
        format!("line {}: {what}", self.line)
    }
    fn space(&mut self) {
        while let Some(&c) = self.b.get(self.i) {
            if c.is_ascii_whitespace() {
                self.line += (c == b'\n') as u32;
                self.i += 1;
            } else if self.b[self.i..].starts_with(b"//") {
                while self.b.get(self.i).is_some_and(|c| *c != b'\n') {
                    self.i += 1;
                }
            } else if self.b[self.i..].starts_with(b"/*") {
                while self.i < self.b.len() && !self.b[self.i..].starts_with(b"*/") {
                    self.line += (self.b[self.i] == b'\n') as u32;
                    self.i += 1;
                }
                self.i = (self.i + 2).min(self.b.len());
            } else {
                break;
            }
        }
    }
    fn text(&mut self) -> Result<String, String> {
        let from = self.i + 1;
        self.i = from;
        while let Some(&c) = self.b.get(self.i) {
            match c {
                b'\\' => self.i += 2,
                b'"' => {
                    let s = std::str::from_utf8(&self.b[from..self.i]).map_err(|_| self.wrong("no UTF-8"))?;
                    self.i += 1;
                    return Ok(crate::lower::unescape(s));
                }
                b'\n' => break,
                _ => self.i += 1,
            }
        }
        Err(self.wrong("a text without an end"))
    }
    fn value(&mut self) -> Result<J, String> {
        self.space();
        match self.b.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                let mut l = vec![];
                loop {
                    self.space();
                    match self.b.get(self.i) {
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Object(l));
                        }
                        Some(b',') => self.i += 1,
                        Some(b'"') => {
                            let line = self.line;
                            let k = self.text()?;
                            self.space();
                            if self.b.get(self.i) != Some(&b':') {
                                return Err(self.wrong("a name without a colon"));
                            }
                            self.i += 1;
                            l.push((k, line, self.value()?));
                        }
                        _ => return Err(self.wrong("no name of a member")),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut l = vec![];
                loop {
                    self.space();
                    match self.b.get(self.i) {
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::List(l));
                        }
                        Some(b',') => self.i += 1,
                        None => return Err(self.wrong("a list without an end")),
                        _ => l.push((self.line, self.value()?)),
                    }
                }
            }
            Some(b'"') => Ok(J::Text(self.text()?)),
            Some(_) => {
                let from = self.i;
                while self.b.get(self.i).is_some_and(|c| !c.is_ascii_whitespace() && !b",]}/".contains(c)) {
                    self.i += 1;
                }
                if self.i == from { Err(self.wrong("no value")) } else { Ok(J::Other) }
            }
            None => Err(self.wrong("no value")),
        }
    }
}

impl J {
    pub fn get(&self, k: &str) -> Option<&J> {
        match self {
            J::Object(l) => l.iter().find(|m| m.0 == k).map(|m| &m.2),
            _ => None,
        }
    }
}

/// One key of the settings: where it is declared, and what is in it. The items of a list stand under `[]`.
#[derive(Default)]
pub struct Key {
    pub places: Vec<Place>,
    pub inner: BTreeMap<String, Key>,
}

pub struct Schema(pub Key);

impl Schema {
    pub fn read(file: &str, text: &str) -> Result<Schema, String> {
        let root = parse(text)?;
        let mut k = Key::default();
        fill(&root, &root, file, &mut k, 0);
        Ok(Schema(k))
    }
    /// The key a dotted text names. A member's name may hold dots itself, so the longest that fits is taken.
    pub fn find(&self, text: &str) -> Option<Vec<String>> {
        fn go(k: &Key, rest: &str, path: &mut Vec<String>) -> bool {
            if rest.is_empty() {
                return true;
            }
            let mut l: Vec<_> = k
                .inner
                .iter()
                .filter(|(n, _)| {
                    rest.strip_prefix(n.as_str()).is_some_and(|r| r.is_empty() || r.starts_with(['.', '[']))
                })
                .collect();
            l.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
            for (n, inner) in l {
                path.push(n.clone());
                if go(inner, rest[n.len()..].trim_start_matches('.'), path) {
                    return true;
                }
                path.pop();
            }
            // An item of a list, by its number.
            if rest.starts_with('[')
                && let (Some(i), Some(e)) = (k.inner.get("[]"), rest.find(']'))
            {
                path.push("[]".into());
                if go(i, rest[e + 1..].trim_start_matches('.'), path) {
                    return true;
                }
                path.pop();
            }
            false
        }
        let mut p = vec![];
        go(&self.0, text, &mut p).then_some(p)
    }
}

/// `a.b[].c`
pub fn dotted(path: &[String]) -> String {
    let mut s = String::new();
    for p in path {
        if !s.is_empty() && p != "[]" {
            s.push('.');
        }
        s.push_str(p);
    }
    s
}

fn fill(root: &J, at: &J, file: &str, k: &mut Key, deep: u32) {
    if deep > 40 {
        return;
    }
    if let Some(J::Text(r)) = at.get("$ref") {
        let to = r.trim_start_matches("#/").split('/').try_fold(root, |j, p| j.get(p));
        if let Some(to) = to {
            fill(root, to, file, k, deep + 1);
        }
    }
    for l in ["allOf", "anyOf", "oneOf"] {
        if let Some(J::List(l)) = at.get(l) {
            l.iter().for_each(|j| fill(root, &j.1, file, k, deep + 1));
        }
    }
    if let Some(J::Object(l)) = at.get("properties") {
        for (n, line, j) in l {
            let inner = k.inner.entry(n.clone()).or_default();
            let p = Place { file: file.into(), line: *line };
            if !inner.places.contains(&p) {
                inner.places.push(p);
            }
            fill(root, j, file, inner, deep + 1);
        }
    }
    for n in ["items", "additionalProperties"] {
        if let Some(j @ J::Object(_)) = at.get(n) {
            fill(root, j, file, k.inner.entry("[]".into()).or_default(), deep + 1);
        }
    }
}

/// Each key a file of values sets, with its line: down to the values, lists whole.
pub fn values(j: &J, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, u32)>) {
    let J::Object(l) = j else { return };
    for (n, line, v) in l {
        path.push(n.clone());
        if matches!(v, J::Object(m) if !m.is_empty()) {
            values(v, path, out);
        } else {
            out.push((path.clone(), *line));
        }
        path.pop();
    }
}

/// Every text a file of values holds, with its key and line.
pub fn texts(j: &J, path: &mut Vec<String>, line: u32, out: &mut Vec<(Vec<String>, u32, String)>) {
    match j {
        J::Object(l) => {
            for (n, line, v) in l {
                path.push(n.clone());
                texts(v, path, *line, out);
                path.pop();
            }
        }
        J::List(l) => {
            path.push("[]".into());
            for (line, v) in l {
                texts(v, path, *line, out);
            }
            path.pop();
        }
        J::Text(t) => out.push((path.clone(), line, t.clone())),
        J::Other => {}
    }
}
