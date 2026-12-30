//! The commands a build compiles its sources with, as its compile database has them. They change while the server runs: a
//! source comes in, another flag is set. Each tree has a copy, so that a build can write its own while readers have this one
//! open, and in the copy of another tree the paths lead there. A tree that has been built itself goes by its own database,
//! and by that of the build only for the sources its own doesn't have.
//!
//! What a build makes is ignored by git and most often lies only in the tree that was built. The reader of C++ looks for it
//! in the tree it reads and then there, so that it tells the same in every tree; for the others the paths go on leading there.

use super::Facts;
use super::store::state;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// The file a compile database is in.
pub(super) const DATABASE: &str = "compile_commands.json";
/// Beside the copy, what git keeps in the root of the tree that was built.
pub(super) const KEPT: &str = "kept.txt";

/// Each unit with what tells its commands from all others. It is the same in every tree.
type States = BTreeMap<String, String>;

/// The size and time of a database.
pub(super) type Seen = (u64, Option<SystemTime>);

pub(super) fn seen(file: &Path) -> std::io::Result<Seen> {
    let meta = std::fs::metadata(file)?;
    Ok((meta.len(), meta.modified().ok()))
}

pub(super) struct Commands {
    /// The database of the build, by its folder, that of the tree itself in the same place, and the tree that was built.
    from: PathBuf,
    own: Option<PathBuf>,
    built: PathBuf,
    /// The tree the copy is for, and its folder.
    root: PathBuf,
    copy: PathBuf,
    /// All paths lead into the tree of the copy, also those to what a build has made.
    is_all: bool,
    seen: Option<[Option<Seen>; 2]>,
    states: States,
    /// The identity of a reader, and with it that of each unit: who reads it, and by which commands.
    by: (String, Arc<HashMap<String, String>>),
}

/// Where another tree would keep its own database, if the build folder is in the tree.
pub(super) fn in_tree(from: &Path, built: &Path, root: &Path) -> Option<PathBuf> {
    Facts::real(from).strip_prefix(built).ok().map(|rest| root.join(rest))
}

impl Commands {
    pub fn new(from: &Path, built: &Path, root: &Path, copy: PathBuf, is_all: bool) -> Result<Self> {
        let (from, built, root) = (from.to_path_buf(), built.to_path_buf(), root.to_path_buf());
        let own = if is_all && root != built { in_tree(&from, &built, &root) } else { None };
        let mut commands = Self {
            from,
            own,
            built,
            root,
            copy,
            is_all,
            seen: None,
            states: States::new(),
            by: Default::default(),
        };
        commands.read()?;
        Ok(commands)
    }

    fn read(&mut self) -> Result<()> {
        let look = |folder: &PathBuf| seen(&folder.join(DATABASE));
        let own = self.own.as_ref().and_then(|own| look(own).ok());
        let from =
            look(&self.from).with_context(|| format!("reading {}", self.from.join(DATABASE).display()));
        let seen = Some([own, from.map(Some)?]);
        if seen == self.seen {
            return Ok(());
        }
        let parts = kept(&self.built);
        let own = self.own.as_ref().filter(|_| own.is_some());
        let own = own.map(|own| by_unit(&text(own)?, &self.root)).transpose()?.unwrap_or_default();
        let mut all = by_unit(&text(&self.from)?, &self.built)?;
        for command in all.values_mut().flat_map(|(commands, _)| commands) {
            move_to(command, &self.built, &self.root, (!self.is_all).then_some(&parts));
        }
        all.extend(own);
        let states = all.iter().map(|(unit, (_, state))| (unit.clone(), state.clone())).collect();
        let commands: Vec<serde_json::Value> = all.into_values().flat_map(|(commands, _)| commands).collect();
        std::fs::create_dir_all(&self.copy)?;
        let part = self.copy.join(format!("{DATABASE}.part"));
        std::fs::write(self.copy.join(KEPT), parts.join("\n"))?;
        std::fs::write(&part, serde_json::to_string(&commands)?)?;
        std::fs::rename(part, self.copy.join(DATABASE))?;
        (self.seen, self.states, self.by) = (seen, states, Default::default());
        Ok(())
    }

