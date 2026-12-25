//! Unity Asset Store, account-level ("My Assets") access from the headless path.
//!
//! Catalog search needs no sign-in. Purchases and download information need the refresh
//! token that the one-time Unity Link step wrote (see [`super::unity_link_runner`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, path};
use sb_log::{Meta, get_logger_safe};
use sb_net::net::{Client, Fetch, RequestInit, Response};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::common::rename::FsError;
use sb_rt::{AbortSignal, Task, date_now, start, yield_now};
use sb_security::security::browser_security::FetchBody;

use super::tool_input::{fs_thrown, js, text_of, thrown, type_error};
use crate::assets_local::machine;
use crate::fsx;

/// The link file's record, as it was read: the key order and any further keys are what is
/// written back. Clones share it, as references to one object do.
#[derive(Clone, Debug, Default)]
pub struct UnityAssetStoreLink(Rc<RefCell<Object>>);

impl UnityAssetStoreLink {
    #[must_use]
    pub fn from_object(object: Object) -> Self {
        Self(Rc::new(RefCell::new(object)))
    }

    /// `linked_at`: epoch ms of when the link was made.
    #[must_use]
    pub fn new(
        refresh_token: &str,
        identity_host: &str,
        packages_host: &str,
        client_secret: &str,
        linked_at: f64,
    ) -> Self {
        let mut object = Object::new();
        for (key, value) in [
            ("refreshToken", refresh_token),
            ("identityHost", identity_host),
            ("packagesHost", packages_host),
            ("clientSecret", client_secret),
        ] {
            object.insert(key, Value::String(js(value)));
        }
        object.insert("linkedAt", Value::Number(linked_at));
        Self::from_object(object)
    }

    #[must_use]
    pub fn object(&self) -> Object {
        self.0.borrow().clone()
    }

    fn text(&self, key: &str) -> JsString {
        match self.0.borrow().get(key) {
            Some(Value::String(s)) => s.clone(),
            _ => JsString::new(),
        }
    }

    #[must_use]
    pub fn refresh_token(&self) -> JsString {
        self.text("refreshToken")
    }

    #[must_use]
    pub fn identity_host(&self) -> JsString {
        self.text("identityHost")
    }

    #[must_use]
    pub fn packages_host(&self) -> JsString {
        self.text("packagesHost")
    }

    #[must_use]
    pub fn client_secret(&self) -> JsString {
        self.text("clientSecret")
    }

