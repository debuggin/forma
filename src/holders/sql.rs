//! The statements of an SQL file, as Postgres' own parser reads them.

use super::Holder;
/// So many characters of a statement make its name at most.
const LONGEST_NAME: usize = 60;

/// Each statement with where it begins and ends. A file that Postgres cannot read has none.
pub fn statements(text: &[u8]) -> Vec<Holder> {
    let line = |at: usize| text[..at].iter().filter(|sign| **sign == b'\n').count() + 1;
    let mut found = Vec::new();
    // Behind the statement before.
    let mut behind = 0;
    for std::ops::Range { start, end } in forma_postgres::split(text) {
        let (start, comment) = begin(text, behind, start, end);
        let end = start + text[start..end].trim_ascii_end().len();
        let first = line(start);
        let from = comment.map_or(first, line);
        found.push(Holder {
            name: name(&text[start..end]),
            from,
            first,
            last: line(end),
            function: false,
            code: false,
        });
        behind = text[end..].iter().position(|sign| *sign == b';').map_or(end, |at| end + at + 1);
    }
    found
}

/// Where a statement begins, after the blanks and comments that Postgres may count to it, and where the comment begins
/// that stands right above it.
fn begin(text: &[u8], behind: usize, start: usize, end: usize) -> (usize, Option<usize>) {
    let mut at = behind.min(start);
    let mut comment = None;
    // Line ends since the last comment, or since the statement before.
    let mut ends = 0;
    while at < end {
        let rest = &text[at..end];
        let len = if rest.starts_with(b"--") {
            rest.iter().position(|sign| *sign == b'\n').unwrap_or(rest.len())
        } else if rest.starts_with(b"/*") {
            block(rest)
        } else if rest[0].is_ascii_whitespace() {
            if rest[0] == b'\n' {
                ends += 1;
            }
            at += 1;
            continue;
        } else {
            break;
        };
        // What stands beside the end of the statement before belongs to that one.
        let beside = ends == 0 && behind > 0;
        if beside || comment.is_none() || ends > 1 {
            comment = (!beside).then_some(at);
        }
        ends = 0;
        at += len;
    }
    (at, comment.filter(|_| ends == 1))
}

/// The length of a comment in /* */, which may hold others.
fn block(text: &[u8]) -> usize {
    let (mut at, mut depth) = (0, 0);
    while at < text.len() {
        match &text[at..] {
            [b'/', b'*', ..] => (at, depth) = (at + 2, depth + 1),
            [b'*', b'/', ..] => (at, depth) = (at + 2, depth - 1),
            _ => at += 1,
        }
        if depth == 0 {
            break;
        }
    }
    at
}

/// How it begins, up to its first bracket: `CREATE TABLE IF NOT EXISTS items`.
fn name(statement: &[u8]) -> String {
    let text = String::from_utf8_lossy(statement);
    let head = text.split('(').next().unwrap_or_default();
    let mut name = String::new();
    for word in head.split_whitespace() {
        if name.len() + word.len() >= LONGEST_NAME {
            name.push_str(" ...");
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(word);
    }
    name
}
