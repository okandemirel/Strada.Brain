//! `common/openai-subscription-auth.ts`: the ChatGPT/Codex subscription credential in the Codex
//! CLI's auth file, and its refresh.

use sb_js::json::truthy;
use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_js::{DepthGuard, JsString, date, template_string, to_lower_case, trim};
use sb_log::node_fs;
use sb_log::runtime_paths::{Env, home_dir};
use sb_rt::{Task, date_now, start, yield_now};

use super::cli_process::{process_env, process_platform};
use super::host_path;

pub const OPENAI_CHATGPT_AUTH_DEFAULT_FILE: &str = "~/.codex/auth.json";
/// Fallback OAuth issuer and client when they cannot be derived from the token.
const DEFAULT_OPENAI_ISSUER: &str = "https://auth.openai.com";
/// Issuers a refresh token may be sent to (lowercase, no trailing slash).
const TRUSTED_OPENAI_ISSUERS: [&str; 2] = [DEFAULT_OPENAI_ISSUER, "https://auth0.openai.com"];
const FALLBACK_CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenAiSubscriptionAuthIssue {
    MissingAuthFile,
    InvalidAuthFile,
    MissingCredentials,
    ExpiredToken,
}

impl OpenAiSubscriptionAuthIssue {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingAuthFile => "missing-auth-file",
            Self::InvalidAuthFile => "invalid-auth-file",
            Self::MissingCredentials => "missing-credentials",
            Self::ExpiredToken => "expired-token",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpenAiSubscriptionAuthInspection {
    pub ok: bool,
    pub auth_file: String,
    pub access_token: Option<JsString>,
    /// Whatever the auth file holds: it is not checked to be text.
    pub account_id: Option<Value>,
    pub expires_at: Option<String>,
    pub issue: Option<OpenAiSubscriptionAuthIssue>,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub struct InspectOpenAiSubscriptionAuthOptions {
    pub auth_file: Option<String>,
    pub access_token: Option<JsString>,
    pub account_id: Option<JsString>,
    /// `process.env` when absent.
    pub env: Option<Env>,
    pub now_ms: Option<f64>,
    pub grace_ms: Option<f64>,
}

/// `Buffer.from(text, "base64")`: what is in neither alphabet is skipped, the first `=` ends it.
fn base64_decode(text: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0_u32);
    for &unit in text {
        let sextet = match u8::try_from(unit) {
            Ok(b'=') => break,
            Ok(c @ b'A'..=b'Z') => c - b'A',
            Ok(c @ b'a'..=b'z') => c - b'a' + 26,
            Ok(c @ b'0'..=b'9') => c - b'0' + 52,
            Ok(b'+' | b'-') => 62,
            Ok(b'/' | b'_') => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(sextet);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

fn env_or_process(env: Option<&Env>) -> Env {
    env.cloned().unwrap_or_else(process_env)
}

/// Expands a leading `~/` or `~\`; the default auth file follows Codex's `CODEX_HOME`.
pub fn expand_home_path(path_value: &str, env: Option<&Env>, platform: Option<&str>) -> String {
    let env = env_or_process(env);
    let platform = platform.map_or_else(process_platform, str::to_owned);
    let codex_home = env.get("CODEX_HOME").map(|home| trim(home));
    if path_value == OPENAI_CHATGPT_AUTH_DEFAULT_FILE
        && let Some(codex_home) = codex_home.filter(|h| !h.is_empty())
    {
        return host_path::join(&[&host_path::resolve(codex_home), "auth.json"]);
    }
    let rest = path_value
        .strip_prefix("~/")
        .or_else(|| path_value.strip_prefix("~\\"))
        .or_else(|| (path_value == "~").then_some(""));
    let Some(rest) = rest else {
        return path_value.to_owned();
    };
    let names = if platform == "win32" {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    let home = names
        .iter()
        .find_map(|name| env.get(*name).filter(|v| !v.is_empty()))
        .cloned()
        .unwrap_or_else(home_dir);
    host_path::join(&[&home, rest])
}

/// The claims of a JWT, decoded and never verified: an object or an array, or nothing.
pub fn decode_jwt_claims(token: Option<&JsString>) -> Option<Value> {
    let token = token?.units();
    let payload = token.split(|u| *u == u16::from(b'.')).nth(1)?;
    if payload.is_empty() {
        return None;
    }
    let decoded = base64_decode(payload);
    let parsed = json::parse(&String::from_utf8_lossy(&decoded)).ok()?;
    matches!(parsed, Value::Object(_) | Value::Array(_)).then_some(parsed)
}

pub fn decode_jwt_expiry_ms(token: &JsString) -> Option<f64> {
    let claims = decode_jwt_claims(Some(token))?;
    let exp = claims.get("exp")?.as_number()?;
    exp.is_finite().then_some(exp * 1000.0)
}

/// `new Date(ms).toISOString()`.
fn iso(ms: f64) -> Result<String, AppError> {
    date::to_iso_string(date::time_clip(ms)).ok_or_else(|| AppError {
        name: "RangeError".to_owned(),
        ..AppError::new("Invalid time value")
    })
}

fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

/// Node's system error of a file call: `ENOENT: no such file or directory, open '/x'`.
fn fs_message(error: &io::Error, rest: &str) -> String {
    format!("{}, {rest}", node_fs::reason(error))
}

/// `readFileSync(path, "utf8")`.
fn read_file_utf8(path: &str) -> Result<String, AppError> {
    if path.contains('\0') {
        return Err(type_error(node_fs::null_byte_path("path", path)));
    }
    // Windows will not open a directory (`EPERM`); libuv does, and fails the read.
    if cfg!(windows) && Path::new(path).is_dir() {
        return Err(AppError::new(
            "EISDIR: illegal operation on a directory, read",
        ));
    }
    let mut file = fs::File::open(path)
        .map_err(|e| AppError::new(fs_message(&e, &format!("open '{path}'"))))?;
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut file, &mut bytes)
        .map_err(|e| AppError::new(fs_message(&e, "read")))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `JSON.parse(readFileSync(path, "utf8"))`.
pub(crate) fn read_json(path: &str) -> Result<Value, AppError> {
    let text = read_file_utf8(path)?;
    json::parse(&text).map_err(|e| AppError {
        name: "SyntaxError".to_owned(),
        ..AppError::new(e.message)
    })
}

/// `value?.name` where `value` itself may be `null`.
fn property<'a>(value: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    value?.get(name)
}

pub fn inspect_open_ai_subscription_auth(
    options: &InspectOpenAiSubscriptionAuthOptions,
) -> Result<OpenAiSubscriptionAuthInspection, AppError> {
    use OpenAiSubscriptionAuthIssue::{
        ExpiredToken, InvalidAuthFile, MissingAuthFile, MissingCredentials,
    };
    let auth_file = expand_home_path(
        options
            .auth_file
            .as_deref()
            .unwrap_or(OPENAI_CHATGPT_AUTH_DEFAULT_FILE),
        options.env.as_ref(),
        None,
    );
    let now_ms = options.now_ms.unwrap_or_else(date_now);
    let grace_ms = options.grace_ms.unwrap_or(60_000.0);

    let mut access_token = options.access_token.clone().map(Value::String);
    let mut account_id = options.account_id.clone().map(Value::String);
    let failed = |issue, detail: String| {
        Ok(OpenAiSubscriptionAuthInspection {
            ok: false,
            auth_file: auth_file.clone(),
            access_token: None,
            account_id: None,
            expires_at: None,
            issue: Some(issue),
            detail,
        })
    };

    if !access_token.as_ref().is_some_and(truthy) || !account_id.as_ref().is_some_and(truthy) {
        if !Path::new(&auth_file).exists() {
            return failed(
                MissingAuthFile,
                format!("ChatGPT/Codex subscription auth file was not found at {auth_file}."),
            );
        }
        // What the caller gave, even empty, is not looked up: two of them ask nothing of the file.
        let asked = access_token.is_none() || account_id.is_none();
        let parsed = read_json(&auth_file).and_then(|parsed| match parsed {
            Value::Null if asked => Err(type_error(
                "Cannot read properties of null (reading 'tokens')",
            )),
            parsed => Ok(parsed),
        });
        match parsed {
            Ok(parsed) => {
                let tokens = parsed.get("tokens");
                // `??`: what the caller gave stands.
                access_token = access_token.or_else(|| property(tokens, "access_token").cloned());
                account_id = account_id.or_else(|| property(tokens, "account_id").cloned());
            }
            Err(error) => {
                return failed(
                    InvalidAuthFile,
                    format!(
                        "ChatGPT/Codex subscription auth file could not be read: {}",
                        error.message
                    ),
                );
            }
        }
    }

    let (Some(access_token), Some(account_id)) =
        (access_token.filter(truthy), account_id.filter(truthy))
    else {
        return failed(
            MissingCredentials,
            "ChatGPT/Codex subscription auth is missing access_token/account_id.".to_owned(),
        );
    };
    let Value::String(access_token) = &access_token else {
        return Err(type_error("token.split is not a function"));
    };
    let access_token = access_token.clone();

    let expiry_ms = decode_jwt_expiry_ms(&access_token);
    let mut inspection = OpenAiSubscriptionAuthInspection {
        ok: true,
        auth_file,
        access_token: Some(access_token),
        account_id: Some(account_id),
        expires_at: None,
        issue: None,
        detail: "ChatGPT/Codex subscription session is available.".to_owned(),
    };
    let Some(expiry_ms) = expiry_ms else {
        return Ok(inspection);
    };
    let expired = expiry_ms <= now_ms + grace_ms;
    let expires_at = iso(expiry_ms)?;
    if expired {
        inspection.ok = false;
        inspection.issue = Some(ExpiredToken);
        inspection.detail =
            format!("ChatGPT/Codex subscription access token expired at {expires_at}.");
    } else {
        inspection.detail =
            format!("ChatGPT/Codex subscription session is valid until {expires_at}.");
    }
    inspection.expires_at = Some(expires_at);
    Ok(inspection)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenAiSubscriptionRefreshResult {
    pub ok: bool,
    pub rotated_refresh_token: Option<bool>,
    pub error: Option<String>,
}

/// The one request the refresh makes.
#[derive(Clone, Debug, PartialEq)]
pub struct FetchRequest {
    pub url: String,
    pub method: &'static str,
    pub headers: Vec<(&'static str, &'static str)>,
    pub body: String,
}

/// The parts of a `Response` the refresh reads.
pub trait FetchResponse {
    fn ok(&self) -> bool;
    fn status(&self) -> f64;
    /// `response.json()`.
    fn json(&self) -> Task<Result<Value, AppError>>;
}

/// `fetch`. There is no default: the HTTP client is a later layer's, and is passed in.
pub trait Fetch {
    fn fetch(&self, request: FetchRequest) -> Task<Result<Rc<dyn FetchResponse>, AppError>>;
}

#[derive(Clone)]
pub struct RefreshOptions {
    pub auth_file: Option<String>,
    pub env: Option<Env>,
    pub fetch: Rc<dyn Fetch>,
    pub now_ms: Option<f64>,
}

type Refresh = Task<Result<OpenAiSubscriptionRefreshResult, AppError>>;

thread_local! {
    /// Concurrent refreshes of one auth file share one request.
    static IN_FLIGHT_REFRESH: RefCell<Vec<(String, Refresh)>> = const { RefCell::new(Vec::new()) };
}

fn resolve_oauth_client_id(access: Option<&Value>, id: Option<&Value>) -> JsString {
    let text = |s: &str| {
        let mut out = JsString::new();
        out.push_str(s);
        out
    };
    let is_app = |value: &JsString| value.units().starts_with(text("app_").units());
    if let Some(from_access) = property(access, "client_id").and_then(Value::as_str)
        && !from_access.is_empty()
    {
        return from_access.clone();
    }
    let present = |v: &&Value| !matches!(v, Value::Null);
    let aud = property(id, "aud")
        .filter(present)
        .or_else(|| property(access, "aud"));
    match aud {
        Some(Value::String(aud)) if is_app(aud) => return aud.clone(),
        Some(Value::Array(entries)) => {
            let found = entries.iter().filter_map(Value::as_str).find(|e| is_app(e));
            if let Some(app) = found {
                return app.clone();
            }
        }
        _ => {}
    }
    text(FALLBACK_CODEX_CLIENT_ID)
}

/// Obtains a fresh access token with the stored `refresh_token` and writes it back to the auth
/// file. A refresh already under way for that file is returned instead. An `Err` is what the
/// original's promise rejects with.
pub fn refresh_open_ai_subscription_token(options: RefreshOptions) -> Refresh {
    let auth_file = expand_home_path(
        options
            .auth_file
            .as_deref()
            .unwrap_or(OPENAI_CHATGPT_AUTH_DEFAULT_FILE),
        options.env.as_ref(),
        None,
    );
    let existing = IN_FLIGHT_REFRESH.with_borrow(|held| {
        held.iter()
            .find(|(file, _)| *file == auth_file)
            .map(|(_, run)| run.clone())
    });
    if let Some(existing) = existing {
        return existing;
    }
    let performed = start(perform_refresh(auth_file.clone(), options));
    let run: Refresh = Task::pending();
    IN_FLIGHT_REFRESH.with_borrow_mut(|held| {
        // `Map.set`: a refresh that `fetch` itself started for this file is replaced.
        held.retain(|(file, _)| *file != auth_file);
        held.push((auth_file.clone(), run.clone()));
    });
    let settle = run.clone();
    start(async move {
        let result = performed.await;
        IN_FLIGHT_REFRESH.with_borrow_mut(|held| held.retain(|(file, _)| *file != auth_file));
        // What `finally` adds before the result passes on.
        yield_now().await;
        yield_now().await;
        settle.settle(result);
    });
    run
}

fn refused(error: String) -> Result<OpenAiSubscriptionRefreshResult, AppError> {
    Ok(OpenAiSubscriptionRefreshResult {
        ok: false,
        rotated_refresh_token: None,
        error: Some(error),
    })
}

/// `String(value)` of a claim already known to be text, its trailing slashes removed.
fn claimed_issuer(access: Option<&Value>, id: Option<&Value>) -> String {
    let claim = |claims| {
        property(claims, "iss")
            .and_then(Value::as_str)
            .filter(|iss| !iss.is_empty())
            .map(JsString::to_string_lossy)
    };
    let claim = claim(access)
        .or_else(|| claim(id))
        .unwrap_or_else(|| DEFAULT_OPENAI_ISSUER.to_owned());
    claim.trim_end_matches('/').to_owned()
}

/// `writeFileSync(tmp, text, { mode: 0o600 })` then `renameSync(tmp, file)`.
fn save(auth_file: &str, text: &str) -> Result<(), String> {
    let tmp = format!("{auth_file}.strada-refresh-tmp");
    let mut open = OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    // Windows refuses to create over a directory with `EPERM`; libuv says `EISDIR`.
    if cfg!(windows) && Path::new(&tmp).is_dir() {
        return Err(format!(
            "EISDIR: illegal operation on a directory, open '{tmp}'"
        ));
    }
    let mut file = open
        .open(&tmp)
        .map_err(|e| fs_message(&e, &format!("open '{tmp}'")))?;
    file.write_all(text.as_bytes())
        .map_err(|e| fs_message(&e, "write"))?;
    drop(file);
    sb_log::node_fs::rename(&tmp, auth_file)
        .map_err(|e| fs_message(&e, &format!("rename '{tmp}' -> '{auth_file}'")))
}

async fn perform_refresh(
    auth_file: String,
    options: RefreshOptions,
) -> Result<OpenAiSubscriptionRefreshResult, AppError> {
    if !Path::new(&auth_file).exists() {
        return refused(format!("Auth file not found at {auth_file}."));
    }
    let mut parsed = match read_json(&auth_file) {
        Ok(parsed) => parsed,
        Err(error) => return refused(format!("Could not read auth file: {}", error.message)),
    };
    if matches!(parsed, Value::Null) {
        return Err(type_error(
            "Cannot read properties of null (reading 'tokens')",
        ));
    }
    let tokens = match parsed.get("tokens") {
        Some(Value::Object(tokens)) => tokens.clone(),
        _ => Object::new(),
    };
    let text_of = |name: &str| tokens.get(name).and_then(Value::as_str).cloned();
    let Some(refresh_token) = text_of("refresh_token").filter(|t| !t.is_empty()) else {
        return refused("No refresh_token available; sign in again.".to_owned());
    };

    let access_claims = decode_jwt_claims(text_of("access_token").as_ref());
    let id_claims = decode_jwt_claims(text_of("id_token").as_ref());
    // The claims are decoded, never verified: only a known issuer may receive the token.
    let claimed = claimed_issuer(access_claims.as_ref(), id_claims.as_ref());
    let issuer = if TRUSTED_OPENAI_ISSUERS.contains(&to_lower_case(&claimed).as_str()) {
        claimed.as_str()
    } else {
        DEFAULT_OPENAI_ISSUER
    };
    let client_id = resolve_oauth_client_id(access_claims.as_ref(), id_claims.as_ref());

    let mut body = Object::new();
    body.insert("client_id", Value::String(client_id));
    body.insert("grant_type", "refresh_token");
    body.insert("refresh_token", Value::String(refresh_token.clone()));
    body.insert("scope", "openid profile email");
    let request = FetchRequest {
        url: format!("{issuer}/oauth/token"),
        method: "POST",
        headers: vec![("Content-Type", "application/json")],
        body: json::stringify(&Value::Object(body)).map_err(|e| AppError::new(e.message))?,
    };

    let response = match options.fetch.fetch(request).await {
        Ok(response) => response,
        Err(error) => {
            return refused(format!("Token refresh request failed: {}", error.message));
        }
    };
    if !response.ok() {
        return refused(format!(
            "Token refresh rejected (HTTP {}); sign in again.",
            sb_js::number::number_to_string(response.status())
        ));
    }
    let Ok(data) = response.json().await else {
        return refused("Token refresh returned an unreadable response.".to_owned());
    };
    if matches!(data, Value::Null) {
        return Err(type_error(
            "Cannot read properties of null (reading 'access_token')",
        ));
    }
    let given = |name: &str| data.get(name).filter(|v| truthy(v)).cloned();
    let Some(access_token) = given("access_token") else {
        return refused("Token refresh response did not include an access token.".to_owned());
    };

    let mut tokens = tokens;
    tokens.insert("access_token", access_token);
    if let Some(id_token) = given("id_token") {
        tokens.insert("id_token", id_token);
    }
    let mut rotated = false;
    if let Some(next) = given("refresh_token")
        && next.as_str() != Some(&refresh_token)
    {
        tokens.insert("refresh_token", next);
        rotated = true;
    }
    if let Value::Object(parsed) = &mut parsed {
        parsed.insert("tokens", Value::Object(tokens));
        let now = options.now_ms.unwrap_or_else(date_now);
        parsed.insert("last_refresh", iso(now)?.as_str());
    }

    let written = json::stringify_pretty(&parsed, "  ")
        .map_err(|e| e.message)
        .and_then(|text| save(&auth_file, &format!("{text}\n")));
    if let Err(error) = written {
        return refused(format!("Refreshed token could not be saved: {error}"));
    }
    Ok(OpenAiSubscriptionRefreshResult {
        ok: true,
        rotated_refresh_token: Some(rotated),
        error: None,
    })
}

/// Inspects the auth and, when the access token has expired, refreshes it from the auth file
/// before inspecting again.
pub async fn ensure_open_ai_subscription_auth(
    options: InspectOpenAiSubscriptionAuthOptions,
    fetch: Rc<dyn Fetch>,
) -> Result<OpenAiSubscriptionAuthInspection, AppError> {
    let initial = inspect_open_ai_subscription_auth(&options)?;
    if initial.ok || initial.issue != Some(OpenAiSubscriptionAuthIssue::ExpiredToken) {
        return Ok(initial);
    }
    // A caller's own access token has no refresh_token to renew it with.
    if options.access_token.as_ref().is_some_and(|t| !t.is_empty()) {
        return Ok(initial);
    }

    let refreshed = refresh_open_ai_subscription_token(RefreshOptions {
        auth_file: options.auth_file.clone(),
        env: options.env.clone(),
        fetch,
        now_ms: options.now_ms,
    })
    .await?;
    if !refreshed.ok {
        let detail = format!("{} {}", initial.detail, refreshed.error.unwrap_or_default());
        return Ok(OpenAiSubscriptionAuthInspection {
            detail: trim(&detail).to_owned(),
            ..initial
        });
    }

    inspect_open_ai_subscription_auth(&InspectOpenAiSubscriptionAuthOptions {
        access_token: None,
        account_id: None,
        ..options
    })
}

/// `${value}`.
pub(crate) fn template(value: &Value) -> Result<String, AppError> {
    template_string(value, &mut DepthGuard::new(10_000)).map_err(|e| AppError {
        name: format!("{:?}", e.kind),
        ..AppError::new(e.message)
    })
}
