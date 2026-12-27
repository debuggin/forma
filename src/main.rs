//! The Forma server: speaks MCP over HTTP to every agent on this machine that has the token.

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::response::{IntoResponse, Response};
use forma::calls::TREES;
use forma::facts::{Base, LANGUAGES, Language, Reader, Trees};
use forma::tools::{INSTRUCTIONS, call, tools};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tracing::{Level, info};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::prelude::*;

/// Who has it may read every file that the server can.
const TOKEN_VAR: &str = "FORMA_TOKEN";
const LISTEN_VAR: &str = "FORMA_LISTEN";
const LISTEN: &str = "127.0.0.1:8771";

/// The tree that was built; facts are kept of it and of all other working trees of its repository. Without it there are
/// none. With it goes a folder for the facts.
const BUILT_VAR: &str = "FORMA_BUILT";
const STORES_VAR: &str = "FORMA_STORES";
/// The C++ reader and the folder of the build's compile_commands.json.
const CPP_VAR: &str = "FORMA_CPP";
const COMMANDS_VAR: &str = "FORMA_COMMANDS";
/// A file that names the readers of the other languages; readers/README.md tells its form.
const READERS_VAR: &str = "FORMA_READERS";
/// Folders beside the tree that was built, with scripts that need no build, parted as those of PATH are.
const FOLDERS_VAR: &str = "FORMA_FOLDERS";

/// An agent waits this long at most for what has changed; its own program gives up after a minute.
const PATIENCE: Duration = Duration::from_secs(20);

/// The facts these settings ask for.
fn trees() -> Result<Option<Trees>> {
    let Some(root) = std::env::var_os(BUILT_VAR) else { return Ok(None) };
    let path = |name: &'static str| std::env::var_os(name).map(Into::into).context(name);
    let folder = path(STORES_VAR)?;
    let (mut readers, mut names) = (Vec::new(), None);
    // One of the two without the other is a mistake; without both C++ is not read.
    if std::env::var_os(CPP_VAR).is_some() || std::env::var_os(COMMANDS_VAR).is_some() {
        readers.push(Reader {
            language: Language::Cpp,
            program: path(CPP_VAR)?,
            database: Some(path(COMMANDS_VAR)?),
            arguments: Vec::new(),
            environment: Vec::new(),
        });
    }
    if let Some(file) = std::env::var_os(READERS_VAR) {
        let text = std::fs::read(&file).with_context(|| format!("{READERS_VAR} {}", file.display()))?;
        let (others, one) = others(&text).with_context(|| format!("{READERS_VAR} {}", file.display()))?;
        readers.extend(others);
        names = one;
    }
    // A reader takes a processor and up to 1.5 GB, and builds run beside it.
    let at_once = std::thread::available_parallelism().map_or(4, usize::from).div_ceil(2);
    let folders = std::env::var_os(FOLDERS_VAR).unwrap_or_default();
    let folders = std::env::split_paths(&folders).filter(|folder| !folder.as_os_str().is_empty()).collect();
    let root = root.into();
    Trees::new(Base { root, folder, readers, names, at_once, folders, patience: PATIENCE }).map(Some)
}

/// The readers of the languages, and the one for names with its file.
type Others = (Vec<Reader>, Option<(Reader, String)>);

/// The readers a settings file names: for each language its program, and with it, where it needs them, the folder of its
/// commands, further arguments and what its environment has to have. The one for names comes by itself, with its file.
fn others(text: &[u8]) -> Result<Others> {
    let given: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(text)?;
    let (mut readers, mut names) = (Vec::new(), None);
    for (key, one) in &given {
        let mut all = LANGUAGES.into_iter().chain([Language::Names]);
        let language = all.find(|language| language.key() == key && *language != Language::Cpp);
        let language = language.with_context(|| format!("there is no reader called {key}"))?;
        let one = one.as_object().with_context(|| format!("{key} is no object"))?;
        let known = ["program", "commands", "arguments", "environment", "file"];
        if let Some(odd) = one.keys().find(|name| !known.contains(&name.as_str())) {
            bail!("{key} has {odd}; there are {}", known.join(", "));
        }
        let text = |value: &serde_json::Value| value.as_str().map(String::from);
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
        let search = tokio::task::spawn_blocking(move || call(&request.name, &args, &gone));
        let answer = tokio::select! {
            answer = search => answer.map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
            () = context.ct.cancelled() => return Err(ErrorData::internal_error("the caller is gone", None)),
        };
        let result = match answer {
            Ok(answer) => CallToolResult::success(vec![ContentBlock::text(answer)]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))]),
        };
        Ok(result.into())
    }
}

struct Door {
    token: String,
    service: StreamableHttpService<FormaServer, NeverSessionManager>,
}

async fn answer(State(door): State<Arc<Door>>, request: Request) -> Response {
    let token = request.headers().get(AUTHORIZATION);
    let token = token.and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
    if !token.is_some_and(|token| token.ct_eq(door.token.as_bytes()).into()) {
        return (StatusCode::UNAUTHORIZED, [(WWW_AUTHENTICATE, "Bearer")]).into_response();
    }
    match request.uri().path() {
        "/mcp" => door.service.handle(request).await.map(Body::new),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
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
    if let Some(trees) = trees()? {
        // Nobody else sets it.
        let _ = TREES.set(trees);
    }
    let listen = std::env::var(LISTEN_VAR).unwrap_or_else(|_| LISTEN.to_string());
    let listen: SocketAddr = listen.parse().with_context(|| format!("{LISTEN_VAR} {listen}"))?;
    let mut config = StreamableHttpServerConfig::default();
    config.legacy_session_mode = false;
    config.json_response = true;
    let service = StreamableHttpService::new(|| Ok(FormaServer), Arc::default(), config);
    let listener = TcpListener::bind(listen).await.with_context(|| format!("address {listen}"))?;
    info!("Forma {} answers on http://{listen}/mcp", env!("CARGO_PKG_VERSION"));
    let app = Router::new().fallback(answer).with_state(Arc::new(Door { token, service }));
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
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await.expect("the signal can be waited for");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_file_names_readers() {
        let text = br#"{"go": {"program": "/r/go", "environment": {"PATH": "/go/bin"}},
            "csharp": {"program": "/r/cs", "commands": "/c", "arguments": ["--others", "lib"]},
            "names": {"program": "/r/names", "file": "tools/names.json"}}"#;
        let (readers, names) = others(text).unwrap();
        assert_eq!((readers[0].language, readers[0].environment.len()), (Language::Go, 1));
        assert_eq!((readers[1].language, readers[1].arguments.len()), (Language::CSharp, 2));
        assert_eq!(names.unwrap().1, "tools/names.json");
        let wrong = [
            (r#"{"names": {"program": "x"}}"#, "names has no file"),
            (r#"{"go": {"program": "x", "file": "y"}}"#, "go goes by no file"),
            (r#"{"perl": {}}"#, "there is no reader called perl"),
            (r#"{"go": {}}"#, "go has no program"),
            (r#"{"go": {"program": "x", "command": "y"}}"#, "go has command; there are"),
            (r#"{"csharp": {"program": "x"}}"#, "csharp has no commands"),
            (r#"{"lua": {"program": "x", "commands": "y"}}"#, "lua goes by no commands"),
        ];
        for (text, says) in wrong {
            let error = format!("{:#}", others(text.as_bytes()).unwrap_err());
            assert!(error.contains(says), "{error}");
        }
    }
}