    fn set_refresh_token(&self, token: JsString) {
        self.0
            .borrow_mut()
            .insert("refreshToken", Value::String(token));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoreCatalogHit {
    pub id: JsString,
    pub title: JsString,
    pub publisher: Option<JsString>,
    pub category: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PurchasedPackage {
    pub product_id: JsString,
    pub title: JsString,
    pub publisher: Option<JsString>,
    /// True when the package's files are already in the local download cache.
    pub downloaded_locally: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DownloadInfo {
    pub product_id: JsString,
    pub url: JsString,
    pub filename: Option<JsString>,
    /// Unity's filename-safe publisher and category labels, the cache layout's keys.
    pub publisher: Option<JsString>,
    pub category: Option<JsString>,
}

/// A package written to the local Asset Store cache, ready to import.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadedPackage {
    pub product_id: JsString,
    pub package_path: String,
    pub bytes: usize,
    pub filename: JsString,
}

fn named(name: &str, message: impl Into<String>) -> AppError {
    AppError {
        name: name.to_owned(),
        ..AppError::new(message.into())
    }
}

/// `new UnityLinkMissingError()`.
#[must_use]
pub fn unity_link_missing_error() -> AppError {
    named(
        "UnityLinkMissingError",
        "Unity account is not linked. Run the Unity Link step once (it opens the standard \
         Unity sign-in dialog) so the headless path can refresh tokens.",
    )
}

/// `new UnityNotEntitledError(productId, status)`: the link authenticates, but this product
/// is not one the account may download.
#[must_use]
pub fn unity_not_entitled_error(product_id: &JsString, status: f64) -> AppError {
    named(
        "UnityNotEntitledError",
        format!(
            "download-info returned HTTP {} for productId {} right after a successful token \
             refresh — the Unity link is live; this product is not one the account may download \
             (not in its purchases/claimed library, or the id is wrong). List the owned ids with action \
             'purchases' and download one of those; a free package must be claimed in the store first.",
            sb_js::number::number_to_string(status),
            product_id.to_string_lossy()
        ),
    )
}

/// `new UnityLinkExpiredError(detail)`.
#[must_use]
pub fn unity_link_expired_error(detail: &str) -> AppError {
    named(
        "UnityLinkExpiredError",
        format!(
            "The Unity account link expired or was revoked — re-run the Unity Link step. \
             Detail: {detail}"
        ),
    )
}

/// `<app home>/unity-asset-store.json`, or where a link made earlier already is.
#[must_use]
pub fn unity_link_file_path() -> String {
    machine::strada_home_entry("unity-asset-store.json")
}

/// The stored link, when the file holds a usable one.
#[must_use]
pub fn load_unity_link() -> Option<UnityAssetStoreLink> {
    let file = unity_link_file_path();
    if !fsx::exists(&file) {
        return None;
    }
    let parsed = json::parse(&fsx::read_text(&file).ok()?).ok()?;
    let Value::Object(raw) = &parsed else {
        return None;
    };
    let text = |key: &str| match raw.get(key) {
        Some(Value::String(s)) => Some(s.units()),
        _ => None,
    };
    let https: Vec<u16> = "https://".encode_utf16().collect();
    let usable = text("refreshToken").is_some_and(|t| t.len() >= 10)
        && text("identityHost").is_some_and(|t| t.starts_with(&https))
        && text("packagesHost").is_some_and(|t| t.starts_with(&https))
        && text("clientSecret").is_some_and(|t| !t.is_empty());
    usable.then(|| UnityAssetStoreLink::from_object(raw.clone()))
}

const KHARMA_BASE: &str = "https://kharma.unity3d.com";

/// `value[key]`, which throws when `value` is `null` or `undefined`.
pub(crate) fn property<'a>(
    value: Option<&'a Value>,
    key: &str,
) -> Result<Option<&'a Value>, AppError> {
    match value {
        None | Some(Value::Undefined) => Err(type_error(format!(
            "Cannot read properties of undefined (reading '{key}')"
        ))),
        Some(Value::Null) => Err(type_error(format!(
            "Cannot read properties of null (reading '{key}')"
        ))),
        Some(value) => Ok(member(value, key)),
    }
}

/// `value?.[key]`.
fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(o) => o.get(key).filter(|v| !matches!(v, Value::Undefined)),
        _ => None,
    }
}

/// `typeof value === "string" ? value : undefined`.
fn string(value: Option<&Value>) -> Option<JsString> {
    match value {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// `String(row[a] ?? row[b] ?? … ?? "")`.
fn first_text(row: &Value, keys: &[&str]) -> Result<JsString, AppError> {
    for key in keys {
        match property(Some(row), key)? {
            None | Some(Value::Null) => {}
            Some(value) => return text_of(value),
        }
    }
    Ok(JsString::new())
}

/// The rows of `value.map(…)`, where `call` is how the source names the receiver.
fn rows<'a>(value: &'a Value, call: &str) -> Result<&'a [Value], AppError> {
    match value {
        Value::Array(rows) => Ok(rows),
        _ => Err(type_error(format!("{call}.map is not a function"))),
    }
}

fn component(value: &JsString) -> Result<String, AppError> {
    sb_js::uri::encode_uri_component(value).map_err(|error| AppError {
        name: "URIError".to_owned(),
        ..AppError::new(error.to_string())
    })
}

/// `Math.max(a, b)`: `NaN` when either is.
fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

fn timeout(ms: f64) -> Result<Option<AbortSignal>, AppError> {
    AbortSignal::timeout(ms).map(Some).map_err(thrown)
}

