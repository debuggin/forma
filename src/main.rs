//! The Forma server: speaks MCP over HTTP to every agent on this machine that has the token.

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::http::{Extensions, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::serve::IncomingStream;
use forma::askers::{Asker, Connection};
use forma::calls::{NOT_SET_UP, OPENING, SETUP, TREES, discover, update};
use forma::facts::{Base, LANGUAGES, Language, Places, Projects, Reader, Trees, start_reader};
use forma::tools::{INSTRUCTIONS, call, no_answer, paths, tools};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Map, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tracing::{Level, info};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::prelude::*;

/// Who has it may read every file that the server can.
const TOKEN_VAR: &str = "FORMA_TOKEN";
const LISTEN_VAR: &str = "FORMA_LISTEN";
const LISTEN: &str = "127.0.0.1:8771";

/// In bytes; Windows allows no longer one.
const LONGEST_PATH: usize = 128 << 10;

/// A folder with a file NAME.json for each project whose code is to be known; deploy/README.md tells its form. Without one
/// the server only searches. With it goes a folder for the facts.
const PROJECTS_VAR: &str = "FORMA_PROJECTS";
const STORES_VAR: &str = "FORMA_STORES";

/// The projects these settings name. One that cannot be opened holds up no other.
fn projects(discovery: &Value, places: &Places) -> Result<Projects> {
    let mut projects = Projects::default();
    let Some(folder) = std::env::var_os(PROJECTS_VAR).map(PathBuf::from).filter(|folder| folder.is_dir())
    else {
        return Ok(projects);
    };
    let stores = PathBuf::from(std::env::var_os(STORES_VAR).context(STORES_VAR)?);
    let files = std::fs::read_dir(&folder)?.map(|file| Ok(file?.path())).collect::<Result<Vec<_>>>()?;
    let mut files: Vec<_> =
        files.into_iter().filter(|file| file.extension() == Some("json".as_ref())).collect();
    files.sort();
    for file in files {
        match open(&file, &stores, places, discovery, &mut projects.disabled) {
            Ok(Some(trees)) => projects.put(trees),
            Ok(None) => {}
            Err(error) => {
                let broken = format!("the project in {} could not be opened: {error:#}", file.display());
                tracing::error!("{broken}");
                projects.broken.push(broken);
            }
        }
    }
    Ok(projects)
}

/// One project: the tree that was built, folders beside it with scripts that need no build, and the readers. Its facts
/// stand in a folder with the name of its file.
fn open(
    file: &Path,
    stores: &Path,
    places: &Places,
    discovery: &Value,
    disabled: &mut Vec<PathBuf>,
) -> Result<Option<Trees>> {
    let name = file.file_stem().context("it has no name")?;
    let key = name.to_string_lossy();
    let missing = &discovery["missing"][key.as_ref()];
    let environment = &discovery["environment"][key.as_ref()];
    let given: Map<String, Value> = serde_json::from_slice(&std::fs::read(file)?)?;
    let known = ["built", "folders", "readers", "disabled"];
    if let Some(odd) = given.keys().find(|name| !known.contains(&name.as_str())) {
        bail!("it has {odd}; there are {}", known.join(", "));
    }
    let root = PathBuf::from(given.get("built").and_then(Value::as_str).context("it has no built")?);
    if !root.try_exists()? {
        return Ok(None);
    }
    let folders = match given.get("folders") {
        None => Vec::new(),
        Some(all) => all
            .as_array()
            .and_then(|all| all.iter().map(|one| one.as_str().map(PathBuf::from)).collect())
            .context("folders is no list of texts")?,
    };
    if given.get("disabled") == Some(&Value::Bool(true)) {
        disabled.push(root);
        disabled.extend(folders);
        return Ok(None);
    }
    let mut readers =
        given.get("readers").and_then(Value::as_object).cloned().context("it has no readers")?;
    if let Some(extra) = discovery["extra"][key.as_ref()].as_object() {
        for (language, reader) in extra {
            readers.entry(language).or_insert_with(|| reader.clone());
        }
    }
    let (mut readers, names) = readers_of(&readers)?;
    // A missing database must not prevent the other readers from opening the tree.
    readers.retain(|r| !missing[r.language.key()].is_string());
    for reader in &mut readers {
        if let Some(changes) = environment[reader.language.key()].as_object() {
            for (key, value) in changes {
                reader.environment.push((key.clone(), value.as_str().context("expected text")?.to_owned()));
            }
        }
    }
    let names = names.filter(|_| !missing["names"].is_string());
    let folder = stores.join(name);
    std::fs::create_dir_all(&folder)?;
    let trees = Trees::new(Base { root, folder, readers, names, places: places.clone(), folders })?;
    for language in LANGUAGES.into_iter().chain([Language::Names]) {
        if let Some(why) = missing[language.key()].as_str() {
            trees.needs(language, format!("{} needs {why}", language.name()));
        }
    }
    Ok(Some(trees))
}

/// Ask the same program as run.sh add, without the token. Only the new project is opened.
fn add(root: &Path, asker: Asker, python: &Path, places: &Places) -> Result<()> {
    let projects = TREES.get().context("the projects are not open")?;
    let mut known = projects.languages(root).unwrap_or_default();
    // The database may have been made since the last session.
    for key in [Language::CSharp, Language::Cpp] {
        if !projects.notice(root, Some(key)).is_empty() {
            known.remove(&key);
        }
    }
    let mut command = Command::new(python);
    command.arg(std::env::current_exe()?.with_file_name("forma_tools.py")).arg(root);
    command.args(known.into_iter().map(Language::key));
    command.env_remove(TOKEN_VAR).stdin(Stdio::null()).stdout(Stdio::piped());
    let output = start_reader(&mut command, false)?.wait_with_output()?;
    if !output.status.success() {
        bail!("project setup ended with {}", output.status);
    }
    let discovery: Value = serde_json::from_slice(&output.stdout)?;
    if let Some(file) = discovery["file"].as_str() {
        let stores = PathBuf::from(std::env::var_os(STORES_VAR).context(STORES_VAR)?);
        if let Some(trees) = open(Path::new(file), &stores, places, &discovery, &mut Vec::new())? {
            projects.put(trees);
        }
    }
    update(vec![root.to_path_buf()], None, Some(asker));
    Ok(())
}

/// The readers of the languages, and the one for names with its file.
type Others = (Vec<Reader>, Option<(Reader, String)>);

/// The readers a project names: for each language its program, and with it, where it needs them, the folder of its
/// commands, further arguments and what its environment has to have. The one for names comes by itself, with its file.
fn readers_of(given: &Map<String, Value>) -> Result<Others> {
    let (mut readers, mut names) = (Vec::new(), None);
    for (key, one) in given {
        let mut all = LANGUAGES.into_iter().chain([Language::Names]);
        let language = all.find(|language| language.key() == key);
        let language = language.with_context(|| format!("there is no reader called {key}"))?;
        let one = one.as_object().with_context(|| format!("{key} is no object"))?;
        let known = ["program", "commands", "arguments", "environment", "file"];
        if let Some(odd) = one.keys().find(|name| !known.contains(&name.as_str())) {
            bail!("{key} has {odd}; there are {}", known.join(", "));
        }
        let text = |value: &Value| value.as_str().map(String::from);
        let program = one.get("program").and_then(text).with_context(|| format!("{key} has no program"))?;
        let database = one.get("commands").and_then(text).map(Into::into);
        if database.is_some() != language.has_database() {
            bail!("{key} {} commands", if language.has_database() { "has no" } else { "goes by no" });
        }
        let arguments = one.get("arguments").and_then(|all| all.as_array()).into_iter().flatten();
        let arguments =
            arguments.map(|word| text(word).context("an argument is no text")).collect::<Result<_>>()?;
        let environment = one.get("environment").and_then(|all| all.as_object()).into_iter().flatten();
        let environment = environment
            .map(|(name, value)| {
                Ok((name.clone(), text(value).with_context(|| format!("{name} is no text"))?))
            })
            .collect::<Result<_>>()?;
        let reader = Reader { language, program: program.into(), database, arguments, environment };
        match (one.get("file").and_then(text), language) {
            (Some(file), Language::Names) => names = Some((reader, file)),
            (None, Language::Names) => bail!("{key} has no file"),
            (Some(_), _) => bail!("{key} goes by no file"),
            (None, _) => readers.push(reader),
        }
    }
    Ok((readers, names))
}

#[derive(Clone)]
struct FormaServer;

/// Tells a search that its caller is gone.
struct Unwanted(Arc<AtomicBool>);

impl Drop for Unwanted {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl ServerHandler for FormaServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("forma", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools().into_iter().find(|tool| tool.name == name)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let gone = Arc::new(AtomicBool::new(false));
        let _unwanted = Unwanted(gone.clone());
        let line = context.extensions.get::<Parts>().and_then(|parts| Line::of(&parts.extensions));
        let search = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let asker = line.map_or(Asker::UNSEEN, |line| line.0.asker());
            let answer = asker.during(|| call(&request.name, &args, &gone));
            // So the next answer is of the files as they are now.
            update(paths(&args), Some(start), Some(asker));
            answer
        });
        let answer = tokio::select! {
            answer = search => answer.map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
            () = context.ct.cancelled() => return Err(ErrorData::internal_error("the caller is gone", None)),
        };
        let result = match answer {
            Ok(answer) => CallToolResult::success(vec![ContentBlock::text(answer)]),
            Err(e) => no_answer(&e)?,
        };
        Ok(result.into())
    }
}

