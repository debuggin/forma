//! Tells who calls whom in Python. Pyrefly, a type checker, settles the calls: what it knows is a link, and what it does
//! not is named as not settled. Nothing is tied by its name. The syntax tells the rest: where a function begins and ends,
//! and in whose code a call stands.
//!
//! Its own arguments: `--pyrefly PROGRAM`, and for each folder with packages of others, as site-packages, `--packages
//! FOLDER`. Without that a call into a package is one of something that is not ours, and what comes back from it is unknown.

mod source;

use anyhow::{Context, Result, bail};
use forma_lines::{Asked, Lines, escape, hand_over};
use serde_json::Value;
use source::{Place, Source, children, place, string};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tree_sitter::Node;

/// The type of every value that is called, and of every function that is taken as one: Python writes none.
const CALLABLE: &str = "a value";

fn main() -> std::process::ExitCode {
    forma_lines::ended(run())
}

fn run() -> Result<()> {
    let asked = Asked::read(std::env::args().skip(1))?;
    let (mut pyrefly, mut packages) = (None, vec![]);
    let mut own = asked.own.iter();
    while let Some(word) = own.next() {
        let value = own.next().with_context(|| format!("{word} needs a value"))?;
        match word.as_str() {
            "--pyrefly" => pyrefly = Some(value.clone()),
            "--packages" => packages.push(value.clone()),
            _ => bail!("it does not know the word {word}"),
        }
    }
    let pyrefly = pyrefly.context("--pyrefly is missing")?;
    let mut all = All {
        root: asked.root.clone(),
        files: HashMap::new(),
        modules: HashMap::new(),
        report: PathBuf::new(),
    };
    // Each file with all it imports, also through others: what one of these says can change what is called here.
    let mut needs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut open = asked.units.clone();
    while let Some(path) = open.pop() {
        if needs.contains_key(&path) {
            continue;
        }
        let Some(source) = all.source(&path)? else { continue };
        let there = |file: &str| Path::new(&asked.root).join(file).is_file();
        let found = source.candidates(&there);
        open.extend(found.iter().filter(|file| there(file)).cloned());
        needs.insert(path, found);
    }
    let place = asked.out.parent().unwrap_or(Path::new(".")).join("python");
    let _held = all.check(&pyrefly, &packages, &asked, &place, &needs)?;
    let mut out = String::new();
    let modules = all.index()?;
    for unit in &asked.units {
        out += &all.tell(unit, &modules, &needs)?;
    }
    hand_over(&asked.out, &out)
}

/// A module as Pyrefly numbers them. A file can be several: one for each name it is imported by.
struct Module {
    /// Empty for one that is not of the tree.
    path: String,
    name: String,
    file: Option<String>,
    is_asked: bool,
    failed: bool,
}

struct All {
    root: String,
    files: HashMap<String, Option<Source>>,
    /// The definitions in a module, by its number.
    modules: HashMap<u64, Value>,
    report: PathBuf,
}

/// What a call leads to.
enum Target {
    /// One of ours: its file and which of the items in it.
    Ours(String, usize),
    /// A class of ours whose constructor nobody has written.
    Made(String, usize),
    Others(String),
}

impl All {
    fn source(&mut self, path: &str) -> Result<Option<&Source>> {
        if !self.files.contains_key(path) {
            let read = match std::fs::read(Path::new(&self.root).join(path)) {
                Ok(bytes) => Some(Source::read(path, bytes).with_context(|| path.to_string())?),
                Err(_) => None,
            };
            self.files.insert(path.to_string(), read);
        }
        Ok(self.files[path].as_ref())
    }

