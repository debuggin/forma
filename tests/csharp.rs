//! Holds what the C# reader tells against the calls in the assembly the compiler has made of the same source: each of them
//! must be told, and nothing may be told that is not among them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

type Lines = Vec<Vec<String>>;

fn run(command: &mut Command) -> String {
    let run = command.output().unwrap_or_else(|error| panic!("{command:?}: {error}"));
    let (told, wrong) = (String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "{command:?}\n{told}{wrong}");
    told.into_owned()
}

fn lines(text: &str) -> Lines {
    text.lines().map(|line| line.split('\t').map(String::from).collect()).collect()
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The program FORMA_CSHARP names.
fn reader() -> Command {
    Command::new(std::env::var("FORMA_CSHARP").expect("FORMA_CSHARP names the C# reader"))
}

struct Cases {
    _folder: tempfile::TempDir,
    root: PathBuf,
    commands: PathBuf,
}

/// The made-up projects, built, with their command lines kept.
fn built() -> Cases {
    let folder = tempfile::tempdir().unwrap();
    // Exercise two spellings even when Windows hasn't given us a short name for the temp folder.
    let root = folder.path().join(".").join("tree");
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("readers/csharp/cases"), &root);
    std::fs::write(root.join(".gitignore"), "bin/\nobj/\n").unwrap();
    run(Command::new("git").arg("-C").arg(&root).args(["init", "-q"]));
    // The reader records full paths. Use the server's spelling when moving them to another tree.
    let root = forma::facts::working_tree(&root).unwrap();
    let commands = root.parent().unwrap().join("commands");
    let version = run(Command::new("dotnet").arg("--version").current_dir(&root));
    let framework = format!("-p:CasesFramework=net{}.0", version.split('.').next().unwrap());
    let build = ["build", "app/app.csproj", "-nologo", "--disable-build-servers", &framework];
    run(Command::new("dotnet").args(build).current_dir(&root));
    run(reader().arg("commands").args([&root, &commands]).arg(&framework));
    Cases { _folder: folder, root, commands }
}

fn read(cases: &Cases, root: &Path) -> Lines {
    let (told, said) = ask(cases, root);
    assert!(told.iter().filter(|line| line[0] == "Z").count() == 2, "{said}");
    told
}

/// What it hands over, and what it says of the projects it could not read.
fn ask(cases: &Cases, root: &Path) -> (Lines, String) {
    let (list, out) = (cases.commands.join("units"), cases.commands.join("told"));
    std::fs::write(&list, "app/app.csproj\nlib/lib.csproj\n").unwrap();
    let mut asked = reader();
    asked.arg("--root").arg(root).arg("--built").arg(&cases.root).arg("--commands").arg(&cases.commands);
    let said = asked.arg("--units").arg(list).arg("--out").arg(&out).output().unwrap();
    (lines(&std::fs::read_to_string(out).unwrap_or_default()), String::from_utf8_lossy(&said.stderr).into())
}