    /// The units there are now, each with its identity for this reader. While a build writes its database the last one
    /// counts.
    pub fn units(&mut self, reader: &str) -> Arc<HashMap<String, String>> {
        if let Err(error) = self.read() {
            tracing::warn!("the last compile database is used: {error:#}");
        }
        if self.by.0 != reader || self.by.1.len() != self.states.len() {
            let all = self.states.iter().map(|(unit, one)| (unit.clone(), with(reader, one)));
            self.by = (reader.to_string(), Arc::new(all.collect()));
        }
        self.by.1.clone()
    }
}

/// The identity of a reader that goes by these commands.
fn with(reader: &str, commands: &str) -> String {
    state(format!("{reader}\n{commands}"))
}

fn text(from: &Path) -> Result<String> {
    let path = from.join(DATABASE);
    std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
}

/// The units of the database of a tree, each with its commands and what tells them from all others. For that the tree is
/// left out of their paths.
fn by_unit(text: &str, tree: &Path) -> Result<BTreeMap<String, (Vec<serde_json::Value>, String)>> {
    let commands: Vec<serde_json::Value> = serde_json::from_str(text)?;
    let root = slashes(tree).trim_end_matches('/').to_string() + "/";
    // A source can have several.
    let mut all: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
    let mut folders = HashMap::new();
    for mut command in commands {
        let file = command["file"].as_str().unwrap_or_default().replace('\\', "/");
        let here = file.get(..root.len()).is_some_and(|start| start.eq_ignore_ascii_case(&root));
        let unit =
            if here && !file.contains("/../") {
                file[root.len()..].to_string()
            } else {
                // The build may know the tree by another name. Ask the disk once per folder, even
                // when a source is missing, and give the reader the same paths as the server.
                let path = Path::new(&file);
                let Some(other) = path.ancestors().skip(1).find(|part| {
                    *folders.entry(part.to_path_buf()).or_insert_with(|| Facts::real(part) == tree)
                }) else {
                    continue;
                };
                let rest = path.strip_prefix(other)?;
                if rest.components().any(|c| c == std::path::Component::ParentDir) {
                    continue;
                }
                rename(&mut command, other, tree);
                slashes(rest)
            };
        all.entry(unit).or_default().push(command);
    }
    let with_state = |(unit, commands): (String, Vec<serde_json::Value>)| {
        let mut plain = commands.clone();
        for command in &mut plain {
            rename(command, tree, Path::new(""));
        }
        let plain: Vec<String> = plain.iter().map(ToString::to_string).collect();
        (unit, (commands, state(plain.join("\n"))))
    };
    Ok(all.into_iter().map(with_state).collect())
}

