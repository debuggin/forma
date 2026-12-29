//! How a name is used where it stands in a file, by the syntax alone. Which function or type is meant only a compiler can
//! tell.

use super::{Lang, grammar, kinds};
use ast_grep_language::SupportLang;
use std::ops::Range;
use tree_sitter::{Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum How {
    Called,
    /// After a dot or an arrow: of an object, a class or a module.
    CalledOf,
    Of,
    /// Only said to be there, and written elsewhere.
    Declared,
    Named,
    /// The file has a function of this name itself.
    Own,
}

/// A name in a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub how: How,
    /// What stands before it and `::`, or the type that the declaration is in.
    pub scope: Option<String>,
    /// It stands in a type or in a function that is written with a scope before its name. Elsewhere C++ calls no method
    /// without an object.
    pub in_type: bool,
}

/// How the name is used in each of these places, that come in rising order. None in a comment or a text, and where the file
/// gives the name to something of its own that is no function.
pub fn uses(lang: Lang, text: &[u8], places: &[Range<usize>]) -> Vec<Option<Use>> {
    let named = || Some(Use { how: How::Named, scope: None, in_type: true });
    let (Some(grammar), Some(kinds), mut parser) = (grammar(lang), kinds(lang), Parser::new()) else {
        return places.iter().map(|_| named()).collect();
    };
    parser.set_language(&grammar).expect("the language fits the parser it was built with");
    let readable = (lang == Lang::PowerShell).then(|| forma_shell::powershell::readable(text));
    let Some(tree) = parser.parse(readable.as_deref().unwrap_or(text), None) else {
        return places.iter().map(|_| named()).collect();
    };
    let root = tree.root_node();
    let mut found: Vec<Option<Use>> = Vec::with_capacity(places.len());
    // The names of variables and the like, each with where it means that.
    let mut shadows: Vec<(&[u8], Range<usize>)> = Vec::new();
    while let Some(place) = places.get(found.len()) {
        let around = around(root, place);
        let (leaf, _) = *around.last().expect("the root is there");
        if lang == Lang::Svelte && leaf.kind().ends_with("raw_text") {
            // The code in it is parsed for itself, once for all places in it.
            let within = leaf.byte_range();
            let here = places[found.len()..].iter().take_while(|one| one.end <= within.end);
            let here: Vec<Range<usize>> =
                here.map(|one| one.start - within.start..one.end - within.start).collect();
            let is_style = around.iter().rev().nth(1).is_some_and(|(node, _)| node.kind() == "style_element");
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
        // Those around it that have this name themselves, each with whether it is a function.
        let own = around.iter().filter_map(|(node, _)| {
            let is_function = kinds.functions.contains(&node.kind());
            let is_one = is_function || kinds.types.contains(&node.kind());
            let whole = is_one.then(|| super::name(lang, *node, text)).flatten()?;
            let before = whole.as_bytes().strip_suffix(name)?;
            (!before.last().is_some_and(is_part)).then_some((node.start_position().row + 1, is_function))
        });
        let own: Vec<(usize, bool)> = own.collect();
        let is_holder = is_first && own.iter().any(|(first, _)| *first == line);
        let is_function = own.iter().any(|(_, is_function)| *is_function);
        let scope = scope(text, place);
        found.push(if is_prototype(&around) {
            Some(Use {
                how: How::Declared,
                scope: scope.or_else(|| type_around(&around, text)),
                in_type: true,
            })
        } else if is_holder || is_declared(&around) {
            if !is_function {
                shadows.push((name, reach(&around)));
            }
            is_function.then_some(Use { how: How::Own, scope, in_type: true })
        } else {
            let in_type = stands_in_type(&around, text);
            Some(Use { how: used(&around, text, place), scope, in_type })
        });
    }
    for (place, one) in places.iter().zip(&mut found) {
        let is_bare = |one: &Use| one.scope.is_none() && matches!(one.how, How::Named | How::Called);
        let is_it = |(name, reach): &(&[u8], Range<usize>)| {
            *name == &text[place.clone()] && reach.contains(&place.start)
        };
        if one.as_ref().is_some_and(is_bare) && shadows.iter().any(is_it) {
            *one = None;
        }
    }
    found
}

/// How far a variable, a parameter or a field gives its name a meaning of its own: from there to the end of the block or
/// function around it, and in a type everywhere.
fn reach(around: &[(Node, Option<&str>)]) -> Range<usize> {
    let (leaf, _) = around[around.len() - 1];
    let holds = |kind: &str| {
        !kind.ends_with("declarator")
            && [
                "block",
                "body",
                "compound",
                "function",
                "method",
                "lambda",
                "closure",
                "for_",
                "declaration_list",
            ]
            .iter()
            .any(|one| kind.contains(one))
    };
    let outer = around.iter().rev().skip(1).find(|(node, _)| holds(node.kind()));
    let (outer, _) = outer.unwrap_or(&around[0]);
    let is_type = outer.kind().ends_with("declaration_list");
    if is_type { outer.byte_range() } else { leaf.start_byte()..outer.end_byte() }
}

/// Whether a place in C++ is in a type, or in a function written outside of its type.
fn stands_in_type(around: &[(Node, Option<&str>)], text: &[u8]) -> bool {
    around.iter().any(|(node, _)| match node.kind() {
        // What the parser has not understood can be anything.
        "class_specifier" | "struct_specifier" | "union_specifier" | "ERROR" => true,
        "function_definition" => node.child_by_field_name("declarator").is_some_and(|head| {
            let to = head.child_by_field_name("parameters").map_or(head.end_byte(), |node| node.start_byte());
            text[head.start_byte()..to].windows(2).any(|sign| sign == b"::")
        }),
        "preproc_arg" => true,
        _ => false,
    })
}

/// The nodes a place stands in, each with its field in the one before, from the root down to the innermost.
fn around<'a>(root: Node<'a>, place: &Range<usize>) -> Vec<(Node<'a>, Option<&'a str>)> {
    let mut cursor = root.walk();
    let mut path = vec![(root, None)];
    while cursor.goto_first_child_for_byte(place.start).is_some() {
        let node = cursor.node();
        if node.start_byte() > place.start || node.end_byte() < place.end {
            break;
        }
        path.push((node, cursor.field_name()));
    }
    path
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

/// What stands before a name and `::`.
fn scope(text: &[u8], place: &Range<usize>) -> Option<String> {
    let before = text[..place.start].trim_ascii_end().strip_suffix(b"::")?;
    let begin = before.iter().rposition(|byte| !is_part(byte)).map_or(0, |end| end + 1);
    Some(String::from_utf8_lossy(&before[begin..]).into_owned())
}

/// Whether it is a function of C or C++ that is declared here and written elsewhere.
fn is_prototype(around: &[(Node, Option<&str>)]) -> bool {
    let mut outer = around.iter().rev().skip_while(|(node, _)| node.kind() != "function_declarator");
    let is_name = around.iter().rev().take_while(|(node, _)| node.kind() != "function_declarator");
    is_name.into_iter().all(|(_, field)| matches!(field, Some("name" | "declarator")))
        && outer.next().is_some()
        && outer.find(|(node, _)| !node.kind().ends_with("_declarator")).is_some_and(|(node, _)| {
            matches!(node.kind(), "declaration" | "field_declaration" | "friend_declaration")
        })
}

/// The name of the innermost type around a place.
fn type_around(around: &[(Node, Option<&str>)], text: &[u8]) -> Option<String> {
    let of = around
        .iter()
        .rev()
        .find(|(node, _)| ["class_specifier", "struct_specifier", "union_specifier"].contains(&node.kind()));
    let name = of?.0.child_by_field_name("name")?;
    Some(super::read(name, text))
}

/// Whether a declaration around it gives this name to what it declares.
fn is_declared(around: &[(Node, Option<&str>)]) -> bool {
    for at in (1..around.len()).rev() {
        let kind = around[at - 1].0.kind();
        let is_name = match around[at].1 {
            Some(field) => matches!(field, "name" | "declarator"),
            // A reference and what is taken apart have no field for it.
            None => matches!(kind, "reference_declarator" | "structured_binding_declarator"),
        };
        if !is_name {
            return false;
        }
        if ["declar", "defin", "_item", "signature", "_spec", "parameter"]
            .iter()
            .any(|one| kind.contains(one))
        {
            return true;
        }
    }
    false
}

/// A use, by what stands before and after the name.
fn used(around: &[(Node, Option<&str>)], text: &[u8], place: &Range<usize>) -> How {
    let (leaf, field) = around[around.len() - 1];
    let before = text[..place.start].trim_ascii_end();
    let ends = |sign: &str| before.ends_with(sign.as_bytes());
    let of = ends(".") && !ends("..")
        || ends("->")
        || ends(":") && !ends("::") && leaf.language().name() == Some("lua");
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
    let is_command = |node: Node| node.kind() == "command_name";
    // Some languages call without a bracket.
    let is_called = after.starts_with(b"(")
        || is_command(leaf)
        || around.iter().rev().nth(1).is_some_and(|(outer, _)| {
            is_command(*outer)
                || outer.kind().contains("call") && matches!(field, Some("name" | "function" | "method"))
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
        found(file, text).into_iter().map(|one| one.map(|one| one.how)).collect()
    }

    fn found(file: &str, text: &str) -> Vec<Option<Use>> {
        let places: Vec<_> = text.match_indices("fare").map(|(at, name)| at..at + name.len()).collect();
        uses(super::super::language(Path::new(file)).unwrap(), text.as_bytes(), &places)
    }

    #[test]
    fn a_call_a_member_and_a_declaration_are_told_apart() {
        use How::{Called, CalledOf, Declared, Named, Of};
        let own = Some(How::Own);
        let one = |how| vec![Some(how)];
        for (file, text, how) in [
            ("a.cpp", "int fare(int);\n", one(Declared)),
            ("a.cpp", "int Ship::fare(int n) { return n; }\n", vec![own]),
            ("a.cpp", "struct S { int fare; void go(int fare); };\n", vec![None, None]),
            (
                "a.cpp",
                "int x() { return fare(1) + s.fare(2) + p->fare; }\n",
                vec![Some(Called), Some(CalledOf), Some(Of)],
            ),
            ("a.cpp", "int x() { return harbour::fare<int>(1); }\n", one(Called)),
            (
                "a.cpp",
                "void x(int fare) { fare(1); }\nvoid y() { { auto fare = 1; go(fare); } go(fare); }\n",
                vec![None, None, None, None, Some(Named)],
            ),
            (
                "a.cpp",
                "void x(const Ship& fare) { go(fare); for (auto& [a, fare] : all) { go(fare); } }\n",
                vec![None; 4],
            ),
            ("a.cpp", "Ship& fare(int);\nint& x = fare(1);\n", vec![Some(Declared), Some(Called)]),
            (
                "a.cpp",
                "struct S { void x() { go(fare); } int fare; };\nint y = S::fare + fare;\n",
                vec![None, None, Some(Named), Some(Named)],
            ),
            ("a.cpp", "bool x() { return fare < 3 && (y > 2); }\n", one(Named)),
            ("a.cpp", "auto x = &fare; // fare\nconst char* y = \"fare\";\n", vec![Some(Named), None, None]),
            ("a.cpp", "#include \"fare.h\"\n#define PAY fare(1)\n", vec![None, Some(Called)]),
            (
                "a.go",
                "package a\nfunc fare() {}\nfunc x() { b.fare(); y := fare }\n",
                vec![own, Some(CalledOf), Some(Named)],
            ),
            (
                "a.cs",
                "class A { int fare => 1; int X() => this.fare; int Y() => fare(2); }\n",
                vec![own, Some(Of), Some(Called)],
            ),
            (
                "a.py",
                "def fare(): return fare()\nx = f\"fare {fare()}\"\n",
                vec![own, Some(Called), None, Some(Called)],
            ),
            (
                "a.lua",
                "function M:fare() end\nM:fare() fare{} x = a .. fare\n",
                vec![own, Some(CalledOf), Some(Called), Some(Named)],
            ),
            (
                "a.ts",
                "const fare = (n: number) => n\nsend(...fare, `fare ${fare(1)}`)\n",
                vec![own, Some(Named), None, Some(Called)],
            ),
            (
                "a.rs",
                "fn fare() {}\nfn x() { fare::<u32>(); vec![s.fare()]; }\n",
                vec![own, Some(Called), Some(CalledOf)],
            ),
            ("a.sh", "fare() { :; }\nfare 1 # fare\necho \"fare\"\n", vec![own, Some(Called), None, None]),
            ("a.ps1", "function fare { }\nfare 1\n", vec![own, Some(Called)]),
            ("a.cmake", "function(fare a)\nendfunction()\nfare(1)\n", vec![own, Some(Called)]),
            (
                "a.svelte",
                "<script>\nconst fare = () => 1\nfare()\n</script>\n<p>{fare()}</p>\n<style>.fare { }</style>\n",
                vec![own, Some(Called), Some(Called), None],
            ),
        ] {
            assert_eq!(read(file, text), how, "{file}: {text}");
        }
    }

    #[test]
    fn a_use_knows_its_scope() {
        let scopes = |text: &str| -> Vec<Option<String>> {
            found("a.cpp", text).into_iter().map(|one| one.and_then(|one| one.scope)).collect()
        };
        let ship = || Some("Ship".to_string());
        let text =
            "struct Ship { int fare(); };\nint x = harbour::Ship::fare() + fare();\nauto y = &Ship::fare;\n";
        assert_eq!(scopes(text), [ship(), ship(), None, ship()]);
    }
}
