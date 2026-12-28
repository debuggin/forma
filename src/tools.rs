//! The tools: what an agent reads about them, and how their arguments become a question. The arguments have the names
//! that agents know from the search tools they already use.

use crate::calls::{TREES, check};
use crate::find::{Finder, Lines, Place};
use crate::show::{LONGEST, Question};
use crate::typed;
use anyhow::{Result, bail};
use rmcp::model::{JsonObject, MetaObject, Tool, ToolAnnotations};
use serde_json::{Map, Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// What an agent is told when it connects.
pub const INSTRUCTIONS: &str = "\
Searches code and all other text files. grep and ast_grep find what the programs of that name find, and show each hit in \
the function it stands in. Take them instead of a grep in the shell: no reading of the file after it to see where a hit is.";

const GREP: &str = "\
Searches files for a regular expression, as ripgrep does: the same syntax, the same hits, and what git ignores is left \
out. Each hit stands under its file and what it is in, with the lines this goes over: the function or type, the key \
in settings, the statement in SQL, the heading in a text. A few short functions come whole. A line with a hit is number:text, any other number-text. Use it for every search in files.";

const AST_GREP: &str = "\
Searches code for a piece of syntax, as ast-grep does: a pattern is code in which $NAME stands for any one part and $$$ \
for any number of them, as in 'foo($A, $$$)'. Line breaks, spaces and comments make no difference. Take it for what a \
regular expression cannot say, such as calls over several lines. The answer has the form of grep's.";

const SEARCHES: &str = "\
Answers several searches in one call: a list of grep, git grep, rg and ast-grep commands, each written as in the shell, as in \
[\"rg -n 'open_image' src -g '*.cpp'\", \"grep -rnE 'a|b' src/libs --include=*.h | head -20\", \"ast-grep -p 'foo($A)' -l cpp src\"]. \
Patterns and flags mean what they mean there, but grep -r leaves out what git ignores. Each has its answer under it, in \
the form of grep's. Nothing is run: of pipes only | head -N and | cut -c1-N are read, and no variable or second command; what is not is named.";

/// Said of grep when the compilers' facts are there.
const WITH_CALLS: &str = " Such a function comes with who calls it, what it calls and how far a change of it reaches, as the \
compiler knows it, and any other function with a hit has some of its callers behind its name; a type with who builds it and where its fields are written and read. What is tied by a registered name \
and no call is told apart from that: a script and the function of its host, a statement and its table, a setting, a file.";

const CHECK_CHANGE: &str = "\
After an edit: names each function, type and field you have changed that is called or used in places you have not \
touched, with file and line, as the compiler knows it, and who is tied to it by a registered name. Take it before you call a change done; what a search by name \
overlooks stands here.";

/// Claude Code and Antigravity show an agent only the names of the tools at first, unless a tool has this mark.
const SHOWN_AT_ONCE: [&str; 2] = ["anthropic/alwaysLoad", "antigravity/alwaysLoad"];

fn tool(name: &str, help: &str, args: Value, needed: &[&str]) -> Tool {
    let schema = JsonObject::from_iter([
        ("type".to_string(), json!("object")),
        ("properties".to_string(), args),
        ("required".to_string(), json!(needed)),
        ("additionalProperties".to_string(), json!(false)),
    ]);
    let shown = SHOWN_AT_ONCE.map(|mark| (mark.to_string(), json!(true)));
    Tool::new(name.to_string(), help.to_string(), schema)
        .with_annotations(ToolAnnotations::new().read_only(true).idempotent(true).open_world(false))
        .with_meta(MetaObject(JsonObject::from_iter(shown)))
}

pub fn tools() -> Vec<Tool> {
    let text = |help: &str| json!({ "type": "string", "description": help });
    let count = |help: &str| json!({ "type": "integer", "minimum": 0, "description": help });
    let yes = |help: &str| json!({ "type": "boolean", "description": help });
    let list = |help: &str| json!({ "type": "array", "items": { "type": "string" }, "description": help });
    let path = list(
        "Files or folders to search, each with its whole path, as in C:/code/project/src or /home/me/project",
    );
    let glob = list("Only files that fit, as in *.cpp or src/**/*.h, or with ! in front all but those");
    let limit = count("Show at most so many hits; the others are counted");
    let mode = json!({ "type": "string", "enum": ["content", "files_with_matches", "count"],
        "description": "content, the lines, if left out. The other two list the files with their number of hits" });
    let facts = TREES.get().is_some();
    let mut tools = vec![
        tool(
            "grep",
            &(GREP.to_string() + if facts { WITH_CALLS } else { "" }),
            json!({
                "pattern": text("The regular expression. Either-or is a|b, a bracket as a sign is \\("),
                "path": path,
                "glob": glob,
                "type": list("Only files of this type, as in cpp, cs, go, lua, py, rust, sql, json"),
                "-i": yes("Ignore case"),
                "-n": yes("Line numbers; they are always there"),
                "-A": count("Lines to show after each hit"),
                "-B": count("Lines to show before each hit"),
                "-C": count("Lines to show before and after each hit"),
                "multiline": yes("Let the pattern go over line ends, with \\n or (?s:.)"),
                "output_mode": mode,
                "head_limit": limit,
            }),
            &["pattern", "path"],
        ),
        tool(
            "ast_grep",
            AST_GREP,
            json!({
                "pattern": text("The piece of code"),
                "lang": text("Its language, as in cpp, cs, go, lua, py, rust, ts, bash"),
                "path": path,
                "glob": glob,
                "output_mode": mode,
                "head_limit": limit,
            }),
            &["pattern", "lang", "path"],
        ),
    ];
    let args = json!({
        "commands": list("The commands, one search in each"),
        "path": text("The folder they are written for, its whole path; what is no whole path in them counts from it"),
    });
    tools.push(tool("searches", SEARCHES, args, &["commands", "path"]));
    if facts {
        let args = json!({
            "path": text("The folder you work in, as in C:/code/project or /home/me/project"),
            "since": text("Compare with this commit; the last one if left out"),
        });
        tools.push(tool("check_change", CHECK_CHANGE, args, &["path"]));
    }
    tools
}

/// Runs a tool and returns its answer.
pub fn call(name: &str, args: &Map<String, Value>, unwanted: &AtomicBool) -> Result<String> {
    let tools = tools();
    let Some(tool) = tools.iter().find(|tool| tool.name == name) else {
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        bail!("There is no tool '{name}'. There are {}", names.join(", "));
    };
    let args = Args::checked(tool, args)?;
    let since = Instant::now();
    if name == "searches" {
        let folder = args.whole(&args.text("path"))?;
        return searches(&args.list("commands"), &folder, since, unwanted);
    }
    if name == "check_change" {
        let since = args.text("since");
        return check(&args.whole(&args.text("path"))?, if since.is_empty() { "HEAD" } else { &since });
    }
    let pattern = args.text("pattern");
    let finder = if name == "grep" {
        let around = args.count("-C");
        Finder::text(
            &pattern,
            Lines {
                ignore_case: args.is_set("-i"),
                multiline: args.is_set("multiline"),
                before: args.count("-B").or(around).unwrap_or(0),
                after: args.count("-A").or(around).unwrap_or(0),
                ..Lines::default()
            },
        )?
    } else {
        Finder::syntax(&pattern, &args.text("lang"))?
    };
    let odd = finder.has_error();
    let place = Place {
        paths: args.paths()?,
        globs: args.list("glob"),
        types: args.list("type"),
        ..Place::default()
    };
    let question = Question {
        finder,
        place,
        limit: args.count("head_limit").filter(|limit| *limit > 0),
        only_files: matches!(args.text("output_mode").as_str(), "files_with_matches" | "count"),
        longest: LONGEST,
        since,
    };
    let mut answer = question.answer(unwanted)?;
    if answer.starts_with("No hits") {
        if name == "grep" && pattern.contains("\\|") {
            answer.push_str("\\| stands for the sign | itself. Either-or is a|b, without the backslash\n");
        }
        if odd {
            answer.push_str("The pattern is no whole piece of code in this language, so it may never fit\n");
        }
    }
    Ok(answer)
}

/// Answers each of these commands under it. Together they have the room of one answer: what is short comes whole, and the
/// others share what is left.
fn searches(commands: &[String], folder: &Path, since: Instant, unwanted: &AtomicBool) -> Result<String> {
    let answer = |command: &String, longest: usize| -> Result<String> {
        let typed = typed::read(command, folder)?;
        let (finder, place) = (typed.finder, typed.place);
        let question = Question {
            finder,
            place,
            limit: typed.limit.filter(|limit| *limit > 0),
            only_files: typed.only_files,
            longest,
            since,
        };
        let notes: String = typed.notes.iter().map(|note| format!("{note}\n")).collect();
        Ok(notes + &question.answer(unwanted)?)
    };
    let mut answers: Vec<_> = commands.iter().map(|command| answer(command, LONGEST)).collect();
    let mut lengths: Vec<usize> = answers.iter().flatten().map(String::len).collect();
    lengths.sort_unstable();
    let (mut room, mut share) = (LONGEST, LONGEST);
    for (at, length) in lengths.iter().enumerate() {
        share = room / (lengths.len() - at);
        if *length > share {
            break;
        }
        room -= length;
    }
    for (command, one) in commands.iter().zip(&mut answers) {
        if one.as_ref().is_ok_and(|one| one.len() > share) {
            *one = answer(command, share);
        }
    }
    let told = commands.iter().zip(answers).map(|(command, one)| {
        let one = one.unwrap_or_else(|error| format!("Not searched: {error:#}\n"));
        format!("$ {}\n{one}", command.trim())
    });
    Ok(told.collect::<Vec<_>>().join("\n"))
}

/// Whole paths a call is about, whatever tool it is of.
pub fn paths(args: &Map<String, Value>) -> Vec<PathBuf> {
    let given = match args.get("path") {
        Some(Value::Array(all)) => all.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(one)) => vec![one.as_str()],
        _ => Vec::new(),
    };
    given.into_iter().map(|path| plain(Path::new(path))).filter(|path| path.is_absolute()).collect()
}

