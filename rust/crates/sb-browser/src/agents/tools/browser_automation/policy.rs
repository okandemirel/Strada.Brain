//! The network policy: every request the browser context makes is held to the resolved-target
//! policy, documents and credentialed sub-resources are fetched hop by hop over the pinned
//! transport, WebSockets are refused and every frame navigation is checked again.

use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_rt::{AbortController, AbortReason, set_timeout, start};
use sb_security::security::browser_security::{
    Dispose, FetchBody, FetchResponse, FetchWithPolicyOptions, Hop, HopHeaders, OnSetCookie,
    PinnedTransport, PublicTargetOptions, TargetResolver, TargetUrl, assert_public_target,
    discard_body, fetch_with_policy,
};

use super::cookies::{CookieRequestContext, cookie_header_for, parse_set_cookie};
use super::credentials::{OriginCredentials, credential_headers_for_request, origin_of};
use super::error::{
    BrowserError, CrossOriginRedirectError, SameOriginRedirectError, VettedDocument,
};
use super::fetch_body::{
    MB_IN_BYTES, SUBRESOURCE_MAX_SPOOL_BYTES, is_document_request, net_response, normalize_url,
    read_bounded, read_for_delivery, relative_base_of, scheme_of,
};
use super::host::{
    Fulfillment, Headers, PolicyContext, PolicyPage, PolicyRoute, Reply, RouteHandler,
};

/// The context option the policy requires: service-worker requests do not reach `context.route`.
pub const POLICY_CONTEXT_SERVICE_WORKERS: &str = "block";

/// Schemes that never touch the network from the browser; nothing to resolve.
const NON_NETWORK_SCHEMES: [&str; 3] = ["about:", "blob:", "data:"];

/// Bound on one document fetch through the pinned transport (all redirect hops).
const DOCUMENT_FETCH_TIMEOUT_MS: f64 = 30_000.0;

/// Largest document body the fulfil path buffers.
const DOCUMENT_MAX_BYTES: f64 = 32.0 * MB_IN_BYTES;

/// The largest credentialed sub-resource body kept in memory; past it the body is spooled.
const SUBRESOURCE_MAX_BYTES: f64 = 32.0 * MB_IN_BYTES;

/// Request headers the browser sets that must not be forwarded by the pinned transport.
const DOCUMENT_REQUEST_HEADERS_DROPPED: [&str; 9] = [
    "accept-encoding",
    "connection",
    "content-length",
    "cookie",
    "host",
    "keep-alive",
    "proxy-connection",
    "transfer-encoding",
    "upgrade",
];

/// Response headers that describe the wire form no longer delivered. `Set-Cookie` is applied to
/// the context's jar per hop instead.
const DOCUMENT_RESPONSE_HEADERS_DROPPED: [&str; 6] = [
    "content-encoding",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "set-cookie",
];

/// Resource types the browser resolves nothing against.
const BASE_INSENSITIVE_RESOURCE_TYPES: [&str; 7] = [
    "image",
    "font",
    "media",
    "xhr",
    "fetch",
    "eventsource",
    "ping",
];

/// Methods a refused credentialed sub-resource may be re-issued with.
const REPLAYABLE_SUBRESOURCE_METHODS: [&str; 2] = ["GET", "HEAD"];

pub type OnForbidden = Rc<dyn Fn(String, String) -> Reply<()>>;
pub type OnBlocked = Rc<dyn Fn(&str, &str)>;

pub struct NetworkPolicyOptions {
    /// What `undici` is to the original.
    pub transport: Rc<dyn PinnedTransport>,
    /// Defaults to `dns.lookup`.
    pub resolver: Option<TargetResolver>,
    /// The agent's credentials for ONE origin, read fresh on every request.
    pub origin_credentials: Option<Rc<dyn Fn() -> Option<OriginCredentials>>>,
    /// A frame has navigated to a forbidden destination.
    pub on_forbidden_navigation: OnForbidden,
    /// A sub-resource's redirect chain contains a forbidden hop. Defaults to
    /// `on_forbidden_navigation`.
    pub on_forbidden_redirect: Option<OnForbidden>,
    /// Called for every aborted request: URL and reason.
    pub on_blocked_request: Option<OnBlocked>,
    /// A document's redirect chain ended on another origin: URL and final URL.
    pub on_cross_origin_redirect: Option<OnBlocked>,
    /// A document's redirect chain ended on another URL of the same origin.
    #[allow(clippy::type_complexity)]
    pub on_same_origin_redirect: Option<Rc<dyn Fn(&str, &str, Option<VettedDocument>)>>,
    /// A response kept by a previous `on_same_origin_redirect` for exactly this URL.
    #[allow(clippy::type_complexity)]
    pub take_vetted_document: Option<Rc<dyn Fn(&str) -> Option<VettedDocument>>>,
    pub on_blocked_web_socket: Option<Rc<dyn Fn(&str)>>,
    /// Bound on one document fetch (all hops).
    pub document_timeout_ms: Option<f64>,
}

