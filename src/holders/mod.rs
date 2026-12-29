//! Reads from the syntax tree of a file what its lines stand in, and how far each goes: functions and types in code, keys
//! in settings, statements in SQL, headings in a text. Which nodes declare one stands in a table for each language.

mod keys;
mod sql;
mod words;

pub use words::{How, Use, uses};

use ast_grep_core::tree_sitter::LanguageExt;
use ast_grep_language::{Language, SupportLang};
use papaya::HashMap;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use tree_sitter::{Node, Parser};

/// A language whose files can be read here: those of ast-grep, and some more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Known(SupportLang),
    Batch,
    CMake,
    Containerfile,
    PowerShell,
    Proto,
    Sql,
    Svelte,
    Toml,
}

/// What a line stands in: a function or type with a name and a body, or what does the same in other files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// With the types it stands in.
    pub name: String,
    /// Where the comment above it begins, or else the same as `first`.
    pub from: usize,
    pub first: usize,
    pub last: usize,
    pub function: bool,
    /// A function or type, which is worth reading whole. Of the other parts it is enough to know them.
    pub code: bool,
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

fn kinds(lang: Lang) -> Option<Kinds> {
    use SupportLang as L;
    let (functions, types, around, between): (&[&str], &[&str], &[&str], &str) = match lang {
        Lang::CMake => (&["function_def", "macro_def", "normal_command"], NONE, NONE, "."),
        Lang::PowerShell => (
            &["function_statement", "class_method_definition"],
            &["class_statement", "enum_statement"],
            NONE,
            ".",
        ),
        Lang::Proto => (&["rpc"], &["message", "enum", "service", "oneof", "extend"], NONE, "."),
        Lang::Svelte => (&["snippet_statement"], NONE, NONE, "."),
        Lang::Batch | Lang::Containerfile | Lang::Sql | Lang::Toml => return None,
        Lang::Known(lang) => match lang {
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
                    "pair",
                    "public_field_definition",
                    "field_definition",
                    "assignment_expression",
                    "method_signature",
                    "export_statement",
                ],
                &[
                    "class_declaration",
                    "interface_declaration",
                    "enum_declaration",
                    "abstract_class_declaration",
                ],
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
            L::Markdown => (NONE, &["section"], NONE, " > "),
            _ => return None,
        },
    };
    Some(Kinds { functions, types, around, between })
}

/// The language in which the parts of a file can be read. A header is read as C++, which has nearly all of C in it.
pub fn language(path: &Path) -> Option<Lang> {
    let name = path.file_name()?.to_str()?;
    let ending = path.extension().and_then(|ending| ending.to_str()).unwrap_or_default();
    let known = match (name, ending) {
        ("CMakeLists.txt", _) | (_, "cmake") => return Some(Lang::CMake),
        ("Dockerfile" | "Containerfile", _) | (_, "Dockerfile" | "Containerfile" | "dockerfile") => {
            return Some(Lang::Containerfile);
        }
        (_, "bat" | "cmd") => return Some(Lang::Batch),
        (_, "ps1" | "psm1") => return Some(Lang::PowerShell),
        (_, "proto") => return Some(Lang::Proto),
        (_, "sql") => return Some(Lang::Sql),
        (_, "svelte") => return Some(Lang::Svelte),
        (_, "toml") => return Some(Lang::Toml),
        (_, "h" | "hxx" | "inl" | "ipp" | "tpp" | "inc" | "cppm" | "ixx") => SupportLang::Cpp,
        (_, "jsonc") => SupportLang::Json,
        _ => SupportLang::from_path(path)?,
    };
    let lang = Lang::Known(known);
    (kinds(lang).is_some() || matches!(known, SupportLang::Json | SupportLang::Yaml)).then_some(lang)
}

/// Whether the file has the type that stands before the name of one of its functions.
pub fn is_in_type(all: &[Holder], one: &Holder) -> bool {
    let Some((scope, _)) = one.name.rsplit_once("::") else { return false };
    let is_it =
        |of: &str| of.strip_suffix(scope).is_some_and(|before| before.is_empty() || before.ends_with(':'));
    all.iter().any(|of| of.code && !of.function && is_it(&of.name))
}

/// Whether functions can be written in it.
pub fn has_functions(lang: Lang) -> bool {
    lang == Lang::Batch || kinds(lang).is_some_and(|kinds| !kinds.functions.is_empty())
}

/// Whether the syntax tells what a word in it is.
pub fn has_grammar(lang: Lang) -> bool {
    grammar(lang).is_some()
}

