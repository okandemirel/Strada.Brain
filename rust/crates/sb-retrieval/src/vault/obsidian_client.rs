//! `vault/obsidian-client.ts`: the Obsidian Local REST API.

use std::future::{Future, ready};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_js::uri::encode_uri_component;
use sb_js::{JsError, JsString};
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_net::net::{Client, Fetch, RequestInit, Thrown};
use sb_rt::{AbortSignal, Task, start};
use sb_security::security::browser_security::FetchBody;

use super::node;

/// Per-request bound.
pub const OBSIDIAN_REQUEST_TIMEOUT_MS: f64 = 10_000.0;

#[derive(Clone, Debug, Default)]
pub struct ObsidianApiConfig {
    pub api_url: String,
    pub api_key: String,
    /// PEM certificate the API serves (it is self-signed); trusted by this client only.
    pub cert_path: Option<String>,
    pub request_timeout_ms: Option<f64>,
}

/// An `undici` `Agent` of the client's own.
pub trait ObsidianAgent: Fetch {
    fn close(&self) -> Task<()>;
}

/// What the client takes from its environment.
pub trait ObsidianTransport {
    /// Node's `fetch`.
    fn global(&self) -> Rc<dyn Fetch>;
    /// `new Agent({ connect: { ca } })`.
    fn agent(&self, ca: &[u8]) -> Rc<dyn ObsidianAgent>;
}

impl ObsidianAgent for Client {
    fn close(&self) -> Task<()> {
        self.close_agent()
    }
}

/// The product's transport.
pub struct NetTransport(pub Rc<dyn Fetch>);

impl ObsidianTransport for NetTransport {
    fn global(&self) -> Rc<dyn Fetch> {
        self.0.clone()
    }

    fn agent(&self, ca: &[u8]) -> Rc<dyn ObsidianAgent> {
        Rc::new(Client::agent_with_ca(ca))
    }
}

