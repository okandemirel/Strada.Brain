//! The shared-instance model applied to an HTTP request (`instance-authorization.ts`).
//!
//! The state of the identity store is a three-way answer: identities can be read; this instance
//! never issued one (no database at all); or there is a database that cannot be read, which
//! callers answer with 503.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_js::trim;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_sqlite::{Db, DbError};

use super::instance_access::{
    AccessDecision, AccessRequest, InstanceActor, InstanceResource, InstanceSurface,
    decide_instance_access, instance_role_of,
};
use super::web_identity_store::WebIdentityStore;

/// The part of the identity store these surfaces need.
pub trait InstanceIdentityStoreView {
    /// True only for a pair this instance issued.
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError>;
    /// The instance owner, if one is recorded.
    fn owner_profile_id(&self) -> Result<Option<String>, AppError>;
    /// True when this profile id was issued here.
    fn has(&self, profile_id: &str) -> Result<bool, AppError>;
    /// How many identities exist.
    fn count(&self) -> Result<f64, AppError>;
}

fn thrown(error: DbError) -> AppError {
    let mut out = AppError::new(error.message());
    out.name = error.name().to_owned();
    out.code = error.code().map(str::to_owned);
    out
}

/// `String(error)`.
pub fn error_text(error: &AppError) -> String {
    match (error.name.as_str(), error.message.as_str()) {
        ("", message) => message.to_owned(),
        (name, "") => name.to_owned(),
        (name, message) => format!("{name}: {message}"),
    }
}

impl InstanceIdentityStoreView for WebIdentityStore {
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError> {
        WebIdentityStore::verify(self, profile_id, profile_token).map_err(thrown)
    }

    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        WebIdentityStore::owner_profile_id(self).map_err(thrown)
    }

    fn has(&self, profile_id: &str) -> Result<bool, AppError> {
        WebIdentityStore::has(self, profile_id).map_err(thrown)
    }

    fn count(&self) -> Result<f64, AppError> {
        WebIdentityStore::count(self).map_err(thrown)
    }
}

#[derive(Clone)]
pub enum InstanceIdentityState {
    Store(Rc<dyn InstanceIdentityStoreView>),
    None { why: String },
    Unavailable { why: String },
}

#[derive(Default)]
struct Gate {
    injected: Option<Rc<dyn InstanceIdentityStoreView>>,
    /// The store this module opened from the file fallback: the only one it may close.
    opened: Option<Rc<WebIdentityStore>>,
    /// The database thread of that store.
    db: Option<Db>,
}

thread_local! {
    static GATE: RefCell<Gate> = RefCell::default();
}

/// Forgets the store this module opened and closes it.
fn release_opened_store() {
    let store = GATE.with(|gate| gate.borrow_mut().opened.take());
    if let Some(store) = store {
        // Already unusable when this fails; there is nothing left to release.
        let _ = store.close();
    }
}

/// Hands these surfaces the identity store to verify callers against. `None` clears it and
/// the file fallback applies again.
pub fn set_instance_identity_store(store: Option<Rc<dyn InstanceIdentityStoreView>>) {
    GATE.with(|gate| gate.borrow_mut().injected = store);
    release_opened_store();
}

/// What the crate's tests hand in where the original's are mocked.
#[cfg(any(test, feature = "test-hooks"))]
pub mod hooks {
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Hooks {
        /// `config.memory.dbPath`, in place of the cached configuration's.
        pub memory_db_path: Option<String>,
        /// A directory the stat below it is refused in (`EACCES`), as root is not refused.
        pub untraversable: Option<String>,
    }

    thread_local! {
        pub static HOOKS: RefCell<Hooks> = RefCell::default();
    }
}

/// `config.memory?.dbPath` of the cached configuration.
fn configured_memory_db_path() -> Option<String> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(path) = hooks::HOOKS.with(|h| h.borrow().memory_db_path.clone()) {
        return Some(path);
    }
    sb_config::config::config::get_cached_config().map(|config| config.memory.db_path.clone())
}

/// The identity database the web channel keeps, where bootstrap puts it.
fn identity_db_path() -> Option<String> {
    let dir = configured_memory_db_path().filter(|dir| !dir.is_empty())?;
    Some(sb_js::path::join(&[&dir, "web-identities.db"]))
}

