//! `dashboard/server-vault-routes.ts`: `/api/vaults/*`. The WebSocket updates (owner list
//! W10-12) are in [`ws_updates`].

use std::rc::Rc;

use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::vault::vault_interface::{IVault, VaultFileLang, VaultQuery};
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::logger::{MetaValue, error_value};
use sb_log::{Meta, get_logger_safe};
use sb_retrieval::vault::fts_query::VaultQueryError;
use sb_retrieval::vault::path_policy::resolve_existing_vault_root;
use sb_retrieval::vault::symbol_summarizer::{SymbolInfo, summarize_symbol};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::start;
use sb_tools::agents::tools::file_read::get_vault_file_read_stats;
use sb_tools::agents::tools::vault_search_tool::string_array;
use sha1::{Digest, Sha1};

use super::route_segment::safe_decode_segment;
use super::server_types::{RouteContext, object, search_params, send_json, send_json_error};
use super::workspace_routes::PathApi;
use crate::channels::web::transport::http::{Exchange, Response};

mod body;
mod json_views;
pub mod ws_updates;

pub use ws_updates::{WsBroadcaster, wire_vault_updates_to_ws};

/// Given by the composition root, so that `POST /api/vaults` can make a vault without
/// holding what one is made of.
pub trait VaultFactory {
    fn create(
        &self,
        id: String,
        root_path: String,
        kind: &'static str,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>>;

    /// The debounce given to `startWatch`.
    fn watch_debounce_ms(&self) -> Option<f64> {
        None
    }
}

const MAX_ROOT_PATH_LEN: usize = 1024;
const MAX_QUERY_TEXT_CHARS: i64 = 4096;
const MAX_TOP_K: f64 = 100.0;
const DEFAULT_TOP_K: f64 = 20.0;
const DEFAULT_WATCH_DEBOUNCE_MS: f64 = 800.0;

fn error_meta(error: &AppError) -> MetaValue {
    error_value(
        error.name.as_str(),
        error.message.as_str(),
        None,
        error.code.as_deref().map(MetaValue::from),
        None,
    )
}

fn warn_error(message: &str, error: &AppError) {
    let mut meta = Meta::new();
    meta.insert("err", error_meta(error));
    let _ = get_logger_safe().warn(message, Some(meta));
}

/// `/^[A-Za-z0-9 _\-.]{1,64}$/`.
fn is_vault_name(name: &str) -> bool {
    (1..=64).contains(&sb_js::len16(name))
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
}

struct Registration {
    name: String,
    root_path: String,
    kind: &'static str,
}

fn validate_register_body(body: &Object) -> Result<Registration, &'static str> {
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
    };
    let name = text("name")
        .filter(|n| is_vault_name(n))
        .ok_or("invalid name")?;
    let root_path = text("rootPath")
        .filter(|p| !p.is_empty() && sb_js::len16(p) <= MAX_ROOT_PATH_LEN)
        .ok_or("invalid rootPath")?;
    if !PathApi::native().is_absolute(&root_path) {
        return Err("rootPath must be absolute");
    }
    if root_path.contains('\0') {
        return Err("invalid rootPath");
    }
    let kind = match body.get("kind") {
        None | Some(Value::Null | Value::Undefined) => "generic",
        Some(Value::String(kind)) if *kind == "unity" => "unity",
        Some(Value::String(kind)) if *kind == "generic" => "generic",
        Some(_) => return Err("invalid kind"),
    };
    Ok(Registration {
        name: sb_js::trim(&name).to_owned(),
        root_path,
        kind,
    })
}

fn make_vault_id(kind: &str, root_path: &str) -> String {
    let digest = Sha1::digest(root_path.as_bytes());
    let hash: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{kind}:{hash}")
}

/// The label of a vault registered without a name, derived from its kind so that no path
/// segment reaches the answer.
fn default_vault_name(kind: &str, id: &str) -> String {
    match kind {
        "self" => "Strada.Brain (self)".to_owned(),
        "unity-project" => "Unity Project".to_owned(),
        "obsidian" => "Obsidian Vault".to_owned(),
        "framework" => "Framework".to_owned(),
        _ => id.to_owned(),
    }
}