impl NetworkPolicyOptions {
    pub fn new(transport: Rc<dyn PinnedTransport>, on_forbidden_navigation: OnForbidden) -> Self {
        Self {
            transport,
            resolver: None,
            origin_credentials: None,
            on_forbidden_navigation,
            on_forbidden_redirect: None,
            on_blocked_request: None,
            on_cross_origin_redirect: None,
            on_same_origin_redirect: None,
            take_vetted_document: None,
            on_blocked_web_socket: None,
            document_timeout_ms: None,
        }
    }

    fn blocked(&self, url: &str, reason: &str) {
        if let Some(on_blocked) = &self.on_blocked_request {
            on_blocked(url, reason);
        }
    }

    fn credentials(&self) -> Option<OriginCredentials> {
        self.origin_credentials.as_ref().and_then(|read| read())
    }

    fn policy_options(&self) -> PublicTargetOptions {
        PublicTargetOptions {
            resolver: self.resolver.clone(),
        }
    }
}

async fn assert_public(url: String, options: PublicTargetOptions) -> Result<(), BrowserError> {
    assert_public_target(TargetUrl::Text(&url), options).await?;
    Ok(())
}

/// May the final response of a same-origin redirect chain be delivered AT the requested URL?
fn may_flatten_redirect(requested_url: &str, final_url: &str, resource_type: &str) -> bool {
    relative_base_of(final_url) == relative_base_of(requested_url)
        || BASE_INSENSITIVE_RESOURCE_TYPES.contains(&resource_type)
}

/// `record[name] = value`; `__proto__` makes no property.
fn set_header(record: &mut Object, name: &str, value: &str) {
    if name != "__proto__" {
        record.insert(name, Value::String(value.into()));
    }
}

fn header<'a>(record: &'a Object, name: &str) -> Option<String> {
    match record.get(name)? {
        Value::String(value) => Some(value.to_string_lossy()),
        _ => None,
    }
}

fn response_headers(response: &FetchResponse) -> Headers {
    net_response(response).map_or_else(Vec::new, |response| {
        response
            .headers
            .entries()
            .into_iter()
            .filter(|(name, _)| {
                !DOCUMENT_RESPONSE_HEADERS_DROPPED
                    .contains(&sb_js::to_lower_case(name).as_str())
            })
            .fold(Vec::new(), |mut record: Headers, (name, value)| {
                // A record holds one value of a name.
                match record.iter_mut().find(|(n, _)| *n == name) {
                    Some(entry) => entry.1 = value,
                    None => record.push((name, value)),
                }
                record
            })
    })
}

/// The `hopHeaders` of one fetch: the jar's cookies for that hop, then `extra(hop_url)`.
fn hop_headers(
    context: Rc<dyn PolicyContext>,
    cookie_context: CookieRequestContext,
    extra: Rc<dyn Fn(&str) -> Option<Object>>,
) -> HopHeaders {
    Rc::new(move |hop_url: &str, hop: Hop| {
        let context = context.clone();
        let extra = extra.clone();
        let hop_url = hop_url.to_owned();
        let mut cookie_context = cookie_context.clone();
        cookie_context.method = hop.method;
        start(async move {
            let cookie = start(cookie_header_for(context, hop_url.clone(), cookie_context))
                .await
                .map_err(app_error)?;
            let mut headers = cookie.unwrap_or_default();
            for (name, value) in extra(&hop_url).iter().flat_map(Object::iter) {
                headers.insert(name.clone(), value.clone());
            }
            Ok(Some(headers))
        })
    })
}

fn app_error(error: BrowserError) -> sb_contracts::AppError {
    match error {
        BrowserError::Thrown(error) => error,
        other => sb_contracts::AppError::new(other.to_string()),
    }
}