    /// Lets Pyrefly read the units. Its report goes into a folder that is used again: beside what is asked for it writes the
    /// 7,000 files it has on Python's own library.
    fn check(
        &mut self,
        pyrefly: &str,
        packages: &[String],
        asked: &Asked,
        place: &Path,
        needs: &BTreeMap<String, BTreeSet<String>>,
    ) -> Result<std::fs::File> {
        let mut number = 0;
        let (folder, held) = loop {
            let folder = place.join(number.to_string());
            std::fs::create_dir_all(&folder)?;
            let held = std::fs::File::create(folder.join("held"))?;
            // It is free again when this program ends, however it does.
            if held.try_lock().is_ok() {
                break (folder, held);
            }
            number += 1;
        };
        let folder = std::path::absolute(folder)?;
        self.report = folder.join("report");
        for old in ["call_graphs", "definitions", "type_of_expressions"] {
            let old = self.report.join(old);
            if old.exists() {
                std::fs::remove_dir_all(&old).with_context(|| old.display().to_string())?;
            }
        }
        let index = self.report.join("pyrefly.pysa.json");
        if index.exists() {
            std::fs::remove_file(&index)?;
        }
        let paths: Vec<String> = asked.units.iter().map(|unit| format!("{}/{unit}", asked.root)).collect();
        // Named from the folder above the tree, a module of the tree is never called by one letter alone.
        let above = asked.root.rsplit_once('/').map_or(asked.root.as_str(), |(above, _)| above);
        let above = if above.contains('/') { above.to_string() } else { format!("{above}/") };
        let platform = if cfg!(windows) {
            "win32"
        } else if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        // A text of JSON is one of TOML too.
        let list = |all: &[String]| Value::from(all.to_vec()).to_string();
        let settings = format!(
            "project-includes = {}\nproject-excludes = []\ndisable-project-excludes-heuristics = true\nuse-ignore-files = false\nsearch-path = {}\n\
             enable-fallback-search-path = true\nsite-package-path = {}\nskip-interpreter-query = true\n\
             python-platform = {platform:?}\ncheck-unannotated-defs = true\ninfer-return-types = \"checked\"\n",
            list(&paths),
            list(&[above]),
            list(packages)
        );
        let config = folder.join("pyrefly.toml");
        std::fs::write(&config, settings)?;
        let mut run = Command::new(pyrefly);
        run.arg("check").arg("--config").arg(&config).arg("--report-pysa").arg(&self.report);
        run.args(["--report-pysa-format", "json"]).current_dir(&folder).stdin(Stdio::null());
        let said = run.output().with_context(|| format!("starting {pyrefly}"))?;
        if !index.exists() {
            let letters =
                needs.keys().filter(|path| path.rsplit('/').next().is_some_and(|name| name.len() == 4));
            let imported: Vec<&String> =
                letters.filter(|path| needs.values().any(|found| found.contains(*path))).collect();
            if cfg!(windows) && !imported.is_empty() {
                bail!(
                    "Pyrefly cannot write of a module whose name is one letter, for Windows takes that for a drive: {}",
                    imported[0]
                );
            }
            let text =
                String::from_utf8_lossy(&said.stderr).into_owned() + &String::from_utf8_lossy(&said.stdout);
            let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("nothing");
            bail!("Pyrefly ended with {} and says: {line}", said.status);
        }
        Ok(held)
    }

    fn index(&mut self) -> Result<HashMap<u64, Module>> {
        let index = json(&self.report.join("pyrefly.pysa.json"))?;
        // The number belongs to a form this reader knows.
        if index["format_version"].as_u64() != Some(1) {
            bail!("Pyrefly's report has form {}, this reader knows form 1", index["format_version"]);
        }
        let mut modules = HashMap::new();
        for one in index["modules"].as_object().context("the report has no modules")?.values() {
            let path = one["source_path"]["FileSystem"].as_str().unwrap_or_default().replace('\\', "/");
            let path =
                path.strip_prefix(&self.root).and_then(|path| path.strip_prefix('/')).unwrap_or_default();
            let module = Module {
                path: path.to_string(),
                name: one["module_name"].as_str().unwrap_or_default().to_string(),
                file: one["info_filename"].as_str().map(String::from),
                is_asked: one["is_internal"].as_bool() == Some(true),
                failed: one["failed_to_load"].as_bool() == Some(true),
            };
            modules.insert(one["module_id"].as_u64().context("a module has no number")?, module);
        }
        Ok(modules)
    }

    fn definitions(&mut self, number: u64, modules: &HashMap<u64, Module>) -> Result<&Value> {
        if !self.modules.contains_key(&number) {
            let file = modules.get(&number).and_then(|module| module.file.as_ref());
            let read = file.map(|file| json(&self.report.join("definitions").join(file))).transpose()?;
            self.modules.insert(number, read.unwrap_or(Value::Null));
        }
        Ok(&self.modules[&number])
    }