async fn json_of(response: &Response) -> Result<Value, AppError> {
    let text = response.text().await.map_err(AppError::from)?;
    json::parse(&text).map_err(thrown)
}

fn bearer(token: &JsString) -> Vec<(String, String)> {
    vec![(
        "Authorization".to_owned(),
        format!("Bearer {}", token.to_string_lossy()),
    )]
}

pub struct UnityAssetStoreClient {
    link: UnityAssetStoreLink,
    fetch: Rc<dyn Fetch>,
    /// Keep a rotation in the link file on refresh. Off for an injected fetch, whose
    /// fixture token must never meet the machine's own file.
    sync_with_disk: bool,
    access_token: RefCell<Option<JsString>>,
    access_token_expires_at: Cell<f64>,
    /// Single flight: concurrent calls share one refresh.
    refresh_in_flight: RefCell<Option<Task<Result<JsString, AppError>>>>,
}

impl UnityAssetStoreClient {
    /// `new UnityAssetStoreClient(link, fetchImpl)`, with an injected fetch.
    #[must_use]
    pub fn new(link: UnityAssetStoreLink, fetch: Rc<dyn Fetch>) -> Rc<Self> {
        Self::with_sync(link, fetch, false)
    }

    /// `new UnityAssetStoreClient(link)`: the program's own fetch, the link file kept.
    #[must_use]
    pub fn with_global_fetch(link: UnityAssetStoreLink) -> Rc<Self> {
        Self::with_sync(link, Rc::new(Client::global()), true)
    }

    #[must_use]
    pub fn with_sync(
        link: UnityAssetStoreLink,
        fetch: Rc<dyn Fetch>,
        sync_with_disk: bool,
    ) -> Rc<Self> {
        Rc::new(Self {
            link,
            fetch,
            sync_with_disk,
            access_token: RefCell::new(None),
            access_token_expires_at: Cell::new(0.0),
            refresh_in_flight: RefCell::new(None),
        })
    }

    async fn send(&self, url: &str, init: RequestInit) -> Result<Response, AppError> {
        self.fetch.fetch(url, init).await.map_err(AppError::from)
    }

    /// Store-wide catalog search; `rows` is 10 where the original takes its default.
    pub async fn search_store(
        &self,
        query: &JsString,
        rows_asked: f64,
    ) -> Result<Vec<StoreCatalogHit>, AppError> {
        let url = format!(
            "{KHARMA_BASE}/api/en-US/search/results.json?q={}&page=1&rows={}",
            component(query)?,
            sb_js::number::number_to_string(min(50.0, max(1.0, rows_asked)))
        );
        let init = RequestInit {
            signal: timeout(60_000.0)?,
            ..RequestInit::default()
        };
        let response = self.send(&url, init).await?;
        if !response.ok() {
            return Err(AppError::new(format!(
                "Asset Store search failed (HTTP {})",
                sb_js::number::number_to_string(response.status)
            )));
        }
        let data = json_of(&response).await?;
        let found = match property(Some(&data), "results")? {
            None | Some(Value::Null) => return Ok(Vec::new()),
            Some(found) => rows(found, "(data.results ?? [])")?,
        };
        found
            .iter()
            .map(|row| {
                Ok(StoreCatalogHit {
                    id: first_text(row, &["id"])?,
                    title: first_text(row, &["title", "name"])?,
                    publisher: string(member(row, "publisher")),
                    category: string(member(row, "category")),
                })
            })
            .collect()
    }