/// The `onSetCookie` of one fetch: every hop's cookies land in the jar, scoped to that hop.
fn on_set_cookie(context: Rc<dyn PolicyContext>) -> OnSetCookie {
    Rc::new(move |hop_url: &str, set_cookies: Vec<String>| {
        let context = context.clone();
        let parsed: Vec<_> = set_cookies
            .iter()
            .filter_map(|header| parse_set_cookie(header, hop_url))
            .collect();
        start(async move {
            if !parsed.is_empty() {
                context.add_cookies(parsed).await?;
            }
            Ok(())
        })
    })
}

/// The timer and Agents of one fetch: `finally { clearTimeout(timer); await dispose?.() }`.
struct Bounded {
    controller: AbortController,
    timer: sb_rt::TimerHandle,
}

impl Bounded {
    fn new(options: &NetworkPolicyOptions) -> Self {
        let controller = AbortController::new();
        let abort = AbortController::clone(&controller);
        let timer = set_timeout(
            options
                .document_timeout_ms
                .unwrap_or(DOCUMENT_FETCH_TIMEOUT_MS),
            move || abort.abort(AbortReason::Aborted),
        );
        timer.unref();
        Self { controller, timer }
    }

    async fn finish(self, dispose: Option<Dispose>) {
        self.timer.clear();
        if let Some(dispose) = dispose {
            start(dispose.dispose()).await;
        }
    }
}

/// A sub-resource that carries the agent's credentials is fetched by the same hop-by-hop
/// transport the documents use, and the route is fulfilled with the result: a `continue`
/// override would ride along on the redirects Chromium follows by itself.
///
/// True when the route was answered here, false when the caller should continue the request
/// without credentials.
async fn fulfill_credentialed_subresource(
    context: Rc<dyn PolicyContext>,
    route: Rc<dyn PolicyRoute>,
    options: Rc<NetworkPolicyOptions>,
    credentials: OriginCredentials,
    wire_headers: Object,
) -> Result<bool, BrowserError> {
    let request = route.request();
    let requested_url = request.url();
    let method = request.method();
    let mut headers = Object::new();
    for (name, value) in wire_headers.iter() {
        let lower = sb_js::to_lower_case(&name.to_string_lossy());
        if !DOCUMENT_REQUEST_HEADERS_DROPPED.contains(&lower.as_str()) {
            headers.insert(name.clone(), value.clone());
        }
    }
    let fetch_site = header(&wire_headers, "sec-fetch-site");
    let Some(scoped) = credential_headers_for_request(
        Some(&credentials),
        &requested_url,
        fetch_site.as_deref(),
    ) else {
        return Ok(false);
    };
    let cookie_context = CookieRequestContext {
        requested_url: requested_url.clone(),
        method: method.clone(),
        // A sub-resource is never a top-level navigation, whatever it says.
        top_level_navigation: false,
        sec_fetch_site: fetch_site.filter(|site| !site.is_empty()),
    };
    let bounded = Bounded::new(&options);
    let mut dispose = None;
    let outcome: Result<bool, BrowserError> = async {
        let origin = credentials.origin.clone();
        let fetched = start(fetch_with_policy(
            options.transport.clone(),
            requested_url.clone(),
            FetchWithPolicyOptions {
                signal: Some(bounded.controller.signal().clone()),
                method: Some(method.clone()),
                headers: Some(headers),
                body: request.post_data_buffer().map(FetchBody::Bytes),
                resolver: options.resolver.clone(),
                // The credential, and ONLY on its own origin.
                hop_headers: Some(hop_headers(
                    context.clone(),
                    cookie_context,
                    Rc::new(move |hop_url| (origin_of(hop_url) == origin).then(|| scoped.clone())),
                )),
                on_set_cookie: Some(on_set_cookie(context.clone())),
                ..FetchWithPolicyOptions::default()
            },
        ))
        .await?;
        dispose = Some(fetched.dispose.clone());
        let response = fetched.response;
        if origin_of(&fetched.final_url) != origin_of(&requested_url) {
            start(discard_body(response.body.clone())).await;
            options.blocked(
                &requested_url,
                &format!(
                    "credential-bearing sub-resource redirected to another origin ({}); refetched without credentials",
                    fetched.final_url
                ),
            );
            return Ok(false);
        }
        // A same-origin redirect that moves the directory cannot be delivered at the requested
        // URL. Checked BEFORE the body is read.
        if normalize_url(&fetched.final_url) != normalize_url(&requested_url)
            && !may_flatten_redirect(&requested_url, &fetched.final_url, &request.resource_type())
        {
            start(discard_body(response.body.clone())).await;
            options.blocked(
                &requested_url,
                &format!(
                    "credential-bearing {} redirected to another directory of the same origin ({}); its relative references would resolve against {} instead of {}, so it was refetched without credentials",
                    request.resource_type(),
                    fetched.final_url,
                    relative_base_of(&requested_url),
                    relative_base_of(&fetched.final_url)
                ),
            );
            return Ok(false);
        }
        let headers = response_headers(&response);
        let content_type = response.headers.get("content-type");
        let status = response.status;
        let delivery = start(read_for_delivery(
            response,
            SUBRESOURCE_MAX_BYTES,
            SUBRESOURCE_MAX_SPOOL_BYTES,
        ))
        .await?;
        let fulfillment = match delivery.path.clone() {
            Some(path) => Fulfillment {
                status,
                headers,
                body: None,
                path: Some(path),
                // Playwright derives the content type from the spool file's name when it is
                // not told otherwise, and that derivation overwrites `headers`.
                content_type: Some(
                    content_type.unwrap_or_else(|| "application/octet-stream".to_owned()),
                ),
            },
            None => Fulfillment {
                status,
                headers,
                body: Some(delivery.body.clone().unwrap_or_else(|| Rc::from([]))),
                ..Fulfillment::default()
            },
        };
        let fulfilled = route.fulfill(fulfillment).await;
        // The spool is removed once fulfil has read it.
        std::future::ready(drop(delivery)).await;
        fulfilled?;
        Ok(true)
    }
    .await;
    let answer = match outcome {
        Ok(answer) => Ok(answer),
        Err(BrowserError::Forbidden(error)) => Err(BrowserError::Forbidden(error)),
        // Too large to buffer, or the transport failed: the caller re-issues it through the
        // browser without credentials.
        Err(error) => {
            options.blocked(
                &requested_url,
                &format!(
                    "credential-bearing sub-resource not fetched under the policy ({error}); refetched without credentials"
                ),
            );
            Ok(false)
        }
    };
    bounded.finish(dispose).await;
    answer
}