    /// The class of ours or of others a reference means.
    fn class(&mut self, class: &Value, modules: &HashMap<u64, Module>) -> Result<Option<(String, usize)>> {
        let Some(number) = class["module_id"].as_u64() else { return Ok(None) };
        let Some(module) = modules.get(&number).filter(|module| !module.path.is_empty()) else {
            return Ok(None);
        };
        let known = &self.definitions(number, modules)?["class_definitions"][class["class_id"].to_string()];
        let Some((at, _)) = known["name_location"].as_str().and_then(range) else { return Ok(None) };
        let source = self.source(&module.path)?;
        Ok(source.and_then(|source| source.at.get(&at)).map(|item| (module.path.clone(), *item)))
    }

    fn target(&mut self, function: &Value, modules: &HashMap<u64, Module>) -> Result<Target> {
        let number = function["module_id"].as_u64().context("a function has no module")?;
        let id = function["function_id"].as_str().unwrap_or_default().to_string();
        let name = function["function_name"].as_str().unwrap_or_default();
        let module = modules.get(&number).context("a function is of no module")?;
        let known = self.definitions(number, modules)?["function_definitions"][&id].clone();
        if !module.path.is_empty() {
            if let Some((at, _)) = known["name_location"].as_str().and_then(range) {
                let source = self.source(&module.path)?;
                if let Some(item) = source.and_then(|source| source.at.get(&at)) {
                    return Ok(Target::Ours(module.path.clone(), *item));
                }
            }
            if let Some((path, item)) = self.class(&known["defining_class"], modules)? {
                return Ok(Target::Made(path, item));
            }
        }
        let class = known["defining_class"]["class_name"]
            .as_str()
            .map(|class| format!("{class}."))
            .unwrap_or_default();
        Ok(Target::Others(format!("{}.{class}{name}", module.name)))
    }

    /// The method a class has under a name, its own or the nearest above it.
    fn method(
        &mut self,
        class: &Value,
        name: &str,
        modules: &HashMap<u64, Module>,
    ) -> Result<Option<Target>> {
        let Some(number) = class["module_id"].as_u64() else { return Ok(None) };
        let own =
            self.definitions(number, modules)?["class_definitions"][class["class_id"].to_string()].clone();
        let above = own["mro"]["Resolved"].as_array().cloned().unwrap_or_default();
        for class in std::iter::once(class).chain(&above) {
            let class = if class["class"].is_object() { &class["class"] } else { class };
            let Some(number) = class["module_id"].as_u64() else { continue };
            let known = self.definitions(number, modules)?["function_definitions"].as_object();
            let has = known.into_iter().flatten().find(|(_, function)| {
                function["name"] == *name && function["defining_class"]["class_id"] == class["class_id"]
            });
            if let Some((id, _)) = has {
                let function =
                    serde_json::json!({ "module_id": number, "function_id": id, "function_name": name });
                return self.target(&function, modules).map(Some);
            }
        }
        Ok(None)
    }

