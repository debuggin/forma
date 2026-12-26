//! Reads from the syntax tree of a file which functions and types are in it and how far each goes. Which nodes declare
//! one stands in a table for each language.

use ast_grep_core::tree_sitter::LanguageExt;
use ast_grep_language::{Language, SupportLang};
use papaya::HashMap;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use tree_sitter::{Node, Parser};

/// A function or type with a name and a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// With the types it stands in.
    pub name: String,
    /// Where the comment above it begins, or else the same as `first`.
    pub from: usize,
    pub first: usize,
    pub last: usize,
    pub function: bool,
}

struct Kinds {
    functions: &'static [&'static str],
    types: &'static [&'static str],
    /// What stands around a declaration and begins before it.
    around: &'static [&'static str],
    /// Between a type and what is in it.
    between: &'static str,
}

const NONE: &[&str] = &[];

fn kinds(lang: SupportLang) -> Option<Kinds> {
    use SupportLang as L;
    let (functions, types, around, between): (&[&str], &[&str], &[&str], &str) = match lang {
        L::C | L::Cpp => (
            &["function_definition"],
            &["class_specifier", "struct_specifier", "union_specifier", "enum_specifier"],
            &["template_declaration", "linkage_specification"],
            "::",
        ),
        L::CSharp => (
            &[
                "method_declaration",
                "constructor_declaration",
                "destructor_declaration",
                "operator_declaration",
                "conversion_operator_declaration",
                "local_function_statement",
                "property_declaration",
                "indexer_declaration",
            ],
            &[
                "class_declaration",
                "record_declaration",
                "struct_declaration",
                "interface_declaration",
                "enum_declaration",
            ],
            NONE,
            ".",
        ),
        L::Go => {
            (&["function_declaration", "method_declaration"], &["type_spec"], &["type_declaration"], ".")
        }
        L::Rust => (
            &["function_item"],
            &["struct_item", "enum_item", "union_item", "trait_item", "impl_item", "macro_definition"],
            NONE,
            "::",
        ),
        L::Lua => (&["function_declaration", "assignment_statement"], NONE, NONE, "."),
        L::Python => (&["function_definition"], &["class_definition"], &["decorated_definition"], "."),
        L::Bash => (&["function_definition"], NONE, NONE, "."),
        L::JavaScript | L::TypeScript | L::Tsx => (
            &[
                "function_declaration",
                "generator_function_declaration",
                "method_definition",
                "variable_declarator",
            ],
            &["class_declaration", "interface_declaration", "enum_declaration", "abstract_class_declaration"],
            &["export_statement", "lexical_declaration", "variable_declaration"],
            ".",
        ),
        L::Java => (
            &["method_declaration", "constructor_declaration"],
            &["class_declaration", "interface_declaration", "enum_declaration", "record_declaration"],
            NONE,
            ".",
        ),
        L::Kotlin => (&["function_declaration"], &["class_declaration", "object_declaration"], NONE, "."),
        L::Scala => (
            &["function_definition"],
            &["class_definition", "object_definition", "trait_definition", "enum_definition"],
            NONE,
            ".",
        ),
        L::Ruby => (&["method", "singleton_method"], &["class", "module"], NONE, "."),
        L::Swift => (
            &["function_declaration", "init_declaration", "deinit_declaration"],
            &["class_declaration", "protocol_declaration"],
            NONE,
            ".",
        ),
        L::Php => (
            &["function_definition", "method_declaration"],
            &["class_declaration", "interface_declaration", "trait_declaration", "enum_declaration"],
            NONE,
            ".",
        ),
        _ => return None,
    };
    Some(Kinds { functions, types, around, between })
}