/// Performs the navigation request over the pinned transport and fulfils the route with the
/// vetted response.
async fn fulfill_document_under_policy(
    context: Rc<dyn PolicyContext>,
    route: Rc<dyn PolicyRoute>,
    options: Rc<NetworkPolicyOptions>,
) -> Result<(), BrowserError> {
    let request = route.request();
    let requested_url = request.url();
    let mut headers = Object::new();
    let mut wire_headers = Object::new();
    // allHeaders() is the wire set; the Cookie header itself is dropped and rebuilt per hop.
    for (name, value) in request.all_headers().await? {
        let lower = sb_js::to_lower_case(&name);
        set_header(&mut wire_headers, &lower, &value);
        if !DOCUMENT_REQUEST_HEADERS_DROPPED.contains(&lower.as_str()) {
            set_header(&mut headers, &name, &value);
        }
    }
    // The request context the SameSite rules need; without these headers the request is taken
    // as the tool's own goto.
    let fetch_dest = header(&wire_headers, "sec-fetch-dest");
    let fetch_site = header(&wire_headers, "sec-fetch-site");
    let cookie_context = CookieRequestContext {
        requested_url: requested_url.clone(),
        method: request.method(),
        top_level_navigation: request.is_navigation_request()
            && fetch_dest.is_none_or(|dest| dest == "document"),
        sec_fetch_site: fetch_site.clone().filter(|site| !site.is_empty()),
    };
    // The credentials are added per HOP, so that a request to any other origin never holds them.
    let credentials = options.credentials();
    let scoped = credential_headers_for_request(
        credentials.as_ref(),
        &requested_url,
        fetch_site.as_deref(),
    );
    let for_hop: Rc<dyn Fn(&str) -> Option<Object>> = Rc::new(move |hop_url| {
        let scoped = scoped.as_ref()?;
        (origin_of(hop_url) == credentials.as_ref()?.origin).then(|| scoped.clone())
    });
    let bounded = Bounded::new(&options);
    let mut dispose = None;
    let outcome: Result<(), BrowserError> = async {
        let fetched = start(fetch_with_policy(
            options.transport.clone(),
            requested_url.clone(),
            FetchWithPolicyOptions {
                signal: Some(bounded.controller.signal().clone()),
                method: Some(request.method()),
                headers: Some(headers),
                body: request.post_data_buffer().map(FetchBody::Bytes),
                resolver: options.resolver.clone(),
                // The Lax rule uses the CURRENT hop's method.
                hop_headers: Some(hop_headers(context.clone(), cookie_context, for_hop)),
                on_set_cookie: Some(on_set_cookie(context.clone())),
                ..FetchWithPolicyOptions::default()
            },
        ))
        .await?;
        dispose = Some(fetched.dispose.clone());
        let response = fetched.response;
        // Fulfil only what belongs to the requested URL: `fulfill` cannot change the page's URL.
        if normalize_url(&fetched.final_url) != normalize_url(&requested_url) {
            if origin_of(&fetched.final_url) != origin_of(&requested_url) {
                start(discard_body(response.body.clone())).await;
                return Err(CrossOriginRedirectError {
                    requested_url: requested_url.clone(),
                    final_url: fetched.final_url,
                }
                .into());
            }
            // This chain already SPENT the destination: keep the response for the restart.
            let document = match start(build_document(response.clone())).await {
                Ok(document) => Some(document),
                // Too large to buffer: report the redirect anyway; the restart refetches.
                Err(_) => {
                    start(discard_body(response.body.clone())).await;
                    None
                }
            };
            return Err(SameOriginRedirectError {
                requested_url: requested_url.clone(),
                final_url: fetched.final_url,
                document,
            }
            .into());
        }
        let document = start(build_document(response)).await?;
        route.fulfill(document).await?;
        Ok(())
    }
    .await;
    bounded.finish(dispose).await;
    outcome
}

