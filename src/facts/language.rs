//! What is different between the languages: which files are theirs, what one unit is, and how their reader is started.

use super::commands::KEPT;
use super::store::{hex, state};
use super::words::Code;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::SystemTime;

/// A language with a reader. What a unit is: for C++ a source, for Go a module, for C# a project, for Rust a crate or
/// workspace, for the others a file. Its name is always the path of a file: of the source, or of the go.mod, .csproj or
/// Cargo.toml.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Language {
    Cpp,
    Go,
    CSharp,
    Rust,
    Lua,
    Python,
    TypeScript,
    Shell,
    PowerShell,
    Batch,
    /// No language: what is tied by a registered name, in all of them. No file is its own, and it has one unit, the file
    /// the settings name.
    Names,
}

pub const LANGUAGES: [Language; 10] = [
    Language::Cpp,
    Language::Go,
    Language::CSharp,
    Language::Rust,
    Language::Lua,
    Language::Python,
    Language::TypeScript,
    Language::Shell,
    Language::PowerShell,
    Language::Batch,
];

impl Language {
    /// Whose code is in a file.
    pub fn of(path: &Path) -> Option<Self> {
        Some(match path.extension()?.to_str()? {
            "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "inl" => Self::Cpp,
            "go" => Self::Go,
            "cs" => Self::CSharp,
            "rs" => Self::Rust,
            "lua" => Self::Lua,
            "py" => Self::Python,
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "svelte"
                if !path.iter().any(|part| part == "node_modules") =>
            {
                Self::TypeScript
            }
            "sh" | "bash" => Self::Shell,
            "ps1" | "psm1" => Self::PowerShell,
            "bat" | "cmd" => Self::Batch,
            _ => return None,
        })
    }

    /// A file that has no code and says how code is built.
    fn builds(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        Some(match name {
            "go.mod" | "go.sum" => Self::Go,
            "Cargo.toml" | "Cargo.lock" => Self::Rust,
            _ if [".csproj", ".props", ".targets"].iter().any(|end| name.ends_with(end)) => Self::CSharp,
            _ => return None,
        })
    }

    /// Whether a change of this file can change what an answer tells.
    pub(super) fn counts(path: &Path) -> bool {
        matches!(Code::of(path), Some(Code::Read(_)))
            || Self::builds(path).is_some()
            || Self::is_script(path)
            || path.to_str().is_some_and(forma_lines::has_names)
    }

