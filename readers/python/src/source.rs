//! One file by its syntax: the functions and classes with their extent, in whose code a place is, and what is imported.

use anyhow::{Context, Result};
use std::collections::{BTreeSet, HashMap};
use tree_sitter::{Node, Parser, Tree};

/// A line and a column as Pyrefly counts them: from 1, the column in bytes.
pub type Place = (usize, usize);

pub struct Item {
    pub id: String,
    /// As `file.Class.function`.
    pub name: String,
    pub is_class: bool,
    pub first: usize,
    pub last: usize,
    /// Its head on one line.
    pub head: String,
    /// The class it is written in, when nothing else is between.
    pub in_class: bool,
    /// That class is a Protocol: it says what others have.
    pub in_protocol: bool,
    /// What a decorator has made of it runs in its place.
    pub is_decorated: bool,
}

/// Decorators after which the function itself still runs.
const PLAIN: [&str; 10] = [
    "staticmethod",
    "classmethod",
    "property",
    "setter",
    "getter",
    "deleter",
    "abstractmethod",
    "override",
    "overload",
    "final",
];

pub struct Source {
    pub path: String,
    pub bytes: Vec<u8>,
    pub tree: Tree,
    pub items: Vec<Item>,
    /// The item whose name stands here.
    pub at: HashMap<Place, usize>,
    /// The functions with the bytes of their body, the outer ones first.
    bodies: Vec<(std::ops::Range<usize>, usize)>,
    /// What an import binds, with the module it names.
    pub imports: Vec<Import>,
    /// While it is read: the class around is a Protocol.
    protocol: bool,
}

pub struct Import {
    pub bound: String,
    /// So many folders up; 0 for one that is not relative.
    pub up: usize,
    pub module: String,
    /// What is taken from the module, which can be a module itself.
    pub part: Option<String>,
}

pub fn place(node: Node) -> Place {
    (node.start_position().row + 1, node.start_position().column + 1)
}