/// A vault-relative path as the `/vault/{path}` URL carries it: each folder its own segment. A
/// `.` or `..` segment is refused: the URL parser would send the request outside `/vault/`.
fn vault_url_path(path: &str) -> Result<String, AppError> {
    if path.split('/').any(|s| s == "." || s == "..") {
        return Err(AppError::new(format!(
            "Obsidian vault path has a dot segment: {path}"
        )));
    }
    let segments = path
        .split('/')
        .map(|s| encode(&JsString::from(s)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(segments.join("/"))
}

fn encode(text: &JsString) -> Result<String, AppError> {
    encode_uri_component(text).map_err(|error| {
        let mut out = AppError::new(error.to_string());
        out.name = "URIError".to_owned();
        out
    })
}

/// The thrown value as the logger reads an `Error`.
pub(super) fn thrown_meta(thrown: &Thrown) -> MetaValue {
    // A string on Node's errors, a number on the `DOMException` of a timeout.
    let code = match thrown {
        Thrown::Error(error) => error.code.clone(),
        _ => None,
    };
    sb_log::logger::error_value(
        thrown.name(),
        thrown.message_js(),
        None,
        code.map(MetaValue::from),
        thrown.cause().map(thrown_meta),
    )
}

fn js_thrown(error: JsError) -> Thrown {
    Thrown::named(&format!("{:?}", error.kind), error.message)
}

/// What `AbortSignal.timeout` throws for a time it does not take.
fn out_of_range(error: JsError) -> Thrown {
    Thrown::coded(
        &format!("{:?}", error.kind),
        error.message,
        "ERR_OUT_OF_RANGE",
    )
}

/// What a request does with the body of an answer it takes.
#[derive(Clone, Copy)]
enum Answer {
    Json,
    Ignored,
}

struct Inner {
    base_url: String,
    headers: [(String, String); 2],
    timeout_ms: f64,
    global: Rc<dyn Fetch>,
    /// Set when `cert_path` could be read.
    dispatcher: Option<Rc<dyn ObsidianAgent>>,
}

/// `ObsidianApiClient`. Clones are one client.
#[derive(Clone)]
pub struct ObsidianApiClient(Rc<Inner>);

impl ObsidianApiClient {
    pub fn new(config: ObsidianApiConfig, transport: &dyn ObsidianTransport) -> Self {
        let base_url = config
            .api_url
            .strip_suffix('/')
            .unwrap_or(&config.api_url)
            .to_owned();
        // The plugin's certificate is self-signed: trusted for this client through `cert_path`.
        let dispatcher = config
            .cert_path
            .as_ref()
            .filter(|path| !path.is_empty())
            .and_then(|path| match node::read_file(path) {
                Ok(ca) => Some(transport.agent(&ca)),
                Err(error) => {
                    let mut meta = Meta::new();
                    meta.insert("certPath", path.as_str());
                    meta.insert("error", error.to_string());
                    let _ = get_logger_safe().warn(
                        "[obsidian-client] certPath could not be read; HTTPS calls will use the default trust store",
                        Some(meta),
                    );
                    None
                }
            });
        Self(Rc::new(Inner {
            base_url,
            headers: [
                (
                    "Authorization".to_owned(),
                    format!("Bearer {}", config.api_key),
                ),
                ("Content-Type".to_owned(), "application/json".to_owned()),
            ],
            timeout_ms: config
                .request_timeout_ms
                .unwrap_or(OBSIDIAN_REQUEST_TIMEOUT_MS),
            global: transport.global(),
            dispatcher,
        }))
    }

    /// Release the certificate agent's sockets.
    pub fn close(&self) -> impl Future<Output = ()> + 'static {
        let closed = self.0.dispatcher.as_ref().map(|d| d.close());
        async move {
            match closed {
                Some(closed) => closed.await,
                // `await undefined`
                None => ready(()).await,
            }
        }
    }

    /// `request<T>`: `None` where the original answers `undefined`.
    async fn request(
        self,
        method: &'static str,
        endpoint: String,
        body: Option<JsString>,
        extra_headers: Vec<(String, String)>,
        answer: Answer,
    ) -> Result<Option<Value>, Thrown> {
        let url = format!("{}{endpoint}", self.0.base_url);
        let mut headers = self.0.headers.to_vec();
        let typed = extra_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        headers.extend(extra_headers);
        // Markdown is sent verbatim: the API writes the body as the file's content.
        if body.is_some()
            && !typed
            && let Some(header) = headers.iter_mut().find(|(k, _)| k == "Content-Type")
        {
            header.1 = "text/markdown".to_owned();
        }

        let sent: Result<Option<Value>, Thrown> = async {
            // Every call is bounded by the timeout, and uses the certificate agent when set.
            let signal = AbortSignal::timeout(self.0.timeout_ms).map_err(out_of_range)?;
            let init = RequestInit {
                method: Some(method.to_owned()),
                headers,
                body: body.map(|b| FetchBody::Text(b.to_string_lossy())),
                signal: Some(signal),
                manual_redirect: false,
            };
            let response = match &self.0.dispatcher {
                Some(agent) => agent.fetch(&url, init),
                None => self.0.global.fetch(&url, init),
            };
            let response = response.await?;
            if !response.ok() {
                let text = response.text().await.unwrap_or_default();
                return Err(Thrown::error(format!(
                    "Obsidian API {method} {endpoint} failed: {} {} \u{2014} {text}",
                    sb_js::number::number_to_string(response.status),
                    response.status_text,
                )));
            }
            if response.status == 204.0 {
                return Ok(None);
            }
            match answer {
                Answer::Ignored => {
                    let _ = response.text().await;
                    Ok(None)
                }
                Answer::Json => {
                    let text = response.text().await?;
                    Ok(Some(sb_js::json::parse(&text).map_err(js_thrown)?))
                }
            }
        }
        .await;
        if let Err(error) = &sent {
            let mut meta = Meta::new();
            meta.insert("err", thrown_meta(error));
            let _ = get_logger_safe().warn(
                format!("[obsidian-client] request failed: {method} {endpoint}").as_str(),
                Some(meta),
            );
        }
        sent
    }

    async fn send_note(
        self,
        method: &'static str,
        path: String,
        content: JsString,
    ) -> Result<(), Thrown> {
        let encoded = vault_url_path(&path)?;
        let request = self.request(
            method,
            format!("/vault/{encoded}"),
            Some(content),
            Vec::new(),
            Answer::Json,
        );
        start(request).await.map(|_| ())
    }

    /// Write or overwrite a note.
    pub async fn put_note(self, path: String, content: JsString) -> Result<(), AppError> {
        Ok(self.put_note_thrown(path, content).await?)
    }

    /// `put_note` with the error as it was thrown: an `AppError` holds no `cause`.
    pub(super) async fn put_note_thrown(
        self,
        path: String,
        content: JsString,
    ) -> Result<(), Thrown> {
        self.send_note("PUT", path, content).await
    }

    /// Append to the end of a note, creating it when missing. `POST`, not `PUT`, which
    /// replaces the whole file.
    pub async fn append_note(self, path: String, content: JsString) -> Result<(), AppError> {
        Ok(self.send_note("POST", path, content).await?)
    }

    /// Search notes with Obsidian's own fuzzy search: the answer as it came.
    pub async fn search(self, query: JsString) -> Result<Value, AppError> {
        let endpoint = format!("/search/simple/?query={}", encode(&query)?);
        let request = self.request("POST", endpoint, None, Vec::new(), Answer::Json);
        Ok(start(request).await?.unwrap_or(Value::Undefined))
    }

    /// Append at the end of a heading's section: `Parent::Child` for a nested one, leading `#`s
    /// dropped. A 1.x header-targeted `PATCH`, which every plugin version serves.
    pub async fn append_to_heading(
        self,
        path: String,
        heading: JsString,
        content: JsString,
    ) -> Result<(), AppError> {
        let encoded = vault_url_path(&path)?;
        let target = heading_target(&heading);
        let headers = [
            ("Markdown-Patch-Version", "1".to_owned()),
            ("Operation", "append".to_owned()),
            ("Target-Type", "heading".to_owned()),
            ("Target", encode(&target)?),
        ];
        let request = self.request(
            "PATCH",
            format!("/vault/{encoded}"),
            Some(content),
            headers
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
            // A patch answers 200 with the patched note as text.
            Answer::Ignored,
        );
        start(request).await?;
        Ok(())
    }

    /// Whether the API is reachable.
    pub async fn health_check(self) -> bool {
        let request = self.request("GET", "/vault/".to_owned(), None, Vec::new(), Answer::Json);
        start(request).await.is_ok()
    }
}

/// `heading.split('::').map(p => p.trim().replace(/^#+\s*/, '')).join('::')`.
fn heading_target(heading: &JsString) -> JsString {
    let colons = [u16::from(b':'); 2];
    let mut parts = Vec::new();
    let mut rest = heading.units();
    while let Some(at) = rest.windows(2).position(|w| w == colons) {
        parts.push(rest.get(..at).unwrap_or_default());
        rest = rest.get(at + 2..).unwrap_or_default();
    }
    parts.push(rest);
    let mut out = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(&colons);
        }
        let mut part = sb_js::trim_units(part);
        if part.first() == Some(&u16::from(b'#')) {
            while part.first() == Some(&u16::from(b'#')) {
                part = part.get(1..).unwrap_or_default();
            }
            // The part is trimmed already, so only its start has spaces left.
            part = sb_js::trim_units(part);
        }
        out.extend_from_slice(part);
    }
    JsString::from_units(out)
}