/// Rejects a traversing path before it reaches the vault, which confines it as well.
fn is_unsafe_path(path: Option<&str>) -> bool {
    let Some(p) = path.filter(|p| !p.is_empty()) else {
        return true;
    };
    let lower = p.to_ascii_lowercase();
    sb_js::len16(p) > 1024
        || p.starts_with(['/', '\\'])
        || p.contains("..")
        || p.contains('\0')
        || ["%2e%2e", "%2f", "%5c", "%00"]
            .iter()
            .any(|escape| lower.contains(escape))
}

/// A number, or what `Number(string)` makes of a string; `NaN` for the rest.
fn number_of(raw: Option<&Value>) -> f64 {
    match raw {
        Some(Value::Number(n)) => *n,
        Some(Value::String(s)) => sb_js::number::to_number(&s.to_string_lossy()),
        _ => f64::NAN,
    }
}

fn coerce_top_k(raw: Option<&Value>) -> f64 {
    let n = number_of(raw);
    if !n.is_finite() || n <= 0.0 {
        return DEFAULT_TOP_K;
    }
    n.floor().min(MAX_TOP_K)
}

fn coerce_positive_integer(raw: Option<&Value>) -> Option<f64> {
    let n = number_of(raw);
    (n.is_finite() && n > 0.0).then(|| n.floor())
}

fn build_search_query(body: &Object, text: &JsString) -> VaultQuery {
    let path_glob = match body.get("pathGlob") {
        Some(Value::String(glob)) => {
            let trimmed = JsString::from_units(sb_js::trim_units(glob.units()).to_vec());
            (!trimmed.is_empty()).then_some(trimmed)
        }
        _ => None,
    };
    VaultQuery {
        text: text.slice(0, Some(MAX_QUERY_TEXT_CHARS)),
        top_k: Some(coerce_top_k(body.get("topK"))),
        budget_tokens: coerce_positive_integer(body.get("budgetTokens")),
        lang_filter: string_array(body.get("langFilter")).map(|langs| {
            langs
                .iter()
                .map(|lang| VaultFileLang::from(lang.to_string_lossy().as_str()))
                .collect()
        }),
        path_glob,
        focus_files: string_array(body.get("focusFiles"))
            .map(|files| files.iter().map(JsString::to_string_lossy).collect()),
    }
}

/// Point-in-time retrieval telemetry, behind `GET /api/vaults/stats`.
pub fn build_vault_retrieval_stats_snapshot(
    hits: f64,
    misses: f64,
    stale: f64,
    now_ms: f64,
) -> Value {
    let total = hits + misses;
    let pct = if total == 0.0 {
        0.0
    } else {
        hits / total * 100.0
    };
    object([
        (
            "fileRead",
            object([
                ("hits", Value::Number(hits)),
                ("misses", Value::Number(misses)),
                ("stale", Value::Number(stale)),
                (
                    "hitRatePct",
                    Value::Number(sb_js::number::round(pct * 100.0) / 100.0),
                ),
            ]),
        ),
        (
            "timestamp",
            sb_js::date::to_iso_string(now_ms)
                .unwrap_or_default()
                .into(),
        ),
    ])
}

/// The vault a route's `:id` segment names, or `None` once the answer is sent.
fn vault_for_segment(
    registry: &VaultRegistry,
    segment: &str,
    res: &Response,
) -> Option<Rc<dyn IVault>> {
    let Some(id) = safe_decode_segment(segment) else {
        send_json_error(res, 400, "invalid vault id");
        return None;
    };
    let vault = registry.get(&id);
    if vault.is_none() {
        send_json_error(res, 404, "vault not found");
    }
    vault
}

fn list_vaults(registry: &VaultRegistry, res: &Response) {
    let items = registry
        .registered()
        .iter()
        .map(|vault| {
            let (id, kind) = (vault.id(), vault.kind());
            let name = registry
                .name(&id)
                .unwrap_or_else(|| default_vault_name(kind.as_str(), &id));
            object([
                ("id", id.into()),
                ("kind", kind.as_str().into()),
                ("name", name.into()),
            ])
        })
        .collect();
    send_json(res, &object([("items", Value::Array(items))]), 200);
}

