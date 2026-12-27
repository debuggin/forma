//! PowerShell: scripts, modules, and the methods of classes written in them.

use crate::path::{HOLE, MOST, ROOT, above, fits, joined, normal};
use crate::space::{At, Function, Space, What, Which, Word};
use crate::values::{Vars, named};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::Node;

/// What runs a block in another session, that has none of our functions.
const ELSEWHERE: [&str; 4] = ["start-job", "start-threadjob", "invoke-command", "icm"];

/// The text as the grammar can read it, sign for sign as long as it was: it knows neither `1MB` or `10L` nor a command that
/// begins with `./`.
pub fn readable(text: &[u8]) -> Vec<u8> {
    let mut out = text.to_vec();
    let mut before = b'\n';
    let mut i = 0;
    while i < text.len() {
        let begins = before.is_ascii_whitespace() || b"([{,;=+-*/<>|&.".contains(&before);
        if begins && text[i].is_ascii_digit() && before != b'.' {
            let digits = text[i..].iter().take_while(|sign| sign.is_ascii_digit() || **sign == b'.').count();
            let letters = text[i + digits..].iter().take_while(|sign| sign.is_ascii_alphabetic()).count();
            let unit = text[i + digits..i + digits + letters].to_ascii_lowercase();
            let unit = unit.strip_prefix(b"l").or(unit.strip_prefix(b"d")).unwrap_or(&unit);
            if letters > 0 && [&b""[..], b"kb", b"mb", b"gb", b"tb", b"pb"].contains(&unit) {
                out[i + digits..i + digits + letters].fill(b'0');
            }
            i += digits + letters;
            before = b'0';
            continue;
        }
        if text[i..].starts_with(b"./") && (before.is_ascii_whitespace() || b"({;&|=".contains(&before)) {
            out[i + 1] = b'\\';
        }
        before = text[i];
        i += 1;
    }
    out
}

fn parse(text: &str) -> tree_sitter::Tree {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_powershell::LANGUAGE.into()).expect("the grammar fits the library");
    parser.parse(readable(text.as_bytes()), None).expect("a parse without a limit ends")
}

#[derive(Default)]
struct Class {
    bases: Vec<String>,
    /// By their names in small letters.
    methods: Vec<(String, usize)>,
}

/// On which value a method is called.
enum On {
    Class(String),
    Unknown,
}

struct Call {
    on: On,
    method: String,
    at: At,
    file: String,
    line: usize,
}

#[derive(Default)]
struct Rest {
    classes: BTreeMap<String, Class>,
    calls: Vec<Call>,
    /// The scripts and modules that are being read.
    open: Vec<String>,
    /// What each module that was read hands out.
    modules: HashMap<String, Vec<usize>>,
}

pub fn tell(root: &str, unit: &str) -> String {
    let mut space = Space::new(root, "ps");
    let mut rest = Rest::default();
    script(&mut space, &mut rest, unit, Vars::new(), &At::default());
    methods(&mut space, &rest);
    space.tell(unit)
}

/// Reads a script. Gives back what its variables hold after it, and what it says it hands out.
fn script(
    space: &mut Space,
    rest: &mut Rest,
    file: &str,
    vars: Vars,
    at: &At,
) -> (Vars, Option<Vec<String>>) {
    let Some(text) = space.text(file) else { return (vars, None) };
    let tree = parse(&text);
    if tree.root_node().has_error() {
        space.is_broken();
    }
    rest.open.push(file.to_string());
    let mut walk = Walk {
        space,
        rest,
        text: &text,
        file,
        vars,
        types: HashMap::new(),
        this: None,
        given: vec![],
        out: None,
    };
    for _ in 0..2 {
        walk.look(tree.root_node());
    }
    walk.walk(tree.root_node(), at);
    let end = (walk.vars, walk.out);
    rest.open.pop();
    end
}

