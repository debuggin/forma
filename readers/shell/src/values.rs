//! What the words of a shell script stand for, as far as the script itself says it.

use crate::path::{HOLE, MOST, ROOT, above, joined, tidy};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

pub type Vars = BTreeMap<String, BTreeSet<String>>;

pub fn parse(text: &str) -> tree_sitter::Tree {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_bash::LANGUAGE.into()).expect("the grammar fits the library");
    parser.parse(text, None).expect("a parse without a limit ends")
}

/// The parts of a node, without comments.
pub fn named(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).filter(|child| child.kind() != "comment").collect()
}

fn collect<'t>(node: Node<'t>, kind: &str, out: &mut Vec<Node<'t>>) {
    for child in named(node) {
        if child.kind() == kind {
            out.push(child);
        } else {
            collect(child, kind, out);
        }
    }
}

/// Whether what happens here ends with a subshell or a substitution.
fn inside(node: Node) -> bool {
    std::iter::successors(node.parent(), |node| node.parent()).any(|around| {
        matches!(around.kind(), "command_substitution" | "subshell" | "pipeline" | "function_definition")
    })
}

pub struct Values<'a> {
    pub text: &'a str,
    /// The script that runs, and the file this text stands in, by their paths in the tree. An image has no script.
    pub script: Option<&'a str>,
    pub file: &'a str,
    pub vars: Vars,
    pub cwd: Option<String>,
}