    fn tell(
        &mut self,
        unit: &str,
        modules: &HashMap<u64, Module>,
        needs: &BTreeMap<String, BTreeSet<String>>,
    ) -> Result<String> {
        let mut lines = Lines::default();
        let (mut open, mut seen) = (vec![unit.to_string()], BTreeSet::new());
        // What comes from a broken file is not known here either.
        let mut is_whole = true;
        while let Some(path) = open.pop() {
            if !seen.insert(path.clone()) {
                continue;
            }
            match self.source(&path)? {
                Some(source) => {
                    lines.read(&path, &source.bytes);
                    is_whole &= !source.tree.root_node().has_error();
                }
                None => lines.say(&["H", &path, ""]),
            }
            open.extend(needs.get(&path).into_iter().flatten().cloned());
        }
        let (number, module) = modules
            .iter()
            .find(|(_, module)| module.is_asked && module.path == unit)
            .with_context(|| format!("Pyrefly has not read {unit}"))?;
        let definitions = self.definitions(*number, modules)?.clone();
        // It is taken out for as long as the others are asked.
        let source = self
            .files
            .insert(unit.to_string(), None)
            .flatten()
            .with_context(|| format!("{unit} is not there"))?;
        let mut one = One { lines, source: &source, calls: BTreeSet::new(), ours: BTreeSet::new() };
        is_whole &= !module.failed;
        one.declared();
        for import in &source.imports {
            let first = import.module.split('.').next().unwrap_or_default();
            let is_there = |name: &str| {
                needs[unit].iter().any(|file| {
                    let file = file.trim_end_matches("/__init__.py").trim_end_matches(".py");
                    Path::new(&self.root).join(format!("{file}.py")).is_file()
                        && file.rsplit('/').next() == Some(name)
                        || Path::new(&self.root).join(file).join("__init__.py").is_file()
                            && file.rsplit('/').next() == Some(name)
                })
            };
            if import.up > 0 || is_there(first) {
                one.ours.insert(import.bound.clone());
            }
        }
        self.files.insert(unit.to_string(), Some(source_again(&source)?));
        self.overrides(&mut one, &definitions, modules)?;
        let graphs = match &module.file {
            Some(file) => json(&self.report.join("call_graphs").join(file))?,
            None => Value::Null,
        };
        for (at, what) in graphs["call_graphs"]
            .as_object()
            .into_iter()
            .flatten()
            .flat_map(|(_, graph)| graph.as_object())
            .flatten()
        {
            self.expression(&mut one, at, what, modules)?;
        }
        one.unanswered();
        Ok(one.lines.end(unit, is_whole))
    }

    fn overrides(
        &mut self,
        one: &mut One,
        definitions: &Value,
        modules: &HashMap<u64, Module>,
    ) -> Result<()> {
        for (name, known) in definitions["global_variables"].as_object().into_iter().flatten() {
            if let Some((at, _)) = known["location"].as_str().and_then(range) {
                let id = format!("py|{}|{name}", one.source.path);
                one.lines.say(&["N", &id, &one.source.path, &at.0.to_string(), "global", name, "-"]);
            }
        }
        for known in
            definitions["function_definitions"].as_object().into_iter().flatten().map(|(_, known)| known)
        {
            let Some((at, _)) = known["name_location"].as_str().and_then(range) else { continue };
            let Some(item) = one.source.at.get(&at).map(|item| &one.source.items[*item]) else { continue };
            if known["overridden_base_method"].is_object() {
                match self.target(&known["overridden_base_method"], modules)? {
                    Target::Ours(path, base) => {
                        let base = self.files[&path].as_ref().map(|source| source.items[base].id.clone());
                        one.lines.say(&["O", &item.id, &base.unwrap_or_default()]);
                    }
                    Target::Others(name) => one.lines.say(&["I", &item.id, &name]),
                    Target::Made(..) => {}
                }
            }
        }
        Ok(())
    }

