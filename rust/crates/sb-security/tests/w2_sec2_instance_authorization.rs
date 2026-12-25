//! `channels/web/instance-authorization.test.ts`. The configuration's `memory.dbPath` and the
//! refused stat (for root) come from the module's test hooks, where the original mocks them.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::Once;

use sb_contracts::AppError;
use sb_replay::TempDir;
use sb_security::channels::web::instance_access::{AccessDecision, InstanceSurface};
use sb_security::channels::web::instance_authorization::{
    HeaderValue, IncomingHttpHeaders, InstanceAuthorization, InstanceIdentityState,
    InstanceIdentityStoreView, ViewerResolution, authorize_instance_request, hooks,
    instance_identity_state, set_instance_identity_store, verified_request_viewer,
};
use sb_security::channels::web::web_identity_store::{WebIdentity, WebIdentityStore};
use sb_sqlite::Db;

/// A configuration directory of its own, with no identity store handed in; all of the gate's
/// state is this test thread's.
struct Instance {
    db: Db,
    dir: TempDir,
}

impl Instance {
    fn new() -> Self {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let dir = TempDir::new().expect("a temporary folder");
            sb_log::create_logger("error", &dir.join("gate.log")).expect("a logger");
        });
        let instance = Self {
            db: Db::spawn().expect("a database thread"),
            dir: TempDir::new().expect("a temporary folder"),
        };
        let memory = instance.dir.path();
        hooks::HOOKS.with(|h| h.borrow_mut().memory_db_path = Some(memory));
        set_instance_identity_store(None);
        instance
    }

    fn db_path(&self) -> String {
        self.dir.join("web-identities.db")
    }

    fn open(&self) -> WebIdentityStore {
        WebIdentityStore::new(self.db.clone(), Some(&self.db_path()), None).expect("a store")
    }

    /// An instance that has served a portal: an owner and one guest.
    fn seed(&self) -> (WebIdentity, WebIdentity) {
        let store = self.open();
        let owner = store.issue(Some("owner-profile")).expect("an identity");
        let guest = store.issue(Some("guest-profile")).expect("an identity");
        store.close().expect("closed");
        (owner, guest)
    }

    fn write_garbage(&self, text: &str) {
        fs::write(self.db_path(), text).expect("a file");
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        set_instance_identity_store(None);
        hooks::HOOKS.with(|h| *h.borrow_mut() = hooks::Hooks::default());
    }
}

/// Removes traversal permission on `dir`; dropping it gives the permission back. Root ignores
/// permission bits, so there the module's hook raises the `EACCES` the kernel would.
struct Untraversable(String);

impl Untraversable {
    fn new(dir: String) -> Self {
        let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode));
        mode(0o000).expect("chmod");
        if fs::metadata(format!("{dir}/web-identities.db")).is_ok() {
            mode(0o700).expect("chmod");
            let refused = dir.clone();
            hooks::HOOKS.with(|h| h.borrow_mut().untraversable = Some(refused));
        }
        Self(dir)
    }
}

impl Drop for Untraversable {
    fn drop(&mut self) {
        hooks::HOOKS.with(|h| h.borrow_mut().untraversable = None);
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
    }
}

fn headers(pairs: &[(&str, &str)]) -> IncomingHttpHeaders {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), HeaderValue::One((*v).to_owned())))
        .collect::<HashMap<_, _>>()
}

fn headers_for(identity: &WebIdentity) -> IncomingHttpHeaders {
    headers(&[
        ("x-strada-profile-id", &identity.profile_id),
        ("x-strada-profile-token", &identity.profile_token),
    ])
}

fn authorize(
    headers: &IncomingHttpHeaders,
    surface: InstanceSurface,
    what: &str,
) -> InstanceAuthorization {
    authorize_instance_request(Some(headers), surface, what, None)
}

fn stop(headers: &IncomingHttpHeaders) -> InstanceAuthorization {
    authorize(
        headers,
        InstanceSurface::InstanceControl,
        "POST /api/daemon/stop",
    )
}

fn nobody() -> IncomingHttpHeaders {
    IncomingHttpHeaders::new()
}

/// `verdict.kind === "decision" && verdict.decision.allowed`.
fn allowed(verdict: &InstanceAuthorization) -> bool {
    matches!(verdict, InstanceAuthorization::Decision(d) if d.allowed)
}