/// The language whose functions can be read in a file. A header is read as C++, which has nearly all of C in it.
pub fn language(path: &Path) -> Option<SupportLang> {
    let lang = match path.extension().and_then(|e| e.to_str()) {
        Some("h" | "hxx" | "inl" | "ipp" | "tpp" | "inc" | "cppm" | "ixx") => SupportLang::Cpp,
        _ => SupportLang::from_path(path)?,
    };
    kinds(lang).map(|_| lang)
}

/// The functions of so many contents are kept. All of them are let go when there are more, and read again when asked for.
const MOST_KEPT: usize = 50_000;

/// By the content itself, so what is kept can never be out of date, and files that are the same share it.
type Kept = HashMap<(SupportLang, [u8; 32]), Arc<Vec<Holder>>>;

/// The same as `holders`, but a content is parsed only the first time. Parsing is most of the work of an answer.
pub fn known(lang: SupportLang, text: &[u8]) -> Arc<Vec<Holder>> {
    static KEPT: LazyLock<Kept> = LazyLock::new(HashMap::new);
    let kept = KEPT.pin();
    let content = (lang, Sha256::digest(text).into());
    if let Some(known) = kept.get(&content) {
        return known.clone();
    }
    let read = Arc::new(holders(lang, text));
    if kept.len() >= MOST_KEPT {
        kept.clear();
    }
    kept.insert(content, read.clone());
    read
}

/// All functions and types of a text, in its order.
pub fn holders(lang: SupportLang, text: &[u8]) -> Vec<Holder> {
    let Some(kinds) = kinds(lang) else {
        return Vec::new();
    };
    let mut parser = Parser::new();
    parser.set_language(&lang.get_ts_language()).expect("the language fits the parser it was built with");
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut found: Vec<Holder> = Vec::new();
    // Each node with the name of the type around it.
    let mut open = vec![(tree.root_node(), String::new())];
    while let Some((node, mut within)) = open.pop() {
        let function = kinds.functions.contains(&node.kind());
        if (function || kinds.types.contains(&node.kind()))
            && let Some(name) = name(lang, node, text)
        {
            let name = if within.is_empty() { name } else { format!("{within}{}{name}", kinds.between) };
            let mut outer = node;
            while let Some(around) = outer.parent()
                && kinds.around.contains(&around.kind())
                && alone(around, outer)
            {
                outer = around;
            }
            let first = outer.start_position().row + 1;
            found.push(Holder {
                name: name.clone(),
                from: comment_above(outer).unwrap_or(first),
                first,
                last: last_line(node),
                function,
            });
            if !function {
                within = name;
            }
        }
        let mut cursor = node.walk();
        open.extend(node.named_children(&mut cursor).map(|child| (child, within.clone())));
    }
    found.sort_by_key(|h| (h.first, std::cmp::Reverse(h.last)));
    found
}

/// The innermost of them that holds a line. A comment belongs to what it stands above.
pub fn at(holders: &[Holder], line: usize) -> Option<&Holder> {
    let around = holders.iter().filter(|h| h.from <= line && line <= h.last);
    around.min_by_key(|h| h.last - h.from)
}

/// Whether a node is the only one of its kind in the one around it.
fn alone(around: Node, node: Node) -> bool {
    let mut cursor = around.walk();
    around.named_children(&mut cursor).filter(|child| child.kind() == node.kind()).count() == 1
}

/// A node may end with the line's end, which counts as the start of the next line.
fn last_line(node: Node) -> usize {
    let end = node.end_position();
    if end.column == 0 && end.row > node.start_position().row { end.row } else { end.row + 1 }
}

/// The first line of the comments and attributes that stand right above a node.
fn comment_above(node: Node) -> Option<usize> {
    let mut first = node.start_position().row;
    let mut above = node.prev_sibling();
    while let Some(comment) = above
        && (comment.kind().contains("comment") || comment.kind() == "attribute_item")
        && last_line(comment) == first
        && comment.prev_sibling().is_none_or(|before| last_line(before) <= comment.start_position().row)
    {
        first = comment.start_position().row;
        above = comment.prev_sibling();
    }
    (first < node.start_position().row).then_some(first + 1)
}