/// What follows the answer of a registration: the index, then the watcher.
fn index_and_watch(
    registry: VaultRegistry,
    factory: &Rc<dyn VaultFactory>,
    id: String,
    vault: Rc<dyn IVault>,
) {
    let init = {
        let vault = vault.clone();
        start(async move { vault.init().await })
    };
    registry.track_init(&vault, init.clone());
    let debounce = factory.watch_debounce_ms();
    drop(start(async move {
        let failed =
            |error: AppError| warn_error(&format!("[vault] async init failed for {id}"), &error);
        if let Err(error) = init.await {
            failed(error);
            return;
        }
        // A DELETE may have disposed this vault while it was indexing: a watcher on the
        // orphan would hold its files for good.
        let current = registry.get(&id);
        if !current.is_some_and(|now| std::ptr::addr_eq(Rc::as_ptr(&now), Rc::as_ptr(&vault))) {
            return;
        }
        let debounce = debounce.unwrap_or(DEFAULT_WATCH_DEBOUNCE_MS);
        if let Some(watching) = vault.start_watch(Some(debounce))
            && let Err(error) = watching.await
        {
            failed(error);
        }
    }));
}

/// `POST /api/vaults`, once the body is read.
async fn register_vault(
    registry: VaultRegistry,
    factory: Rc<dyn VaultFactory>,
    res: Response,
    body: Object,
) {
    let parsed = match validate_register_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => {
            send_json_error(&res, 400, error);
            return;
        }
    };
    let requested = parsed.root_path.clone();
    let root = start(async move { resolve_existing_vault_root(&requested).await }).await;
    let real_path = match root {
        Ok(real_path) => real_path,
        Err(error) => {
            send_json_error(&res, 400, error);
            return;
        }
    };
    let id = make_vault_id(parsed.kind, &real_path);
    // The factory is awaited between this check and `register`, so an id being registered
    // counts as registered.
    let pending = registry.pending_registrations();
    if registry.get(&id).is_some() || pending.borrow().contains(&id) {
        send_json_error(&res, 409, "vault already registered");
        return;
    }
    pending.borrow_mut().insert(id.clone());
    let failed = |error: AppError| {
        warn_error("[vault] registration failed", &error);
        send_json_error(&res, 500, "registration failed");
    };
    match start(factory.create(id.clone(), real_path, parsed.kind)).await {
        // Registered at once, so it is listed while the indexing runs behind.
        Ok(vault) => match registry.register(vault.clone(), Some(&parsed.name)) {
            Ok(()) => {
                send_json(
                    &res,
                    &object([
                        ("id", vault.id().into()),
                        ("name", parsed.name.into()),
                        ("kind", vault.kind().as_str().into()),
                        ("status", "indexing".into()),
                        ("symbolCount", Value::Number(0.0)),
                    ]),
                    201,
                );
                index_and_watch(registry.clone(), &factory, id.clone(), vault);
            }
            Err(error) => failed(error),
        },
        Err(error) => failed(error),
    }
    pending.borrow_mut().remove(&id);
}

fn dispose(registry: &VaultRegistry, segment: &str, res: &Response) {
    let Some(id) = safe_decode_segment(segment) else {
        send_json_error(res, 400, "invalid vault id");
        return;
    };
    let Some(vault) = registry.get(&id) else {
        send_json_error(res, 404, "vault not found");
        return;
    };
    registry.unregister(&id);
    let warned = id.clone();
    drop(start(async move {
        if let Err(error) = vault.dispose().await {
            warn_error(&format!("[vault] dispose failed for {warned}"), &error);
        }
    }));
    send_json(
        res,
        &object([("ok", Value::Bool(true)), ("id", id.into())]),
        200,
    );
}

/// The answer of a vault call that gives a value, or the 500 that names what failed.
fn answer_later(
    res: Response,
    failure: &'static str,
    value: impl Future<Output = Result<Value, AppError>> + 'static,
) {
    drop(start(async move {
        match value.await {
            Ok(value) => send_json(&res, &value, 200),
            Err(_) => send_json_error(&res, 500, failure),
        }
    }));
}