/// The connection a request came over.
#[derive(Clone)]
struct Line(Arc<Connection>);

impl Line {
    fn of(extensions: &Extensions) -> Option<Self> {
        Some(extensions.get::<ConnectInfo<Self>>()?.0.clone())
    }
}

impl Connected<IncomingStream<'_, TcpListener>> for Line {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        let peer = *stream.remote_addr();
        // Without its own end nobody is found at the other one.
        let here = stream.io().local_addr().unwrap_or(peer);
        Self(Arc::new(Connection::new(peer, here)))
    }
}

struct Door {
    token: String,
    service: StreamableHttpService<FormaServer, NeverSessionManager>,
    ready: tokio::sync::watch::Receiver<bool>,
}

async fn answer(State(door): State<Arc<Door>>, request: Request) -> Response {
    let token = request.headers().get(AUTHORIZATION);
    let token = token.and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
    if !token.is_some_and(|token| token.ct_eq(door.token.as_bytes()).into()) {
        return (StatusCode::UNAUTHORIZED, [(WWW_AUTHENTICATE, "Bearer")]).into_response();
    }
    match request.uri().path() {
        "/mcp" => door.service.handle(request).await.map(Body::new),
        // An agent has begun to work in this folder.
        "/update" => {
            let line = Line::of(request.extensions());
            let Ok(folder) = to_bytes(request.into_body(), LONGEST_PATH).await else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let folder = PathBuf::from(String::from_utf8_lossy(&folder).trim());
            let mut notice = String::new();
            if folder.is_absolute() {
                // The hook soon gives up, and once it has ended nobody can say who has started it.
                let asker = move || line.map_or(Asker::UNSEEN, |line| line.0.asker());
                let asker = tokio::task::spawn_blocking(asker).await.unwrap_or(Asker::UNSEEN);
                // It already bounds its wait. Keep the folder until the projects are known.
                let _ = door.ready.clone().wait_for(|ready| *ready).await;
                if let Some(projects) = TREES.get() {
                    notice = projects.notice(&folder, None);
                }
                asker.during(|| discover(std::slice::from_ref(&folder), None));
                update(vec![folder], None, Some(asker));
            }
            (StatusCode::ACCEPTED, notice).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn begin(discovery: &Value, folders: std::sync::mpsc::Receiver<(PathBuf, Asker)>) -> Result<()> {
    let places = Places::new(std::thread::available_parallelism().map_or(4, usize::from));
    let projects = projects(discovery, &places)?;
    if SETUP.get().is_some() || !projects.open().is_empty() || !projects.broken.is_empty() {
        let named = projects.named();
        // Nobody else sets it.
        let _ = TREES.set(projects);
        // Other trees begin with what is known of these.
        update(named, None, None);
    }
    if let Some(python) = std::env::var_os("FORMA_PYTHON") {
        std::thread::spawn(move || {
            for (root, asker) in folders {
                let failed =
                    add(&root, asker, Path::new(&python), &places).err().map(|error| format!("{error:#}"));
                if let Some(why) = &failed {
                    tracing::error!("{} was not set up: {why}", root.display());
                }
                let mut not_set_up = NOT_SET_UP.lock().unwrap_or_else(|broken| broken.into_inner());
                match failed {
                    Some(why) => not_set_up.insert(root, why),
                    None => not_set_up.remove(&root),
                };
            }
        });
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    // The library behind the protocol tells of every request; here only what went wrong in it counts.
    let wanted = Targets::new().with_default(Level::INFO).with_target("rmcp", Level::WARN);
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(std::io::stderr))
        .with(wanted)
        .init();

    let token = std::env::var(TOKEN_VAR).context(TOKEN_VAR)?;
    if token.is_empty() {
        bail!("{TOKEN_VAR} is empty");
    }
    let (done, ready) = tokio::sync::watch::channel(false);
    // A search can arrive while the projects are still opening. Keep its folder too.
    let (setup, folders) = std::sync::mpsc::channel();
    if std::env::var_os("FORMA_PYTHON").is_some() {
        let _ = SETUP.set(setup);
    }
    let start = move || -> Result<()> {
        let discovery = if std::env::var_os("FORMA_DISCOVERY").is_some() {
            serde_json::from_reader(std::io::stdin()).context("checking the readers")?
        } else {
            Value::Null
        };
        begin(&discovery, folders)?;
        done.send_replace(true);
        Ok(())
    };
    if std::env::var("FORMA_DISCOVERY").as_deref() == Ok("session") {
        OPENING.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            if let Err(error) = start() {
                tracing::error!("could not open projects: {error:#}");
            }
            OPENING.store(false, Ordering::Relaxed);
        });
    } else {
        start()?;
    }
    let listen = std::env::var(LISTEN_VAR).unwrap_or_else(|_| LISTEN.to_string());
    let listen: SocketAddr = listen.parse().with_context(|| format!("{LISTEN_VAR} {listen}"))?;
    let mut config = StreamableHttpServerConfig::default();
    config.legacy_session_mode = false;
    config.json_response = true;
    let service = StreamableHttpService::new(|| Ok(FormaServer), Arc::default(), config);
    let listener = TcpListener::bind(listen).await.with_context(|| format!("address {listen}"))?;
    info!("Forma {} answers on http://{listen}/mcp", env!("CARGO_PKG_VERSION"));
    let app = Router::new().fallback(answer).with_state(Arc::new(Door { token, service, ready }));
    let app = app.into_make_service_with_connect_info::<Line>();
    axum::serve(listener, app).with_graceful_shutdown(told_to_stop()).await?;
    info!("Forma stopped");
    Ok(())
}

/// Returns when the server is told to stop. What is under way is then still answered.
async fn told_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut stop = signal(SignalKind::terminate()).expect("the signal can be waited for");
        tokio::select! {
            _ = stop.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let wait = "the signal can be waited for";
        let (mut ctrl_c, mut ctrl_break) =
            (windows::ctrl_c().expect(wait), windows::ctrl_break().expect(wait));
        let (mut close, mut shutdown) =
            (windows::ctrl_close().expect(wait), windows::ctrl_shutdown().expect(wait));
        tokio::select! {
            _ = ctrl_c.recv() => {}
            _ = ctrl_break.recv() => {}
            _ = close.recv() => {}
            _ = shutdown.recv() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_and_departed_projects_stay_quiet() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("shop");
        let file = home.path().join("shop.json");
        let places = Places::new(1);
        let mut projects = Projects::default();
        for disabled in [true, false] {
            if disabled {
                std::fs::create_dir_all(root.join(".git")).unwrap();
            } else {
                std::fs::rename(&root, home.path().join("elsewhere")).unwrap();
            }
            let given = serde_json::json!({"built": root, "disabled": disabled, "readers": {}});
            std::fs::write(&file, given.to_string()).unwrap();
            let trees = open(&file, home.path(), &places, &Value::Null, &mut projects.disabled).unwrap();
            assert!(trees.is_none());
            if disabled {
                assert!(projects.excluded(&root));
            }
            assert!(!home.path().join("shop/base.db").exists());
        }
    }

    #[test]
    fn one_notice_for_the_hits_that_need_it() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("café Δ");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("a.go"), "package a\nfunc fare() {}\nfunc fares() {}\n").unwrap();
        std::fs::write(root.join("note.txt"), "ticket\n").unwrap();
        let file = home.path().join("shop.json");
        let config = serde_json::json!({"built": root, "readers": {
            "go": {"program": "no-go"}, "csharp": {"program": "no-cs", "commands": "absent"}
        }});
        std::fs::write(&file, config.to_string()).unwrap();
        let missing = serde_json::json!({"go": "Go from https://go.dev/dl/", "csharp": "the .NET SDK"});
        let discovery = serde_json::json!({"missing": {"shop": missing}});
        let trees = open(&file, home.path(), &Places::new(1), &discovery, &mut Vec::new()).unwrap().unwrap();
        let projects = Projects::default();
        projects.put(trees);
        let session = projects.notice(&root, None);
        assert!(session.contains("go.dev") && session.contains(".NET"));
        assert!(projects.notice(home.path(), None).is_empty());
        let ask = |pattern: &str, mode: &str| {
            let args = serde_json::json!({"path": [root], "pattern": pattern, "output_mode": mode});
            call("grep", args.as_object().unwrap(), &AtomicBool::new(false)).unwrap()
        };
        let plain = ask("fare", "content");
        let text = ask("ticket", "content");
        OPENING.store(true, Ordering::Relaxed);
        let waiting = ask("fare", "content");
        assert_eq!(waiting.lines().nth(1), Some("indexing callers has not completed"), "{waiting}");
        assert_eq!(waiting.matches("its name stands nowhere else in code\n").count(), 2, "{waiting}");
        assert_eq!(ask("ticket", "content"), text);
        let check = || call("check_change", &Map::new(), &AtomicBool::new(false)).unwrap_err().to_string();
        assert_eq!(check(), "indexing has not completed");
        OPENING.store(false, Ordering::Relaxed);
        assert_eq!(ask("fare", "content"), plain);
        assert!(check().starts_with("There is no tool 'check_change'"), "{}", check());
        assert!(TREES.set(projects).is_ok());
        for mode in ["content", "count"] {
            let answer = ask("fare", mode);
            assert!(answer.contains("2 hits") && answer.contains("a.go"), "{answer}");
            assert_eq!(answer.matches("go.dev").count(), 1, "{answer}");
            assert!(!answer.contains(".NET") && !answer.contains("no reader"), "{answer}");
        }
        let text = ask("ticket", "content");
        assert!(text.ends_with("note.txt\n1:ticket\n") && !text.contains("needs"), "{text}");
    }

    #[test]
    fn a_project_names_its_readers() {
        let readers_of = |text: &str| readers_of(&serde_json::from_str(text).unwrap());
        let text = r#"{"cpp": {"program": "/r/cpp", "commands": "/b"}, "go": {"program": "/r/go", "environment": {"PATH": "/go/bin"}},
            "csharp": {"program": "/r/cs", "commands": "/c", "arguments": ["--others", "lib"]},
            "names": {"program": "/r/names", "file": "tools/names.json"}}"#;
        let (readers, names) = readers_of(text).unwrap();
        assert_eq!((readers[0].language, readers[0].database.is_some()), (Language::Cpp, true));
        assert_eq!((readers[1].language, readers[1].environment.len()), (Language::Go, 1));
        assert_eq!((readers[2].language, readers[2].arguments.len()), (Language::CSharp, 2));
        assert_eq!(names.unwrap().1, "tools/names.json");
        let wrong = [
            (r#"{"names": {"program": "x"}}"#, "names has no file"),
            (r#"{"go": {"program": "x", "file": "y"}}"#, "go goes by no file"),
            (r#"{"perl": {}}"#, "there is no reader called perl"),
            (r#"{"go": {}}"#, "go has no program"),
            (r#"{"go": {"program": "x", "command": "y"}}"#, "go has command; there are"),
            (r#"{"csharp": {"program": "x"}}"#, "csharp has no commands"),
            (r#"{"cpp": {"program": "x"}}"#, "cpp has no commands"),
            (r#"{"lua": {"program": "x", "commands": "y"}}"#, "lua goes by no commands"),
        ];
        for (text, says) in wrong {
            let error = format!("{:#}", readers_of(text).unwrap_err());
            assert!(error.contains(says), "{error}");
        }
    }
}