/// The arguments of a call, each known and of its type.
struct Args(Map<String, Value>);

impl Args {
    /// Tells all that is wrong at once, with the arguments that would be right.
    fn checked(tool: &Tool, args: &Map<String, Value>) -> Result<Self> {
        let schema = &tool.input_schema;
        let known = schema["properties"].as_object().expect("a tool has arguments");
        let mut wrong = Vec::new();
        let mut unknown = false;
        let mut checked = Map::new();
        for (key, value) in args.iter().filter(|(_, value)| !value.is_null()) {
            let Some(property) = known.get(key) else {
                wrong.push(format!("{} has no argument '{key}'", tool.name));
                unknown = true;
                continue;
            };
            let value = match (property["type"].as_str(), value) {
                (Some("array"), Value::String(one)) => json!([one]),
                _ => value.clone(),
            };
            let fits = match property["type"].as_str() {
                Some("string") => value.as_str().is_some_and(|text| {
                    property["enum"].as_array().is_none_or(|all| all.iter().any(|one| one == text))
                }),
                Some("integer") => value.as_u64().is_some(),
                Some("boolean") => value.is_boolean(),
                _ => value.as_array().is_some_and(|all| all.iter().all(Value::is_string)),
            };
            if !fits {
                wrong.push(match property.get("enum") {
                    Some(all) => format!("{key} is one of {all}"),
                    None => format!("{key} is of the type {}", property["type"]),
                });
            }
            checked.insert(key.clone(), value);
        }
        for needed in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if checked.get(needed).is_none_or(|value| value == "" || value == &json!([])) {
                wrong.push(format!("{needed} is missing"));
            }
        }
        if unknown {
            let known: Vec<&str> = known.keys().map(String::as_str).collect();
            wrong.push(format!("It has {}", known.join(", ")));
        }
        if !wrong.is_empty() {
            bail!("{}", wrong.join(". "));
        }
        Ok(Self(checked))
    }

    fn text(&self, name: &str) -> String {
        self.0.get(name).and_then(Value::as_str).unwrap_or_default().to_string()
    }

    fn list(&self, name: &str) -> Vec<String> {
        let all = self.0.get(name).and_then(Value::as_array).into_iter().flatten();
        all.filter_map(|one| one.as_str().map(String::from)).collect()
    }

    fn count(&self, name: &str) -> Option<usize> {
        self.0.get(name).and_then(Value::as_u64).map(|count| count as usize)
    }

    fn is_set(&self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    /// The server does not know the folder an agent works in, and never guesses it.
    fn paths(&self) -> Result<Vec<PathBuf>> {
        self.list("path").iter().map(|path| self.whole(path)).collect()
    }

    fn whole(&self, path: &str) -> Result<PathBuf> {
        let path = plain(Path::new(path));
        if !path.is_absolute() {
            bail!("'{}' is no whole path. Give it from the top, with the folder you work in", path.display());
        }
        if !path.exists() {
            bail!("There is no file or folder {}", path.display());
        }
        Ok(path)
    }
}

/// A path without the steps . and .. in it, so that one file has one path.
pub(crate) fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if plain.file_name().is_some() => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}
