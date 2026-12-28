//! Selection and numbering on a stream. All offsets inside this module are zero based.
use super::{Reader, Row, Word};
use anyhow::{Context, Result, ensure};
use std::ops::Range;

pub(super) enum Operation {
    Cat,
    Number { blanks: bool, width: usize, separator: String },
    End { tail: bool, bytes: bool, count: usize, from_start: bool },
    Sed(Vec<Range<usize>>),
    Cut { ranges: Vec<Range<usize>>, delimiter: Option<char>, suppress: bool },
    Select { skip: usize, take: usize, last: Option<usize> },
    Count,
}

use Operation::*;

pub(super) fn parse(name: &str, words: &[Word]) -> Result<Option<Reader>> {
    let mut args = words.iter().peekable();
    let mut files = Vec::new();
    let mut action = match name {
        "cat" => Cat,
        "nl" => Number { blanks: false, width: 6, separator: "\t".into() },
        "head" | "tail" => End { tail: name == "tail", bytes: false, count: 10, from_start: name == "head" },
        "sed" => {
            ensure!(args.next().is_some_and(|w| w.text() == "-n"), "only sed -n print ranges are read here");
            args.next_if(|w| w.text() == "-e");
            let script = args.next().context("sed -n needs a range")?.text();
            let ranges = script
                .split(';')
                .filter(|s| !s.trim().is_empty())
                .map(|part| {
                    let range = part
                        .trim()
                        .strip_suffix('p')
                        .with_context(|| format!("sed cannot read '{part}' here"))?;
                    let (a, b) = range.split_once(',').unwrap_or((range, range));
                    let first = position(a)?;
                    let last = if b == "$" { usize::MAX } else { position(b)? };
                    Ok(first - 1..last.max(first))
                })
                .collect::<Result<Vec<_>>>()?;
            ensure!(!ranges.is_empty(), "sed needs a print range");
            Sed(ranges)
        }
        "wc" => {
            ensure!(args.next().is_some_and(|w| w.text() == "-l"), "only wc -l is read here");
            Count
        }
        "cut" => Cut { ranges: Vec::new(), delimiter: None, suppress: false },
        _ if ["Get-Content", "gc", "Select-Object", "select"]
            .iter()
            .any(|v| name.eq_ignore_ascii_case(v)) =>
        {
            Select { skip: 0, take: usize::MAX, last: None }
        }
        _ => return Ok(None),
    };
    let mut fields = false;
    while let Some(word) = args.next() {
        let arg = word.text();
        if arg == "--" {
            files.extend(args.cloned());
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            if matches!(action, Select { .. }) {
                for name in arg.split(',').filter(|p| !p.is_empty()) {
                    files.push(Word { text: name.chars().map(|ch| (ch, true)).collect() });
                }
            } else {
                files.push(word.clone());
            }
            continue;
        }
        let mut value = |rest: &str| -> Result<String> {
            if rest.is_empty() {
                args.next().map(Word::text).with_context(|| format!("missing value after {arg}"))
            } else {
                Ok(rest.into())
            }
        };
        let unsupported = || anyhow::anyhow!("the flag {arg} of {name} is not read here");
        match &mut action {
            Cat | Number { .. } if name == "cat" && matches!(&*arg, "-n" | "-b") => {
                action = Number { blanks: arg == "-n", width: 6, separator: "\t".into() };
            }
            Number { blanks, width, separator } if name == "nl" => {
                let (flag, rest) = arg.split_at_checked(2).context("bad nl flag")?;
                let v = value(rest)?;
                match (flag, &*v) {
                    ("-b", "a" | "t") => *blanks = v == "a",
                    ("-w", _) => {
                        *width = v.parse()?;
                        ensure!(*width < crate::show::LONGEST, "an nl number is wider than the answer");
                    }
                    ("-s", _) => *separator = v,
                    _ => return Err(unsupported()),
                }
            }
            End { tail, bytes, count, from_start } => {
                let n = if arg[1..].bytes().all(|b| b.is_ascii_digit()) {
                    *bytes = false;
                    arg[1..].to_owned()
                } else {
                    let (kind, rest) = arg.split_once('=').unwrap_or_else(|| {
                        if arg.starts_with("--") {
                            (&arg, "")
                        } else {
                            arg.split_at_checked(2).unwrap_or((&arg, ""))
                        }
                    });
                    *bytes = match kind {
                        "-c" | "--bytes" => true,
                        "-n" | "--lines" => false,
                        _ => return Err(unsupported()),
                    };
                    value(rest)?
                };
                *from_start = if *tail { n.starts_with('+') } else { !n.starts_with('-') };
                *count = n
                    .strip_prefix('-')
                    .unwrap_or(&n)
                    .parse()
                    .with_context(|| format!("invalid {name} count {n}"))?;
            }
            Cut { ranges, delimiter, suppress } => {
                let (flag, rest) = arg.split_at_checked(2).context("bad cut flag")?;
                match flag {
                    "-c" | "-f" => {
                        ensure!(ranges.is_empty(), "cut takes one list");
                        fields = flag == "-f";
                        for item in value(rest)?.split(',') {
                            let (a, b) = item.split_once('-').unwrap_or((item, item));
                            ensure!(!a.is_empty() || !b.is_empty(), "cut needs a range");
                            let first = if a.is_empty() { 1 } else { position(a)? };
                            let last = if b.is_empty() { usize::MAX } else { position(b)? };
                            ensure!(last >= first, "cut range {item} is backwards");
                            ranges.push(first - 1..last);
                        }
                    }
                    "-d" => {
                        let v = value(rest)?;
                        ensure!(v.chars().count() == 1, "cut needs one delimiter");
                        *delimiter = v.chars().next();
                    }
                    "-s" if rest.is_empty() => *suppress = true,
                    _ => return Err(unsupported()),
                }
            }
            Select { skip, take, last } => match arg.to_ascii_lowercase().as_str() {
                "-path" | "-literalpath" => {}
                "-skip" => *skip = value("")?.parse()?,
                "-first" | "-head" | "-totalcount" => *take = value("")?.parse()?,
                "-last" | "-tail" => *last = Some(value("")?.parse()?),
                _ => return Err(unsupported()),
            },
            _ => return Err(unsupported()),
        }
    }
    if let Cut { ranges, delimiter, suppress } = &mut action {
        ensure!(!ranges.is_empty(), "cut needs -c or -f");
        ensure!(fields || delimiter.is_none() && !*suppress, "cut -d and -s need -f");
        if fields {
            delimiter.get_or_insert('\t');
        }
    }
    Ok(Some(Reader { action, files }))
}

