//! How a name is used where it stands in a file, by the syntax alone. Which function or type is meant only a compiler can
//! tell.

use super::{Lang, declared, grammar};
use ast_grep_language::SupportLang;
use std::ops::Range;
use tree_sitter::{Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum How {
    Called,
    /// After a dot or an arrow: of an object, a class or a module.
    CalledOf,
    Of,
    /// The file has something of this name itself, or only says that there is one.
    Declared,
    Named,
}

/// How the name is used in each of these places, that come in rising order. None in a comment or a text.
pub fn uses(lang: Lang, text: &[u8], places: &[Range<usize>]) -> Vec<Option<How>> {
    let (Some(grammar), mut parser) = (grammar(lang), Parser::new()) else {
        return places.iter().map(|_| Some(How::Named)).collect();
    };
    parser.set_language(&grammar).expect("the language fits the parser it was built with");
    let readable = (lang == Lang::PowerShell).then(|| forma_shell::powershell::readable(text));
    let Some(tree) = parser.parse(readable.as_deref().unwrap_or(text), None) else {
        return places.iter().map(|_| Some(How::Named)).collect();
    };
    let root = tree.root_node();
    let holders = declared(lang, root, text);
    let mut found: Vec<Option<How>> = Vec::with_capacity(places.len());
    while let Some(place) = places.get(found.len()) {
        let Some(leaf) = root.descendant_for_byte_range(place.start, place.end) else {
            found.push(Some(How::Named));
            continue;
        };
        if lang == Lang::Svelte && leaf.kind().ends_with("raw_text") {
            // The code in it is parsed for itself, once for all places in it.
            let within = leaf.byte_range();
            let here = places[found.len()..].iter().take_while(|one| one.end <= within.end);
            let here: Vec<Range<usize>> =
                here.map(|one| one.start - within.start..one.end - within.start).collect();
            let is_style = leaf.parent().is_some_and(|around| around.kind() == "style_element");
            found.extend(if is_style {
                vec![None; here.len()]
            } else {
                uses(Lang::Known(SupportLang::TypeScript), &text[within], &here)
            });
            continue;
        }
        if is_text(leaf) {
            found.push(None);
            continue;
        }
        let line = leaf.start_position().row + 1;
        let name = &text[place.clone()];
        let is_first = found.is_empty() || places[found.len() - 1].end <= begin_of_line(text, place.start);
        let is_holder = is_first
            && holders.iter().any(|one| {
                let before = one.name.as_bytes().strip_suffix(name);
                one.first == line && before.is_some_and(|before| !before.last().is_some_and(is_part))
            });
        found.push(Some(if is_holder || is_declared(leaf) { How::Declared } else { used(leaf, text, place) }));
    }
    found
}

fn begin_of_line(text: &[u8], at: usize) -> usize {
    text[..at].iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1)
}

fn is_part(byte: &u8) -> bool {
    byte.is_ascii_alphanumeric() || *byte == b'_' || !byte.is_ascii()
}

/// Whether what stands there is no code. In a text with code in it that code has nodes of its own.
fn is_text(leaf: Node) -> bool {
    let kind = leaf.kind();
    ["comment", "string", "char", "heredoc", "regex", "quoted", "fragment", "jsx_text"]
        .iter()
        .any(|text| kind.contains(text) && !kind.starts_with("unquoted"))
}

/// Whether a declaration around it gives this name to what it declares.
fn is_declared(leaf: Node) -> bool {
    let mut node = leaf;
    while let Some(around) = node.parent() {
        let mut cursor = around.walk();
        let mut at = cursor.goto_first_child();
        while at && cursor.node() != node {
            at = cursor.goto_next_sibling();
        }
        if !matches!(cursor.field_name(), Some("name" | "declarator")) {
            return false;
        }
        let kind = around.kind();
        if ["declar", "defin", "_item", "signature", "_spec", "parameter"].iter().any(|one| kind.contains(one)) {
            return true;
        }
        node = around;
    }
    false
}