    /// The user's purchased and claimed library, paged; 50 and 0 are the defaults.
    pub async fn list_purchases(
        self: &Rc<Self>,
        limit: f64,
        offset: f64,
    ) -> Result<Vec<PurchasedPackage>, AppError> {
        let token = self.token_call().await?;
        let url = format!(
            "{}/-/api/purchases?limit={}&offset={}",
            self.link.packages_host().to_string_lossy(),
            sb_js::number::number_to_string(min(200.0, max(1.0, limit))),
            sb_js::number::number_to_string(max(0.0, offset))
        );
        let init = RequestInit {
            headers: bearer(&token),
            signal: timeout(60_000.0)?,
            ..RequestInit::default()
        };
        let response = self.send(&url, init).await?;
        let status = sb_js::number::number_to_string(response.status);
        if response.status == 401.0 || response.status == 403.0 {
            return Err(unity_link_expired_error(&format!(
                "purchases returned HTTP {status}"
            )));
        }
        if !response.ok() {
            return Err(AppError::new(format!("purchases failed (HTTP {status})")));
        }
        let data = json_of(&response).await?;
        // An unrecognized envelope must not read as "owns nothing".
        let found = if let Value::Array(all) = &data {
            all
        } else if let Some(Value::Array(results)) = property(Some(&data), "results")? {
            results
        } else {
            let keys: Vec<String> = match &data {
                Value::Object(o) => o.keys().take(8).map(JsString::to_string_lossy).collect(),
                Value::String(s) => (0..s.units().len().min(8)).map(|i| i.to_string()).collect(),
                _ => Vec::new(),
            };
            return Err(AppError::new(format!(
                "purchases returned an unrecognized payload shape (keys: {}) — treat as an API change, not an empty library",
                keys.join(",")
            )));
        };
        found
            .iter()
            .map(|row| {
                Ok(PurchasedPackage {
                    product_id: first_text(row, &["productId", "id"])?,
                    title: first_text(row, &["title", "displayName", "name"])?,
                    publisher: string(member(row, "publisher")),
                    // Merged by the caller against the disk cache.
                    downloaded_locally: false,
                })
            })
            .collect()
    }

    /// Signed download information for a purchased package.
    pub async fn get_download_info(
        self: &Rc<Self>,
        product_id: &JsString,
    ) -> Result<DownloadInfo, AppError> {
        let token = self.token_call().await?;
        let url = format!(
            "{}/-/api/legacy-package-download-info/{}",
            self.link.packages_host().to_string_lossy(),
            component(product_id)?
        );
        let init = RequestInit {
            headers: bearer(&token),
            signal: timeout(60_000.0)?,
            ..RequestInit::default()
        };
        let response = self.send(&url, init).await?;
        let status = sb_js::number::number_to_string(response.status);
        if response.status == 401.0 {
            return Err(unity_link_expired_error(&format!(
                "download-info returned HTTP {status}"
            )));
        }
        if response.status == 403.0 {
            return Err(unity_not_entitled_error(product_id, response.status));
        }
        let id = product_id.to_string_lossy();
        if !response.ok() {
            return Err(AppError::new(format!(
                "download-info failed (HTTP {status}) for {id}"
            )));
        }
        let data = json_of(&response).await?;
        // The live shape is {"result":{"download":{"url": …}}}; flat and single-nested
        // variants are taken too.
        let nested = property(Some(&data), "result")?;
        let download = match nested.and_then(|n| member(n, "download")) {
            None | Some(Value::Null) => member(&data, "download"),
            found => found,
        };
        let of_download = |key: &str| string(download.and_then(|d| member(d, key)));
        let url = string(member(&data, "url"))
            .or_else(|| of_download("url"))
            .filter(|url| !url.units().is_empty());
        let Some(url) = url else {
            return Err(AppError::new(format!(
                "download-info for {id} carried no url"
            )));
        };
        let filename = match of_download("filename_safe_package_name") {
            Some(name) => Some(joined_text(&[name.units(), js(".unitypackage").units()])),
            None => string(member(&data, "filename")),
        };
        Ok(DownloadInfo {
            product_id: product_id.clone(),
            url,
            filename,
            publisher: of_download("filename_safe_publisher_name"),
            category: of_download("filename_safe_category_name"),
        })
    }

