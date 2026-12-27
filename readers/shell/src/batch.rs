//! Batch files. Their functions are labels that are called; one goes on up to the next label.

use crate::path::{HOLE, fits};
use forma_lines::{Lines, sha256};

pub struct Label {
    /// With its colon.
    pub name: String,
    /// The line of the comment above it, or its own.
    pub from: usize,
    pub first: usize,
    pub last: usize,
}

fn is_comment(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches('@');
    let word = line.split(|c: char| c.is_whitespace()).next().unwrap_or_default();
    line.starts_with("::") || word.eq_ignore_ascii_case("rem")
}

/// The word behind a colon, up to a sign that ends it.
fn name(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let end = text.find(|c: char| c.is_whitespace() || ":+&|<>(),;=".contains(c)).unwrap_or(text.len());
    (end > 0).then_some(&text[..end])
}

pub fn labels(text: &str) -> Vec<Label> {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let mut found: Vec<Label> = vec![];
    for (i, line) in lines.iter().enumerate() {
        let Some(name) = line.trim_start().strip_prefix(':').filter(|_| !is_comment(line)).and_then(name)
        else {
            continue;
        };
        let comments = lines[..i].iter().rev().take_while(|line| is_comment(line)).count();
        if let Some(before) = found.last_mut() {
            before.last = i - comments;
        }
        found.push(Label {
            name: format!(":{name}"),
            from: i + 1 - comments,
            first: i + 1,
            last: lines.len(),
        });
    }
    found
}

/// Stands between two commands, where no word can.
const END: &str = "\n";

