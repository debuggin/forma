//! The shell of Unix: sh and bash.

use crate::path::HOLE;
use crate::space::{At, Function, Space, What, Which, Word};
use crate::values::{Values, Vars, named, parse};
use std::collections::BTreeSet;
use tree_sitter::Node;

/// What starts another program with its arguments and hands on the environment, and so the functions exported to it.
const STARTERS: [&str; 9] = ["bash", "env", "exec", "find", "nice", "nohup", "setsid", "timeout", "xargs"];
const SHELLS: [&str; 5] = ["bash", "sh", "dash", "ksh", "zsh"];

pub fn tell(root: &str, unit: &str) -> String {
    let mut space = Space::new(root, "sh");
    let mut open = vec![];
    script(&mut space, unit, unit, Vars::new(), &At::default(), &mut open);
    space.tell(unit)
}

/// Reads a script, and gives back what its variables hold after it.
fn script(space: &mut Space, script: &str, file: &str, vars: Vars, at: &At, open: &mut Vec<String>) -> Vars {
    let Some(text) = space.text(file) else { return vars };
    let tree = parse(&text);
    if tree.root_node().has_error() {
        space.is_broken();
    }
    let mut values = Values { text: &text, script: Some(script), file, vars, cwd: None };
    values.settle(tree.root_node());
    open.push(file.to_string());
    let mut walk = Walk { space, values, first: 1, taken: vec![Which::At(0)], open };
    walk.walk(tree.root_node(), at);
    let vars = walk.values.vars;
    open.pop();
    vars
}

struct Walk<'a, 'r> {
    space: &'a mut Space<'r>,
    values: Values<'a>,
    /// The line of the file on which the text begins.
    first: usize,
    /// For the script and each function around: the argument that is the first one now.
    taken: Vec<Which>,
    /// The scripts that are being read.
    open: &'a mut Vec<String>,
}

impl Walk<'_, '_> {
    fn line(&self, node: Node) -> usize {
        self.first + node.start_position().row
    }

    fn say(&mut self, what: What, node: Node, at: &At) {
        let (file, line) = (self.values.file, self.line(node));
        self.space.say(what, at, file, line);
    }

    fn all(&mut self, nodes: Vec<Node>, at: &At) {
        nodes.into_iter().for_each(|node| self.walk(node, at));
    }

    fn scoped(&mut self, at: &At) -> At {
        let mut at = at.clone();
        at.scopes.push(self.space.number());
        at
    }

    fn walk(&mut self, node: Node, at: &At) {
        self.values.take(node);
        match node.kind() {
            "function_definition" => self.function(node, at),
            "subshell" | "command_substitution" | "process_substitution" => {
                let at = self.scoped(at);
                self.all(named(node), &at);
            }
            // Every part of it runs in a shell of its own.
            "pipeline" => {
                for part in named(node) {
                    let at = self.scoped(at);
                    self.walk(part, &at);
                }
            }
            "for_statement" | "c_style_for_statement" | "while_statement" => {
                let again = at.again.unwrap_or_else(|| self.space.number());
                self.all(named(node), &At { again: Some(again), maybe: true, ..at.clone() });
            }
            "if_statement" | "case_statement" => self.all(named(node), &At { maybe: true, ..at.clone() }),
            "list" => {
                let parts = named(node);
                for (i, part) in parts.into_iter().enumerate() {
                    self.walk(part, &At { maybe: at.maybe || i > 0, ..at.clone() });
                }
            }
            "command" => {
                self.all(named(node), at);
                for words in self.values.commands(node) {
                    self.command(&words, at);
                }
                self.values.moved(node);
            }
            "declaration_command" | "unset_command" => {
                let words = named(node).iter().map(|word| self.values.text(*word).to_string()).collect();
                let kind = self.values.text(node).split_whitespace().next().unwrap_or_default().to_string();
                self.declaration(&kind, words, node, at);
                self.all(named(node), at);
            }
            _ => self.all(named(node), at),
        }
    }

    fn function(&mut self, node: Node, at: &At) {
        let (Some(name), Some(body)) = (node.child_by_field_name("name"), node.child_by_field_name("body"))
        else {
            return;
        };
        let name = self.values.text(name).to_string();
        let function = self.space.function(Function {
            file: self.values.file.to_string(),
            first: self.line(node),
            column: node.start_position().column + 1,
            last: self.first + node.end_position().row,
            head: format!("{name}()"),
            name,
            around: at.from,
            runs: BTreeSet::new(),
        });
        self.say(What::Defines(function), node, at);
        let at = At {
            from: Some(function),
            within: Some(function),
            scopes: at.scopes.clone(),
            wall: at.wall,
            exported: at.exported,
            soft: at.soft,
            ..At::default()
        };
        self.taken.push(Which::At(0));
        self.walk(body, &at);
        let mut cursor = node.walk();
        let after: Vec<Node> = node.children_by_field_name("redirect", &mut cursor).collect();
        self.all(after, &at);
        self.taken.pop();
    }