async fn build_document(response: FetchResponse) -> Result<VettedDocument, BrowserError> {
    let headers = response_headers(&response);
    let status = response.status;
    let body = start(read_bounded(response, DOCUMENT_MAX_BYTES)).await?;
    Ok(Fulfillment {
        status,
        headers,
        body: Some(body),
        ..Fulfillment::default()
    })
}

/// The handler of the `**/*` route.
async fn handle_route(
    context: Rc<dyn PolicyContext>,
    route: Rc<dyn PolicyRoute>,
    options: Rc<NetworkPolicyOptions>,
) -> Result<(), sb_contracts::AppError> {
    let request = route.request();
    let url = request.url();
    if NON_NETWORK_SCHEMES.contains(&scheme_of(&url).as_str()) {
        return route.continue_().await;
    }
    if let Err(error) = start(assert_public(url.clone(), options.policy_options())).await {
        options.blocked(&url, &error.to_string());
        let _ = route.abort("blockedbyclient").await;
        return Ok(());
    }
    if !is_document_request(request.as_ref()) {
        // A sub-resource of the credential origin is fetched through the policy transport;
        // everything else continues untouched.
        if let Some(credentials) = options.credentials()
            && origin_of(&url) == credentials.origin
        {
            let mut wire = Object::new();
            for (name, value) in request.all_headers().await? {
                set_header(&mut wire, &sb_js::to_lower_case(&name), &value);
            }
            let site = header(&wire, "sec-fetch-site");
            if credential_headers_for_request(Some(&credentials), &url, site.as_deref()).is_some()
            {
                match start(fulfill_credentialed_subresource(
                    context.clone(),
                    route.clone(),
                    options.clone(),
                    credentials,
                    wire,
                ))
                .await
                {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(error) => {
                        options.blocked(&url, &error.to_string());
                        let _ = route.abort("blockedbyclient").await;
                        return Ok(());
                    }
                }
                // A safe method is re-issued by the browser WITHOUT the credentials; an unsafe
                // one is not replayed at all.
                if !REPLAYABLE_SUBRESOURCE_METHODS.contains(&request.method().as_str()) {
                    options.blocked(
                        &url,
                        "credential-bearing sub-resource with an unsafe method was not delivered under the policy",
                    );
                    let _ = route.abort("failed").await;
                    return Ok(());
                }
            }
        }
        return route.continue_().await;
    }
    // Documents are fetched hop by hop under the policy and fulfilled.
    let outcome: Result<(), BrowserError> = async {
        // A refused same-origin redirect already fetched THIS URL and kept the response.
        let kept = options
            .take_vetted_document
            .as_ref()
            .and_then(|take| take(&url));
        if let Some(kept) = kept {
            route.fulfill(kept).await?;
            return Ok(());
        }
        start(fulfill_document_under_policy(
            context.clone(),
            route.clone(),
            options.clone(),
        ))
        .await
    }
    .await;
    let Err(error) = outcome else { return Ok(()) };
    let reason = error.to_string();
    let code = match &error {
        BrowserError::Forbidden(_) => {
            options.blocked(&url, &reason);
            "blockedbyclient"
        }
        BrowserError::CrossOrigin(redirect) => {
            options.blocked(&url, &reason);
            if let Some(on_redirect) = &options.on_cross_origin_redirect {
                on_redirect(&url, &redirect.final_url);
            }
            "blockedbyclient"
        }
        BrowserError::SameOrigin(redirect) => {
            options.blocked(&url, &reason);
            if let Some(on_redirect) = &options.on_same_origin_redirect {
                on_redirect(&url, &redirect.final_url, redirect.document.clone());
            }
            "blockedbyclient"
        }
        BrowserError::Thrown(_) => "failed",
    };
    let _ = route.abort(code).await;
    Ok(())
}

