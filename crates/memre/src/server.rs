//! HTTP API (dropshot) plus the embedded web UI.

use dropshot::{
    ApiDescription, Body, ConfigDropshot, ConfigLogging, ConfigLoggingLevel, HttpError, HttpResponseOk, Path,
    Query, RequestContext, ServerBuilder, endpoint,
};
use http::{Response, StatusCode, header};
use memre_core::vault::{GraphView, NoteDetail};
use memre_core::{NoteSummary, TagCount, Vault};
use rust_embed::RustEmbed;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Assets;

pub struct App {
    pub vault: Arc<RwLock<Vault>>,
    pub changes: broadcast::Sender<String>,
}

pub fn api() -> ApiDescription<App> {
    let mut api = ApiDescription::new();
    api.register(list_notes).unwrap();
    api.register(get_note).unwrap();
    api.register(list_tags).unwrap();
    api.register(get_graph).unwrap();
    api.register(events).unwrap();
    api.register(index).unwrap();
    api.register(asset).unwrap();
    api
}

pub async fn serve(app: App, port: u16) -> anyhow::Result<()> {
    let log = ConfigLogging::StderrTerminal { level: ConfigLoggingLevel::Warn }
        .to_logger("memre")
        .map_err(|e| anyhow::anyhow!("logger: {e}"))?;
    let config = ConfigDropshot {
        bind_address: SocketAddr::from(([127, 0, 0, 1], port)),
        ..Default::default()
    };
    let server = ServerBuilder::new(api(), app, log)
        .config(config)
        .start()
        .map_err(|e| anyhow::anyhow!("starting server: {e}"))?;
    println!("memre: serving on http://{}", server.local_addr());
    if Assets::get("index.html").is_none() {
        println!("memre: web UI not built; run `npm run build` in web/ (or `npm run dev` for development)");
    }
    server.await.map_err(|e| anyhow::anyhow!(e))
}

fn internal(e: impl std::fmt::Display) -> HttpError {
    HttpError::for_internal_error(e.to_string())
}

fn split_tags(tags: Option<&str>) -> Vec<String> {
    tags.unwrap_or("").split(',').map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect()
}

#[derive(Deserialize, JsonSchema)]
struct ListParams {
    /// Full-text query. Empty or absent lists notes newest first.
    q: Option<String>,
    /// Comma-separated tags; a note must have all of them.
    tags: Option<String>,
    limit: Option<usize>,
}

#[derive(Serialize, JsonSchema)]
struct ListedNote {
    #[serde(flatten)]
    note: NoteSummary,
    /// Present for search results: HTML with matches in `<b>`.
    snippet: Option<String>,
    score: Option<f32>,
}

#[endpoint { method = GET, path = "/api/notes" }]
async fn list_notes(
    rqctx: RequestContext<App>,
    params: Query<ListParams>,
) -> Result<HttpResponseOk<Vec<ListedNote>>, HttpError> {
    let p = params.into_inner();
    let tags = split_tags(p.tags.as_deref());
    let limit = p.limit.unwrap_or(200).min(1000);
    let vault = rqctx.context().vault.read().unwrap();
    let out = match p.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => vault
            .search(q, &tags, limit)
            .map_err(internal)?
            .into_iter()
            .map(|h| ListedNote { note: h.note, snippet: Some(h.snippet), score: Some(h.score) })
            .collect(),
        None => vault
            .list(&tags)
            .into_iter()
            .take(limit)
            .map(|note| ListedNote { note, snippet: None, score: None })
            .collect(),
    };
    Ok(HttpResponseOk(out))
}

#[derive(Deserialize, JsonSchema)]
struct NoteKey {
    /// Note id, slug or alias.
    key: String,
}

#[endpoint { method = GET, path = "/api/notes/{key}" }]
async fn get_note(rqctx: RequestContext<App>, path: Path<NoteKey>) -> Result<HttpResponseOk<NoteDetail>, HttpError> {
    let key = path.into_inner().key;
    let vault = rqctx.context().vault.read().unwrap();
    vault
        .resolve(&key)
        .and_then(|n| vault.detail(&n.id))
        .map(HttpResponseOk)
        .ok_or_else(|| HttpError::for_not_found(None, format!("no note {key:?}")))
}