#[test]
#[ignore = "needs the .NET SDK and the C# reader, named by FORMA_CSHARP"]
fn every_call_is_one_the_compiler_makes() {
    let cases = built();
    let told = read(&cases, &cases.root);
    let of = |sort: &'static str| told.iter().filter(move |line| line[0] == sort);
    let ends: Vec<_> = of("Z").map(|line| line[1..].join(" ")).collect();
    assert_eq!(ends, ["app/app.csproj whole", "lib/lib.csproj whole"]);

    let mut names: HashMap<&str, &str> = HashMap::new();
    let declared: BTreeSet<&str> =
        told.iter().filter(|l| ["F", "N"].contains(&&*l[0])).map(|l| &*l[1]).collect();
    for line in told.iter().filter(|line| ["E", "R", "O"].contains(&&*line[0])) {
        let to = if line[0] == "O" { &line[1] } else { &line[2] };
        assert!(declared.contains(to.as_str()), "named, but nowhere declared: {line:?}");
    }
    let mut within: HashMap<&str, &str> = HashMap::new();
    let mut stands_for: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    let implied: BTreeSet<&str> =
        of("F").filter(|line| line[5].contains('i')).map(|line| &*line[1]).collect();
    let mut constructors: BTreeSet<&str> = BTreeSet::new();
    for line in of("F") {
        names.insert(&line[1], &line[6]);
        if line[1].contains(".#ctor") || line[1].contains(".#cctor") {
            constructors.insert(&line[6]);
        }
    }
    for line in of("E").filter(|line| line[3] == "lambda") {
        within.insert(&line[2], &line[1]);
    }
    for line in of("O") {
        stands_for.entry(names[line[1].as_str()]).or_default().insert(names[line[2].as_str()]);
    }

    // What the compiler has made. A field's value is set in each constructor.
    let mut generated: BTreeMap<(String, String), bool> = BTreeMap::new();
    let mut bodies: BTreeSet<String> = BTreeSet::new();
    let known: BTreeSet<&str> = names.values().copied().collect();
    for assembly in ["app", "lib"] {
        let made = run(Command::new("git").arg("-C").arg(&cases.root).args([
            "ls-files",
            "-oi",
            "--exclude-standard",
            "*.dll",
        ]));
        let made = made.lines().find(|path| {
            path.starts_with(&format!("{assembly}/bin/")) && path.ends_with(&format!("/{assembly}.dll"))
        });
        for line in lines(&run(reader().arg("calls").arg(cases.root.join(made.unwrap())))) {
            if line[0] == "B" {
                bodies.insert(line[1].clone());
            } else if known.contains(line[1].as_str()) {
                generated.insert((line[1].clone(), line[2].clone()), false);
            }
        }
    }

    let same = |told: &str, made: &str| {
        let (mut open, mut seen) = (vec![told], BTreeSet::new());
        while let Some(name) = open.pop() {
            if name == made {
                return true;
            }
            if seen.insert(name) {
                open.extend(stands_for.get(name).into_iter().flatten());
            }
        }
        false
    };
    let mut only_told = BTreeSet::new();
    let mut pairs = 0;
    for line in of("E").filter(|line| !["lambda", "names"].contains(&line[3].as_str())) {
        let mut from = line[1].as_str();
        while let Some(around) = within.get(from) {
            from = around;
        }
        let to = names[line[2].as_str()];
        // An attribute is data, and a struct without a constructor of its own is memory that is cleared.
        if to.ends_with("Attribute") || (implied.contains(line[2].as_str()) && !bodies.contains(to)) {
            continue;
        }
        let from: Vec<&str> = match names.get(from) {
            Some(name) => vec![name],
            None => constructors.iter().copied().collect(),
        };
        // The compiler ends a using through the interface.
        let ends = |made: &str| line[3] == "ends" && made == "System.IDisposable.Dispose";
        let mut found = false;
        for ((caller, called), seen) in &mut generated {
            if from.contains(&caller.as_str()) && (same(to, called) || ends(called)) {
                (*seen, found) = (true, true);
            }
        }
        pairs += usize::from(found);
        if !found && from.iter().any(|name| bodies.contains(*name)) {
            only_told.insert(format!("{from:?} -> {to} ({}, line {})", line[3], line[5]));
        }
    }
    let only_made: Vec<_> = generated
        .iter()
        .filter(|((_, to), seen)| !**seen && known.contains(to.as_str()))
        .map(|(pair, _)| pair)
        .collect();
    assert!(
        only_told.is_empty() && only_made.is_empty(),
        "only told: {only_told:#?}\nonly made: {only_made:#?}"
    );
    assert!(pairs > 60, "{pairs}");

    let has =
        |fields: &[&str]| told.iter().any(|line| line.iter().zip(fields).all(|(a, b)| a == b || *b == "*"));
    assert!(has(&["S", "app/Left.cs", "1", "2"]) && has(&["H", "app/Left.cs"]), "a file no project compiles");
    assert!(has(&["H", "common.props"]) && has(&["H", "lib/Shape.cs"]) && has(&["H", "app/app.csproj"]));
    assert!(has(&["G", "c", "far_away", "uses"]) && has(&["U", "*", "app/Calls.cs", "*", "Whatever"]));
    assert!(has(&["E", "*", "*", "names", "app/Calls.cs"]) && has(&["P", "*", "app/Calls.cs", "*", "*"]));
}