fn decision(verdict: InstanceAuthorization) -> AccessDecision {
    match verdict {
        InstanceAuthorization::Decision(decision) => decision,
        InstanceAuthorization::Unavailable { why } => panic!("unavailable: {why}"),
    }
}

fn unavailable(verdict: InstanceAuthorization) -> String {
    match verdict {
        InstanceAuthorization::Unavailable { why } => why,
        InstanceAuthorization::Decision(decision) => panic!("decided: {decision:?}"),
    }
}

fn kind() -> &'static str {
    match instance_identity_state() {
        InstanceIdentityState::Store(_) => "store",
        InstanceIdentityState::None { .. } => "none",
        InstanceIdentityState::Unavailable { .. } => "unavailable",
    }
}

#[test]
fn reports_none_for_an_instance_that_has_issued_no_web_identity() {
    let _instance = Instance::new();
    assert_eq!(kind(), "none");
    // …and the model then grants an unattributed owner-only action.
    let decision = decision(stop(&nobody()));
    assert!(decision.allowed);
    assert_eq!(decision.code.as_str(), "allow:sole-identity");
}

#[test]
fn reports_store_and_lets_the_model_decide_once_identities_exist() {
    let instance = Instance::new();
    let (owner, guest) = instance.seed();
    assert_eq!(kind(), "store");

    assert!(allowed(&stop(&headers_for(&owner))));

    let as_guest = decision(stop(&headers_for(&guest)));
    assert!(!as_guest.allowed);
    assert_eq!(as_guest.code.as_str(), "deny:guest-owner-only");

    assert!(!allowed(&stop(&nobody())));

    // A claimed id with a token that does not verify is not that identity.
    let forged = stop(&headers(&[
        ("x-strada-profile-id", &owner.profile_id),
        ("x-strada-profile-token", "guessed"),
    ]));
    assert!(!allowed(&forged));
}

#[test]
fn reports_unavailable_not_none_when_the_existing_database_cannot_be_opened() {
    let instance = Instance::new();
    instance.seed();
    set_instance_identity_store(None);
    // The database is there and unreadable.
    instance.write_garbage("this is not a sqlite database");

    assert_eq!(kind(), "unavailable");

    let why = unavailable(stop(&nobody()));
    assert!(why.contains("web-identities.db"), "{why}");
}

#[test]
fn does_not_cache_the_failure_the_very_next_request_is_judged_again() {
    let instance = Instance::new();
    let (owner, _) = instance.seed();
    set_instance_identity_store(None);
    instance.write_garbage("this is not a sqlite database");
    let ask =
        |headers: &IncomingHttpHeaders| authorize(headers, InstanceSurface::InstanceControl, "x");
    unavailable(ask(&nobody()));
    // Asking twice must not be what fixes or breaks it.
    unavailable(ask(&nobody()));

    // The file restored — and the owner is served again, without a restart.
    fs::remove_file(instance.db_path()).expect("unlinked");
    let restored = instance.open();
    let restored_owner = restored
        .issue(Some(&owner.profile_id))
        .expect("an identity");
    restored.close().expect("closed");

    assert!(decision(ask(&headers_for(&restored_owner))).allowed);
}

#[test]
fn reports_unavailable_when_the_identity_directory_cannot_be_traversed() {
    let instance = Instance::new();
    instance.seed();
    set_instance_identity_store(None);
    {
        let _refused = Untraversable::new(instance.dir.path());
        // An unreadable stat must not say "there is no file".
        assert_eq!(kind(), "unavailable");
        unavailable(stop(&nobody()));
    }

    // …and once permission is back, the very next request is judged normally.
    assert_eq!(kind(), "store");
}

/// How many descriptors this process holds open on `file`. Linux only, through
/// `/proc/self/fd`; elsewhere 0, as in the original's helper.
fn open_descriptors_on(file: &str) -> usize {
    #[cfg(target_os = "linux")]
    {
        let file = Path::new(file);
        let target = match (file.parent().map(fs::canonicalize), file.file_name()) {
            (Some(Ok(dir)), Some(name)) => dir.join(name),
            _ => file.to_path_buf(),
        };
        let deleted = format!("{} (deleted)", target.display());
        fs::read_dir("/proc/self/fd")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|fd| fs::read_link(fd.path()).ok())
            .filter(|link| *link == target || link.to_string_lossy() == deleted)
            .count()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        0
    }
}