/// The calls of methods, when all classes are known.
fn methods(space: &mut Space, rest: &Rest) {
    let is_name =
        |name: &str| rest.classes.values().any(|class| class.methods.iter().any(|(known, _)| known == name));
    for call in &rest.calls {
        let (method, found) = match &call.on {
            On::Class(class) if call.method == "new" => (class.clone(), of_class(rest, class, class, false)),
            On::Class(class) => (call.method.clone(), of_class(rest, class, &call.method, true)),
            On::Unknown => (call.method.clone(), BTreeSet::new()),
        };
        let what = match found.len() {
            1 => {
                let kind = if call.method == "new" { "builds" } else { "call" };
                What::Means(*found.first().expect("it is one"), kind)
            }
            _ if is_name(&method) && !(found.is_empty() && call.method == "new") => {
                let known =
                    rest.classes.values().flat_map(|class| &class.methods).find(|(name, _)| *name == method);
                let name =
                    known.map(|(_, function)| space.functions[*function].name.clone()).unwrap_or(method);
                What::Unsettled(name.rsplit('.').next().unwrap_or(&name).to_string())
            }
            _ => continue,
        };
        space.say(what, &call.at, &call.file, call.line);
    }
}

/// The methods of this name that a value of a class can have: that of the nearest class above, and those of classes that
/// are made from it.
fn of_class(rest: &Rest, class: &str, method: &str, and_below: bool) -> BTreeSet<usize> {
    let own = |class: &Class| -> BTreeSet<usize> {
        class.methods.iter().filter(|(name, _)| name == method).map(|(_, function)| *function).collect()
    };
    let mut found = BTreeSet::new();
    let (mut now, mut seen) = (class.to_string(), BTreeSet::new());
    while let Some(known) = rest.classes.get(&now).filter(|_| seen.insert(now.clone())) {
        found = own(known);
        let base = known.bases.iter().find(|base| rest.classes.contains_key(*base));
        match base.filter(|_| found.is_empty() && and_below) {
            Some(base) => now = base.clone(),
            None => break,
        }
    }
    let mut above: Vec<&str> = if and_below { vec![class] } else { vec![] };
    let mut seen = BTreeSet::new();
    while let Some(base) = above.pop().filter(|base| seen.insert(base.to_string())) {
        for (name, below) in
            rest.classes.iter().filter(|(_, below)| below.bases.iter().any(|known| known == base))
        {
            found.extend(own(below));
            above.push(name);
        }
    }
    found
}

struct Walk<'a, 'r> {
    space: &'a mut Space<'r>,
    rest: &'a mut Rest,
    text: &'a str,
    file: &'a str,
    vars: Vars,
    /// The classes a variable of a function, or of the script, is known to hold; an empty name for anything else.
    types: HashMap<(Option<usize>, String), BTreeSet<String>>,
    /// The class whose method this is.
    this: Option<String>,
    /// The parameters of the functions around.
    given: Vec<Vec<String>>,
    /// What `Export-ModuleMember` names.
    out: Option<Vec<String>>,
}

/// `$script:Name` or `${Name}` as `name`.
fn bare(variable: &str) -> String {
    let name =
        variable.trim_start_matches(['$', '@']).trim_start_matches('{').trim_end_matches('}').to_lowercase();
    match name.split_once(':') {
        Some(("script" | "global" | "local" | "private", name)) => name.to_string(),
        _ => name,
    }
}

/// Down to the one part of a node that says something.
fn core(mut node: Node) -> Node {
    while !matches!(node.kind(), "string_literal" | "invokation_expression" | "member_access" | "command")
        && node.named_child_count() == 1
        && let Some(child) = node.named_child(0)
        && child.byte_range() == node.byte_range()
    {
        node = child;
    }
    node
}

impl Walk<'_, '_> {
    fn of(&self, node: Node) -> &str {
        &self.text[node.byte_range()]
    }

    fn say(&mut self, what: What, node: Node, at: &At) {
        self.space.say(what, at, self.file, node.start_position().row + 1);
    }