    /// Fetches a purchased package into the local Asset Store cache, written atomically and
    /// never empty.
    pub async fn download_package(
        self: &Rc<Self>,
        product_id: &JsString,
        cache_root: &str,
    ) -> Result<DownloadedPackage, AppError> {
        let info = {
            let (client, id) = (Rc::clone(self), product_id.clone());
            start(async move { client.get_download_info(&id).await }).await?
        };
        let id = product_id.to_string_lossy();
        let fallback_name = joined_text(&[product_id.units(), js(".unitypackage").units()]);
        let filename = info
            .filename
            .clone()
            .unwrap_or_else(|| fallback_name.clone());
        let dir = path::join(&[
            cache_root,
            &safe(info.publisher.as_ref(), &js("Unknown Publisher")).to_string_lossy(),
            &safe(info.category.as_ref(), &js("Unknown Category")).to_string_lossy(),
        ]);
        let package_path = path::join(&[
            &dir,
            &safe(Some(&filename), &fallback_name).to_string_lossy(),
        ]);

        // The signed URL authorises itself; the bearer belongs on the packages host alone.
        let mut headers = Vec::new();
        if info
            .url
            .units()
            .starts_with(self.link.packages_host().units())
        {
            headers = bearer(&self.token_call().await?);
        }
        let init = RequestInit {
            headers,
            signal: timeout(10.0 * 60_000.0)?,
            ..RequestInit::default()
        };
        let response = self.send(&info.url.to_string_lossy(), init).await?;
        if !response.ok() {
            return Err(AppError::new(format!(
                "package download for {id} failed: HTTP {}",
                sb_js::number::number_to_string(response.status)
            )));
        }
        let body = response.array_buffer().await.map_err(AppError::from)?;
        if body.is_empty() {
            return Err(AppError::new(format!(
                "package download for {id} returned an empty body — not written"
            )));
        }
        // `await import("node:fs")`
        yield_now().await;
        fsx::mkdirs(&dir).map_err(fs_thrown)?;
        let tmp = format!("{package_path}.part-{}", std::process::id());
        fsx::write(&tmp, &body).map_err(fs_thrown)?;
        rename(&tmp, &package_path).map_err(fs_thrown)?;
        Ok(DownloadedPackage {
            product_id: product_id.clone(),
            package_path,
            bytes: body.len(),
            filename: safe(Some(&filename), &filename),
        })
    }

    /// `this.getToken()`, the call of an async method.
    fn token_call(self: &Rc<Self>) -> Task<Result<JsString, AppError>> {
        let client = Rc::clone(self);
        start(async move { client.token().await })
    }

    fn fresh_token(&self) -> Option<JsString> {
        self.access_token
            .borrow()
            .clone()
            .filter(|_| date_now() < self.access_token_expires_at.get())
    }

    async fn token(self: Rc<Self>) -> Result<JsString, AppError> {
        if let Some(token) = self.fresh_token() {
            return Ok(token);
        }
        // A rotation makes a second concurrent refresh fatal, so one runs and all await it.
        let running = self.refresh_in_flight.borrow().clone();
        let refresh = running.unwrap_or_else(|| {
            let client = Rc::clone(&self);
            let refreshing = start(async move { client.refresh_access_token().await });
            let client = Rc::clone(&self);
            // `.finally(…)`
            let settled = start(async move {
                let result = refreshing.await;
                client.refresh_in_flight.replace(None);
                // The promise of `.finally(…)` settles two ticks after its callback.
                yield_now().await;
                yield_now().await;
                result
            });
            self.refresh_in_flight.replace(Some(settled.clone()));
            settled
        });
        refresh.await
    }

    async fn refresh_access_token(self: Rc<Self>) -> Result<JsString, AppError> {
        // A second Strada process refreshing in parallel would race the same rotation.
        let lock = if self.sync_with_disk {
            let home = path::dirname(&unity_link_file_path());
            let options = LockOptions {
                timeout_ms: Some(30_000.0),
                stale_ms: None,
            };
            Some(
                start(async move { Rc::new(acquire_project_write_lock(&home, options).await) })
                    .await,
            )
        } else {
            None
        };
        let result = self.refresh_locked().await;
        if let Some(lock) = lock {
            lock.release();
        }
        result
    }

