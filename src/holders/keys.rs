//! What a line of settings stands in: the keys and list entries around it, as one path such as `tools[3].files`.

use super::{Holder, last_line, read};
use std::collections::HashSet;
use tree_sitter::Node;

/// Each key and each list entry that goes over more than one line. A key on one line is told by the line itself.
pub fn keys(root: Node, text: &[u8]) -> Vec<Holder> {
    let comments = comments(root, text);
    let mut found = Vec::new();
    let mut open = vec![(root, String::new())];
    while let Some((node, path)) = open.pop() {
        match node.kind() {
            "pair" | "block_mapping_pair" | "flow_pair" => {
                let Some(key) = node.child_by_field_name("key") else { continue };
                let path = below(&path, &read(key, text));
                if let Some(value) = node.child_by_field_name("value") {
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
        if at.kind().ends_with("_scalar") {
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

/// The path of a key in what the path so far leads to. A key that is no plain word stands in brackets.
fn below(path: &str, key: &str) -> String {
    let bare = |mark| key.strip_prefix(mark).and_then(|key| key.strip_suffix(mark));
    let key = bare('"').or_else(|| bare('\'')).unwrap_or(key);
    let plain = !key.is_empty() && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$'));
    match (plain, path.is_empty()) {
        (true, true) => key.to_string(),
        (true, false) => format!("{path}.{key}"),
        (false, _) => format!("{path}[\"{key}\"]"),
    }
}