fn position(text: &str) -> Result<usize> {
    let n: usize = text.parse().with_context(|| format!("expected a line or column number, got '{text}'"))?;
    ensure!(n > 0, "lines and columns start at 1");
    Ok(n)
}

impl Operation {
    pub(super) fn each_file(&self) -> bool {
        matches!(self, End { .. } | Select { .. })
    }

    pub(super) fn headers(&self) -> bool {
        matches!(self, End { .. })
    }

    pub(super) fn apply(&self, rows: &mut Vec<Row>) -> Result<()> {
        match self {
            Cat => {}
            Number { blanks, width, separator } => {
                let mut number = 0;
                for row in rows {
                    if *blanks || !row.text.is_empty() {
                        number += 1;
                        row.text = format!("{number:width$}{separator}{}", row.text);
                    } else {
                        row.text = format!("{:width$} {}", "", row.text);
                    }
                    row.prefix = 0;
                }
            }
            End { tail, bytes, count, from_start } => {
                let size = if *bytes {
                    rows.iter().map(|r| r.text.len() + usize::from(r.newline)).sum()
                } else {
                    rows.len()
                };
                let at = if *from_start {
                    count.saturating_sub(usize::from(*tail)).min(size)
                } else {
                    size.saturating_sub(*count)
                };
                if *bytes {
                    let mut done = 0;
                    rows.retain_mut(|row| {
                        let start = done;
                        done += row.text.len() + usize::from(row.newline);
                        if start < at && at < done {
                            // Never cut in the middle of a UTF-8 character.
                            let cut = at - start;
                            if *tail {
                                row.text.drain(..row.text.ceil_char_boundary(cut));
                                row.prefix = 0;
                            } else {
                                row.text.truncate(row.text.floor_char_boundary(cut));
                                row.newline = false;
                            }
                        }
                        if *tail { done > at } else { start < at }
                    });
                } else if *tail {
                    rows.drain(..at);
                } else {
                    rows.truncate(at);
                }
            }
            Select { skip, take, last } => {
                rows.drain(..rows.len().min(*skip));
                rows.truncate(*take);
                if let Some(last) = last {
                    rows.drain(..rows.len().saturating_sub(*last));
                }
            }
            Sed(ranges) => {
                let mut selected = Vec::new();
                for (index, row) in rows.drain(..).enumerate() {
                    let copies = ranges.iter().filter(|r| r.contains(&index)).count();
                    if copies > 0 {
                        selected.extend(std::iter::repeat_n(row, copies));
                    }
                }
                *rows = selected;
            }
            Cut { ranges, delimiter, suppress } => {
                let take = |i| ranges.iter().any(|r| r.contains(&i));
                rows.retain_mut(|row| {
                    row.newline = true;
                    if let Some(ch) = delimiter {
                        if !row.text.contains(*ch) {
                            return !suppress;
                        }
                        let fields =
                            row.text.split(*ch).enumerate().filter_map(|(i, s)| take(i).then_some(s));
                        row.text = fields.collect::<Vec<_>>().join(&ch.to_string());
                        row.prefix = 0;
                    } else {
                        let mut i = 0;
                        if !ranges.iter().any(|r| r.start == 0 && r.end >= row.prefix) {
                            row.prefix = 0;
                        }
                        row.text.retain(|_| {
                            i += 1;
                            take(i - 1)
                        });
                    }
                    true
                });
            }
            Count => {
                let lines = rows.iter().filter(|row| row.newline).count();
                *rows = vec![Row::plain(lines.to_string())];
            }
        }
        Ok(())
    }
}
