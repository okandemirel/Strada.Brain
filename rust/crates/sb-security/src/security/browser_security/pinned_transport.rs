//! The one address-pinned, hop-by-hop transport (`browser-security.ts`). The socket side,
//! undici's `Agent` and `fetch`, is handed in as a [`PinnedTransport`].

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::whatwg_url::parse_url;
use sb_rt::{AbortSignal, Task, all, race, set_timeout, start, yield_now};

use super::target_policy::{
    ForbiddenTargetError, PublicTargetOptions, ResolvedAddress, ResolvedTarget, TargetResolver,
    TargetUrl, assert_public_target,
};

/// Redirect hops [`fetch_with_policy`] will follow.
pub const POLICY_MAX_REDIRECTS: f64 = 5.0;

/// How long `dispose` lets an Agent drain before it is destroyed.
pub const AGENT_CLOSE_GRACE_MS: f64 = 1000.0;

/// Request headers that carry credentials for one origin.
pub const CROSS_ORIGIN_STRIPPED_HEADERS: [&str; 3] =
    ["authorization", "proxy-authorization", "cookie"];

/// A `Record<string, string>`: every value is a string.
pub type HeaderRecord = Object;

/// True for HTTP statuses whose `Location` header a client would follow.
pub fn is_redirect_status(status: f64) -> bool {
    [301.0, 302.0, 303.0, 307.0, 308.0].contains(&status)
}

// ── The pinned lookup ───────────────────────────────────────────────────────

/// `options` of a `net` lookup call.
#[derive(Clone, Copy, Debug, Default)]
pub struct LookupOptions {
    /// 4 and 6 for `4`/`"IPv4"` and `6`/`"IPv6"`; anything else is no family.
    pub family: Option<u8>,
    pub all: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookupAnswer {
    All(Vec<ResolvedAddress>),
    One(ResolvedAddress),
}

/// The `connect.lookup` of a pinned Agent: it answers only with the vetted addresses.
#[derive(Clone, Debug)]
pub struct PinnedLookup {
    hostname: String,
    pinned: Vec<ResolvedAddress>,
}

impl PinnedLookup {
    pub fn new(target: &ResolvedTarget) -> Self {
        Self {
            hostname: target.hostname.clone(),
            pinned: target.addresses.clone(),
        }
    }