/// `statSync`: `Err` holds Node's code.
fn stat(path: &str) -> Result<(), String> {
    #[cfg(any(test, feature = "test-hooks"))]
    if hooks::HOOKS.with(|h| {
        h.borrow().untraversable.as_deref().is_some_and(|dir| {
            path.strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with(sb_js::path::SEP))
        })
    }) {
        return Err("EACCES".to_owned());
    }
    if path.contains('\0') {
        return Err("ERR_INVALID_ARG_VALUE".to_owned());
    }
    std::fs::metadata(sb_log::node_fs::named(path))
        .map(drop)
        .map_err(|error| {
            let reason = sb_log::node_fs::reason(&error);
            reason.split(':').next().unwrap_or_default().to_owned()
        })
}

fn database() -> Result<Db, DbError> {
    if let Some(db) = GATE.with(|gate| gate.borrow().db.clone()) {
        return Ok(db);
    }
    let db = Db::spawn()?;
    GATE.with(|gate| gate.borrow_mut().db = Some(db.clone()));
    Ok(db)
}

fn warn(message: &str, meta: Vec<(&str, MetaValue)>) {
    let meta: Meta = meta.into_iter().collect();
    // A logger that cannot take the line changes no answer.
    let _ = get_logger_safe().warn(message, Some(meta));
}

/// Can this process read who the identities on this instance are? A failed open is never
/// cached.
pub fn instance_identity_state() -> InstanceIdentityState {
    let (injected, opened) = GATE.with(|gate| {
        let gate = gate.borrow();
        (gate.injected.clone(), gate.opened.clone())
    });
    if let Some(store) = injected {
        return InstanceIdentityState::Store(store);
    }
    if let Some(store) = opened {
        // A store that was readable can stop being readable.
        return match store.count() {
            Ok(_) => InstanceIdentityState::Store(store),
            Err(error) => {
                let error = error_text(&thrown(error));
                let why = format!("the identity database stopped being readable: {error}");
                warn(
                    "[instance-access] identity store unreadable",
                    vec![("error", MetaValue::from(error.as_str()))],
                );
                release_opened_store();
                InstanceIdentityState::Unavailable { why }
            }
        };
    }

    let Some(db_path) = identity_db_path() else {
        return InstanceIdentityState::None {
            why: "no configuration is loaded, so this process serves no portal identities"
                .to_owned(),
        };
    };
    // Only an existing database is opened. The absence of a file and the inability to look
    // are different answers.
    if let Err(code) = stat(&db_path) {
        if code == "ENOENT" || code == "ENOTDIR" {
            return InstanceIdentityState::None {
                why: format!("this instance has issued no web identity ({db_path} does not exist)"),
            };
        }
        let why = format!("the identity database at {db_path} could not be examined ({code})");
        warn(
            "[instance-access] identity database not examinable",
            vec![
                ("dbPath", MetaValue::from(db_path.as_str())),
                ("code", MetaValue::from(code.as_str())),
            ],
        );
        return InstanceIdentityState::Unavailable { why };
    }
    match database().and_then(|db| WebIdentityStore::new(db, Some(&db_path), None)) {
        Ok(store) => {
            let store = Rc::new(store);
            GATE.with(|gate| gate.borrow_mut().opened = Some(store.clone()));
            InstanceIdentityState::Store(store)
        }
        Err(error) => {
            let error = error_text(&thrown(error));
            let why = format!(
                "the identity database at {db_path} exists but could not be opened: {error}"
            );
            warn(
                "[instance-access] identity store could not be opened",
                vec![
                    ("dbPath", MetaValue::from(db_path.as_str())),
                    ("error", MetaValue::from(error.as_str())),
                ],
            );
            InstanceIdentityState::Unavailable { why }
        }
    }
}

/// A request header's value: `string | string[]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderValue {
    One(String),
    Many(Vec<String>),
}

/// `req.headers`, whose names Node gives in lower case.
pub type IncomingHttpHeaders = HashMap<String, HeaderValue>;

fn single_header<'a>(headers: Option<&'a IncomingHttpHeaders>, name: &str) -> Option<&'a str> {
    match headers?.get(name)? {
        HeaderValue::One(value) => Some(value),
        HeaderValue::Many(values) => values.first().map(String::as_str),
    }
}