fn items(value: Value) -> Value {
    object([("items", value)])
}

async fn summarize(
    vault: Rc<dyn IVault>,
    provider: Rc<dyn IAIProvider>,
    res: Response,
    symbol_id: String,
) -> Result<(), AppError> {
    let short = symbol_id.rsplit("::").next().unwrap_or(&symbol_id);
    let symbols = match vault.find_symbols_by_name(short, Some(20.0)) {
        Some(found) => found.await?,
        None => Vec::new(),
    };
    let Some(symbol) = symbols.into_iter().find(|s| s.symbol_id == symbol_id) else {
        send_json_error(&res, 404, "symbol not found");
        return Ok(());
    };
    let info = SymbolInfo {
        name: symbol.name,
        kind: symbol.kind.as_str().to_owned(),
        path: symbol.path,
        start_line: symbol.start_line,
        end_line: symbol.end_line,
    };
    let reader = vault.clone();
    let summary = start(async move {
        summarize_symbol(provider, &info, |path| {
            Box::pin(async move { reader.read_file(&path).await.map(JsString::from) })
        })
        .await
    })
    .await?;
    send_json(
        &res,
        &object([("summary", summary.map_or(Value::Null, Value::from))]),
        200,
    );
    Ok(())
}

/// `POST /api/vaults/:id/search`, once throttling has let it through.
async fn search(vault: Rc<dyn IVault>, res: Response, body: Object) -> Result<(), AppError> {
    let Some(Value::String(text)) = body.get("text") else {
        send_json_error(&res, 400, "invalid text");
        return Ok(());
    };
    let query = build_search_query(&body, text);
    match vault.query(query).await {
        Ok(result) => send_json(&res, &json_views::query_result(&result), 200),
        Err(error) if error.name == VaultQueryError::NAME => {
            send_json_error(&res, 400, &error.message);
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

async fn stats_of(registry: VaultRegistry, vault: Rc<dyn IVault>) -> Result<Value, AppError> {
    let mut stats = json_views::stats(&vault.stats().await?);
    if let Some(init) = registry.init_state(&vault.id()) {
        stats.insert("status", Value::from(init.status.as_str()));
        if init.status == VaultInitStatus::Error
            && let Some(error) = init.error.filter(|e| !e.is_empty())
        {
            stats.insert("error", Value::from(error));
        }
    }
    Ok(Value::Object(stats))
}

/// The segments of `/api/vaults/…`.
fn parts(path: &str) -> Vec<&str> {
    path.strip_prefix("/api/vaults/")
        .map(|rest| rest.split('/').collect())
        .unwrap_or_default()
}

/// The vault segment and the rest of `/api/vaults/:id/<head>/<rest>/<tail>`, the rest being
/// one segment or more: the patterns with `(.+)`.
fn around<'a>(path: &'a str, head: &str, tail: &str) -> Option<(&'a str, &'a str)> {
    let (id, rest) = path.strip_prefix("/api/vaults/")?.split_once('/')?;
    let rest = rest.strip_prefix(head)?.strip_prefix('/')?;
    let middle = rest.strip_suffix(tail)?.strip_suffix('/')?;
    (!id.is_empty() && !middle.is_empty()).then_some((id, middle))
}

/// The routes under one vault that only some vaults implement.
fn handle_graph_route(
    path_only: &str,
    url: &str,
    method: &str,
    exchange: &Exchange,
    registry: &VaultRegistry,
    llm_provider: Option<&Rc<dyn IAIProvider>>,
) -> bool {
    let res = &exchange.res;
    let parts = parts(path_only);
    if parts.iter().all(|part| !part.is_empty()) {
        match (parts.as_slice(), method) {
            ([id, "canvas"], "GET") => {
                if let Some(vault) = vault_for_segment(registry, id, res) {
                    answer_later(res.clone(), "canvas unavailable", async move {
                        match vault.read_canvas() {
                            Some(read) => read.await,
                            None => Ok(object([
                                ("nodes", Value::Array(Vec::new())),
                                ("edges", Value::Array(Vec::new())),
                            ])),
                        }
                    });
                }
                return true;
            }
            ([id, "regenerate-canvas"], "POST") => {
                if let Some(vault) = vault_for_segment(registry, id, res) {
                    answer_later(res.clone(), "regenerate failed", async move {
                        if let Some(regenerate) = vault.regenerate_canvas() {
                            regenerate.await?;
                        }
                        Ok(object([("ok", Value::Bool(true))]))
                    });
                }
                return true;
            }
            ([id, "symbols", "by-name"], "GET") => {
                let Some(vault) = vault_for_segment(registry, id, res) else {
                    return true;
                };
                let params = search_params(url);
                let q = params.get("q").unwrap_or("").to_owned();
                if q.is_empty() || sb_js::len16(&q) > 200 {
                    send_json_error(res, 400, "invalid q");
                    return true;
                }
                answer_later(res.clone(), "by-name failed", async move {
                    let found = match vault.find_symbols_by_name(&q, Some(20.0)) {
                        Some(found) => found.await?,
                        None => Vec::new(),
                    };
                    Ok(items(json_views::symbols(&found)))
                });
                return true;
            }
            ([id, "symbols", symbol, "callers"], "GET") => {
                let Some(vault) = vault_for_segment(registry, id, res) else {
                    return true;
                };
                let symbol = safe_decode_segment(symbol)
                    .filter(|s| !s.is_empty() && sb_js::len16(s) <= 1024);
                let Some(symbol) = symbol else {
                    send_json_error(res, 400, "invalid symbol id");
                    return true;
                };
                answer_later(res.clone(), "callers failed", async move {
                    let found = match vault.find_callers(&symbol) {
                        Some(found) => found.await?,
                        None => Vec::new(),
                    };
                    Ok(items(json_views::edges(&found)))
                });
                return true;
            }
            _ => {}
        }
    }
    if method == "POST"
        && let Some((id, symbol)) = around(path_only, "symbols", "summarize")
    {
        let Some(vault) = vault_for_segment(registry, id, res) else {
            return true;
        };
        let symbol =
            safe_decode_segment(symbol).filter(|s| !s.is_empty() && sb_js::len16(s) <= 1024);
        let Some(symbol) = symbol else {
            send_json_error(res, 400, "invalid symbol id");
            return true;
        };
        let Some(provider) = llm_provider.cloned() else {
            send_json_error(res, 503, "LLM provider not available");
            return true;
        };
        let res = res.clone();
        drop(start(async move {
            if summarize(vault, provider, res.clone(), symbol)
                .await
                .is_err()
            {
                send_json_error(&res, 500, "summarize failed");
            }
        }));
        return true;
    }
    if method == "GET"
        && let Some((id, note)) = around(path_only, "notes", "backlinks")
    {
        let Some(vault) = vault_for_segment(registry, id, res) else {
            return true;
        };
        let note = safe_decode_segment(note).filter(|p| !is_unsafe_path(Some(p)));
        let Some(note) = note else {
            send_json_error(res, 400, "invalid path");
            return true;
        };
        answer_later(res.clone(), "backlinks failed", async move {
            Ok(match vault.list_backlinks(&note) {
                Some(links) => json_views::backlinks(&links.await?),
                None => object([
                    ("wikilinks", Value::Array(Vec::new())),
                    ("callers", Value::Array(Vec::new())),
                ]),
            })
        });
        return true;
    }
    false
}

/// Handle `/api/vaults/*`. `Ok(false)` when no route matched; an error is what the original
/// throws out of the handler.
pub fn handle_vault_routes(
    url: &str,
    method: &str,
    exchange: &Exchange,
    ctx: &RouteContext,
) -> Result<bool, AppError> {
    if !url.starts_with("/api/vaults") {
        return Ok(false);
    }
    let res = &exchange.res;
    let Some(registry) = ctx.vault_registry.as_ref() else {
        send_json_error(res, 503, "vault subsystem not enabled");
        return Ok(true);
    };
    let path_only = url.split_once('?').map_or(url, |(path, _)| path);

    if path_only == "/api/vaults" && method == "GET" {
        list_vaults(registry, res);
        return Ok(true);
    }
    if path_only == "/api/vaults" && method == "POST" {
        let Some(factory) = ctx.vault_factory.clone() else {
            send_json_error(
                res,
                503,
                "VaultFactory not installed (bootstrap ordering issue or embedding provider missing)",
            );
            return Ok(true);
        };
        let (registry, upload, res) = (registry.clone(), exchange.body.clone(), res.clone());
        drop(start(async move {
            match body::read_json_body(&upload, &res).await {
                Ok(body) => register_vault(registry, factory, res, body).await,
                Err(()) => send_json_error(&res, 500, "registration failed"),
            }
        }));
        return Ok(true);
    }
    if method == "DELETE"
        && let [id] = parts(path_only).as_slice()
        && !id.is_empty()
    {
        dispose(registry, id, res);
        return Ok(true);
    }
    if path_only == "/api/vaults/stats" && method == "GET" {
        let stats = get_vault_file_read_stats();
        let snapshot = build_vault_retrieval_stats_snapshot(
            stats.hits as f64,
            stats.misses as f64,
            stats.stale as f64,
            sb_rt::date_now(),
        );
        send_json(res, &snapshot, 200);
        return Ok(true);
    }
    if handle_graph_route(
        path_only,
        url,
        method,
        exchange,
        registry,
        ctx.llm_provider.as_ref(),
    ) {
        return Ok(true);
    }

    // /api/vaults/:id/{stats,tree,file,search,sync}
    let parts = parts(path_only);
    let [id, op @ ("stats" | "tree" | "file" | "search" | "sync")] = parts.as_slice() else {
        return Ok(false);
    };
    if id.is_empty() {
        return Ok(false);
    }
    let Some(vault) = vault_for_segment(registry, id, res) else {
        return Ok(true);
    };
    match (*op, method) {
        ("stats", "GET") => {
            answer_later(
                res.clone(),
                "stats failed",
                stats_of(registry.clone(), vault),
            );
        }
        ("tree", "GET") => {
            let files = vault
                .list_files()?
                .iter()
                .map(|file| {
                    object([
                        ("path", file.path.as_str().into()),
                        ("lang", file.lang.as_str().into()),
                    ])
                })
                .collect();
            send_json(res, &items(Value::Array(files)), 200);
        }
        ("file", "GET") => {
            let params = search_params(url);
            let path = params.get("path");
            if is_unsafe_path(path) {
                send_json_error(res, 400, "invalid path");
                return Ok(true);
            }
            // `maxChars` lets a hover preview avoid shipping a whole file.
            let max = coerce_positive_integer(params.get("maxChars").map(Value::from).as_ref());
            let path = path.unwrap_or_default().to_owned();
            let res = res.clone();
            drop(start(async move {
                match vault.read_file(&path).await {
                    Ok(content) => {
                        let content = JsString::from(content);
                        let content = match max {
                            Some(max) => content.slice(0, Some(max as i64)),
                            None => content,
                        };
                        send_json(&res, &object([("body", content.into())]), 200);
                    }
                    Err(_) => send_json_error(&res, 400, "invalid path"),
                }
            }));
        }
        ("search", "POST") => {
            // Throttled before the body is read.
            let source = exchange.req.remote_address.as_deref().unwrap_or("unknown");
            if let Some(limiter) = &ctx.vault_search_rate_limiter
                && !limiter.is_allowed(sb_rt::date_now(), source)
            {
                send_json_error(res, 429, "rate limit exceeded");
                return Ok(true);
            }
            let (upload, res) = (exchange.body.clone(), res.clone());
            drop(start(async move {
                let searched = match body::read_json_body(&upload, &res).await {
                    Ok(body) => search(vault, res.clone(), body).await.map_err(drop),
                    Err(()) => Err(()),
                };
                if searched.is_err() {
                    send_json_error(&res, 500, "search failed");
                }
            }));
        }
        ("sync", "POST") => {
            answer_later(res.clone(), "sync failed", async move {
                Ok(json_views::sync_response(&vault.sync().await?))
            });
        }
        _ => return Ok(false),
    }
    Ok(true)
}