    /// `export -f name`, `declare -f name` and `unset -f name`.
    fn declaration(&mut self, kind: &str, words: Vec<String>, node: Node, at: &At) {
        if !words.iter().any(|word| word.starts_with('-') && word.contains(['f', 'F'])) {
            return;
        }
        for name in words.into_iter().filter(|word| !word.starts_with('-')) {
            if kind == "unset" {
                self.say(What::Removes(name), node, at);
            } else {
                if kind == "export" {
                    self.space.exported.insert(name.clone());
                }
                self.say(What::Names(name), node, at);
            }
        }
    }

    /// A word without anything in it that is only known when it runs.
    fn literal(&self, node: Node) -> Option<String> {
        fn is_fixed(node: Node) -> bool {
            !node.kind().ends_with("expansion")
                && !node.kind().ends_with("substitution")
                && named(node).into_iter().all(is_fixed)
        }
        let values = self.values.eval(node);
        is_fixed(node).then(|| values.into_iter().next()).flatten().filter(|text| !text.contains(HOLE))
    }

    fn word(&self, node: Node) -> Word {
        if let Some(text) = self.literal(node) {
            return Word::Text(text);
        }
        let now = *self.taken.last().expect("the script has arguments");
        let from = |n: usize| match now {
            Which::At(taken) => Which::At(taken + n),
            Which::Any => Which::Any,
        };
        let text = self.values.text(node).trim_matches('"').trim_start_matches('$');
        let text = text.strip_prefix('{').and_then(|text| text.strip_suffix('}')).unwrap_or(text);
        match text.split_once(':') {
            _ if text == "@" || text == "*" => Word::All(from(0)),
            Some(("@", first)) => match first.parse::<usize>() {
                Ok(first) if first > 0 => Word::All(from(first - 1)),
                _ => Word::Unknown,
            },
            _ => match text.parse::<usize>() {
                Ok(n) if n > 0 => Word::One(from(n - 1)),
                _ => Word::Unknown,
            },
        }
    }

    /// A text that is run as code, at this place.
    fn code(&mut self, node: Node, at: &At) {
        let raw = self.values.text(node);
        let text = match raw.as_bytes().first() {
            Some(b'\'') => raw.trim_matches('\'').to_string(),
            Some(b'"') => raw[1..raw.len().max(2) - 1].replace("\\\"", "\"").replace("\\$", "$"),
            _ => raw.to_string(),
        };
        let tree = parse(&text);
        let mut inner = Walk {
            values: Values {
                text: &text,
                script: self.values.script,
                file: self.values.file,
                vars: self.values.vars.clone(),
                cwd: self.values.cwd.clone(),
            },
            first: self.line(node),
            taken: self.taken.clone(),
            space: &mut *self.space,
            open: &mut *self.open,
        };
        inner.walk(tree.root_node(), at);
    }