    /// One place for which Pyrefly has an answer: `line:column-line:column`, and behind `|` what is meant there when it is
    /// not the call that is written.
    fn expression(
        &mut self,
        one: &mut One,
        at: &str,
        what: &Value,
        modules: &HashMap<u64, Module>,
    ) -> Result<()> {
        let mut parts = at.splitn(3, '|');
        let (from, to) =
            parts.next().and_then(range).with_context(|| format!("a place cannot be read: {at}"))?;
        let (sort, detail) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        let node =
            one.source.node(from, to).with_context(|| format!("{} has nothing at {at}", one.source.path))?;
        let (kind, what) =
            what.as_object().and_then(|what| what.iter().next()).context("an answer is empty")?;
        let is_call = kind == "Call" && sort.is_empty() && node.kind() == "call";
        if is_call {
            one.calls.insert((node.start_byte(), node.end_byte()));
        }
        let line = one.line(node, is_call);
        let scope = one.source.around(node.start_byte());
        match kind.as_str() {
            "Call" | "FormatStringStringify" => {
                let mut is_ours_made = false;
                for list in ["call_targets", "init_targets", "new_targets", "targets"] {
                    for target in what[list].as_array().into_iter().flatten() {
                        if (list == "init_targets" || list == "new_targets")
                            && let Some((path, class)) = self.class(&target["receiver_class"], modules)?
                        {
                            let id = self.id(&path, class);
                            one.lines.say(&["R", &scope, &id, "builds", &one.source.path, &line]);
                            is_ours_made = true;
                        }
                        // cls(...) makes one of the class it is asked of, which can be one below.
                        let is_open = is_call
                            && node
                                .child_by_field_name("function")
                                .is_some_and(|name| one.source.text(name) == "cls");
                        let kind = match list {
                            "init_targets" | "new_targets" if is_open => "virtual",
                            "init_targets" | "new_targets" => "builds",
                            _ => "call",
                        };
                        self.link(one, &scope, target, kind, &line, modules)?;
                    }
                }
                if what["unresolved"].is_object() && !is_ours_made {
                    one.unsettled(node, is_call, detail, &scope, &line);
                }
                if detail.ends_with("with-enter") {
                    let class = what["call_targets"][0]["receiver_class"].clone();
                    let target = &what["call_targets"][0]["target"];
                    let enter = target
                        .as_object()
                        .and_then(|target| target.values().next())
                        .map(|target| &target["function_name"]);
                    let name =
                        if enter.is_some_and(|name| name == "__aenter__") { "__aexit__" } else { "__exit__" };
                    match self.method(&class, name, modules)? {
                        Some(Target::Ours(path, item)) => {
                            let id = self.id(&path, item);
                            one.lines.say(&["E", &scope, &id, "virtual", &one.source.path, &line, "-"]);
                        }
                        Some(_) => {}
                        None => one.lines.say(&["U", &scope, &one.source.path, &line, name]),
                    }
                }
            }
            "Identifier" | "AttributeAccess" => {
                for (list, kind) in [("property_getters", "call"), ("property_setters", "call")] {
                    for target in what[list].as_array().into_iter().flatten() {
                        self.link(one, &scope, target, kind, &line, modules)?;
                    }
                }
                for global in what["global_targets"].as_array().into_iter().flatten() {
                    let number = global["module_id"].as_u64().unwrap_or_default();
                    let path = modules.get(&number).map(|module| module.path.clone()).unwrap_or_default();
                    let name = global["name"].as_str().unwrap_or_default();
                    let known =
                        self.definitions(number, modules)?["global_variables"][name]["location"].is_string();
                    if !path.is_empty() && known {
                        let id = format!("py|{path}|{name}");
                        one.lines.say(&["R", &scope, &id, "reads", &one.source.path, &line]);
                    }
                }
                // What is called here has its own answer; else it is taken as a value.
                let is_called = |node: Node| {
                    node.parent().is_some_and(|up| {
                        up.kind() == "call" && up.child_by_field_name("function") == Some(node)
                    })
                };
                if is_called(node) {
                    return Ok(());
                }
                let called = &what["if_called"];
                for target in called["init_targets"].as_array().into_iter().flatten() {
                    if let Some((path, class)) = self.class(&target["receiver_class"], modules)? {
                        let id = self.id(&path, class);
                        one.lines.say(&["R", &scope, &id, "type", &one.source.path, &line]);
                    }
                }
                for target in called["call_targets"].as_array().into_iter().flatten() {
                    let function =
                        target["target"].as_object().and_then(|target| target.values().next()).cloned();
                    if let Target::Ours(path, item) = self.target(&function.unwrap_or_default(), modules)? {
                        let id = self.id(&path, item);
                        one.lines.say(&["E", &scope, &id, "names", &one.source.path, &line, "-"]);
                        one.lines.say(&["I", &id, CALLABLE]);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn id(&self, path: &str, item: usize) -> String {
        self.files[path].as_ref().map(|source| source.items[item].id.clone()).unwrap_or_default()
    }

    fn link(
        &mut self,
        one: &mut One,
        scope: &str,
        target: &Value,
        kind: &str,
        line: &str,
        modules: &HashMap<u64, Module>,
    ) -> Result<()> {
        let Some((sort, function)) = target["target"].as_object().and_then(|target| target.iter().next())
        else {
            return Ok(());
        };
        let path = one.source.path.clone();
        match self.target(function, modules)? {
            Target::Ours(file, item) => {
                let kind = if sort == "Overrides" { "virtual" } else { kind };
                one.lines.say(&["E", scope, &self.id(&file, item), kind, &path, line, "-"]);
                let source = self.files[&file].as_ref().context("its file was read")?;
                if source.items[item].is_decorated {
                    one.lines.say(&["P", scope, &path, line, CALLABLE]);
                }
                if source.items[item].in_protocol {
                    // Whatever has a method of this name fits, and no class has to say so.
                    let name = source.items[item].name.rsplit('.').next().unwrap_or_default().to_string();
                    one.lines.say(&["U", scope, &path, line, &name]);
                }
            }
            Target::Made(file, item) => {
                one.lines.say(&["R", scope, &self.id(&file, item), "builds", &path, line]);
            }
            Target::Others(name) => {
                one.lines.say(&["X", scope, &path, line, name.rsplit('.').next().unwrap_or(&name)]);
                if sort == "Overrides" {
                    one.lines.say(&["P", scope, &path, line, &name]);
                }
            }
        }
        Ok(())
    }
}

/// What is told of one file.
struct One<'a> {
    lines: Lines,
    source: &'a Source,
    /// The calls that have an answer: where they begin and end.
    calls: BTreeSet<(usize, usize)>,
    /// Names that an import of a file of ours binds.
    ours: BTreeSet<String>,
}

impl One<'_> {
    fn declared(&mut self) {
        let path = &self.source.path;
        for item in &self.source.items {
            let (first, last) = (item.first.to_string(), item.last.to_string());
            if item.is_class {
                self.lines.say(&["N", &item.id, path, &first, "type", &item.name, "-"]);
                continue;
            }
            self.lines.say(&["F", &item.id, path, &first, &last, "d", &item.name, &item.head]);
            if item.is_decorated {
                // Its decorator gets it as a value.
                self.lines.say(&["I", &item.id, CALLABLE]);
            }
            let own = item.name.rsplit('.').next().unwrap_or_default();
            if item.in_class && own.starts_with("__") && own.ends_with("__") {
                // len(x) and the like: Python calls it, and no place in the code says so.
                self.lines.say(&["I", &item.id, own]);
            }
        }
        let mut open = vec![self.source.tree.root_node()];
        while let Some(node) = open.pop() {
            open.extend(children(node));
            let text = match node.kind() {
                "concatenated_string" => {
                    let parts: Vec<Option<String>> = children(node)
                        .into_iter()
                        .filter(|part| part.kind() == "string")
                        .map(|part| string(self.source, part))
                        .collect();
                    parts.into_iter().collect::<Option<String>>()
                }
                "string" if node.parent().is_none_or(|up| up.kind() != "concatenated_string") => {
                    string(self.source, node)
                }
                _ => None,
            };
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                let scope = self.source.around(node.start_byte());
                self.lines.say(&["L", &scope, path, &place(node).0.to_string(), &escape(&text)]);
            }
        }
    }

    /// The line people look at: of a call that of the name that is called.
    fn line(&self, node: Node, is_call: bool) -> String {
        let named = node
            .child_by_field_name("function")
            .filter(|_| is_call)
            .map(|function| function.child_by_field_name("attribute").unwrap_or(function));
        place(named.unwrap_or(node)).0.to_string()
    }

    /// A call nobody can say the target of before it runs.
    fn unsettled(&mut self, node: Node, is_call: bool, detail: &str, scope: &str, line: &str) {
        let path = self.source.path.clone();
        if is_call {
            let Some(function) = node.child_by_field_name("function") else { return };
            self.unsettled_value(function, scope, line);
            return;
        }
        if detail.ends_with("for-decorated-target") {
            self.unsettled_value(node, scope, line);
            return;
        }
        for name in operator(detail, node, self.source) {
            self.lines.say(&["U", scope, &path, line, &name]);
        }
    }

    fn unsettled_value(&mut self, function: Node, scope: &str, line: &str) {
        let path = self.source.path.clone();
        let mut root = function;
        while let Some(inner) =
            root.child_by_field_name("object").or_else(|| root.child_by_field_name("function"))
        {
            root = inner;
        }
        let root = self.source.text(root);
        let name = function.child_by_field_name("attribute").map(|attribute| self.source.text(attribute));
        let is_imported = self.source.imports.iter().any(|import| import.bound == root);
        if is_imported && !self.ours.contains(&root) {
            // A package that is not in the tree.
            self.lines.say(&["X", scope, &path, line, &name.unwrap_or(root)]);
        } else if let Some(name) = name {
            self.lines.say(&["U", scope, &path, line, &name]);
        } else if function.kind() == "identifier"
            && (is_imported || self.source.items.iter().any(|item| item.name.ends_with(&format!(".{root}"))))
        {
            self.lines.say(&["U", scope, &path, line, &root]);
        } else {
            self.lines.say(&["P", scope, &path, line, CALLABLE]);
        }
    }

    /// Every call that is written has an answer. One that Pyrefly has passed over is named.
    fn unanswered(&mut self) {
        let mut open = vec![self.source.tree.root_node()];
        while let Some(node) = open.pop() {
            open.extend(children(node));
            if node.kind() == "call" && !self.calls.contains(&(node.start_byte(), node.end_byte())) {
                let scope = self.source.around(node.start_byte());
                let line = self.line(node, true);
                self.unsettled(node, true, "", &scope, &line);
            }
        }
    }
}

/// The methods Python can call for an operator.
fn operator(detail: &str, node: Node, source: &Source) -> Vec<String> {
    let names = |all: &[&str]| all.iter().map(|name| (*name).to_string()).collect::<Vec<_>>();
    let last = detail.rsplit('>').next().unwrap_or(detail);
    match last {
        "binary" | "augmented-assign-dunder-call" | "augmented-assign-rhs" | "augmented-assign-statement" => {
            let sign = node.child_by_field_name("operator").map(|sign| source.text(sign)).unwrap_or_default();
            let name = match sign.trim_end_matches('=') {
                "+" => "add",
                "-" => "sub",
                "*" => "mul",
                "/" => "truediv",
                "//" => "floordiv",
                "%" => "mod",
                "**" => "pow",
                "@" => "matmul",
                "&" => "and",
                "|" => "or",
                "^" => "xor",
                "<<" => "lshift",
                ">>" => "rshift",
                _ => return vec![],
            };
            let mut all = names(&[&format!("__{name}__"), &format!("__r{name}__")]);
            if sign.ends_with('=') {
                all.push(format!("__i{name}__"));
            }
            all
        }
        "comparison" => {
            let signs: Vec<&str> = children(node).iter().map(Node::kind).collect();
            let mut all = vec![];
            for (sign, name) in [
                ("==", "__eq__"),
                ("!=", "__ne__"),
                ("<", "__lt__"),
                (">", "__gt__"),
                ("<=", "__le__"),
                (">=", "__ge__"),
                ("in", "__contains__"),
                ("not in", "__contains__"),
            ] {
                if signs.contains(&sign) {
                    all.extend(names(&[name]));
                }
            }
            all
        }
        "subscript-get-item" => names(&["__getitem__"]),
        "subscript-set-item" => names(&["__setitem__"]),
        "generator-iter" | "for-iter" | "iter-call" => names(&["__iter__", "__aiter__"]),
        "generator-next" | "for-next" | "next-call" => names(&["__next__", "__anext__"]),
        "with-enter" => names(&["__enter__", "__aenter__"]),
        "repr-call" => names(&["__repr__"]),
        "abs-call" => names(&["__abs__"]),
        "str-call-to-dunder-method" => names(&["__str__"]),
        _ if detail.is_empty() => names(&["__str__", "__repr__", "__format__"]),
        _ => vec![],
    }
}

fn source_again(source: &Source) -> Result<Source> {
    Source::read(&source.path, source.bytes.clone())
}

fn json(path: &Path) -> Result<Value> {
    let text = std::fs::read(path).with_context(|| path.display().to_string())?;
    serde_json::from_slice(&text).with_context(|| path.display().to_string())
}

/// `line:column-line:column`
fn range(text: &str) -> Option<(Place, Place)> {
    let one = |text: &str| {
        let (line, column) = text.split_once(':')?;
        Some((line.parse().ok()?, column.parse().ok()?))
    };
    let (from, to) = text.split_once('-')?;
    Some((one(from)?, one(to)?))
}
