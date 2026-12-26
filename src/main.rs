//! The Forma server: speaks MCP over HTTP to every agent on this machine that has the token.

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::response::{IntoResponse, Response};
use forma::calls::TREES;
use forma::facts::{Base, Trees};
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
/// none. With it go a folder for the facts, the C++ reader, and the folder of the build's compile_commands.json.
const BUILT_VAR: &str = "FORMA_BUILT";
const STORES_VAR: &str = "FORMA_STORES";
const CPP_VAR: &str = "FORMA_CPP";
const COMMANDS_VAR: &str = "FORMA_COMMANDS";

/// The facts these settings ask for.
fn trees() -> Result<Option<Trees>> {
    let Some(root) = std::env::var_os(BUILT_VAR) else { return Ok(None) };
    let path = |name: &'static str| std::env::var_os(name).map(Into::into).context(name);
    let (folder, program, database) = (path(STORES_VAR)?, path(CPP_VAR)?, path(COMMANDS_VAR)?);
    // A reader takes a processor and up to 1.5 GB, and builds run beside it.
    let at_once = std::thread::available_parallelism().map_or(4, usize::from).div_ceil(2);
    Trees::new(Base { root: root.into(), folder, program, database, at_once }).map(Some)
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