    /// The language of a unit.
    pub(super) fn of_unit(unit: &str) -> Option<Self> {
        let path = Path::new(unit);
        Self::builds(path).or_else(|| Self::of(path))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Cpp => "C++",
            Self::Go => "Go",
            Self::CSharp => "C#",
            Self::Rust => "Rust",
            Self::Lua => "Lua",
            Self::Python => "Python",
            Self::TypeScript => "TypeScript/JavaScript",
            Self::Shell => "shell",
            Self::PowerShell => "PowerShell",
            Self::Batch => "batch",
            Self::Names => "names",
        }
    }

    /// Its name among the settings.
    pub fn key(self) -> &'static str {
        match self {
            Self::Cpp => "cpp",
            Self::Go => "go",
            Self::CSharp => "csharp",
            Self::Rust => "rust",
            Self::Lua => "lua",
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Shell => "shell",
            Self::PowerShell => "powershell",
            Self::Batch => "batch",
            Self::Names => "names",
        }
    }

    /// Whether its reader goes by the commands of a build, kept in a folder as a compile database.
    pub fn has_database(self) -> bool {
        matches!(self, Self::Cpp | Self::CSharp)
    }

    /// Whether its code can be read as it lies there, in any folder and without a build.
    pub(super) fn needs_no_build(self) -> bool {
        matches!(self, Self::Lua | Self::Python | Self::TypeScript) || self.is_shell()
    }

    /// Whether its reader tells where something of a type is built. That of another language says only that it is named.
    pub(super) fn tells_who_builds(self) -> bool {
        matches!(self, Self::Cpp | Self::Python)
    }

    /// Whether its functions are called by a command, that is looked up by its whole name.
    pub(super) fn is_shell(self) -> bool {
        matches!(self, Self::Shell | Self::PowerShell | Self::Batch)
    }

    /// Whether two names are one in this language.
    pub(super) fn same(self, one: &str, other: &str) -> bool {
        match self {
            Self::PowerShell | Self::Batch => one.eq_ignore_ascii_case(other),
            _ => one == other,
        }
    }

    /// Whether a file can have code of this language in it that no reader sees: Python is often written into a script of
    /// the shell.
    pub(super) fn is_script(path: &Path) -> bool {
        path.extension()
            .and_then(|end| end.to_str())
            .is_some_and(|end| ["sh", "bash", "cmd", "bat", "ps1", "psm1", "yml", "yaml"].contains(&end))
    }

    pub(super) fn comment(self) -> &'static str {
        match self {
            Self::Lua => "--",
            Self::Python | Self::Shell | Self::PowerShell => "#",
            Self::Batch => "::",
            _ => "//",
        }
    }

    /// The units there are, by the files of the tree. For a language with a database it names them.
    pub(super) fn units<'a>(self, files: impl Iterator<Item = &'a str>) -> Vec<String> {
        let is_unit = |file: &&str| match self {
            Self::Go => name(file) == "go.mod",
            Self::Rust => name(file) == "Cargo.toml",
            Self::Lua => file.ends_with(".lua"),
            Self::Python | Self::TypeScript | Self::Shell | Self::PowerShell | Self::Batch => {
                Self::of(Path::new(file)) == Some(self)
            }
            Self::Cpp | Self::CSharp | Self::Names => false,
        };
        let mut found: Vec<&str> = files.filter(is_unit).collect();
        if self == Self::Rust {
            // The outermost Cargo.toml speaks for the members under it.
            let all: BTreeSet<&str> = found.iter().map(|unit| folder(unit)).collect();
            found.retain(|unit| !above(folder(unit)).any(|folder| all.contains(folder)));
        }
        found.sort_unstable();
        found.into_iter().map(String::from).collect()
    }

    /// Whether each source is a unit; else a unit is a folder with its sources.
    pub(super) fn is_read_by_file(self) -> bool {
        self == Self::Cpp || self.needs_no_build()
    }

    /// The units that have to look at a file no unit has read: those of the nearest folder above it. The readers tell of
    /// every such file, also of one the build leaves out, so it is looked at once.
    pub(super) fn homes<'a>(self, file: &str, units: &'a [String]) -> Vec<&'a str> {
        if self.is_read_by_file() {
            return Vec::new();
        }
        let here = |at: &str| -> Vec<&'a str> {
            units.iter().map(String::as_str).filter(|unit| folder(unit) == at).collect()
        };
        std::iter::once(folder(file))
            .chain(above(folder(file)))
            .map(here)
            .find(|units| !units.is_empty())
            .unwrap_or_default()
    }

    /// How many of the units that belong together one program reads.
    pub(super) fn together(self, is_urgent: bool) -> usize {
        match self {
            Self::Go | Self::Rust | Self::Names => 1,
            Self::Cpp | Self::CSharp if is_urgent => 1,
            _ => usize::MAX,
        }
    }
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The folders a folder is in, the nearest first; the last is the root, with an empty name.
fn above(folder: &str) -> impl Iterator<Item = &str> {
    let mut left = (!folder.is_empty()).then_some(folder);
    std::iter::from_fn(move || {
        let up = left?.rsplit_once('/').map_or("", |(up, _)| up);
        left = (!up.is_empty()).then_some(up);
        Some(up)
    })
}

/// The reader of a language as the settings name it.
#[derive(Debug, Clone)]
pub struct Reader {
    pub language: Language,
    pub program: PathBuf,
    /// The folder with the compile database, for a language that goes by one.
    pub database: Option<PathBuf>,
    /// Words of the settings that are handed on to the program.
    pub arguments: Vec<String>,
    /// What the program finds in its environment beside the server's own, as the place of its compiler.
    pub environment: Vec<(String, String)>,
}

impl Reader {
    /// The version of the facts and the arguments. For a reader without a matching build stamp, the
    /// program itself and its parts (as reader.exe and reader.dll) are the version.
    pub(super) fn identity(&self) -> Option<String> {
        type Parts = Vec<(PathBuf, u64, Option<SystemTime>)>;
        static KNOWN: Mutex<Option<HashMap<PathBuf, (Parts, String)>>> = Mutex::new(None);
        let stem = self.program.file_stem()?;
        let mut parts: Parts = Vec::new();
        for entry in self.program.parent()?.read_dir().ok()?.flatten() {
            let name = entry.file_name();
            let rest = name.as_encoded_bytes().strip_prefix(stem.as_encoded_bytes());
            if let Some(meta) = entry.metadata().ok().filter(std::fs::Metadata::is_file)
                && rest.is_some_and(|rest| rest.is_empty() || rest[0] == b'.')
            {
                parts.push((entry.path(), meta.len(), meta.modified().ok()));
            }
        }
        parts.sort();
        if !parts.iter().any(|(path, ..)| path.file_name() == self.program.file_name()) {
            return None;
        }
        // Others ask for other readers while this one is read.
        let known = || KNOWN.lock().unwrap_or_else(|broken| broken.into_inner());
        let last = known().get_or_insert_default().get(&self.program).cloned();
        let content = match last {
            Some((then, content)) if then == parts => content,
            _ => {
                let stamp = self.program.with_extension("facts");
                let mut content = String::new();
                let mut bytes = [0; 32768];
                for (path, ..) in &parts {
                    if path == &stamp && path != &self.program {
                        continue;
                    }
                    let mut part = std::fs::File::open(path).ok()?;
                    let mut hash = Sha256::new();
                    loop {
                        let n = part.read(&mut bytes).ok()?;
                        if n == 0 {
                            break;
                        }
                        hash.update(&bytes[..n]);
                    }
                    content += &hex(&hash.finalize());
                }
                if stamp != self.program
                    && let Ok(text) = std::fs::read_to_string(stamp)
                    && let Some((built, version)) = text.split_once(' ')
                    && built == content
                    && !version.is_empty()
                {
                    content = version.to_string();
                }
                known().get_or_insert_default().insert(self.program.clone(), (parts, content.clone()));
                content
            }
        };
        Some(state(content + "\n" + &self.arguments.join("\n")))
    }