/// The folders and files in the root of a tree that git doesn't ignore.
fn kept(root: &Path) -> Vec<String> {
    let walk = ignore::WalkBuilder::new(root).hidden(false).max_depth(Some(1)).build();
    walk.flatten().skip(1).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

/// Another name for the same tree also applies to the working directory.
fn rename(command: &mut serde_json::Value, from: &Path, to: &Path) {
    if let Some(folder) = command["directory"].as_str() {
        command["directory"] = if Path::new(folder) == from {
            slashes(to)
        } else {
            replaced(folder, &slashes(from), &slashes(to), None, false)
        }
        .into();
    }
    move_to(command, from, to, None);
}

/// Makes a command of one tree one of another. Given the parts of the tree that move, all others stay.
fn move_to(command: &mut serde_json::Value, from: &Path, to: &Path, parts: Option<&Vec<String>>) {
    let (from, to) = (slashes(from), slashes(to));
    for key in ["file", "command", "output"] {
        if let Some(text) = command[key].as_str() {
            command[key] = replaced(text, &from, &to, parts, key == "command").into();
        }
    }
    if let Some(words) = command.get_mut("arguments").and_then(|words| words.as_array_mut()) {
        for word in words {
            *word = replaced(word.as_str().unwrap_or_default(), &from, &to, parts, false).into();
        }
    }
}

/// A text in which the paths of one tree lead to another.
fn replaced(text: &str, from: &str, to: &str, parts: Option<&Vec<String>>, line: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // Paths come with either slash and, on Windows, in any case.
    while let Some(at) = find(rest, from) {
        let after = &rest[at + from.len()..];
        let moves = parts.is_none_or(|parts| {
            parts.iter().any(|part| {
                after.get(1..=part.len()).is_some_and(|name| name.eq_ignore_ascii_case(part))
                    && !after[1 + part.len()..]
                        .starts_with(|c: char| c.is_alphanumeric() || "_-.".contains(c))
            })
        });
        out.push_str(&rest[..at]);
        // A short name can expand to several words. Only a command line needs quotes, never
        // an argument that the build already gave us on its own.
        if moves && line && to.contains(char::is_whitespace) && !quoted(&out) {
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            out.push('"');
            out.push_str(to);
            out.push_str(&after[..end]);
            out.push('"');
            rest = &after[end..];
            continue;
        }
        out.push_str(if moves { to } else { &rest[at..at + from.len()] });
        rest = after;
    }
    out + rest
}

/// Whether a path at this point in the command line is already in quotes.
fn quoted(before: &str) -> bool {
    let mut quote = None;
    let mut chars = before.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && quote != Some('\'') {
            chars.next();
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && (c == '"' || (cfg!(unix) && c == '\'')) {
            quote = Some(c);
        }
    }
    quote.is_some()
}

/// Where a path that is written with forward slashes begins in a text.
fn find(text: &str, path: &str) -> Option<usize> {
    let same =
        |a: u8, b: u8| a == b || (a == b'\\' && b == b'/') || (cfg!(windows) && a.eq_ignore_ascii_case(&b));
    let (text, path) = (text.as_bytes(), path.as_bytes());
    let ends = |at: usize| text.get(at + path.len()).is_some_and(|c| matches!(c, b'/' | b'\\'));
    (0..text.len().saturating_sub(path.len()))
        .find(|at| ends(*at) && text[*at..*at + path.len()].iter().zip(path).all(|(a, b)| same(*a, *b)))
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_moves_with_what_git_keeps() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("one");
        std::fs::create_dir_all(from.join("src")).unwrap();
        std::fs::create_dir_all(from.join("build")).unwrap();
        std::fs::create_dir_all(from.join(".git")).unwrap();
        std::fs::write(from.join(".gitignore"), "build/\n").unwrap();
        let one = slashes(&from);
        let text = serde_json::json!([{
            "directory": format!("{one}/build"),
            "file": format!("{one}/src/a.cpp"),
            "command": format!("cc -I{one}/build/made -I{}\\src\\x -I{one}/src2 {one}/src/a.cpp", one.replace('/', "\\")),
        }]);
        let move_it = |parts: Option<&Vec<String>>| {
            let mut all = text.clone();
            all.as_array_mut()
                .unwrap()
                .iter_mut()
                .for_each(|one| move_to(one, &from, Path::new("/two"), parts));
            all
        };
        let moved = move_it(Some(&kept(&from)));
        assert_eq!(moved[0].as_object().unwrap().len(), 3, "nothing is added");
        assert_eq!(moved[0]["directory"], format!("{one}/build"));
        assert_eq!(moved[0]["file"], "/two/src/a.cpp");
        assert_eq!(
            moved[0]["command"],
            format!("cc -I{one}/build/made -I/two\\src\\x -I{one}/src2 /two/src/a.cpp")
        );
        let all = move_it(None);
        assert_eq!(all[0]["command"], "cc -I/two/build/made -I/two\\src\\x -I/two/src2 /two/src/a.cpp");
    }
    #[test]
    fn expanding_a_short_name_keeps_each_compiler_argument_whole() {
        let mut command = serde_json::json!({
            "file": "/short/a.cpp",
            "command": r#"cc -I/short/inc -I"/short/other inc" /short/a.cpp"#,
        });
        rename(&mut command, Path::new("/short"), Path::new("/long name"));
        assert_eq!(command["file"], "/long name/a.cpp");
        assert_eq!(
            command["command"],
            r#"cc -I"/long name/inc" -I"/long name/other inc" "/long name/a.cpp""#
        );
        move_to(&mut command, Path::new("/long name"), Path::new("/other"), None);
        assert_eq!(command["command"], r#"cc -I"/other/inc" -I"/other/other inc" "/other/a.cpp""#);
    }

    #[test]
    fn commands_under_another_name_of_the_tree_are_the_same() {
        let folder = tempfile::tempdir().unwrap();
        let tree = folder.path().join("tree");
        std::fs::create_dir(&tree).unwrap();
        let real = Facts::real(&tree);
        let commands = |root: &Path| {
            let name = slashes(root);
            let text = serde_json::json!([{
                "directory": format!("{name}/build"),
                "file": format!("{name}/src/a.cpp"),
                "arguments": ["cc", format!("-I{name}/include"), format!("{name}/src/a.cpp")],
            }, { "file": format!("{name}-other/src/a.cpp") }]);
            by_unit(&text.to_string(), &real).unwrap()
        };
        let expected = commands(&real);
        assert_eq!(expected.keys().collect::<Vec<_>>(), ["src/a.cpp"]);
        assert_eq!(commands(&tree.join("../tree")), expected);
    }

    #[test]
    fn a_tree_goes_by_its_own_database_and_for_the_rest_by_that_of_the_build() {
        let folder = tempfile::tempdir().unwrap();
        let real = Facts::real(folder.path());
        let (built, own) = (real.join("built"), real.join("own"));
        let write = |tree: &Path, sources: &[(&str, &str)]| {
            let one = slashes(tree);
            let commands: Vec<serde_json::Value> = sources
                .iter()
                .map(|(name, flags)| {
                    serde_json::json!({ "directory": format!("{one}/build"), "file": format!("{one}/{name}"),
                        "command": format!("cc {flags} -I{one}/build/made {one}/{name}") })
                })
                .collect();
            std::fs::create_dir_all(tree.join("build")).unwrap();
            std::fs::write(tree.join("build").join(DATABASE), serde_json::json!(commands).to_string())
                .unwrap();
        };
        write(&built, &[("a.cpp", ""), ("b.cpp", ""), ("c.cpp", "")]);
        let from = folder.path().join("built/../built/build");
        let open = |root: &Path, copy: &str| {
            Commands::new(&from, &built, root, folder.path().join(copy), true).unwrap()
        };
        let base = open(&built, "copy0").units("reader");
        let mut commands = open(&own, "copy1");
        assert_eq!(commands.units("reader"), base, "without one of its own");
        write(&own, &[("a.cpp", ""), ("b.cpp", "-DMORE"), ("new.cpp", "")]);
        let units = commands.units("reader");
        assert_eq!(units.len(), 4);
        assert_eq!((&units["a.cpp"], &units["c.cpp"]), (&base["a.cpp"], &base["c.cpp"]), "the same commands");
        assert_ne!(units["b.cpp"], base["b.cpp"]);
        let copy = text(&folder.path().join("copy1")).unwrap();
        let copy: Vec<serde_json::Value> = serde_json::from_str(&copy).unwrap();
        let one = slashes(&own);
        assert_eq!(copy[2]["command"], format!("cc  -I{one}/build/made {one}/c.cpp"));
        // When it is taken away, that of the build counts again.
        std::fs::remove_file(own.join("build").join(DATABASE)).unwrap();
        assert_eq!(commands.units("reader"), base);
    }
}