#[test]
#[ignore = "needs the .NET SDK and the C# reader, named by FORMA_CSHARP"]
fn another_tree_is_read_with_the_files_it_has() {
    let cases = built();
    let mut told = read(&cases, &cases.root);
    let other = cases.commands.join("other");
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("readers/csharp/cases"), &other);
    let kept = std::fs::read_to_string(cases.commands.join("compile_commands.json")).unwrap();
    let mut commands: Vec<serde_json::Value> = serde_json::from_str(&kept).unwrap();
    for command in &mut commands {
        let project = Path::new(command["file"].as_str().unwrap()).strip_prefix(&cases.root).unwrap();
        command["file"] = other.join(project).to_string_lossy().replace('\\', "/").into();
        for word in command["arguments"].as_array_mut().unwrap() {
            *word = word
                .as_str()
                .unwrap()
                .replace(&*cases.root.to_string_lossy(), &other.to_string_lossy())
                .into();
        }
    }
    std::fs::write(cases.commands.join("compile_commands.json"), serde_json::to_string(&commands).unwrap())
        .unwrap();
    let mut again = read(&cases, &other);
    let ours = |line: &Vec<String>| !line.iter().any(|field| field.contains("/obj/"));
    told.retain(ours);
    again.retain(ours);
    assert_eq!(told, again, "the same files in another place");

    std::fs::write(other.join("app/New.cs"), "class New { int Far() => Cases.Calls.One(); }\n").unwrap();
    std::fs::remove_file(other.join("app/Parts.Second.cs")).unwrap();
    let changed = read(&cases, &other);
    let named = |lines: &Lines, sort: &str, name: &str| {
        lines.iter().any(|line| line[0] == sort && line.iter().any(|f| f == name))
    };
    assert!(named(&changed, "F", "New.Far") && !named(&changed, "H", "app/Parts.Second.cs"), "{changed:?}");
    let whole = changed.iter().filter(|line| line[0] == "Z" && line[2] == "whole").count();
    assert_eq!(whole, 2, "what the build has made is still found: {changed:?}");

    // A project further in that has no command line, since it was never restored, is no unit. The one around it leaves its
    // files out, and tells that nobody compiles them.
    let app = std::fs::read_to_string(other.join("app/app.csproj")).unwrap();
    let leaves_out = "<ItemGroup><Compile Remove=\"inner/**\" /></ItemGroup></Project>";
    std::fs::write(other.join("app/app.csproj"), app.replace("</Project>", leaves_out)).unwrap();
    std::fs::create_dir(other.join("app/inner")).unwrap();
    std::fs::write(other.join("app/inner/inner.csproj"), "<Project Sdk=\"Microsoft.NET.Sdk\" />\n").unwrap();
    std::fs::write(other.join("app/inner/Far.cs"), "class Far { }\n").unwrap();
    let with_inner = read(&cases, &other);
    let of_inner: Vec<_> = with_inner.iter().filter(|line| line[1].starts_with("app/inner/")).collect();
    assert_eq!(of_inner.len(), 2, "{of_inner:?}");
    assert!(named(&with_inner, "H", "app/inner/Far.cs") && named(&with_inner, "S", "app/inner/Far.cs"));
    std::fs::remove_dir_all(other.join("app/inner")).unwrap();
    std::fs::write(other.join("app/app.csproj"), &app).unwrap();

    // Who writes a file is not kept from it, and does not keep the reader from it.
    let writes = std::fs::File::options().append(true).open(other.join("app/New.cs")).unwrap();
    assert_eq!(read(&cases, &other), changed, "while a source is open to be written");
    drop(writes);

    // One project that MSBuild cannot read does not keep the others from being read.
    std::fs::write(other.join("app/app.csproj"), "<Project").unwrap();
    let (rest, said) = ask(&cases, &other);
    assert!(named(&rest, "Z", "lib/lib.csproj") && !named(&rest, "Z", "app/app.csproj"), "{said}");
    assert!(said.lines().any(|line| line.starts_with("app/app.csproj: ")), "{said}");
    std::fs::write(other.join("app/app.csproj"), app).unwrap();

    // A library that is not there leaves the project that names it with errors, and is looked for.
    let mut lacks = commands.clone();
    for command in &mut lacks {
        if command["file"].as_str().unwrap().ends_with("lib.csproj") {
            let gone = format!("/reference:{}", other.join("made/Gone.dll").display());
            command["arguments"].as_array_mut().unwrap().push(gone.into());
        }
    }
    let kept = cases.commands.join("compile_commands.json");
    std::fs::write(&kept, serde_json::to_string(&lacks).unwrap()).unwrap();
    let (told, said) = ask(&cases, &other);
    let has = |fields: &[&str]| told.iter().any(|line| line.iter().zip(fields).all(|(a, b)| a == b));
    assert!(has(&["Z", "app/app.csproj", "whole"]) && has(&["Z", "lib/lib.csproj", "errors"]), "{said}");
    assert!(has(&["H", "made/Gone.dll", ""]) && named(&told, "F", "Shapes.Shape.Area"), "{said}");
    std::fs::write(&kept, serde_json::to_string(&commands).unwrap()).unwrap();

    // A project that is told apart by more than its files is asked for anew.
    let project = other.join("lib/lib.csproj");
    let text = std::fs::read_to_string(&project).unwrap();
    std::fs::write(
        &project,
        text.replace("</Project>", "<ItemGroup><Compile Remove=\"Shape.cs\" /></ItemGroup></Project>"),
    )
    .unwrap();
    let less = read(&cases, &other);
    assert!(named(&less, "S", "lib/Shape.cs") && !named(&less, "F", "Shapes.Shape.Area"));
}