impl Values<'_> {
    pub fn text(&self, node: Node) -> &str {
        &self.text[node.byte_range()]
    }

    /// The path as it is from the folder the script is in at this place, if that is known.
    pub fn full(&self, path: &str) -> Option<String> {
        if path.starts_with([ROOT, HOLE, '/']) {
            return Some(path.to_string());
        }
        self.cwd.as_ref().map(|cwd| format!("{cwd}/{path}"))
    }

    fn tidied(&self, paths: &[String]) -> Vec<String> {
        let tidied = |path: &String| self.full(path).and_then(|path| tidy(&path)).unwrap_or(HOLE.to_string());
        paths.iter().map(tidied).collect()
    }

    pub fn eval(&self, node: Node) -> Vec<String> {
        match node.kind() {
            "word" => vec![self.text(node).trim_start_matches('\n').replace("\\\n", "").replace('\\', "")],
            "number" | "variable_name" => vec![self.text(node).to_string()],
            "raw_string" => vec![self.text(node).trim_matches('\'').to_string()],
            "string" | "concatenation" | "command_name" => {
                let mut parts = vec![];
                let mut at = node.start_byte() + (node.kind() == "string") as usize;
                let end = node.end_byte() - (node.kind() == "string") as usize;
                for child in named(node) {
                    // The grammar leaves blanks between two pieces out.
                    if child.start_byte() > at {
                        parts.push(vec![self.text[at..child.start_byte()].to_string()]);
                    }
                    parts.push(if child.kind() == "string_content" {
                        vec![self.text(child).replace("\\\n", "").replace("\\\"", "\"")]
                    } else {
                        self.eval(child)
                    });
                    at = child.end_byte();
                }
                if at < end {
                    parts.push(vec![self.text[at..end].to_string()]);
                }
                joined(parts)
            }
            // Any of them, for a loop goes over all.
            "array" => named(node).into_iter().flat_map(|one| self.eval(one)).collect(),
            "simple_expansion" => self.var(self.text(node).trim_start_matches('$')),
            "expansion" => {
                let text = self.text(node);
                let inner = &text[2..text.len() - 1];
                let end = inner.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(inner.len());
                let (name, rest) = inner.split_at(end);
                let mut values = self.var(name);
                match rest {
                    "[0]" if self.vars.contains_key(&format!("{name}[0]")) => self.var(&format!("{name}[0]")),
                    "" | "[0]" | "[@]" | "[*]" => values,
                    rest if rest.starts_with(":-") || rest.starts_with('-') => {
                        values.retain(|value| value != &HOLE.to_string());
                        // What it is when nobody gives another.
                        values.extend(named(node).into_iter().skip(1).flat_map(|child| self.eval(child)));
                        values.push(HOLE.to_string());
                        values
                    }
                    rest if rest.starts_with(":?") || rest.starts_with('?') => values,
                    // `${path%/*}` is the folder.
                    "%/*" => values
                        .iter()
                        .map(|path| {
                            above(path).unwrap_or(if path.contains(HOLE) {
                                HOLE.to_string()
                            } else {
                                path.clone()
                            })
                        })
                        .collect(),
                    _ => vec![HOLE.to_string()],
                }
            }
            "command_substitution" => self.substituted(node),
            _ => vec![HOLE.to_string()],
        }
    }

    fn substituted(&self, node: Node) -> Vec<String> {
        let mut commands = vec![];
        collect(node, "command", &mut commands);
        let words: Vec<Vec<Vec<String>>> = commands
            .iter()
            .flat_map(|command| self.commands(*command))
            .map(|words| self.words(&words))
            .collect();
        let name = |i: usize| {
            words.get(i).and_then(|words| words.first()).and_then(|word| word.first()).map(String::as_str)
        };
        let last = || words[0].last().map(Vec::as_slice).unwrap_or_default();
        match (name(0), name(1), words.len()) {
            (Some("cd"), Some("pwd"), 2) => {
                let to = words[0].iter().skip(1).find(|word| {
                    !word.iter().any(|text| text.starts_with('-') || text.starts_with("CDPATH"))
                });
                to.map_or(vec![HOLE.to_string()], |to| self.tidied(to))
            }
            (Some("pwd"), None, 1) => vec![self.cwd.clone().unwrap_or(HOLE.to_string())],
            (Some("dirname"), None, 1) => {
                last().iter().map(|path| above(path).unwrap_or(HOLE.to_string())).collect()
            }
            (Some("realpath"), None, 1) => self.tidied(last()),
            (Some("readlink"), None, 1) if words[0].get(1).is_some_and(|word| word == &["-f"]) => {
                self.tidied(last())
            }
            (Some("git"), None, 1)
                if words[0].len() == 3 && words[0][1..] == [["rev-parse"], ["--show-toplevel"]] =>
            {
                vec![ROOT.to_string()]
            }
            // The commands inside are read by themselves.
            _ => vec![HOLE.to_string()],
        }
    }

    fn var(&self, name: &str) -> Vec<String> {
        match (name, self.script) {
            ("0", Some(script)) => vec![format!("{ROOT}/{script}")],
            ("BASH_SOURCE", _) => vec![format!("{ROOT}/{}", self.file)],
            _ => self
                .vars
                .get(name)
                .map_or_else(|| vec![HOLE.to_string()], |values| values.iter().cloned().collect()),
        }
    }

    /// The words of a command, without what is put into its environment and where its output goes. The grammar at times
    /// takes the end of a line for a blank and reads the commands of the next lines as more words, so there can be several.
    pub fn commands<'t>(&self, command: Node<'t>) -> Vec<Vec<Node<'t>>> {
        let mut found = vec![vec![]];
        let mut cursor = command.walk();
        let mut end = command.start_byte();
        for word in command.named_children(&mut cursor) {
            let begin = word.end_byte() - self.text(word).trim_start_matches('\n').len();
            if self.text[end..begin].replace("\\\n", "").contains('\n') {
                found.push(vec![]);
            }
            end = word.end_byte();
            if !matches!(
                word.kind(),
                "comment"
                    | "variable_assignment"
                    | "file_redirect"
                    | "heredoc_redirect"
                    | "herestring_redirect"
            ) {
                found.last_mut().expect("it begins with one").push(word);
            }
        }
        for words in found.iter_mut().skip(1) {
            let sets = |word: &Node| {
                let name = self.text(*word).trim_start().split_once('=').map(|(name, _)| name);
                name.is_some_and(|name| {
                    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                })
            };
            let set = words.iter().take_while(|word| sets(word)).count();
            words.drain(..set);
        }
        found.retain(|words| !words.is_empty());
        found
    }

    pub fn words(&self, command: &[Node]) -> Vec<Vec<String>> {
        command.iter().map(|word| self.eval(*word)).collect()
    }

    fn put(&mut self, name: String, values: Vec<String>) {
        let known = self.vars.entry(name).or_default();
        known.extend(values);
        if known.len() > MOST {
            *known = BTreeSet::from([HOLE.to_string()]);
        }
    }

    /// Takes in what a variable, a loop or a new checkout says, before what is in it is looked at.
    pub fn take(&mut self, node: Node) {
        match node.kind() {
            "variable_assignment" => {
                if let (Some(name), Some(value)) =
                    (node.child_by_field_name("name"), node.child_by_field_name("value"))
                {
                    let mut cursor = node.walk();
                    let adds = node.children(&mut cursor).any(|child| child.kind() == "+=");
                    let values = if adds { vec![HOLE.to_string()] } else { self.eval(value) };
                    let name = self.text(name).to_string();
                    if let Some(first) = named(value).first().filter(|_| value.kind() == "array") {
                        self.put(format!("{name}[0]"), self.eval(*first));
                    }
                    self.put(name, values);
                }
            }
            "for_statement" => {
                let mut cursor = node.walk();
                let values: Vec<String> = node
                    .children_by_field_name("value", &mut cursor)
                    .flat_map(|value| self.eval(value))
                    .collect();
                if let Some(name) = node.child_by_field_name("variable") {
                    self.put(self.text(name).to_string(), values);
                }
            }
            "command" => {
                for name in
                    self.commands(node).iter().filter_map(|words| self.checkout(words)).collect::<Vec<_>>()
                {
                    self.vars.insert(name, BTreeSet::from([ROOT.to_string()]));
                }
            }
            _ => {}
        }
    }

    /// After a command: the folder the script is in now.
    pub fn moved(&mut self, command: Node) {
        for words in self.commands(command).iter().map(|words| self.words(words)).collect::<Vec<_>>() {
            if words.first().is_some_and(|name| name == &["cd"]) && !inside(command) {
                self.cwd = match words.get(1).map(Vec::as_slice) {
                    Some([one]) => self.full(one).and_then(|path| tidy(&path)),
                    _ => None,
                };
            }
        }
    }

    /// What the variables of the whole text may hold. Twice, for one may be made of another that is set further down.
    pub fn settle(&mut self, root: Node) {
        let cwd = self.cwd.clone();
        for _ in 0..2 {
            self.cwd = cwd.clone();
            self.look(root);
        }
        self.cwd = cwd;
    }

    fn look(&mut self, node: Node) {
        self.take(node);
        named(node).into_iter().for_each(|child| self.look(child));
        if node.kind() == "command" {
            self.moved(node);
        }
    }

    /// The variable that holds the folder of a new checkout: `git worktree add "$folder" commit`.
    fn checkout(&self, command: &[Node]) -> Option<String> {
        let words = self.words(command);
        let is = |i: usize, text: &str| words.get(i).is_some_and(|word| word == &[text]);
        let mut i = (1..words.len()).find(|i| is(*i, "worktree") && is(i + 1, "add") && is(0, "git"))? + 2;
        while words.get(i)?.iter().any(|word| word.starts_with('-')) {
            i += 1 + ["-b", "-B", "--reason"].iter().any(|flag| is(i, flag)) as usize;
        }
        let folder = self.text(*command.get(i)?).trim_matches('"').strip_prefix('$')?;
        let folder = folder.strip_prefix('{').and_then(|name| name.strip_suffix('}')).unwrap_or(folder);
        folder.chars().all(|c| c.is_alphanumeric() || c == '_').then(|| folder.to_string())
    }
}