fn grammar(lang: Lang) -> Option<tree_sitter::Language> {
    Some(match lang {
        Lang::Known(lang) => lang.get_ts_language(),
        Lang::CMake => tree_sitter_cmake::LANGUAGE.into(),
        Lang::Containerfile => tree_sitter_containerfile::LANGUAGE.into(),
        Lang::PowerShell => tree_sitter_powershell::LANGUAGE.into(),
        Lang::Proto => tree_sitter_proto::LANGUAGE.into(),
        Lang::Svelte => tree_sitter_svelte_ng::LANGUAGE.into(),
        Lang::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
        Lang::Batch | Lang::Sql => return None,
    })
}

/// The functions of so many contents are kept. All of them are let go when there are more, and read again when asked for.
const MOST_KEPT: usize = 50_000;

/// By the content itself, so what is kept can never be out of date, and files that are the same share it.
type Kept = HashMap<(Lang, [u8; 32]), Arc<Vec<Holder>>>;

/// The same as `holders`, but a content is parsed only the first time. Parsing is most of the work of an answer.
pub fn known(lang: Lang, text: &[u8]) -> Arc<Vec<Holder>> {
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

/// All that lines of a text can stand in, in its order.
pub fn holders(lang: Lang, text: &[u8]) -> Vec<Holder> {
    let mut found = match grammar(lang) {
        None if lang == Lang::Batch => labels(text),
        None => sql::statements(text),
        Some(grammar) => {
            let mut parser = Parser::new();
            parser.set_language(&grammar).expect("the language fits the parser it was built with");
            let readable = (lang == Lang::PowerShell).then(|| forma_shell::powershell::readable(text));
            let Some(tree) = parser.parse(readable.as_deref().unwrap_or(text), None) else {
                return Vec::new();
            };
            let root = tree.root_node();
            match lang {
                Lang::Known(SupportLang::Json | SupportLang::Yaml) | Lang::Toml => keys::keys(root, text),
                Lang::Containerfile => sections(root, text, "from_instruction", stage),
                _ => declared(lang, root, text),
            }
        }
    };
    // Markup outside a snippet belongs to the component's default export.
    if lang == Lang::Svelte && !text.trim_ascii_end().is_empty() {
        let last = text.trim_ascii_end().iter().filter(|sign| **sign == b'\n').count() + 1;
        found.push(Holder { name: "component".into(), from: 1, first: 1, last, function: true, code: true });
    }
    found.sort_by_key(|h| (h.first, std::cmp::Reverse(h.last)));
    found
}

/// What begins with a line of its own and goes on up to the next such line, or to the end of the file.
fn sections(root: Node, text: &[u8], kind: &str, name: fn(Node, &[u8]) -> Option<String>) -> Vec<Holder> {
    let mut cursor = root.walk();
    let begins: Vec<Node> = root.named_children(&mut cursor).filter(|node| node.kind() == kind).collect();
    let end = text.trim_ascii_end().iter().filter(|sign| **sign == b'\n').count() + 1;
    let mut found = Vec::new();
    for (i, node) in begins.iter().enumerate() {
        let first = node.start_position().row + 1;
        let from = comment_above(*node).unwrap_or(first);
        let last = begins
            .get(i + 1)
            .map_or(end, |next| comment_above(*next).unwrap_or(next.start_position().row + 1) - 1);
        if let Some(name) = name(*node, text) {
            found.push(Holder { name, from, first, last, function: false, code: false });
        }
    }
    found
}

/// The labels of a batch file, that are its functions.
fn labels(text: &[u8]) -> Vec<Holder> {
    let found = forma_shell::batch::labels(&String::from_utf8_lossy(text)).into_iter();
    let holder = |label: forma_shell::batch::Label| Holder {
        name: label.name,
        from: label.from,
        first: label.first,
        last: label.last,
        function: true,
        code: true,
    };
    found.map(holder).collect()
}

/// A stage by its name, or else by the image it begins with.
fn stage(node: Node, text: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    let image = node.named_children(&mut cursor).find(|child| child.kind() == "image_spec");
    let name = node.child_by_field_name("as").or(image)?;
    Some(format!("stage {}", read(name, text)))
}

/// The functions and types of code, by the table of its language.
fn declared(lang: Lang, root: Node, text: &[u8]) -> Vec<Holder> {
    let Some(kinds) = kinds(lang) else {
        return Vec::new();
    };
    let mut found: Vec<Holder> = Vec::new();
    // Each node with the name of the type around it.
    let mut open = vec![(root, String::new())];
    while let Some((node, mut within)) = open.pop() {
        // Module and instance scripts have separate scopes. Parse each body as TypeScript,
        // keeping the line numbers of the component.
        if lang == Lang::Svelte
            && node.kind() == "raw_text"
            && node.parent().is_some_and(|p| p.kind() == "script_element")
        {
            let offset = node.start_position().row;
            for mut item in holders(Lang::Known(SupportLang::TypeScript), &text[node.byte_range()]) {
                item.from += offset;
                item.first += offset;
                item.last += offset;
                found.push(item);
            }
        }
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
                function: function && node.kind() != "normal_command",
                code: !matches!(node.kind(), "normal_command" | "section"),
            });
            if !function {
                within = name;
            }
        }
        let mut cursor = node.walk();
        // The commands in a function of CMake belong to it.
        if !(function && lang == Lang::CMake) {
            open.extend(node.named_children(&mut cursor).map(|child| (child, within.clone())));
        }
    }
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