#[test]
fn closes_the_identity_database_it_opened_when_that_store_is_let_go() {
    let instance = Instance::new();
    instance.seed();
    let db_path = instance.db_path();
    assert_eq!(kind(), "store");
    if cfg!(target_os = "linux") && Path::new("/proc/self/fd").exists() {
        assert!(open_descriptors_on(&db_path) > 0);
    }
    set_instance_identity_store(None);
    assert_eq!(open_descriptors_on(&db_path), 0);

    // …and a store that fails its probe is closed when it is dropped, too.
    assert_eq!(kind(), "store");
    instance.write_garbage("this is not a sqlite database");
    assert_eq!(kind(), "unavailable");
    assert_eq!(open_descriptors_on(&db_path), 0);
    fs::remove_file(&db_path).expect("unlinked");
}

/// A store whose every read fails.
struct Failing;

fn malformed<T>() -> Result<T, AppError> {
    Err(AppError::new("database disk image is malformed"))
}

impl InstanceIdentityStoreView for Failing {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        malformed()
    }

    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        malformed()
    }

    fn has(&self, _: &str) -> Result<bool, AppError> {
        malformed()
    }

    fn count(&self) -> Result<f64, AppError> {
        malformed()
    }
}

#[test]
fn reports_unavailable_when_a_store_that_was_readable_stops_being_readable() {
    let _instance = Instance::new();
    set_instance_identity_store(Some(Rc::new(Failing)));

    let why = unavailable(authorize(
        &nobody(),
        InstanceSurface::SetupWrite,
        "POST /api/settings/env",
    ));
    assert!(why.contains("malformed"), "{why}");
}

fn viewer(headers: &IncomingHttpHeaders) -> ViewerResolution {
    verified_request_viewer(Some(headers))
}

#[test]
fn is_the_verified_profile_and_nothing_a_caller_claims() {
    let instance = Instance::new();
    let (owner, guest) = instance.seed();
    let named = |id: &str| ViewerResolution::Viewer {
        viewer: Some(id.to_owned()),
    };
    let unnamed = ViewerResolution::Viewer { viewer: None };

    assert_eq!(viewer(&headers_for(&owner)), named(&owner.profile_id));
    assert_eq!(viewer(&headers_for(&guest)), named(&guest.profile_id));

    // Named, not proven: no viewer at all.
    assert_eq!(
        viewer(&headers(&[("x-strada-profile-id", &owner.profile_id)])),
        unnamed
    );
    assert_eq!(
        viewer(&headers(&[
            ("x-strada-profile-id", &owner.profile_id),
            ("x-strada-profile-token", "guessed"),
        ])),
        unnamed
    );
    assert_eq!(viewer(&nobody()), unnamed);
}

#[test]
fn refuses_to_name_a_viewer_when_the_identity_state_cannot_be_read() {
    let instance = Instance::new();
    instance.seed();
    set_instance_identity_store(None);
    instance.write_garbage("not a database");
    assert!(matches!(
        viewer(&nobody()),
        ViewerResolution::Unavailable { .. }
    ));
}

/// What a store throws without a message is its name alone, as `String(error)` gives it.
#[test]
fn an_error_without_a_message_is_named_without_a_colon() {
    struct Silent;
    impl InstanceIdentityStoreView for Silent {
        fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
            Err(AppError::new(""))
        }
        fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
            Err(AppError::new(""))
        }
        fn has(&self, _: &str) -> Result<bool, AppError> {
            Err(AppError::new(""))
        }
        fn count(&self) -> Result<f64, AppError> {
            Err(AppError::new(""))
        }
    }
    let _instance = Instance::new();
    set_instance_identity_store(Some(Rc::new(Silent)));
    let said = "the identity database could not be read: Error";
    assert_eq!(unavailable(stop(&nobody())), said);
    let pair = headers(&[
        ("x-strada-profile-id", "a"),
        ("x-strada-profile-token", "b"),
    ]);
    assert_eq!(
        viewer(&pair),
        ViewerResolution::Unavailable {
            why: said.to_owned()
        }
    );
}