    fn command(&mut self, words: &[Node], at: &At) {
        let Some(first) = words.first() else { return };
        let Some(name) = self.literal(*first) else {
            let shown = self.values.text(*first).to_string();
            let word = self.word(*first);
            // Of a list the first is the command, and so is the first word of a text without quotes.
            let list = shown.trim_matches('"').strip_prefix("${").and_then(|text| text.split_once('['));
            let known = list.and_then(|(name, _)| self.values.vars.get(&format!("{name}[0]")));
            let can = known.map_or_else(|| self.values.eval(*first), |known| known.iter().cloned().collect());
            let is_quoted = shown.starts_with('"');
            let one = |text: String| match text.split_whitespace().next() {
                Some(first) if !is_quoted => first.to_string(),
                _ => text,
            };
            let can: Vec<String> = can.into_iter().map(one).collect();
            // A program that is started by its path.
            if can.iter().all(|text| text.contains('/')) {
                return;
            }
            return self.say(What::Open(shown, word, can), *first, at);
        };
        let rest = &words[1..];
        let texts: Vec<Option<String>> = rest.iter().map(|word| self.literal(*word)).collect();
        let is_flag = |i: usize| {
            texts.get(i).is_some_and(|text| text.as_ref().is_some_and(|text| text.starts_with('-')))
        };
        let after_flags = (0..).find(|i| !is_flag(*i)).unwrap_or_default();
        match name.as_str() {
            "." | "source" => self.source(rest.get(after_flags).copied(), *first, at),
            "builtin" | "command" => match texts.first().and_then(Option::as_deref) {
                Some("." | "source" | "eval" | "trap") => self.command(rest, at),
                Some("-v" | "-V") => self.names(&texts[1..], *first, at),
                _ => {}
            },
            "export" | "declare" | "typeset" | "unset" => {
                self.declaration(&name, texts.into_iter().flatten().collect(), *first, at);
            }
            "type" => self.names(&texts, *first, at),
            "complete" => {
                let after = texts
                    .iter()
                    .position(|text| text.as_deref() == Some("-F"))
                    .map_or(texts.len(), |i| i + 1);
                self.names(&texts[after..texts.len().min(after + 1)], *first, at);
            }
            "time" => self.command(&rest[after_flags.min(rest.len())..], at),
            "shift" => {
                let by = texts.first().map_or(Some(1), |text| text.as_ref()?.parse::<usize>().ok());
                self.taken_off(by.filter(|_| !at.maybe && at.again.is_none()));
            }
            // It gives the function or script other arguments.
            "set" if texts.iter().flatten().any(|text| text == "--") => self.taken_off(None),
            "alias" => {
                for text in texts.into_iter().flatten() {
                    if let Some((name, _)) = text.split_once('=') {
                        self.say(What::Alias(name.to_string()), *first, at);
                    }
                }
            }
            "eval" => {
                self.say(What::Open("eval".into(), Word::Unknown, vec![]), *first, at);
                rest.iter().take(1).for_each(|word| self.code(*word, &At { soft: true, ..at.clone() }));
            }
            "trap" => {
                if let Some(word) = rest.get(after_flags).filter(|_| rest.len() > after_flags + 1) {
                    self.code(*word, &At { late: true, maybe: true, ..at.clone() });
                }
            }
            _ => {
                if SHELLS.contains(&name.as_str()) || STARTERS.contains(&name.as_str()) {
                    self.other_shell(&name, rest, &texts, at);
                }
                let words = rest.iter().map(|word| self.word(*word)).collect();
                self.say(What::Calls(name, words, true), *first, at);
            }
        }
    }

    fn taken_off(&mut self, by: Option<usize>) {
        let now = self.taken.last_mut().expect("the script has arguments");
        *now = match (*now, by) {
            (Which::At(taken), Some(by)) => Which::At(taken + by),
            _ => Which::Any,
        };
    }

    fn names(&mut self, texts: &[Option<String>], node: Node, at: &At) {
        for text in texts.iter().flatten().filter(|text| !text.starts_with('-')) {
            self.say(What::Names(text.clone()), node, at);
        }
    }

    /// `bash -c 'code'`: a shell of its own, that has only the functions exported to it.
    fn other_shell(&mut self, name: &str, rest: &[Node], texts: &[Option<String>], at: &At) {
        let is_shell = |text: &str| SHELLS.contains(&text.rsplit('/').next().unwrap_or(text));
        let is_code = |text: &str| text.starts_with('-') && !text.starts_with("--") && text.ends_with('c');
        let shell = if is_shell(name) {
            0
        } else {
            match texts.iter().position(|text| text.as_deref().is_some_and(is_shell)) {
                Some(shell) => shell + 1,
                None => return,
            }
        };
        let code = (shell..texts.len()).find(|i| texts[*i].as_deref().is_some_and(is_code));
        if let Some(code) = code.and_then(|i| rest.get(i + 1)) {
            let mut at = self.scoped(at);
            (at.wall, at.exported) = (at.scopes.len(), true);
            self.taken.push(Which::Any);
            self.code(*code, &at);
            self.taken.pop();
        }
    }

    fn source(&mut self, path: Option<Node>, node: Node, at: &At) {
        let Some(path) = path else { return };
        let mut unclear = false;
        for value in self.values.eval(path) {
            let full = self.values.full(&value).unwrap_or(value);
            let Some(file) = self.space.file(&full, self.values.script.unwrap_or(self.values.file), &[""])
            else {
                unclear = true;
                continue;
            };
            if self.open.contains(&file) {
                continue;
            }
            let vars = self.values.vars.clone();
            let at = At { from: None, ..at.clone() };
            let after =
                script(self.space, self.values.script.unwrap_or_default(), &file, vars, &at, self.open);
            self.values.vars = after;
        }
        if unclear {
            let shown = format!(". {}", self.values.text(path));
            self.say(What::Unclear(shown), node, at);
        }
    }
}