impl Source {
    pub fn read(path: &str, bytes: Vec<u8>) -> Result<Self> {
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_python::LANGUAGE.into())?;
        let tree = parser.parse(&bytes, None).context("the syntax cannot be read")?;
        let mut one = Self {
            path: path.to_string(),
            bytes,
            tree: tree.clone(),
            items: vec![],
            at: HashMap::new(),
            bodies: vec![],
            imports: vec![],
            protocol: false,
        };
        let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".py");
        // A package is called by its folder.
        let stem = match path.rsplit('/').nth(1) {
            Some(folder) if stem == "__init__" => folder,
            _ => stem,
        };
        one.look(tree.root_node(), &mut vec![], stem, false, &mut HashMap::new());
        Ok(one)
    }

    pub fn text(&self, node: Node) -> String {
        String::from_utf8_lossy(&self.bytes[node.byte_range()]).into_owned()
    }

    fn look(
        &mut self,
        node: Node,
        around: &mut Vec<String>,
        stem: &str,
        in_class: bool,
        seen: &mut HashMap<String, usize>,
    ) {
        let kind = node.kind();
        if matches!(kind, "import_statement" | "import_from_statement") {
            self.import(node);
        }
        let named = matches!(kind, "function_definition" | "class_definition");
        let Some(name) = node.child_by_field_name("name").filter(|_| named) else {
            for child in children(node) {
                self.look(child, around, stem, in_class, seen);
            }
            return;
        };
        around.push(self.text(name));
        let inner = around.join(".");
        let count = seen.entry(inner.clone()).or_default();
        *count += 1;
        let first = node.start_position().row + 1;
        // Of several with one name, as the getter and the setter of a property, each is one of its own.
        let id = if *count == 1 {
            format!("py|{}|{inner}", self.path)
        } else {
            format!("py|{}|{inner}@@{first}", self.path)
        };
        let body = node.child_by_field_name("body");
        let head =
            self.bytes[node.start_byte()..body.map_or(node.end_byte(), |body| body.start_byte())].to_vec();
        let head = String::from_utf8_lossy(&head).split_whitespace().collect::<Vec<_>>().join(" ");
        let is_class = kind == "class_definition";
        let decorators =
            node.parent().filter(|up| up.kind() == "decorated_definition").map(children).unwrap_or_default();
        let is_decorated = decorators.into_iter().filter(|part| part.kind() == "decorator").any(|part| {
            let text = self.text(part);
            !PLAIN.contains(&text.trim_start_matches('@').trim().rsplit('.').next().unwrap_or_default())
        });
        let at = self.items.len();
        self.at.insert(place(name), at);
        self.items.push(Item {
            id,
            name: format!("{stem}.{inner}"),
            is_class,
            first,
            last: node.end_position().row + 1,
            head: head.trim_end_matches([':', ' ']).to_string(),
            in_class: in_class && !is_class,
            in_protocol: in_class && self.protocol,
            is_decorated: is_decorated && !is_class,
        });
        if let Some(body) = body.filter(|_| !is_class) {
            self.bodies.push((body.byte_range(), at));
        }
        let above =
            node.child_by_field_name("superclasses").map(|above| self.text(above)).unwrap_or_default();
        let before = std::mem::replace(&mut self.protocol, is_class && above.contains("Protocol"));
        for child in children(node) {
            self.look(child, around, stem, is_class, seen);
        }
        self.protocol = before;
        around.pop();
    }

    fn import(&mut self, node: Node) {
        let from = node.child_by_field_name("module_name");
        let (mut up, mut module) = (0, String::new());
        if let Some(from) = from {
            let text = self.text(from);
            module = text.trim_start_matches('.').trim().to_string();
            up = text.len() - text.trim_start_matches('.').len();
        }
        let mut cursor = node.walk();
        let names: Vec<Node> = node.children_by_field_name("name", &mut cursor).collect();
        for name in &names {
            let (named, bound) = match (name.child_by_field_name("name"), name.child_by_field_name("alias")) {
                (Some(named), Some(alias)) => (self.text(named), self.text(alias)),
                _ => (self.text(*name), self.text(*name).split('.').next().unwrap_or_default().to_string()),
            };
            self.imports.push(match from {
                Some(_) => Import { bound, up, module: module.clone(), part: Some(named) },
                None => Import { bound, up: 0, module: named, part: None },
            });
        }
        if names.is_empty() && from.is_some() {
            self.imports.push(Import { bound: String::new(), up, module, part: None });
        }
    }

    /// The function in whose code a place runs. A decorator and the default of a parameter run where the function is
    /// written, and not in it.
    pub fn around(&self, byte: usize) -> String {
        let inner = self
            .bodies
            .iter()
            .filter(|(range, _)| range.contains(&byte))
            .min_by_key(|(range, _)| range.len());
        inner.map_or_else(|| format!("outside:{}", self.path), |(_, at)| self.items[*at].id.clone())
    }

    /// The smallest node that goes from one place to another. Of `a < b < c` the second half is none of its own.
    pub fn node(&self, from: Place, to: Place) -> Option<Node<'_>> {
        let point = |(line, column): Place| tree_sitter::Point { row: line - 1, column: column - 1 };
        self.tree.root_node().descendant_for_point_range(point(from), point(to))
    }

    /// The files an import can mean: beside the file, and in each folder above it. Those that are not there count too, for
    /// one that comes changes the meaning.
    pub fn candidates(&self, there: &dyn Fn(&str) -> bool) -> BTreeSet<String> {
        let mut folder = self.path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let mut folders = vec![folder];
        while !folder.is_empty() {
            folder = folder.rsplit_once('/').map_or("", |(folder, _)| folder);
            folders.push(folder);
        }
        let mut found = BTreeSet::new();
        for import in &self.imports {
            let roots = match import.up {
                0 => &folders[..],
                up => folders.get(up - 1..up).unwrap_or_default(),
            };
            let mut parts: Vec<&str> = import.module.split('.').filter(|part| !part.is_empty()).collect();
            parts.extend(import.part.as_deref());
            for root in roots {
                for length in usize::from(import.up == 0)..=parts.len() {
                    let path: Vec<&str> = [*root]
                        .into_iter()
                        .chain(parts[..length].iter().copied())
                        .filter(|part| !part.is_empty())
                        .collect();
                    let path = path.join("/");
                    let init =
                        if path.is_empty() { "__init__.py".into() } else { format!("{path}/__init__.py") };
                    // Only the first part decides which folder is meant.
                    for file in [format!("{path}.py"), init] {
                        if there(&file) || length <= 1 && file != ".py" {
                            found.insert(file);
                        }
                    }
                }
            }
        }
        found
    }
}

pub fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

/// What a string says, its escapes resolved; nothing for bytes. What an f-string puts in is left out.
pub fn string(source: &Source, node: Node) -> Option<String> {
    let mut out = String::new();
    let mut raw = false;
    for child in children(node) {
        match child.kind() {
            "string_start" => {
                let start = source.text(child).to_lowercase();
                if start.contains('b') {
                    return None;
                }
                raw = start.contains('r');
            }
            "string_content" => {
                let mut at = child.start_byte();
                for escape in
                    children(child).into_iter().filter(|part| part.kind() == "escape_sequence" && !raw)
                {
                    out += &String::from_utf8_lossy(&source.bytes[at..escape.start_byte()]);
                    out += &resolved(&source.text(escape));
                    at = escape.end_byte();
                }
                out += &String::from_utf8_lossy(&source.bytes[at..child.end_byte()]);
            }
            _ => {}
        }
    }
    Some(out)
}

fn resolved(escape: &str) -> String {
    let rest = &escape[1..];
    let number = |digits: &str, base| {
        u32::from_str_radix(digits, base).ok().and_then(char::from_u32).map(String::from)
    };
    let one = match rest.as_bytes().first() {
        Some(b'n') => Some("\n".to_string()),
        Some(b't') => Some("\t".to_string()),
        Some(b'r') => Some("\r".to_string()),
        Some(b'\n' | b'\r') => Some(String::new()), // the line goes on
        Some(b'\\' | b'\'' | b'"') => Some(rest.to_string()),
        Some(b'x' | b'u' | b'U') => number(&rest[1..], 16),
        Some(b'0'..=b'7') => number(rest, 8),
        _ => None,
    };
    one.unwrap_or_else(|| escape.to_string())
}