    /// The error has `code` `ENOTFOUND`.
    pub fn lookup(&self, hostname: &str, options: LookupOptions) -> Result<LookupAnswer, AppError> {
        let refuse = |message: String| {
            let mut error = AppError::new(message);
            error.code = Some("ENOTFOUND".to_owned());
            Err(error)
        };
        if sb_js::to_lower_case(hostname) != self.hostname {
            return refuse(format!(
                "Refusing to connect to unvetted host \"{hostname}\""
            ));
        }
        let family = options.family.filter(|family| matches!(family, 4 | 6));
        let candidates: Vec<ResolvedAddress> = self
            .pinned
            .iter()
            .filter(|a| family.is_none_or(|family| a.family == family))
            .cloned()
            .collect();
        let Some(first) = candidates.first().cloned() else {
            let family = family.map_or_else(|| "any".to_owned(), |f| f.to_string());
            return refuse(format!(
                "No vetted address of family {family} for \"{hostname}\""
            ));
        };
        Ok(if options.all {
            LookupAnswer::All(candidates)
        } else {
            LookupAnswer::One(first)
        })
    }
}

// ── The collaborator ────────────────────────────────────────────────────────

/// An undici `Agent`.
pub trait DispatchAgent {
    fn close(&self) -> Task<Result<(), AppError>>;
    fn destroy(&self) -> Task<Result<(), AppError>>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum FetchBody {
    Bytes(Rc<[u8]>),
    Text(String),
}

/// The second argument of `fetch`.
#[derive(Clone)]
pub struct FetchRequest {
    pub signal: Option<AbortSignal>,
    pub method: String,
    pub headers: HeaderRecord,
    pub body: Option<FetchBody>,
    pub redirect: &'static str,
    pub dispatcher: Rc<dyn DispatchAgent>,
}

/// `response.headers`.
pub trait ResponseHeaders {
    /// `headers.get(name)`.
    fn get(&self, name: &str) -> Option<String>;
    /// `headers.getSetCookie()`; `None` where there is no such method.
    fn get_set_cookie(&self) -> Option<Vec<String>>;
}

/// `response.body`.
pub trait ResponseBody {
    fn cancel(&self) -> Task<Result<(), AppError>>;
}

#[derive(Clone)]
pub struct FetchResponse {
    pub status: f64,
    pub headers: Rc<dyn ResponseHeaders>,
    pub body: Option<Rc<dyn ResponseBody>>,
    /// The transport's own response, for the caller that reads the body.
    pub source: Option<Rc<dyn Any>>,
}

/// `undici`: `new Agent({ connect: { lookup } })` and `fetch`.
pub trait PinnedTransport {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent>;
    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>>;
}

// ── The transport ───────────────────────────────────────────────────────────

/// `pinnedDispatcher`: an Agent that connects only to the addresses just vetted.
pub fn pinned_dispatcher(
    transport: &dyn PinnedTransport,
    target: &ResolvedTarget,
) -> Rc<dyn DispatchAgent> {
    transport.agent(PinnedLookup::new(target))
}

/// Graceful `close`, and `destroy` when that has not returned within the grace.
async fn close_agent(agent: Rc<dyn DispatchAgent>) {
    let grace: Task<Result<bool, AppError>> = Task::pending();
    let timer = {
        let grace = grace.clone();
        set_timeout(AGENT_CLOSE_GRACE_MS, move || grace.settle(Ok(true)))
    };
    timer.unref();
    let closing = agent.close();
    let closed = start(async move { closing.await.map(|()| false) });
    let outcome = race(vec![closed, grace]).await.value;
    let failed = match outcome {
        Ok(true) => agent.destroy().await.is_err(),
        Ok(false) => false,
        Err(_) => true,
    };
    if failed {
        let destroying = agent.destroy();
        // `.catch(() => undefined)`
        let _ = start(async move { destroying.await.is_ok() }).await;
    }
    timer.clear();
}

/// The `dispose` of one `fetchWithPolicy` call. Safe to call more than once.
#[derive(Clone, Default)]
pub struct Dispose(Rc<RefCell<Vec<Rc<dyn DispatchAgent>>>>);

impl Dispose {
    /// Closes every per-hop Agent.
    pub async fn dispose(self) {
        let agents = std::mem::take(&mut *self.0.borrow_mut());
        let closing = agents
            .into_iter()
            .map(|agent| {
                let closed = start(close_agent(agent));
                // `.catch(() => undefined)`
                start(async move { closed.await })
            })
            .collect();
        all(closing).await;
    }
}

/// Cancels a response body that will not be read.
pub async fn discard_body(body: Option<Rc<dyn ResponseBody>>) {
    match body {
        // Already consumed or already cancelled: nothing to release.
        Some(body) => {
            let _ = body.cancel().await;
        }
        None => yield_now().await,
    }
}

/// `headers` without the credential headers, matched case-insensitively.
pub fn strip_credential_headers(headers: &HeaderRecord) -> HeaderRecord {
    let mut kept = Object::new();
    for (name, value) in headers.iter() {
        let lower = sb_js::to_lower_case(&name.to_string_lossy());
        // `kept["__proto__"] = value` makes no property.
        if !CROSS_ORIGIN_STRIPPED_HEADERS.contains(&lower.as_str()) && *name != "__proto__" {
            kept.insert(name.clone(), value.clone());
        }
    }
    kept
}

/// Every `Set-Cookie` header of a response, one entry each.
pub fn set_cookies_of(headers: &dyn ResponseHeaders) -> Vec<String> {
    if let Some(all) = headers.get_set_cookie() {
        return all;
    }
    headers
        .get("set-cookie")
        .filter(|single| !single.is_empty())
        .into_iter()
        .collect()
}

/// What `hopHeaders` is told about the request as it will be sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Hop {
    pub method: String,
    pub redirect_count: f64,
}

pub type OnHop = Rc<dyn Fn(&str) -> Result<(), AppError>>;
pub type HopHeaders = Rc<dyn Fn(&str, Hop) -> Task<Result<Option<HeaderRecord>, AppError>>>;
pub type OnSetCookie = Rc<dyn Fn(&str, Vec<String>) -> Task<Result<(), AppError>>>;

#[derive(Clone, Default)]
pub struct FetchWithPolicyOptions {
    pub signal: Option<AbortSignal>,
    pub method: Option<String>,
    pub headers: Option<HeaderRecord>,
    pub body: Option<FetchBody>,
    pub resolver: Option<TargetResolver>,
    /// Defaults to [`POLICY_MAX_REDIRECTS`].
    pub max_redirects: Option<f64>,
    /// Called with every hop URL before it is resolved; an error refuses the hop.
    pub on_hop: Option<OnHop>,
    /// Headers for one hop, merged over `headers` after the cross-origin strip.
    pub hop_headers: Option<HopHeaders>,
    /// Called with every hop's `Set-Cookie` headers before the next hop is requested.
    pub on_set_cookie: Option<OnSetCookie>,
}

#[derive(Clone)]
pub struct PolicyFetchResult {
    pub response: FetchResponse,
    /// URL the final response came from.
    pub final_url: String,
    pub dispose: Dispose,
}

/// What `fetchWithPolicy` throws.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum FetchError {
    #[error(transparent)]
    Forbidden(#[from] ForbiddenTargetError),
    /// Anything else, a callback's or the transport's own error among them.
    #[error("{}", .0.message)]
    Thrown(AppError),
}

impl From<AppError> for FetchError {
    fn from(error: AppError) -> Self {
        FetchError::Thrown(error)
    }
}

fn named(name: &str, message: String) -> AppError {
    let mut error = AppError::new(message);
    error.name = name.to_owned();
    error
}

fn invalid_url() -> AppError {
    let mut error = named("TypeError", "Invalid URL".to_owned());
    error.code = Some("ERR_INVALID_URL".to_owned());
    error
}

/// Requests `initial_url`, following redirects by hand: every hop is vetted by
/// [`assert_public_target`] immediately before its request and its connection is pinned to the
/// vetted addresses. Credential headers are dropped for good at the first change of origin.
pub async fn fetch_with_policy(
    transport: Rc<dyn PinnedTransport>,
    initial_url: String,
    options: FetchWithPolicyOptions,
) -> Result<PolicyFetchResult, FetchError> {
    let agents = Dispose::default();
    match follow(transport, initial_url, options, agents.clone()).await {
        Ok(result) => Ok(result),
        Err(error) => {
            start(agents.dispose()).await;
            Err(error)
        }
    }
}

/// The body of the `try`.
async fn follow(
    transport: Rc<dyn PinnedTransport>,
    initial_url: String,
    options: FetchWithPolicyOptions,
    agents: Dispose,
) -> Result<PolicyFetchResult, FetchError> {
    let policy = PublicTargetOptions {
        resolver: options.resolver.clone(),
    };
    let max_redirects = options.max_redirects.unwrap_or(POLICY_MAX_REDIRECTS);

    let mut current_url = initial_url;
    let mut method = options.method.clone().unwrap_or_else(|| "GET".to_owned());
    let mut body = options.body.clone();
    let mut carried = options.headers.clone().unwrap_or_default();
    let mut previous_origin: Option<String> = None;
    let mut hop = 0.0;
    while hop <= max_redirects {
        if let Some(on_hop) = &options.on_hop {
            on_hop(&current_url)?;
        }
        let target = start(vet(current_url.clone(), policy.clone())).await?;
        let agent = pinned_dispatcher(transport.as_ref(), &target);
        agents.0.borrow_mut().push(agent.clone());

        // An origin change drops the caller's credentials for good.
        let origin = parse_url(&current_url, None)
            .ok_or_else(invalid_url)?
            .origin;
        if previous_origin.as_ref().is_some_and(|p| *p != origin) {
            carried = strip_credential_headers(&carried);
        }
        previous_origin = Some(origin);
        let per_hop = match &options.hop_headers {
            Some(hop_headers) => {
                hop_headers(
                    &current_url,
                    Hop {
                        method: method.clone(),
                        redirect_count: hop,
                    },
                )
                .await?
            }
            None => {
                yield_now().await;
                None
            }
        };
        let mut headers = carried.clone();
        for (name, value) in per_hop.iter().flat_map(Object::iter) {
            headers.insert(name.clone(), Value::clone(value));
        }

        let response = transport
            .fetch(
                &current_url,
                FetchRequest {
                    signal: options.signal.clone(),
                    method: method.clone(),
                    headers,
                    body: body.clone(),
                    redirect: "manual",
                    dispatcher: agent,
                },
            )
            .await?;

        // Every hop's cookies reach the caller's jar, scoped to this hop's URL.
        if let Some(on_set_cookie) = &options.on_set_cookie {
            let cookies = set_cookies_of(response.headers.as_ref());
            if !cookies.is_empty() {
                on_set_cookie(&current_url, cookies).await?;
            }
        }

        let location = is_redirect_status(response.status)
            .then(|| response.headers.get("location"))
            .flatten()
            .filter(|location| !location.is_empty());
        let Some(location) = location else {
            return Ok(PolicyFetchResult {
                response,
                final_url: current_url,
                dispose: agents,
            });
        };
        start(discard_body(response.body.clone())).await;
        current_url = parse_url(&location, Some(&current_url))
            .ok_or_else(invalid_url)?
            .href;
        // 303, and 301/302 on POST, become GET without a body (RFC 9110 §15.4).
        if response.status == 303.0
            || ((response.status == 301.0 || response.status == 302.0) && method == "POST")
        {
            method = "GET".to_owned();
            body = None;
        }
        hop += 1.0;
    }
    Err(FetchError::Thrown(named(
        "Error",
        format!(
            "Too many redirects (more than {}).",
            number_to_string(max_redirects)
        ),
    )))
}

async fn vet(
    url: String,
    options: PublicTargetOptions,
) -> Result<ResolvedTarget, ForbiddenTargetError> {
    assert_public_target(TargetUrl::Text(&url), options).await
}