#[endpoint { method = GET, path = "/api/tags" }]
async fn list_tags(rqctx: RequestContext<App>) -> Result<HttpResponseOk<Vec<TagCount>>, HttpError> {
    Ok(HttpResponseOk(rqctx.context().vault.read().unwrap().tags()))
}

#[derive(Deserialize, JsonSchema)]
struct GraphParams {
    /// Comma-separated tags; only notes with all of them are included.
    tags: Option<String>,
}

#[endpoint { method = GET, path = "/api/graph" }]
async fn get_graph(rqctx: RequestContext<App>, params: Query<GraphParams>) -> Result<HttpResponseOk<GraphView>, HttpError> {
    let tags = split_tags(params.into_inner().tags.as_deref());
    Ok(HttpResponseOk(rqctx.context().vault.read().unwrap().graph_view(&tags)))
}

/// Server-sent events: one `change` event whenever notes change on disk.
#[endpoint { method = GET, path = "/api/events", unpublished = true }]
async fn events(rqctx: RequestContext<App>) -> Result<Response<Body>, HttpError> {
    use http_body_util::StreamBody;
    use hyper::body::{Bytes, Frame};

    let mut changes = rqctx.context().changes.subscribe();
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, std::convert::Infallible>>(16);
    tokio::spawn(async move {
        let frame = |s: String| Ok(Frame::data(Bytes::from(s)));
        if tx.send(frame(": connected\n\n".into())).await.is_err() {
            return;
        }
        let mut keepalive = tokio::time::interval(Duration::from_secs(25));
        keepalive.tick().await; // the first tick is immediate
        loop {
            let msg = tokio::select! {
                change = changes.recv() => match change {
                    Ok(data) => format!("event: change\ndata: {data}\n\n"),
                    // Missed some; the client refetches everything anyway.
                    Err(broadcast::error::RecvError::Lagged(_)) => "event: change\ndata: {}\n\n".into(),
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                _ = keepalive.tick() => ": keepalive\n\n".into(),
            };
            // Fails once the client has gone away.
            if tx.send(frame(msg)).await.is_err() {
                return;
            }
        }
    });
    let body = Body::wrap(StreamBody::new(tokio_stream::wrappers::ReceiverStream::new(rx)));
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(body)?)
}

fn embedded(path: &str) -> Result<Response<Body>, HttpError> {
    let Some(file) = Assets::get(path) else {
        return Err(HttpError::for_not_found(None, format!("no asset {path}")));
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // Vite fingerprints everything under assets/, so it can be cached forever.
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CACHE_CONTROL, cache)
        .body(Body::from(file.data.into_owned()))?)
}

#[endpoint { method = GET, path = "/", unpublished = true }]
async fn index(_rqctx: RequestContext<App>) -> Result<Response<Body>, HttpError> {
    embedded("index.html").or_else(|_| {
        Ok(Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from("memre: the web UI isn't built. Run `npm install && npm run build` in web/.\n"))?)
    })
}

#[derive(Deserialize, JsonSchema)]
struct AssetPath {
    path: Vec<String>,
}

#[endpoint { method = GET, path = "/assets/{path:.*}", unpublished = true }]
async fn asset(_rqctx: RequestContext<App>, path: Path<AssetPath>) -> Result<Response<Body>, HttpError> {
    let parts = path.into_inner().path;
    if parts.iter().any(|p| p == ".." || p == ".") {
        return Err(HttpError::for_bad_request(None, "bad path".into()));
    }
    embedded(&format!("assets/{}", parts.join("/")))
}

/// The OpenAPI document, for generating a typed client later.
pub fn openapi_json() -> anyhow::Result<String> {
    let mut out = Vec::new();
    api().openapi("memre", semver::Version::new(0, 1, 0)).write(&mut out)?;
    Ok(String::from_utf8(out)?)
}