/// The commands of a line that begin with `call` or `goto`, each with what stands behind it.
fn jumps(line: &str) -> Vec<(bool, String)> {
    let mut words: Vec<String> = vec![];
    let (mut word, mut quoted, mut escaped) = (String::new(), false, false);
    for c in line.chars() {
        match c {
            _ if escaped => {
                word.push(c);
                escaped = false;
            }
            '^' if !quoted => escaped = true,
            '"' => {
                quoted = !quoted;
                word.push(c);
            }
            '&' | '|' | '(' | ')' if !quoted => {
                words.push(std::mem::take(&mut word));
                words.push(END.to_string());
            }
            c if !quoted && c.is_whitespace() => words.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    words.push(word);
    words.retain(|word| !word.is_empty());
    let mut found = vec![];
    let mut i = 0;
    while i < words.len() {
        i = command(&words, i, &mut found);
        // On to the next command.
        while i < words.len() && words[i] != END {
            i += 1;
        }
        i += 1;
    }
    found
}

/// Reads the command that begins at a word and gives back where its arguments are.
fn command(words: &[String], mut i: usize, found: &mut Vec<(bool, String)>) -> usize {
    loop {
        let Some(word) = words.get(i) else { return i };
        let word = word.trim_start_matches('@').to_ascii_lowercase();
        // `call:label` and `goto:label` need no blank.
        let (word, stuck) = match word.split_once(':') {
            Some((word @ ("call" | "goto"), _)) => {
                (word.to_string(), words[i].split_once(':').map(|(_, rest)| rest))
            }
            _ => (word, None),
        };
        match word.as_str() {
            "" | "else" => i += 1,
            "call" | "goto" => {
                let target = match stuck {
                    Some(label) => format!(":{label}"),
                    None => words.get(i + 1).cloned().unwrap_or_default(),
                };
                let is_call = word == "call";
                if target.starts_with(':') || !is_call {
                    found.push((is_call, target.trim_start_matches(':').to_string()));
                }
                return i + 1;
            }
            "if" => {
                i += 1;
                while words
                    .get(i)
                    .is_some_and(|word| ["/i", "not"].contains(&word.to_ascii_lowercase().as_str()))
                {
                    i += 1;
                }
                let Some(test) = words.get(i).map(|word| word.to_ascii_lowercase()) else { return i };
                i += match test.as_str() {
                    "exist" | "defined" | "errorlevel" | "cmdextversion" => 2,
                    _ if test.contains("==") && !test.ends_with("==") => 1,
                    _ if test.ends_with("==") => 2,
                    _ if words.get(i + 1).is_some_and(|word| word.starts_with("==") && word.len() > 2) => 2,
                    // `a == b` and `a equ b`.
                    _ => 3,
                };
            }
            // `for %%i in (...) do command`: what is in the brackets is no command.
            "for" => {
                let Some(run) = (i..words.len()).find(|i| words[*i].eq_ignore_ascii_case("do")) else {
                    return words.len();
                };
                i = run + 1;
            }
            _ => return i,
        }
    }
}

pub fn tell(root: &str, unit: &str) -> String {
    let mut lines = Lines::default();
    let Ok(bytes) = std::fs::read(format!("{root}/{unit}")) else {
        lines.say(&["H", unit, ""]);
        return lines.end(unit, true);
    };
    lines.say(&["H", unit, &sha256(&bytes)]);
    let text = String::from_utf8_lossy(&bytes);
    let labels = labels(&text);
    let key = |label: &Label| label.name.to_lowercase();
    let id = |label: &Label| {
        let several = labels.iter().filter(|other| key(other) == key(label)).count() > 1;
        let more = if several { format!("@@{unit}:{}", label.first) } else { String::new() };
        format!("bat|{unit}|{}{more}", key(label))
    };
    for label in &labels {
        let (first, last) = (label.first.to_string(), label.last.to_string());
        lines.say(&["F", &id(label), unit, &first, &last, "d", &label.name, &label.name]);
    }
    let (mut whole, mut begin) = (String::new(), 0);
    for (i, line) in text.lines().enumerate() {
        if whole.is_empty() {
            begin = i + 1;
        }
        // A caret at the end joins the next line to it.
        if let Some(line) = line.strip_suffix('^').filter(|_| !is_comment(line)) {
            whole += line;
            whole.push(' ');
            continue;
        }
        let line = std::mem::take(&mut whole) + line;
        if is_comment(&line) || line.trim_start().starts_with(':') {
            continue;
        }
        let around = labels.iter().rev().find(|label| (label.first..=label.last).contains(&begin));
        let from = around.map_or_else(|| format!("outside:{unit}"), id);
        let at = begin.to_string();
        for (is_call, target) in jumps(&line) {
            if target.contains(['%', '!']) {
                lines.say(&["U", &from, unit, &at, &format!(":{target}")]);
                let pattern = format!(":{}", holes(&target.to_lowercase()));
                for label in
                    labels.iter().filter(|label| pattern != format!(":{HOLE}") && fits(&pattern, &key(label)))
                {
                    lines.say(&["U", &from, unit, &at, &label.name]);
                }
                continue;
            }
            let Some(name) = name(&target).map(|name| format!(":{}", name.to_lowercase())) else { continue };
            if name == ":eof" {
                continue;
            }
            // The search begins behind the jump and goes on at the start of the file.
            let mut all = labels.iter().filter(|label| key(label) == name);
            let behind = all.clone().find(|label| label.first > begin);
            match behind.or_else(|| all.next()) {
                Some(label) => {
                    lines.say(&[
                        "E",
                        &from,
                        &id(label),
                        if is_call { "call" } else { "names" },
                        unit,
                        &at,
                        "-",
                    ]);
                }
                None => lines.say(&["U", &from, unit, &at, &name]),
            }
        }
    }
    lines.end(unit, true)
}

/// The text with a hole for each variable, `%x%`, `!x!`, `%1` or `%%i`.
fn holes(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(['%', '!']) {
        out += &rest[..i];
        out.push(HOLE);
        let sign = rest[i..].chars().next().expect("a sign was found");
        let after = &rest[i + 1..];
        rest = if let Some(after) = after.strip_prefix('%') {
            after.trim_start_matches('~').get(1..).unwrap_or_default()
        } else if after.starts_with(|c: char| c.is_ascii_digit() || c == '~' || c == '*') {
            let end = after.find(|c: char| c.is_ascii_digit() || c == '*').map_or(after.len(), |end| end + 1);
            &after[end..]
        } else {
            after.split_once(sign).map_or("", |(_, rest)| rest)
        };
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_goes_on_up_to_the_comment_of_the_next() {
        let text = "@echo off\r\n:one two\r\necho x\r\n\r\nrem of the second\r\n:: too\r\n:Second\r\nexit /b\r\n\r\n";
        let found: Vec<(String, usize, usize, usize)> =
            labels(text).into_iter().map(|label| (label.name, label.from, label.first, label.last)).collect();
        assert_eq!(found, [(":one".into(), 2, 2, 4), (":Second".into(), 5, 7, 8)]);
    }

    #[test]
    fn only_a_command_jumps() {
        let of = |line: &str| -> Vec<String> {
            jumps(line)
                .into_iter()
                .map(|(call, to)| format!("{}{to}", if call { "call " } else { "" }))
                .collect()
        };
        assert_eq!(of("@call :a x && call:B || goto fail"), ["call a", "call B", "fail"]);
        assert_eq!(of("if not exist \"a b\" (call :a) else goto :b"), ["call a", "b"]);
        assert_eq!(of("if /i \"%x%\"==\"1\" goto one"), ["one"]);
        assert_eq!(of("if %x% == 1 goto one"), ["one"]);
        assert_eq!(of("if errorlevel 1 if defined y call :z"), ["call z"]);
        assert_eq!(of("for %%i in (call :no) do @call :yes %%i"), ["call yes"]);
        assert!(of("echo call :a ^& call :b").is_empty(), "it is only said");
        assert!(of("call other.bat :a").is_empty(), "another file");
    }
}