    async fn refresh_locked(&self) -> Result<JsString, AppError> {
        if let Some(token) = self.fresh_token() {
            return Ok(token);
        }
        // Adopt a rotation another process wrote while this one waited.
        if self.sync_with_disk
            && let Some(on_disk) = load_unity_link()
            && on_disk.refresh_token() != self.link.refresh_token()
        {
            self.link.set_refresh_token(on_disk.refresh_token());
        }
        let body = format!(
            "grant_type=refresh_token&refresh_token={}&client_id=packman&client_secret={}",
            component(&self.link.refresh_token())?,
            component(&self.link.client_secret())?
        );
        let url = format!(
            "{}/v1/oauth2/token",
            self.link.identity_host().to_string_lossy()
        );
        // The timeout matters twice here: the call runs while the link's write lock is held.
        let init = RequestInit {
            method: Some("POST".to_owned()),
            headers: vec![(
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            )],
            body: Some(FetchBody::Text(body)),
            signal: timeout(60_000.0)?,
            manual_redirect: false,
        };
        let response = self.send(&url, init).await?;
        let status = sb_js::number::number_to_string(response.status);
        // 412 is what a stale refresh token answers after a rotation that was not kept.
        if [400.0, 401.0, 403.0, 412.0].contains(&response.status) {
            return Err(unity_link_expired_error(&format!(
                "token refresh returned HTTP {status}"
            )));
        }
        if !response.ok() {
            return Err(AppError::new(format!(
                "token refresh failed (HTTP {status})"
            )));
        }
        let data = json_of(&response).await?;
        let token =
            string(property(Some(&data), "access_token")?).filter(|t| !t.units().is_empty());
        let Some(token) = token else {
            // `Object.keys(data)`: a string and an array have their indices.
            let indices = |length: usize| (0..length).map(|i| js(&i.to_string())).collect();
            let keys: Vec<JsString> = match &data {
                Value::Object(o) => o.keys().cloned().collect(),
                Value::String(text) => indices(text.units().len()),
                Value::Array(items) => indices(items.len()),
                _ => Vec::new(),
            };
            let keys: Vec<&[u16]> = keys.iter().map(JsString::units).collect();
            let mut meta = Meta::new();
            meta.insert(
                "keys",
                Value::String(JsString::from_units(keys.join(&u16::from(b',')))),
            );
            get_logger_safe()
                .warn("Unity token refresh returned no access_token", Some(meta))
                .map_err(thrown)?;
            return Err(AppError::new("token refresh returned no access_token"));
        };
        // Refresh tokens rotate and the old one dies: keep the new one on disk first, then
        // in memory.
        if let Some(rotated) = string(member(&data, "refresh_token"))
            && rotated.units().len() >= 10
            && rotated != self.link.refresh_token()
        {
            if self.sync_with_disk {
                let mut object = self.link.object();
                object.insert("refreshToken", Value::String(rotated.clone()));
                if let Err(error) = persist_unity_link(&UnityAssetStoreLink::from_object(object)) {
                    let mut meta = Meta::new();
                    meta.insert("error", Value::String(js(&error.message)));
                    get_logger_safe()
                        .warn(
                            "Rotated Unity refresh token could not be persisted — the link DIES with this process; re-link will be needed",
                            Some(meta),
                        )
                        .map_err(thrown)?;
                }
            }
            self.link.set_refresh_token(rotated);
        }
        let expires_in = match member(&data, "expires_in") {
            None | Some(Value::Null) => 3600.0,
            found => super::tool_input::number_of(found)?,
        };
        self.access_token.replace(Some(token.clone()));
        self.access_token_expires_at
            .set(date_now() + max(60.0, expires_in - 60.0) * 1000.0);
        Ok(token)
    }
}