/// Installs the resolved-target policy on a browser context.
pub async fn install_network_policy(
    context: Rc<dyn PolicyContext>,
    page: Rc<dyn PolicyPage>,
    options: NetworkPolicyOptions,
) -> Result<(), sb_contracts::AppError> {
    let options = Rc::new(options);

    let handler: RouteHandler = {
        let context = Rc::downgrade(&context);
        let options = options.clone();
        Rc::new(move |route| {
            let (context, options) = (context.upgrade(), options.clone());
            start(async move {
                match context {
                    Some(context) => handle_route(context, route, options).await,
                    None => Ok(()),
                }
            })
        })
    };
    context.route("**/*", handler).await?;

    // WebSockets bypass `route`; refuse them all.
    let web_sockets = options.clone();
    context
        .route_web_socket(
            "**/*",
            Rc::new(move |ws| {
                if let Some(on_blocked) = &web_sockets.on_blocked_web_socket {
                    on_blocked(&ws.url());
                }
                let closing = ws.close(
                    1008.0,
                    "WebSocket connections are blocked by the network policy",
                );
                start(async move {
                    let _ = closing.await;
                    Ok(())
                })
            }),
        )
        .await?;

    // Sub-resources, after the fact: redirect hops never reach the route handler, so the chain
    // is inspected when the response arrives.
    let responses = options.clone();
    context.on_response(Rc::new(move |response| {
        let mut hops = Vec::new();
        let mut request = response.request();
        while let Some(previous) = request.redirected_from() {
            hops.push(request.url());
            request = previous;
        }
        if hops.is_empty() {
            return;
        }
        let options = responses.clone();
        start(async move {
            for hop in hops {
                if NON_NETWORK_SCHEMES.contains(&scheme_of(&hop).as_str()) {
                    continue;
                }
                if let Err(error) =
                    start(assert_public(hop.clone(), options.policy_options())).await
                {
                    let on_forbidden = options
                        .on_forbidden_redirect
                        .as_ref()
                        .unwrap_or(&options.on_forbidden_navigation);
                    let _ = on_forbidden(hop, error.to_string()).await;
                    return;
                }
            }
        });
    }));

    // The recheck belongs to every page in the context, not only the first.
    let attach: Rc<dyn Fn(Rc<dyn PolicyPage>)> = Rc::new(move |target: Rc<dyn PolicyPage>| {
        let options = options.clone();
        target.on_frame_navigated(Rc::new(move |url: String| {
            if url.is_empty() || NON_NETWORK_SCHEMES.contains(&scheme_of(&url).as_str()) {
                return;
            }
            let options = options.clone();
            let checked = start(assert_public(url.clone(), options.policy_options()));
            start(async move {
                if let Err(error) = checked.await {
                    let _ = (options.on_forbidden_navigation)(url, error.to_string()).await;
                }
            });
        }));
    });
    attach(page);
    context.on_page(attach);
    Ok(())
}
