//! What the languages share when their syntax trees become the expressions of `flow`.
use crate::flow::*;
use tree_sitter::Node as T;

pub struct Scope {
    pub slots: u32,
    pub blocks: Vec<HashMap<String, u32>>,
    pub body: Vec<Stmt>,
}
impl Scope {
    pub fn new() -> Self {
        Scope { slots: 0, blocks: vec![HashMap::default()], body: vec![] }
    }
}

pub struct Low<'a> {
    pub flow: &'a mut Flow,
    pub file: u32,
    pub text: &'a str,
    pub scopes: Vec<Scope>,
}

impl<'a> Low<'a> {
    pub fn site(&self, n: T) -> Site {
        Site { file: self.file, line: n.start_position().row as u32 + 1 }
    }
    pub fn t(&self, n: T) -> &'a str {
        &self.text[n.byte_range()]
    }
    pub fn declare(&mut self, name: &str) -> u32 {
        let s = self.scopes.last_mut().unwrap();
        s.slots += 1;
        s.blocks.last_mut().unwrap().insert(name.to_string(), s.slots - 1);
        s.slots - 1
    }
    pub fn find(&self, name: &str) -> Option<(u16, u32)> {
        for (up, s) in self.scopes.iter().rev().enumerate() {
            for b in s.blocks.iter().rev() {
                if let Some(&i) = b.get(name) {
                    return Some((up as u16, i));
                }
            }
        }
        None
    }
    pub fn stmt(&mut self, s: Stmt) {
        self.scopes.last_mut().unwrap().body.push(s);
    }
    pub fn other(&mut self) -> E {
        self.flow.node(Node::Other)
    }
    pub fn unknown(&mut self) -> E {
        self.flow.node(Node::Unknown)
    }
    pub fn key(&mut self, name: &str, n: T) -> E {
        let s = self.site(n);
        self.flow.lit(name, s)
    }
    pub fn field(&mut self, base: E, name: &str, n: T) -> E {
        let k = self.key(name, n);
        let s = self.site(n);
        self.flow.node(Node::Get(base, k, s))
    }
    pub fn seq(&mut self, l: Vec<E>) -> E {
        self.flow.node(if l.is_empty() { Node::Other } else { Node::Seq(l) })
    }
}

pub fn named<'t>(n: T<'t>) -> Vec<T<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}
pub fn all<'t>(n: T<'t>) -> Vec<T<'t>> {
    let mut c = n.walk();
    n.children(&mut c).collect()
}
pub fn child<'t>(n: T<'t>, kind: &str) -> Option<T<'t>> {
    named(n).into_iter().find(|c| c.kind() == kind)
}
pub fn fields<'t>(n: T<'t>, name: &str) -> Vec<T<'t>> {
    let mut c = n.walk();
    n.children_by_field_name(name, &mut c).filter(|c| c.is_named()).collect()
}

/// The text between two quotes, with the escapes the C family and Lua share put back.
pub fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let mut out: Vec<u8> = vec![];
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 == b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 2;
        let number = |from: usize, radix: u32, most: usize| {
            let n = b[from..].iter().take(most).take_while(|c| (**c as char).is_digit(radix)).count();
            (
                std::str::from_utf8(&b[from..from + n]).ok().and_then(|t| u32::from_str_radix(t, radix).ok()),
                from + n,
            )
        };
        match b[i - 1] {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'x' => {
                let (v, e) = number(i, 16, 2);
                out.push(v.unwrap_or(0) as u8);
                i = e;
            }
            c @ (b'u' | b'U') => {
                let open = b.get(i) == Some(&b'{');
                let (v, e) = number(i + open as usize, 16, if open || c == b'U' { 8 } else { 4 });
                i = e + open as usize;
                let mut u = [0; 4];
                out.extend(v.and_then(char::from_u32).unwrap_or('\u{fffd}').encode_utf8(&mut u).bytes());
            }
            b'z' => {
                while b.get(i).is_some_and(u8::is_ascii_whitespace) {
                    i += 1;
                }
            }
            b'0'..=b'9' => {
                let (v, e) = number(i - 1, 10, 3);
                out.push(v.unwrap_or(0) as u8);
                i = e;
            }
            c => out.push(c),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The first lines the grammar could not read, as (first, last) of each such stretch.
pub fn unread(n: T, out: &mut Vec<(u32, u32)>) {
    if n.is_error() || n.is_missing() {
        out.push((n.start_position().row as u32 + 1, n.end_position().row as u32 + 1));
        return;
    }
    if n.has_error() {
        for c in all(n) {
            unread(c, out);
        }
    }
}

/// The text with only the first branch of every `#if`, line for line, and the lines that were left out. A condition in the
/// middle of an expression gives two halves that no grammar reads as one.
pub fn first_branches(text: &str) -> (String, Vec<(u32, u32)>) {
    let mut out = String::with_capacity(text.len());
    let mut left: Vec<(u32, u32)> = vec![];
    // For each open condition whether its present branch is kept, and whether one was kept already.
    let mut open: Vec<(bool, bool)> = vec![];
    let mut more = false;
    for (i, line) in text.split('\n').enumerate() {
        let d = line.trim_start().strip_prefix('#').map(str::trim_start).filter(|_| !more);
        let word = d.map(|d| d.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or(""));
        let directive = matches!(
            word,
            Some("if" | "ifdef" | "ifndef" | "elif" | "elifdef" | "elifndef" | "else" | "endif")
        );
        match word {
            Some("if" | "ifdef" | "ifndef") => {
                let never = d.is_some_and(|d| d[2..].trim() == "0");
                open.push((!never, !never));
            }
            Some("elif" | "elifdef" | "elifndef" | "else") => {
                if let Some(l) = open.last_mut() {
                    *l = (!l.1, true);
                }
            }
            Some("endif") => {
                open.pop();
            }
            _ => {}
        }
        let kept = open.iter().all(|o| o.0);
        if kept && !directive && !more {
            out.push_str(line);
        } else if !kept && !directive && !line.trim().is_empty() {
            let n = i as u32 + 1;
            match left.last_mut() {
                Some(l) if l.1 + 1 == n => l.1 = n,
                _ => left.push((n, n)),
            }
        }
        more = (directive || more) && line.ends_with('\\');
        out.push('\n');
    }
    out.pop();
    (out, left)
}

/// `Type name = {}` in a parameter list as `Type name = Type{}`, which says the same and which the grammar can read.
pub fn plain_defaults(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(i) = text[from..].find("= {}").map(|i| i + from) {
        let end = i + "= {}".len();
        out.push_str(&text[from..i]);
        from = end;
        let name = text[..i].trim_end();
        let ty = name.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
        let ty = ty.trim_end_matches([' ', '&', '*']);
        let start = ty
            .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | ':' | '<' | '>')))
            .map_or(0, |i| i + 1);
        if ty.len() > start && text[end..].trim_start().starts_with([',', ')']) {
            out.push_str("= ");
            out.push_str(&ty[start..]);
            out.push_str("{}");
        } else {
            out.push_str("= {}");
        }
    }
    out.push_str(&text[from..]);
    out
}