/// A use, by what stands before and after the name.
fn used(leaf: Node, text: &[u8], place: &Range<usize>) -> How {
    let before = text[..place.start].trim_ascii_end();
    let ends = |sign: &str| before.ends_with(sign.as_bytes());
    let of = ends(".") && !ends("..") || ends("->") || ends(":") && !ends("::") && leaf.language().name() == Some("lua");
    let mut after = text[place.end..].trim_ascii_start();
    if let Some(types) = after.strip_prefix(b"::<").or_else(|| after.strip_prefix(b"<")) {
        // What it is called with can stand between the name and the bracket.
        let mut depth = 1;
        let end = types.iter().position(|sign| {
            depth += i32::from(*sign == b'<') - i32::from(*sign == b'>');
            depth == 0 || !(is_part(sign) || sign.is_ascii_whitespace() || b"<>:,*&[]?.".contains(sign))
        });
        if let Some(end) = end.filter(|end| types[*end] == b'>') {
            after = types[end + 1..].trim_ascii_start();
        }
    }
    let around = leaf.parent();
    let is_command = |node: Node| node.kind() == "command_name";
    // Some languages call without a bracket.
    let is_called = after.starts_with(b"(")
        || is_command(leaf)
        || around.is_some_and(|around| {
            is_command(around)
                || around.kind().contains("call")
                    && ["name", "function", "method"]
                        .iter()
                        .any(|field| around.child_by_field_name(field) == Some(leaf))
        });
    match (of, is_called) {
        (true, true) => How::CalledOf,
        (true, false) => How::Of,
        (false, true) => How::Called,
        (false, false) => How::Named,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// How `fare` is used in each place of a text.
    fn read(file: &str, text: &str) -> Vec<Option<How>> {
        let places: Vec<_> = text.match_indices("fare").map(|(at, name)| at..at + name.len()).collect();
        uses(super::super::language(Path::new(file)).unwrap(), text.as_bytes(), &places)
    }

    #[test]
    fn a_call_a_member_and_a_declaration_are_told_apart() {
        use How::{Called, CalledOf, Declared, Named, Of};
        let one = |how| vec![Some(how)];
        for (file, text, how) in [
            ("a.cpp", "int fare(int);\n", one(Declared)),
            ("a.cpp", "int Ship::fare(int n) { return n; }\n", one(Declared)),
            ("a.cpp", "struct S { int fare; };\n", one(Declared)),
            ("a.cpp", "int x() { return fare(1) + s.fare(2) + p->fare; }\n", vec![Some(Called), Some(CalledOf), Some(Of)]),
            ("a.cpp", "int x() { return harbour::fare<int>(1); }\n", one(Called)),
            ("a.cpp", "bool x() { return fare < 3 && (y > 2); }\n", one(Named)),
            ("a.cpp", "auto x = &fare; // fare\nconst char* y = \"fare\";\n", vec![Some(Named), None, None]),
            ("a.cpp", "#include \"fare.h\"\n#define PAY fare(1)\n", vec![None, Some(Called)]),
            ("a.go", "package a\nfunc fare() {}\nfunc x() { b.fare(); y := fare }\n", vec![Some(Declared), Some(CalledOf), Some(Named)]),
            ("a.cs", "class A { int fare => 1; int X() => this.fare; int Y() => fare(2); }\n", vec![Some(Declared), Some(Of), Some(Called)]),
            ("a.py", "def fare(): return fare()\nx = f\"fare {fare()}\"\n", vec![Some(Declared), Some(Called), None, Some(Called)]),
            ("a.lua", "function M:fare() end\nM:fare() fare{} x = a .. fare\n", vec![Some(Declared), Some(CalledOf), Some(Called), Some(Named)]),
            ("a.ts", "const fare = (n: number) => n\nsend(...fare, `fare ${fare(1)}`)\n", vec![Some(Declared), Some(Named), None, Some(Called)]),
            ("a.rs", "fn fare() {}\nfn x() { fare::<u32>(); vec![s.fare()]; }\n", vec![Some(Declared), Some(Called), Some(CalledOf)]),
            ("a.sh", "fare() { :; }\nfare 1 # fare\necho \"fare\"\n", vec![Some(Declared), Some(Called), None, None]),
            ("a.ps1", "function fare { }\nfare 1\n", vec![Some(Declared), Some(Called)]),
            ("a.cmake", "function(fare a)\nendfunction()\nfare(1)\n", vec![Some(Declared), Some(Called)]),
            ("a.svelte", "<script>\nconst fare = () => 1\nfare()\n</script>\n<p>{fare()}</p>\n<style>.fare { }</style>\n", vec![Some(Declared), Some(Called), Some(Called), None]),
        ] {
            assert_eq!(read(file, text), how, "{file}: {text}");
        }
    }
}