/// The identity a request proves, never one it claims.
fn verified_profile_id(
    headers: Option<&IncomingHttpHeaders>,
    store: &dyn InstanceIdentityStoreView,
) -> Result<Option<String>, AppError> {
    let id = single_header(headers, "x-strada-profile-id").map(trim);
    let token = single_header(headers, "x-strada-profile-token").map(trim);
    let (Some(id), Some(token)) = (id, token) else {
        return Ok(None);
    };
    if id.is_empty() || token.is_empty() {
        return Ok(None);
    }
    Ok(store.verify(id, token)?.then(|| id.to_owned()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceAuthorization {
    Decision(AccessDecision),
    /// The identity state could not be read: the caller must answer 503 and deny.
    Unavailable {
        why: String,
    },
}

fn read_facts(
    headers: Option<&IncomingHttpHeaders>,
    store: &dyn InstanceIdentityStoreView,
) -> Result<(InstanceFacts, Option<String>), AppError> {
    let owner_profile_id = store.owner_profile_id()?;
    let facts = InstanceFacts {
        shared: store.count()? > 1.0,
        owner_profile_id,
    };
    Ok((facts, verified_profile_id(headers, store)?))
}

/// May the caller behind `headers` act on `surface`? `resource` names who the thing being
/// touched belongs to; `None` where the instance itself is the resource.
pub fn authorize_instance_request(
    headers: Option<&IncomingHttpHeaders>,
    surface: InstanceSurface,
    what: &str,
    resource: Option<&InstanceResource>,
) -> InstanceAuthorization {
    let store = match instance_identity_state() {
        InstanceIdentityState::Unavailable { why } => {
            return InstanceAuthorization::Unavailable { why };
        }
        InstanceIdentityState::None { .. } => {
            // No identity was ever issued here: no owner, and nothing shared.
            return InstanceAuthorization::Decision(decide_instance_access(&AccessRequest {
                surface,
                actor: &InstanceActor {
                    profile_id: None,
                    chat_id: None,
                    role: InstanceRole::Unidentified,
                },
                instance: &InstanceFacts {
                    shared: false,
                    owner_profile_id: None,
                },
                what: Some(what),
                resource,
            }));
        }
        InstanceIdentityState::Store(store) => store,
    };

    let (facts, verified) = match read_facts(headers, store.as_ref()) {
        Ok(read) => read,
        Err(error) => {
            // The same unknown owner as a failed open.
            let error = error_text(&error);
            let why = format!("the identity database could not be read: {error}");
            warn(
                "[instance-access] identity store read failed",
                vec![("error", MetaValue::from(error.as_str()))],
            );
            release_opened_store();
            return InstanceAuthorization::Unavailable { why };
        }
    };

    let role = instance_role_of(verified.as_deref(), &facts, |candidate| {
        // A lookup failure must not promote a stranger to guest.
        store.has(candidate).unwrap_or(false)
    });
    let decision = decide_instance_access(&AccessRequest {
        surface,
        actor: &InstanceActor {
            profile_id: verified,
            chat_id: None,
            role,
        },
        instance: &facts,
        what: Some(what),
        resource,
    });
    if !decision.allowed {
        warn(
            "[instance-access] request refused",
            vec![
                ("surface", MetaValue::from(surface.as_str())),
                ("code", MetaValue::from(decision.code.as_str())),
                ("what", MetaValue::from(what)),
                ("reason", MetaValue::from(decision.reason.as_str())),
            ],
        );
    }
    InstanceAuthorization::Decision(decision)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerResolution {
    /// No `viewer`: the caller proved no identity.
    Viewer {
        viewer: Option<String>,
    },
    Unavailable {
        why: String,
    },
}

/// The identity a read should be scoped to: derived from the verified pair and nothing else.
pub fn verified_request_identity(headers: Option<&IncomingHttpHeaders>) -> ViewerResolution {
    let store = match instance_identity_state() {
        InstanceIdentityState::Unavailable { why } => {
            return ViewerResolution::Unavailable { why };
        }
        InstanceIdentityState::None { .. } => return ViewerResolution::Viewer { viewer: None },
        InstanceIdentityState::Store(store) => store,
    };
    match verified_profile_id(headers, store.as_ref()) {
        Ok(viewer) => ViewerResolution::Viewer { viewer },
        Err(error) => {
            release_opened_store();
            ViewerResolution::Unavailable {
                why: format!(
                    "the identity database could not be read: {}",
                    error_text(&error)
                ),
            }
        }
    }
}

/// The same resolution, under the name the project-history routes use for it.
pub use verified_request_identity as verified_request_viewer;