/// The name of what a node declares, or nothing when it only names it.
fn name(lang: Lang, node: Node, text: &[u8]) -> Option<String> {
    let child = |kind: &str| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor).find(|child| child.kind() == kind)
    };
    match (lang, node.kind()) {
        (Lang::Known(lang), _) => name_in_code(lang, node, text),
        (Lang::Svelte, _) => {
            let head = child("snippet_start")?;
            let mut cursor = head.walk();
            let name = head.named_children(&mut cursor).find(|node| node.kind() == "snippet_name")?;
            Some(read(name, text))
        }
        (Lang::CMake, "normal_command") => {
            // One line tells itself what it is.
            (last_line(node) > node.start_position().row + 1).then(|| command(node, text))?
        }
        (Lang::CMake, _) => command(node.named_child(0)?, text),
        (Lang::Proto, "oneof") => Some(read(child("identifier")?, text)),
        (Lang::Proto, "extend") => Some(format!("extend {}", read(child("full_ident")?, text))),
        (Lang::Proto, kind) => Some(read(child(&format!("{kind}_name"))?, text)),
        (Lang::PowerShell, "function_statement") => Some(read(child("function_name")?, text)),
        (Lang::PowerShell, _) => Some(read(child("simple_name")?, text)),
        _ => None,
    }
}

/// A command of CMake with its first argument, which is what it makes or changes: `add_library box`.
fn command(node: Node, text: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    let args = node.named_children(&mut cursor).find(|child| child.kind() == "argument_list");
    let first = args.and_then(|args| {
        let mut cursor = args.walk();
        args.named_children(&mut cursor).find(|child| child.kind() == "argument")
    });
    let command = read(node.named_child(0)?, text);
    Some(first.map_or(command.clone(), |first| format!("{command} {}", read(first, text))))
}

fn name_in_code(lang: SupportLang, node: Node, text: &[u8]) -> Option<String> {
    let field = |name| node.child_by_field_name(name);
    match (lang, node.kind()) {
        (SupportLang::Markdown, _) => {
            let heading = node.named_child(0).filter(|child| child.kind().ends_with("_heading"))?;
            Some(read(heading.child_by_field_name("heading_content")?, text))
        }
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
        (
            SupportLang::JavaScript | SupportLang::TypeScript | SupportLang::Tsx,
            "variable_declarator"
            | "pair"
            | "public_field_definition"
            | "field_definition"
            | "assignment_expression"
            | "export_statement",
        ) => {
            let value = field("value").or_else(|| field("right"))?;
            if !matches!(value.kind(), "arrow_function" | "function_expression" | "function") {
                return None;
            }
            if node.kind() == "export_statement" {
                return Some("default".into());
            }
            let key = field("name")
                .or_else(|| field("key"))
                .or_else(|| field("property"))
                .or_else(|| field("left"))?;
            Some(read(key, text))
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

#[test]
fn svelte_scripts_and_snippets() {
    let text = r#"<!-- <script>function phantom() {}</script> -->
<script module lang="ts">export function price(n: number) {
    return n
}</script>
<script lang="ts">
    // A click
    const buy = () => price(1)
</script>
{#snippet row(n: number)}
    <button onclick={buy}>{price(n)}</button>
{/snippet}
<button onclick={buy}>Buy</button>
<style>button { color: red }</style>"#;
    let lang = language(Path::new("Shop.svelte")).unwrap();
    let all = holders(lang, text.as_bytes());
    let here = |line| at(&all, line).map(|h| (h.name.as_str(), h.first, h.last));
    assert_eq!(here(3), Some(("price", 2, 4)));
    assert_eq!(here(6), Some(("buy", 7, 7)));
    assert_eq!(here(10), Some(("row", 9, 11)));
    assert_eq!(here(12), Some(("component", 1, 13)));
    assert!(!all.iter().any(|h| h.name == "phantom"));
}