    /// What a word or an expression stands for, with forward slashes.
    fn eval(&self, node: Node) -> Vec<String> {
        let node = core(node);
        let unknown = || vec![HOLE.to_string()];
        match node.kind() {
            "variable" => self.var(self.of(node)),
            "string_literal" => {
                let inner = named(node).into_iter().next().unwrap_or(node);
                let text = self.of(inner);
                match inner.kind() {
                    "verbatim_string_characters" => {
                        vec![text[1..text.len().max(2) - 1].replace("''", "'").replace('\\', "/")]
                    }
                    "expandable_string_literal" => self.pieces(inner, 1),
                    _ => unknown(),
                }
            }
            "member_access" => match self.of(node).to_lowercase().as_str() {
                "$myinvocation.mycommand.path" | "$myinvocation.mycommand.definition" => {
                    vec![format!("{ROOT}/{}", self.file)]
                }
                _ => unknown(),
            },
            "parenthesized_expression"
            | "sub_expression"
            | "statement_list"
            | "pipeline"
            | "pipeline_chain"
            | "array_expression"
                if node.named_child_count() == 1 =>
            {
                self.eval(node.named_child(0).expect("it has one"))
            }
            "array_literal_expression" => named(node).into_iter().flat_map(|one| self.eval(one)).collect(),
            "additive_expression" => {
                let parts = named(node);
                match parts[..] {
                    [a, b] if self.text[a.end_byte()..b.start_byte()].trim() == "+" => {
                        joined(vec![self.eval(a), self.eval(b)])
                    }
                    _ => unknown(),
                }
            }
            "invokation_expression" => {
                let of = self.of(node).to_lowercase();
                if of.starts_with("[io.path]::combine(") || of.starts_with("[system.io.path]::combine(") {
                    let list = named(node).pop().and_then(|list| list.named_child(0));
                    self.combined(list.map(named).unwrap_or_default())
                } else {
                    unknown()
                }
            }
            "command" => self.answered(node),
            "command_name"
            | "command_name_expr"
            | "path_command_name"
            | "generic_token"
            | "path_command_name_token"
            | "decimal_integer_literal" => self.pieces(node, 0),
            _ => unknown(),
        }
    }

    /// A text with variables in it, without the signs at both its ends.
    fn pieces(&self, node: Node, ends: usize) -> Vec<String> {
        let (mut at, end) = (node.start_byte() + ends, node.end_byte().saturating_sub(ends));
        let plain = |from: usize, to: usize| vec![self.text[from..to].replace('\\', "/").replace('`', "")];
        let mut parts = vec![];
        for part in named(node).into_iter().filter(|part| part.kind() != "path_command_name_token") {
            if part.start_byte() > at {
                parts.push(plain(at, part.start_byte()));
            }
            parts.push(self.eval(part));
            at = part.end_byte();
        }
        if at < end {
            parts.push(plain(at, end));
        }
        joined(parts)
    }

    fn combined(&self, parts: Vec<Node>) -> Vec<String> {
        let mut all = vec![];
        for part in parts {
            if !all.is_empty() {
                all.push(vec!["/".to_string()]);
            }
            all.push(self.eval(part));
        }
        joined(all)
    }

    /// What a command gives back, for those that put paths together.
    fn answered(&self, command: Node) -> Vec<String> {
        let (name, words, flags) = self.parts(command);
        let has = |flag: &str| flags.iter().any(|known| flag.starts_with(known.as_str()) && known.len() > 2);
        match name.as_deref() {
            Some("join-path") => self.combined(words),
            Some("resolve-path" | "convert-path") if words.len() == 1 => self.eval(words[0]),
            Some("split-path")
                if words.len() == 1 && (flags.is_empty() || flags.len() == 1 && has("-parent")) =>
            {
                let up = |path: String| above(&path).unwrap_or(HOLE.to_string());
                self.eval(words[0]).into_iter().map(up).collect()
            }
            _ => vec![HOLE.to_string()],
        }
    }