fn joined_text(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

/// `(value ?? fallback).replace(/[/\\\u0000]/g, "_").trim() || fallback`.
fn safe(value: Option<&JsString>, fallback: &JsString) -> JsString {
    let replaced: Vec<u16> = value
        .unwrap_or(fallback)
        .units()
        .iter()
        .map(|&u| {
            if u == u16::from(b'/') || u == u16::from(b'\\') || u == 0 {
                u16::from(b'_')
            } else {
                u
            }
        })
        .collect();
    let trimmed = sb_js::trim_units(&replaced);
    if trimmed.is_empty() {
        fallback.clone()
    } else {
        JsString::from_units(trimmed.to_vec())
    }
}

fn rename(from: &str, to: &str) -> Result<(), FsError> {
    std::fs::rename(from, to).map_err(|e| FsError::new(&e, &format!("rename '{from}' -> '{to}'")))
}

struct Cached {
    client: Rc<UnityAssetStoreClient>,
    link_mtime_ms: f64,
}

thread_local! {
    /// The process's one client, so that its token and its single flight are shared. It is
    /// made anew when the link file changes.
    static CACHED_CLIENT: RefCell<Option<Cached>> = const { RefCell::new(None) };
}

fn link_mtime_ms() -> Option<f64> {
    std::fs::metadata(unity_link_file_path())
        .ok()
        .map(|found| fsx::mtime_ms(&found))
}

/// Loads the stored link and builds a client, or says precisely what to do. With an injected
/// fetch the cache is not used.
pub fn create_unity_asset_store_client(
    fetch: Option<Rc<dyn Fetch>>,
) -> Result<Rc<UnityAssetStoreClient>, AppError> {
    if let Some(fetch) = fetch {
        let link = load_unity_link().ok_or_else(unity_link_missing_error)?;
        return Ok(UnityAssetStoreClient::new(link, fetch));
    }
    let mtime = link_mtime_ms().unwrap_or(0.0);
    let cached = CACHED_CLIENT.with_borrow(|cached| {
        cached
            .as_ref()
            .filter(|c| c.link_mtime_ms == mtime)
            .map(|c| Rc::clone(&c.client))
    });
    if let Some(client) = cached {
        return Ok(client);
    }
    let link = load_unity_link().ok_or_else(unity_link_missing_error)?;
    let client = UnityAssetStoreClient::with_global_fetch(link);
    CACHED_CLIENT.set(Some(Cached {
        client: Rc::clone(&client),
        link_mtime_ms: mtime,
    }));
    Ok(client)
}

/// Whether the Unity Link step has been done on this machine.
#[must_use]
pub fn is_unity_linked() -> bool {
    load_unity_link().is_some()
}

/// Writes the link, mode 600, atomically.
pub fn persist_unity_link(link: &UnityAssetStoreLink) -> Result<(), AppError> {
    // Tests must never write the machine's real link store.
    let env = machine::env();
    if env
        .iter()
        .any(|(key, value)| key == "VITEST" || (key == "NODE_ENV" && value == "test"))
    {
        return Err(AppError::new(
            "persistUnityLink refused under test: writing the REAL ~/.strada link store from a test destroys the user's Unity link.",
        ));
    }
    let file = unity_link_file_path();
    fsx::mkdirs(&path::dirname(&file)).map_err(fs_thrown)?;
    let tmp = format!("{file}.tmp-{}", std::process::id());
    let text = json::stringify_pretty(&Value::Object(link.object()), "  ").map_err(thrown)?;
    if let Err(error) =
        fsx::write_mode(&tmp, text.as_bytes(), 0o600).and_then(|()| rename(&tmp, &file))
    {
        // Removing the temporary file is best effort.
        let _ = std::fs::remove_file(&tmp);
        return Err(fs_thrown(error));
    }
    // Best effort too: the rename already landed the content.
    let _ = fsx::chmod(&file, 0o600);
    // This write changed the file's time; without the new one, every rotation would make the
    // next call build a client, refresh and rotate again.
    CACHED_CLIENT.with_borrow_mut(|cached| {
        if let (Some(cached), Some(mtime)) = (cached.as_mut(), link_mtime_ms()) {
            cached.link_mtime_ms = mtime;
        }
    });
    Ok(())
}
