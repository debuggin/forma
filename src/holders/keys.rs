//! What a line of settings stands in: the keys and list entries around it, as one path such as `tools[3].files`. JSON, YAML and TOML are
//! read alike.

use super::{Holder, last_line, read};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Each key and each list entry that goes over more than one line. A key on one line is told by the line itself.
pub fn keys(root: Node, text: &[u8]) -> Vec<Holder> {
    let comments = comments(root, text);
    let mut found = Vec::new();
    let mut open = tables(root, text);
    for (table, path) in open.iter().filter(|(table, _)| table.kind() != "pair") {
        keep(&mut found, *table, path, &comments);
    }
    if open.is_empty() {
        open.push((root, String::new()));
    }
    while let Some((node, path)) = open.pop() {
        match node.kind() {
            "pair" | "block_mapping_pair" | "flow_pair" => {
                // TOML names neither of the two.
                let named = node.child_by_field_name("key").is_some();
                let Some(key) = node.child_by_field_name("key").or_else(|| node.named_child(0)) else {
                    continue;
                };
                let path = parts(key).iter().fold(path, |path, part| below(&path, &read(*part, text)));
                let value = if named { node.child_by_field_name("value") } else { node.named_child(1) };
                if let Some(value) = value {
                    keep(&mut found, node, &path, &comments);
                    open.push((value, path));
                }
            }
            "array" | "block_sequence" | "flow_sequence" => {
                let mut cursor = node.walk();
                let entries = node.named_children(&mut cursor).filter(|entry| entry.kind() != "comment");
                for (i, entry) in entries.enumerate() {
                    let path = format!("{path}[{i}]");
                    keep(&mut found, entry, &path, &comments);
                    open.push((entry, path));
                }
            }
            _ => {
                let mut cursor = node.walk();
                open.extend(node.named_children(&mut cursor).map(|child| (child, path.clone())));
            }
        }
    }
    found
}

/// The tables of TOML with their paths, and before them what stands above the first. `[[a]]` begins another entry of the
/// list `a`, and what is said of `a` after it is said of that entry.
fn tables<'tree>(root: Node<'tree>, text: &[u8]) -> Vec<(Node<'tree>, String)> {
    let mut entries: HashMap<String, usize> = HashMap::new();
    let mut found = Vec::new();
    let mut cursor = root.walk();
    let children: Vec<Node> = root.named_children(&mut cursor).collect();
    if !children.iter().any(|child| matches!(child.kind(), "table" | "table_array_element")) {
        return found;
    }
    for child in children {
        let entry = child.kind() == "table_array_element";
        if !entry && child.kind() != "table" {
            if child.kind() == "pair" {
                found.push((child, String::new()));
            }
            continue;
        }
        let Some(key) = child.named_child(0) else { continue };
        let parts = parts(key);
        let mut path = String::new();
        for (i, part) in parts.iter().enumerate() {
            path = below(&path, &read(*part, text));
            if entry && i + 1 == parts.len() {
                let next = entries.get(&path).map_or(0, |last| last + 1);
                entries.insert(path.clone(), next);
            }
            if let Some(last) = entries.get(&path) {
                path = format!("{path}[{last}]");
            }
        }
        found.push((child, path));
    }
    found
}

/// The single keys in a key such as `a.b.c`.
fn parts(key: Node) -> Vec<Node> {
    if key.kind() != "dotted_key" {
        return vec![key];
    }
    let mut cursor = key.walk();
    key.named_children(&mut cursor).flat_map(parts).collect()
}

fn keep(found: &mut Vec<Holder>, node: Node, path: &str, comments: &HashSet<usize>) {
    let (first, last) = (node.start_position().row + 1, last_line(last_content(node)));
    if last > first {
        let from = (1..first).rev().take_while(|line| comments.contains(line)).last().unwrap_or(first);
        found.push(Holder { name: path.to_string(), from, first, last, function: false, code: false });
    }
}

/// The lines that hold nothing but a comment. The tree of YAML may keep a comment far from the key it stands above, so
/// they are found by their lines.
fn comments(root: Node, text: &[u8]) -> HashSet<usize> {
    let mut lines = HashSet::new();
    let mut open = vec![root];
    while let Some(node) = open.pop() {
        if node.kind() == "comment" {
            let start = node.start_byte();
            if text[start - node.start_position().column..start].trim_ascii().is_empty() {
                lines.extend(node.start_position().row + 1..=last_line(node));
            }
        }
        let mut cursor = node.walk();
        open.extend(node.named_children(&mut cursor));
    }
    lines
}

/// The last piece in a node that is no comment. A comment after the last entry stands in front of what follows it, but
/// the tree of YAML counts it to the entry.
fn last_content(node: Node) -> Node {
    let mut at = node;
    loop {
        // The signs with a meaning of their own in a text are no end of it.
        if at.kind().ends_with("_scalar") || at.kind() == "string" {
            return at;
        }
        let mut cursor = at.walk();
        let last = at.children(&mut cursor).filter(|child| child.kind() != "comment").last();
        match last {
            Some(last) => at = last,
            None => return at,
        }
    }
}

/// The path of a key in what the path so far leads to. A key that is no plain word stands in brackets, in the quotes it
/// has in the file.
fn below(path: &str, key: &str) -> String {
    let bare = |mark| key.strip_prefix(mark).and_then(|key| key.strip_suffix(mark));
    let bare = bare('"').or_else(|| bare('\''));
    let word = bare.unwrap_or(key);
    let plain = !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$'));
    match (plain, path.is_empty()) {
        (true, true) => word.to_string(),
        (true, false) => format!("{path}.{word}"),
        (false, _) if bare.is_some() => format!("{path}[{key}]"),
        (false, _) => format!("{path}[\"{key}\"]"),
    }
}