fn read(node: Node, text: &[u8]) -> String {
    read_between(node.start_byte(), node.end_byte(), text)
}

fn read_between(start: usize, end: usize, text: &[u8]) -> String {
    let read = String::from_utf8_lossy(&text[start..end]);
    read.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The parameters of a conversion such as `operator bool()`, which is no function declarator in the tree.
fn conversion(node: Node) -> Option<Node> {
    let mut at = node;
    while at.kind() == "qualified_identifier" {
        at = at.child_by_field_name("name")?;
    }
    if at.kind() != "operator_cast" {
        return None;
    }
    while at.kind() != "abstract_function_declarator" {
        at = at.child_by_field_name("declarator")?;
    }
    at.child_by_field_name("parameters")
}

/// The name of a function or type that has a body here, or nothing.
fn name(lang: SupportLang, node: Node, text: &[u8]) -> Option<String> {
    let field = |name| node.child_by_field_name(name);
    match (lang, node.kind()) {
        (SupportLang::C | SupportLang::Cpp, "function_definition") => {
            let mut at = field("declarator")?;
            loop {
                if let Some(cast) = conversion(at) {
                    return Some(read_between(at.start_byte(), cast.start_byte(), text));
                }
                if at.kind() == "function_declarator" {
                    break;
                }
                at = at
                    .child_by_field_name("declarator")
                    .or_else(|| at.named_child(at.named_child_count().checked_sub(1)? as u32))?;
            }
            let name = read(at.child_by_field_name("declarator")?, text);
            // A macro in front makes the type a part of the name for the parser.
            Some(if name.contains("operator") { name } else { name.rsplit(' ').next()?.to_string() })
        }
        // Without a body the type is only named here.
        (SupportLang::C | SupportLang::Cpp, _) => {
            field("body")?;
            Some(read(field("name")?, text))
        }
        (SupportLang::Go, "method_declaration") => {
            let receiver = read(field("receiver")?, text);
            let owner = receiver.trim_matches(['(', ')']).rsplit([' ', '*']).next()?;
            let owner = owner.split('[').next()?;
            Some(format!("{owner}.{}", read(field("name")?, text)))
        }
        (SupportLang::Rust, "impl_item") => {
            let name = read(field("type")?, text);
            Some(name.split('<').next()?.to_string())
        }
        (SupportLang::Lua, "assignment_statement") => {
            let mut cursor = node.walk();
            let values = node.named_children(&mut cursor).find(|c| c.kind() == "expression_list")?;
            let value = values.named_child(0)?;
            (value.kind() == "function_definition").then(|| node.named_child(0).map(|n| read(n, text)))?
        }
        (SupportLang::JavaScript | SupportLang::TypeScript | SupportLang::Tsx, "variable_declarator") => {
            let value = field("value")?;
            matches!(value.kind(), "arrow_function" | "function_expression" | "function")
                .then(|| read(node.child_by_field_name("name").expect("a declarator has a name"), text))
        }
        (SupportLang::CSharp, "indexer_declaration") => Some("this[]".into()),
        (SupportLang::CSharp, "destructor_declaration") => Some(format!("~{}", read(field("name")?, text))),
        (SupportLang::CSharp, "operator_declaration") => {
            Some(format!("operator {}", read(field("operator")?, text)))
        }
        (SupportLang::CSharp, "conversion_operator_declaration") => {
            Some(format!("operator {}", read(field("type")?, text)))
        }
        (SupportLang::Swift, "init_declaration") => Some("init".into()),
        (SupportLang::Swift, "deinit_declaration") => Some("deinit".into()),
        _ => {
            let name = field("name").or_else(|| {
                let mut cursor = node.walk();
                node.named_children(&mut cursor).find(|c| c.kind().ends_with("identifier"))
            })?;
            Some(read(name, text))
        }
    }
}