    /// The call that reads the units named in `list`. A file of the tree that is not in `root` but in `built` is one that
    /// a build has made.
    pub(super) fn command(&self, root: &Path, built: &Path, list: &Path, out: &Path) -> Command {
        let mut command = if self.language == Language::TypeScript {
            let node = self.environment.iter().rev().find(|(key, _)| key == "NODE");
            let mut node = Command::new(node.map_or("node", |(_, path)| path.as_str()));
            node.arg(&self.program);
            node
        } else {
            Command::new(&self.program)
        };
        let slashes =
            |path: &Path| path.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string();
        if self.language == Language::Cpp {
            command.args(&self.database).arg(slashes(root) + "/").arg(out).arg("these").arg(list);
            if let Some(database) = self.database.as_ref().filter(|_| root != built) {
                command.arg(slashes(built) + "/").arg(database.join(KEPT));
            }
        } else {
            command.args(["--root", &slashes(root), "--built", &slashes(built)]);
            command.arg("--units").arg(list).arg("--out").arg(out);
            if let Some(database) = &self.database {
                command.arg("--commands").arg(database);
            }
        }
        command.args(&self.arguments).envs(self.environment.iter().map(|(name, value)| (name, value)));
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: [&str; 9] = [
        "go.mod",
        "a.go",
        "tools/go.mod",
        "tools/deep/b.go",
        "Cargo.toml",
        "crates/one/Cargo.toml",
        "crates/one/src/lib.rs",
        "run/x.lua",
        "src/y.cpp",
    ];

    #[test]
    fn a_rebuild_keeps_its_readings_only_with_a_matching_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let mut reader = Reader {
            language: Language::Cpp,
            program: dir.path().join("reader.exe"),
            database: None,
            arguments: vec!["one".into()],
            environment: vec![],
        };
        let write = |file: &str, text: &str| std::fs::write(dir.path().join(file), text).unwrap();
        write("reader.exe", "old");
        let old = reader.identity().unwrap();
        write("reader.exe", "rebuilt");
        assert_ne!(reader.identity().unwrap(), old);
        write("reader.facts", &format!("{} {}", state("rebuilt"), state("old")));
        assert_eq!(reader.identity().unwrap(), old);
        reader.arguments.clear();
        assert_ne!(reader.identity().unwrap(), old);
        reader.arguments.push("one".into());
        write("reader.facts", &format!("{} cpp-2", state("rebuilt")));
        let new = reader.identity().unwrap();
        assert_ne!(new, old);
        write("reader.dll", "different");
        assert_ne!(reader.identity().unwrap(), new);
    }

    #[test]
    fn typescript_and_javascript_are_read_together() {
        let files = ["a.ts", "a.tsx", "a.mts", "a.cts", "a.js", "a.jsx", "a.mjs", "a.cjs", "a.svelte"];
        let language = Language::of(Path::new(files[0])).unwrap();
        assert_eq!(language.key(), "typescript");
        let more = [
            "tsconfig.json",
            "node_modules/lib/index.js",
            "web/node_modules/ts/lib.d.ts",
            "node_modules/ui/A.svelte",
        ];
        assert_eq!(language.units(files.into_iter().chain(more)).len(), files.len());
        for file in files {
            assert_eq!(Language::of_unit(file), Some(language));
            assert!(crate::holders::language(Path::new(file)).is_some());
        }
    }

    #[test]
    fn the_units_of_a_tree() {
        let of = |language: Language| language.units(FILES.into_iter());
        assert_eq!(of(Language::Go), ["go.mod", "tools/go.mod"]);
        assert_eq!(of(Language::Rust), ["Cargo.toml"], "a member is read with its workspace");
        assert_eq!(of(Language::Lua), ["run/x.lua"]);
        assert!(of(Language::Cpp).is_empty() && of(Language::CSharp).is_empty(), "their database names them");
    }

    #[test]
    fn a_new_file_belongs_to_the_nearest_unit() {
        let units = Language::Go.units(FILES.into_iter());
        assert_eq!(Language::Go.homes("tools/deep/c.go", &units), ["tools/go.mod"]);
        assert_eq!(Language::Go.homes("other/c.go", &units), ["go.mod"]);
        assert!(Language::Go.homes("c.go", &["tools/go.mod".to_string()]).is_empty());
        assert!(
            Language::Lua.homes("run/z.lua", &["run/x.lua".to_string()]).is_empty(),
            "it is a unit itself"
        );
    }
}