    /// The name of a command in small letters, its words, and its flags.
    fn parts<'t>(&self, command: Node<'t>) -> (Option<String>, Vec<Node<'t>>, Vec<String>) {
        let name = command.child_by_field_name("command_name");
        let name = name.filter(|name| name.kind() == "command_name").map(|name| self.of(name).to_lowercase());
        let elements = command.child_by_field_name("command_elements").map(named).unwrap_or_default();
        let is_flag = |node: &Node| node.kind() == "command_parameter";
        let flags =
            elements.iter().filter(|node| is_flag(node)).map(|flag| self.of(*flag).to_lowercase()).collect();
        let words =
            elements.into_iter().filter(|node| !is_flag(node) && node.kind() != "command_argument_sep");
        (name, words.collect(), flags)
    }

    fn var(&self, name: &str) -> Vec<String> {
        let name = bare(name);
        match name.as_str() {
            "psscriptroot" => vec![above(&format!("{ROOT}/{}", self.file)).expect("it has a folder")],
            "pscommandpath" => vec![format!("{ROOT}/{}", self.file)],
            _ => {
                self.vars.get(&name).map_or(vec![HOLE.to_string()], |values| values.iter().cloned().collect())
            }
        }
    }

    fn put(&mut self, name: String, values: Vec<String>) {
        let known = self.vars.entry(name).or_default();
        known.extend(values);
        if known.len() > MOST {
            *known = BTreeSet::from([HOLE.to_string()]);
        }
    }

    /// What an assignment or a loop says of a variable.
    fn take(&mut self, node: Node) {
        match node.kind() {
            "assignment_expression" => {
                let parts = named(node);
                let [left, sign, right] = parts[..] else { return };
                let left = core(left);
                if left.kind() == "variable" {
                    let values = if self.of(sign) == "=" { self.eval(right) } else { vec![HOLE.to_string()] };
                    self.put(bare(self.of(left)), values);
                }
            }
            "foreach_statement" => {
                if let [variable, list, ..] = named(node)[..] {
                    self.put(bare(self.of(variable)), self.eval(list));
                }
            }
            _ => {}
        }
    }

    fn look(&mut self, node: Node) {
        self.take(node);
        named(node).into_iter().for_each(|child| self.look(child));
    }

    fn all(&mut self, nodes: Vec<Node>, at: &At) {
        nodes.into_iter().for_each(|node| self.walk(node, at));
    }

    fn walk(&mut self, node: Node, at: &At) {
        self.take(node);
        match node.kind() {
            "function_statement" => {
                let Some(name) = named(node).into_iter().find(|child| child.kind() == "function_name") else {
                    return;
                };
                let name = self.of(name);
                let name = match name.split_once(':') {
                    Some((scope, name))
                        if ["script", "global", "local", "private"]
                            .contains(&scope.to_lowercase().as_str()) =>
                    {
                        name
                    }
                    _ => name,
                };
                let name = name.to_string();
                self.function(node, name, at);
            }
            "class_statement" => self.class(node, at),
            "script_parameter" => {
                if let Some(variable) = named(node).into_iter().find(|child| child.kind() == "variable") {
                    let class = self.class_named(self.of(node));
                    let name = bare(self.of(variable));
                    self.types.entry((at.from, name)).or_default().insert(class.unwrap_or_default());
                }
                self.all(named(node), at);
            }
            "assignment_expression" => {
                self.typed(node, at);
                self.all(named(node), at);
            }
            "foreach_statement" | "for_statement" | "while_statement" | "do_statement" => {
                let again = at.again.unwrap_or_else(|| self.space.number());
                self.all(named(node), &At { again: Some(again), maybe: true, ..at.clone() });
            }
            "if_statement" | "switch_statement" | "try_statement" => {
                self.all(named(node), &At { maybe: true, ..at.clone() });
            }
            "variable" => {
                if let Some(name) = bare(self.of(node)).strip_prefix("function:") {
                    self.say(What::Names(name.to_string()), node, at);
                }
            }
            "invokation_expression" => {
                self.method(node, at);
                self.all(named(node), at);
            }
            "command" => self.command(node, at),
            _ => self.all(named(node), at),
        }
    }

    fn function(&mut self, node: Node, name: String, at: &At) -> usize {
        let words = |node: Node| self.of(node).split_whitespace().collect::<Vec<_>>().join(" ");
        let mut parameters = vec![];
        let mut lists = named(node);
        if let Some(block) = lists.iter().find(|child| child.kind() == "script_block") {
            lists.extend(named(*block));
        }
        let mut head = name.clone();
        let kinds = ["function_parameter_declaration", "param_block", "class_method_parameter_list"];
        for list in lists.iter().filter(|list| kinds.contains(&list.kind())) {
            head += &format!(" {}", words(*list));
            let mut open = vec![*list];
            while let Some(node) = open.pop() {
                if matches!(node.kind(), "script_parameter" | "class_method_parameter") {
                    let variable = named(node).into_iter().find(|child| child.kind() == "variable");
                    parameters.extend(variable.map(|variable| bare(self.of(variable))));
                } else {
                    open.extend(named(node).into_iter().rev());
                }
            }
        }
        let end = node.end_position();
        let function = self.space.function(Function {
            file: self.file.to_string(),
            first: node.start_position().row + 1,
            column: node.start_position().column + 1,
            last: end.row + (end.column > 0) as usize,
            name,
            head,
            around: at.from,
            runs: BTreeSet::new(),
        });
        if node.kind() == "function_statement" {
            self.say(What::Defines(function), node, at);
        }
        let at = At {
            from: Some(function),
            within: Some(function),
            scopes: at.scopes.clone(),
            wall: at.wall,
            module: at.module,
            ..At::default()
        };
        self.given.push(parameters);
        self.all(named(node), &at);
        self.given.pop();
        function
    }

    fn class(&mut self, node: Node, at: &At) {
        let mut names = vec![];
        let mut methods = vec![];
        for part in named(node) {
            match part.kind() {
                "simple_name" => names.push(self.of(part).to_string()),
                "class_method_definition" => methods.push(part),
                _ => self.walk(part, at),
            }
        }
        if names.is_empty() {
            return;
        }
        let name = names.remove(0);
        let mut class =
            Class { bases: names.iter().map(|name| name.to_lowercase()).collect(), methods: vec![] };
        for method in methods {
            let Some(own) = named(method).into_iter().find(|part| part.kind() == "simple_name") else {
                continue;
            };
            let own = self.of(own).to_string();
            let around = self.this.replace(name.to_lowercase());
            let function = self.function(method, format!("{name}.{own}"), at);
            self.this = around;
            class.methods.push((own.to_lowercase(), function));
        }
        self.rest.classes.insert(name.to_lowercase(), class);
    }

    /// The class in `[Name]` at the start of a text.
    fn class_named(&self, text: &str) -> Option<String> {
        let (name, _) = text.strip_prefix('[')?.split_once(']')?;
        name.chars().all(|c| c.is_alphanumeric() || c == '_').then(|| name.to_lowercase())
    }

    fn typed(&mut self, node: Node, at: &At) {
        let parts = named(node);
        let [left, _, right] = parts[..] else { return };
        let (left, right) = (self.of(left).trim(), self.of(right).trim());
        let made = right.split_once("::").and_then(|(class, call)| {
            let is_all = call.to_lowercase().starts_with("new(")
                && call.matches("::").count() == 0
                && !call.contains(").");
            self.class_named(class).filter(|_| is_all)
        });
        let words: Vec<&str> = right.split_whitespace().collect();
        let made = made.or_else(|| match words[..] {
            [new, class, ..] if new.eq_ignore_ascii_case("New-Object") => Some(class.to_lowercase()),
            _ => None,
        });
        let class = self.class_named(left).or(made);
        let Some(name) = left.rfind('$').map(|i| bare(&left[i..])) else { return };
        if class.is_some() || !right.eq_ignore_ascii_case("$null") {
            self.types.entry((at.from, name)).or_default().insert(class.unwrap_or_default());
        }
    }

    fn method(&mut self, node: Node, at: &At) {
        let parts = named(node);
        let (Some(on), Some(method)) =
            (parts.first(), parts.iter().find(|part| part.kind() == "member_name"))
        else {
            return;
        };
        let method = self.of(*method).to_lowercase();
        let text = self.of(*on);
        let on = match on.kind() {
            "type_literal" => self.class_named(text).map_or(On::Unknown, On::Class),
            "variable" if text.eq_ignore_ascii_case("$this") => {
                self.this.clone().map_or(On::Unknown, On::Class)
            }
            "variable" => {
                let name = bare(text);
                let mut around = vec![None];
                around.extend(
                    std::iter::successors(at.from, |inner| self.space.functions[*inner].around).map(Some),
                );
                let known = around.into_iter().rev().find_map(|from| self.types.get(&(from, name.clone())));
                match known.map(|known| known.iter().collect::<Vec<_>>()).as_deref() {
                    Some([class]) if !class.is_empty() => On::Class(class.to_string()),
                    _ => On::Unknown,
                }
            }
            "invokation_expression"
                if text.to_lowercase().contains("]::new(") && text.matches("::").count() == 1 =>
            {
                self.class_named(text).map_or(On::Unknown, On::Class)
            }
            _ => On::Unknown,
        };
        let (file, line) = (self.file.to_string(), node.start_position().row + 1);
        self.rest.calls.push(Call { on, method, at: at.clone(), file, line });
    }

    /// A word without anything in it that is only known when it runs.
    fn literal(&self, node: Node) -> Option<String> {
        if self.of(node).contains('$') && !self.of(node).starts_with('\'') {
            return None;
        }
        match &self.eval(node)[..] {
            [text] if !text.contains([HOLE, ROOT]) => Some(text.clone()),
            _ => None,
        }
    }

    fn word(&self, node: Node) -> Word {
        if let Some(text) = self.literal(node) {
            return Word::Text(text);
        }
        let node = core(node);
        let name = if node.kind() == "variable" { bare(self.of(node)) } else { return Word::Unknown };
        let place = self.given.last().and_then(|given| given.iter().position(|known| *known == name));
        place.map_or(Word::Unknown, |place| Word::One(Which::At(place)))
    }

    fn command(&mut self, node: Node, at: &At) {
        let children = named(node);
        let sign = children.iter().find(|child| child.kind() == "command_invokation_operator");
        let sign = sign.map(|sign| self.of(*sign).to_string()).unwrap_or_default();
        let Some(called) = node.child_by_field_name("command_name") else { return self.all(children, at) };
        let (name, words, flags) = self.parts(node);
        let elsewhere = name.as_deref().is_some_and(|name| ELSEWHERE.contains(&name))
            && !(matches!(name.as_deref(), Some("invoke-command" | "icm"))
                && flags.iter().all(|flag| {
                    "-scriptblock".starts_with(flag.as_str()) || "-argumentlist".starts_with(flag.as_str())
                }))
            || flags.iter().any(|flag| flag.len() > 2 && "-parallel".starts_with(flag.as_str()));
        let inner = if elsewhere {
            let mut inner = at.clone();
            inner.scopes.push(self.space.number());
            inner.wall = inner.scopes.len();
            inner
        } else {
            At { maybe: true, ..at.clone() }
        };
        self.all(words.clone(), &inner);
        if core(called).kind() == "script_block_expression" {
            let mut at = at.clone();
            if sign != "." {
                at.scopes.push(self.space.number());
            }
            return self.walk(core(called), &at);
        }
        self.all(named(called), at);
        for word in &words {
            let text = self.of(core(*word)).trim_matches(['"', '\'']);
            if text.get(..9).is_some_and(|start| start.eq_ignore_ascii_case("function:")) {
                let name = text[9..].trim_start_matches(['\\', '/']).to_string();
                self.say(What::Names(name), node, at);
            }
        }
        let is_path = |text: &str| text.contains('/') || text.to_lowercase().ends_with(".ps1");
        if sign == "." && !self.literal(called).is_some_and(|text| !is_path(&text)) {
            return self.source(called, node, at);
        }
        let Some(name) = self.literal(called) else {
            let shown = format!("{sign} {}", self.of(called)).trim().to_string();
            let (word, can) = (self.word(called), self.eval(called));
            // A script that is started, and no function.
            if can.iter().all(|text| is_path(text)) {
                return;
            }
            return self.say(What::Open(shown, word, can), node, at);
        };
        match name.to_lowercase().as_str() {
            "import-module" | "ipmo" => {
                let has_prefix =
                    flags.iter().any(|flag| flag.len() > 2 && "-prefix".starts_with(flag.as_str()));
                self.import(words.first().copied(), has_prefix, node, at);
            }
            "using" if words.first().is_some_and(|word| self.of(*word).eq_ignore_ascii_case("module")) => {
                self.import(words.get(1).copied(), false, node, at);
            }
            "set-alias" | "new-alias" | "sal" | "nal" => {
                let names = words.iter().map(|word| self.literal(*word)).collect::<Vec<_>>();
                if let Some(Some(alias)) = names.first() {
                    self.say(What::Alias(alias.clone()), node, at);
                }
                if let Some(Some(name)) = names.get(1) {
                    self.say(What::Names(name.clone()), node, at);
                }
            }
            "invoke-expression" | "iex" => {
                self.say(What::Open("Invoke-Expression".into(), Word::Unknown, vec![]), node, at);
                let texts = words.first().map(|word| self.eval(*word)).unwrap_or_default();
                for text in texts {
                    let first =
                        text.trim_start_matches(['&', ' ']).split([' ', ';', '|']).next().unwrap_or_default();
                    self.say(
                        What::Open("Invoke-Expression".into(), Word::Unknown, vec![first.to_string()]),
                        node,
                        at,
                    );
                }
            }
            "export-modulemember" => {
                let names =
                    words.iter().flat_map(|word| self.eval(*word)).filter(|name| !name.contains(HOLE));
                let names: Vec<String> = names.map(|name| name.to_lowercase()).collect();
                self.out.get_or_insert_default().extend(names.clone());
                names.into_iter().for_each(|name| self.say(What::Names(name), node, at));
            }
            "get-command" | "gcm" => {
                for name in words.iter().filter_map(|word| self.literal(*word)).collect::<Vec<_>>() {
                    self.say(What::Names(name), node, at);
                }
            }
            _ => {
                // `Module\Name`
                let is_module = name.matches('/').count() == 1
                    && !name.starts_with(['.', '/', '~'])
                    && !name.contains(':');
                let name =
                    if is_module { name.rsplit('/').next().unwrap_or_default().to_string() } else { name };
                if is_path(&name) {
                    return;
                }
                // With flags it depends on the names of the parameters which one gets which word.
                let words = words.iter().map(|word| self.word(*word)).collect();
                self.say(What::Calls(name, words, flags.is_empty()), node, at);
            }
        }
    }

    fn source(&mut self, path: Node, node: Node, at: &At) {
        let mut unclear = false;
        for value in self.eval(path) {
            let Some(file) = self.space.file(&value, self.file, &["", ".ps1"]) else {
                unclear = true;
                continue;
            };
            if self.rest.open.contains(&file) {
                continue;
            }
            let at = At { from: None, ..at.clone() };
            let (vars, _) = script(self.space, self.rest, &file, self.vars.clone(), &at);
            self.vars = vars;
        }
        if unclear {
            self.say(What::Unclear(format!(". {}", self.of(path))), node, at);
        }
    }

    fn import(&mut self, path: Option<Node>, has_prefix: bool, node: Node, at: &At) {
        let Some(path) = path else { return };
        let mut unclear = has_prefix;
        for value in self.eval(path) {
            // A name alone is that of a module that is installed.
            if !value.contains(['/', HOLE]) && !value.contains(".psm1") && !value.contains(".psd1") {
                continue;
            }
            if value.to_lowercase().ends_with(".dll") {
                continue;
            }
            let file = self.space.file(&value, self.file, &["", ".psd1", ".psm1", "/*.psd1", "/*.psm1"]);
            match file.filter(|_| !has_prefix) {
                Some(file) => {
                    for function in self.module(&file) {
                        self.say(What::HandsOut(function), node, at);
                    }
                }
                None => unclear = true,
            }
        }
        if unclear {
            self.say(What::Unclear(format!("Import-Module {}", self.of(path))), node, at);
        }
    }

    /// Reads a module once and tells what it hands out. It sees nothing of the script that takes it in.
    fn module(&mut self, file: &str) -> Vec<usize> {
        if let Some(known) = self.rest.modules.get(file) {
            return known.clone();
        }
        if self.rest.open.iter().any(|open| open == file) {
            return vec![];
        }
        if file.to_lowercase().ends_with(".psd1") {
            let (inner, names) = self.manifest(file);
            let mut out: Vec<usize> = inner.iter().flat_map(|file| self.module(file)).collect();
            if let Some(names) = names {
                out.retain(|function| {
                    let name = self.space.functions[*function].name.to_lowercase();
                    names.iter().any(|pattern| fits(pattern, &name))
                });
            }
            self.rest.modules.insert(file.to_string(), out.clone());
            return out;
        }
        let since = self.space.items();
        let scopes = vec![self.space.number()];
        let at = At { wall: 1, module: true, scopes, ..At::default() };
        let (_, names) = script(self.space, self.rest, file, Vars::new(), &at);
        let mut out = self.space.defined(since, &at.scopes);
        if let Some(names) = names.filter(|names| !names.is_empty()) {
            out.retain(|function| {
                let name = self.space.functions[*function].name.to_lowercase();
                names.iter().any(|pattern| fits(pattern, &name))
            });
        }
        self.rest.modules.insert(file.to_string(), out.clone());
        out
    }

    /// The modules a manifest is made of, and the functions it lets out where it names them.
    fn manifest(&mut self, file: &str) -> (Vec<String>, Option<Vec<String>>) {
        let Some(text) = self.space.text(file) else { return (vec![], None) };
        let tree = parse(&text);
        let (mut modules, mut names) = (vec![], None);
        let mut open = vec![tree.root_node()];
        while let Some(node) = open.pop() {
            let parts = named(node);
            if let ("hash_entry", [key, value, ..]) = (node.kind(), &parts[..]) {
                let mut texts = vec![];
                strings(*value, &text, &mut texts);
                match text[key.byte_range()].to_lowercase().as_str() {
                    "rootmodule" | "moduletoprocess" | "nestedmodules" => modules.extend(texts),
                    "functionstoexport" => {
                        names = Some(texts.iter().map(|name| name.to_lowercase()).collect())
                    }
                    _ => {}
                }
            }
            open.extend(parts);
        }
        let folder = file.rsplit_once('/').map_or("", |(folder, _)| folder);
        let inner =
            modules.iter().filter_map(|name| normal(&format!("{folder}/{}", name.replace('\\', "/"))));
        let inner = inner.filter(|name| name.to_lowercase().ends_with(".psm1")).collect();
        (inner, names)
    }
}

fn strings(node: Node, text: &str, out: &mut Vec<String>) {
    if node.kind() == "string_literal" {
        out.push(text[node.byte_range()].trim_matches(['"', '\'']).to_string());
    }
    named(node).into_iter().for_each(|child| strings(child, text, out));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_grammar_does_not_know_is_written_in_another_way() {
        for text in
            ["$a = 1MB", "if ($x -lt 1.5GB) { f 10L }", "./run.ps1 -A\n./b", "(1kb)", "0xFFL; a", "$x[0]"]
        {
            let read = readable(text.as_bytes());
            assert_eq!(read.len(), text.len());
            assert!(!parse(text).root_node().has_error(), "{text}: {}", String::from_utf8_lossy(&read));
        }
        assert_eq!(readable(b"v1MB 'a/./b' x-1mbit"), b"v1MB 'a/./b' x-1mbit");
    }
}
