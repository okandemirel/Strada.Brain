//! Cases recorded from the original by `rust/fixtures/sb-security/W2-SEC3/record.ts`:
//! `cases.json` while the port was written, `heldout.json` with another seed afterwards.
//! `SB_SECURITY_FIXTURE` replays one more file, for a differential run over many seeds.

// A step of a `void` method is written as the call itself.
#![allow(clippy::unit_arg)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Meta;
use sb_replay::{
    Case, Outcome, TempDir, assert_replay, load_here, number, object, replay, to_number,
};
use sb_security::Error;
use sb_security::security::auth_hardened::{
    self as auth, AuthConfigPatch, AuthResult, AuthUser, BruteForceOptions, BruteForceProtection,
    HardenedAuthManager, JwtManager, JwtPurpose, MfaManager, PasswordHasher, Permission,
    RegisterUserOptions, Registration, SessionHandle, SessionManager, User, UserHandle, UserRole,
};
use sb_security::security::communication::{
    self as comm, HeaderValue, Message, PinnedCertificate, SecureWebSocketManager, TlsConfig,
    TlsSecurityManager, TlsVersion, WebSocketConnectionRequest, WebSocketSecurityConfig,
};
use sb_security::security::entropy::hooks;

const T0: f64 = 1_893_456_000_000.0;

// ── The pinned world ───────────────────────────────────────────────────────

thread_local! {
    static BASE: Cell<f64> = const { Cell::new(T0) };
    static TICKS: Cell<f64> = const { Cell::new(0.0) };
    static DRAWS: Cell<usize> = const { Cell::new(0) };
}

const MARK: &str = "-- replay mark --";

fn debug(message: &str, meta: Option<Meta>) {
    let logger = sb_log::get_logger().expect("a logger");
    logger.debug(message, meta).expect("a line");
}

/// What the process's logger was given since the mark, the draws among it.
fn since() -> Value {
    let ring = sb_log::get_logger().expect("a logger").ring_buffer();
    let from = ring
        .iter()
        .rposition(|e| e.message == MARK)
        .expect("the mark is still kept");
    list(ring.iter().skip(from + 1), |e| {
        let meta = e.meta.clone().map_or(Value::Null, Value::Object);
        Value::Array(vec![
            s(e.level.name()),
            Value::String(e.message.clone()),
            meta,
        ])
    })
}

fn s(text: impl AsRef<str>) -> Value {
    Value::String(JsString::from(text.as_ref()))
}

fn list<T>(items: impl IntoIterator<Item = T>, mut each: impl FnMut(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(&mut each).collect())
}

/// An object of the fields that are there.
fn present<const N: usize>(fields: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect::<Object>(),
    )
}

fn pin_world() {
    static LOGGER: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = LOGGER.get_or_init(|| TempDir::new().expect("a folder for the log"));
    let file = format!("{}/log", dir.path());
    sb_log::create_logger("debug", &file).expect("a logger");
}

fn reset() {
    BASE.set(T0);
    TICKS.set(0.0);
    DRAWS.set(0);
    hooks::set_clock(Some(Box::new(|| {
        let at = BASE.get() + TICKS.get();
        TICKS.set(TICKS.get() + 1.0);
        at
    })));
    hooks::set_random(Some(Box::new(|size| {
        DRAWS.set(DRAWS.get() + 1);
        debug(&format!("random {size}"), None);
        (0..size)
            .map(|j| ((DRAWS.get() * 37 + j * 11 + 5) & 255) as u8)
            .collect()
    })));
    auth::reset_auth_manager_for_tests();
}

fn advance(by: f64) {
    BASE.set(BASE.get() + by);
}

fn error_name(error: &Error) -> &'static str {
    match error {
        Error::Range(_) => "RangeError",
        Error::TypeError(_) => "TypeError",
        _ => "Error",
    }
}

/// One step's entry: what came back or was thrown, then what happened on the way.
fn entry(result: Result<Value, Error>) -> Value {
    let log = since();
    match result {
        Ok(Value::Undefined) => object([("r", object([("$js", s("undefined"))])), ("log", log)]),
        Ok(value) => object([("r", value), ("log", log)]),
        Err(e) => object([
            (
                "threw",
                object([("name", s(error_name(&e))), ("message", s(e.to_string()))]),
            ),
            ("log", log),
        ]),
    }
}

fn done(run: impl FnOnce() -> Result<Value, Error>) -> Value {
    debug(MARK, None);
    entry(run())
}

// ── Reading inputs ─────────────────────────────────────────────────────────

static UNDEFINED: Value = Value::Undefined;
static NULL: Value = Value::Null;

fn at(value: &Value, i: usize) -> &Value {
    value
        .as_array()
        .and_then(|a| a.get(i))
        .unwrap_or(&UNDEFINED)
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !matches!(v, Value::Undefined))
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn opt_text(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.to_string_lossy())
}

/// A number a step holds, `$js` forms included.
fn num(value: &Value) -> f64 {
    to_number(value)
}

fn opt_num(value: &Value, key: &str) -> Option<f64> {
    field(value, key).map(to_number)
}

fn opt_bool(value: &Value, key: &str) -> Option<bool> {
    field(value, key).and_then(Value::as_bool)
}

fn steps(case: &Case) -> Vec<Value> {
    case.input
        .get("steps")
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

/// Runs every step; `advance` and `clock` move the clock as the recording did.
fn each_step(case: &Case, mut run: impl FnMut(&str, &Value) -> Result<Value, Error>) -> Value {
    list(steps(case), |step| {
        let what = text(at(&step, 0));
        match what.as_str() {
            "advance" => {
                advance(num(at(&step, 1)));
                Value::Null
            }
            "clock" => {
                BASE.set(num(at(&step, 1)));
                TICKS.set(0.0);
                Value::Null
            }
            _ => done(|| run(&what, &step)),
        }
    })
}

// ── Shapes ─────────────────────────────────────────────────────────────────

fn role(name: &str) -> UserRole {
    UserRole::ALL
        .into_iter()
        .find(|r| r.as_str() == name)
        .expect("a role")
}

fn permission(value: &Value) -> Permission {
    let name = text(value);
    Permission::ALL
        .into_iter()
        .find(|p| p.as_str() == name)
        .expect("a permission")
}

fn permission_list(value: &Value) -> Vec<Permission> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(permission)
        .collect()
}

fn user_in(value: &Value) -> User {
    let get = |k: &str| value.get(k).map(text).unwrap_or_default();
    User {
        id: get("id"),
        username: get("username"),
        email: get("email"),
        role: value
            .get("role")
            .map_or(UserRole::Viewer, |r| role(&text(r))),
        permissions: auth::permissions(permission_list(value.get("permissions").unwrap_or(&NULL))),
        mfa_enabled: false,
        mfa_secret: None,
        password_hash: None,
        failed_login_attempts: 0.0,
        locked_until: None,
        last_login_at: None,
        created_at: 0.0,
    }
}

fn permissions_out(list_of: &[Permission]) -> Value {
    list(list_of, |p| s(p.as_str()))
}

fn user_out(user: &User) -> Value {
    present([
        ("id", Some(s(&user.id))),
        ("username", Some(s(&user.username))),
        ("email", Some(s(&user.email))),
        ("role", Some(s(user.role.as_str()))),
        (
            "permissions",
            Some(permissions_out(&user.permissions.borrow())),
        ),
        ("mfaEnabled", Some(Value::Bool(user.mfa_enabled))),
        ("mfaSecret", user.mfa_secret.as_ref().map(s)),
        ("passwordHash", user.password_hash.as_ref().map(s)),
        (
            "failedLoginAttempts",
            Some(number(user.failed_login_attempts)),
        ),
        ("lockedUntil", user.locked_until.map(number)),
        ("lastLoginAt", user.last_login_at.map(number)),
        ("createdAt", Some(number(user.created_at))),
    ])
}

fn session_out(session: &SessionHandle) -> Value {
    let x = session.borrow();
    object([
        ("id", s(&x.id)),
        ("userId", s(&x.user_id)),
        ("token", s(&x.token)),
        ("refreshToken", s(&x.refresh_token)),
        ("createdAt", number(x.created_at)),
        ("expiresAt", number(x.expires_at)),
        ("refreshExpiresAt", number(x.refresh_expires_at)),
        ("lastActivityAt", number(x.last_activity_at)),
        ("ipAddress", s(&x.ip_address)),
        ("userAgent", s(&x.user_agent)),
        ("isValid", Value::Bool(x.is_valid)),
    ])
}

fn auth_user_out(user: &AuthUser) -> Value {
    match user {
        AuthUser::Full(user) => user_out(&user.borrow()),
        AuthUser::Pending {
            id,
            username,
            email,
            role,
        } => object([
            ("id", s(id)),
            ("username", s(username)),
            ("email", s(email)),
            ("role", s(role.as_str())),
        ]),
    }
}

fn result_out(r: &AuthResult) -> Value {
    present([
        ("success", Some(Value::Bool(r.success))),
        ("user", r.user.as_ref().map(auth_user_out)),
        ("session", r.session.as_ref().map(session_out)),
        (
            "tokens",
            r.tokens.as_ref().map(|t| {
                object([
                    ("accessToken", s(&t.access_token)),
                    ("refreshToken", s(&t.refresh_token)),
                ])
            }),
        ),
        ("requiresMfa", r.requires_mfa.map(Value::Bool)),
        ("mfaToken", r.mfa_token.as_ref().map(s)),
        ("error", r.error.as_ref().map(s)),
        ("retryAfter", r.retry_after.map(number)),
    ])
}

fn config_in(value: &Value) -> AuthConfigPatch {
    let string = |k: &str| field(value, k).map(text);
    AuthConfigPatch {
        jwt_secret: string("jwtSecret"),
        jwt_expires_in: opt_num(value, "jwtExpiresIn"),
        jwt_refresh_expires_in: opt_num(value, "jwtRefreshExpiresIn"),
        session_timeout: opt_num(value, "sessionTimeout"),
        max_login_attempts: opt_num(value, "maxLoginAttempts"),
        lockout_duration: opt_num(value, "lockoutDuration"),
        issuer: string("issuer"),
        audience: string("audience"),
        require_mfa: opt_bool(value, "requireMfa"),
        password_min_length: opt_num(value, "passwordMinLength"),
        bcrypt_rounds: opt_num(value, "bcryptRounds"),
    }
}

fn purpose(value: &Value) -> JwtPurpose {
    if text(value) == "mfa" {
        JwtPurpose::Mfa
    } else {
        JwtPurpose::Access
    }
}

fn shared<T>(value: T) -> Rc<RefCell<T>> {
    Rc::new(RefCell::new(value))
}

fn unit(result: ()) -> Result<Value, Error> {
    let () = result;
    Ok(Value::Null)
}

// ── Ops ────────────────────────────────────────────────────────────────────

fn brute(case: &Case) -> Value {
    let input = &case.input;
    let mut guard = BruteForceProtection::new(
        opt_num(input, "max"),
        opt_num(input, "lockout"),
        BruteForceOptions {
            forget_after_ms: opt_num(input, "forget"),
            max_tracked_keys: opt_num(input, "cap"),
        },
    );
    each_step(case, |what, step| {
        let key = text(at(step, 1));
        Ok(match what {
            "can" => {
                let a = guard.can_attempt(&key);
                present([
                    ("allowed", Some(Value::Bool(a.allowed))),
                    ("retryAfter", a.retry_after.map(number)),
                ])
            }
            "fail" => return unit(guard.record_failure(&key)),
            "success" => return unit(guard.record_success(&key)),
            "reset" => return unit(guard.reset(&key)),
            "count" => number(guard.get_attempt_count(&key)),
            _ => number(guard.tracked_key_count() as f64),
        })
    })
}

fn rbac(case: &Case) -> Value {
    each_step(case, |what, step| {
        if what == "role" {
            return Ok(permissions_out(
                &auth::get_role_permissions(role(&text(at(step, 1)))).borrow(),
            ));
        }
        let mut user = user_in(&NULL);
        user.permissions = auth::permissions(permission_list(at(step, 1)));
        Ok(Value::Bool(match what {
            "has" => auth::has_permission(&user, permission(at(step, 2))),
            "any" => auth::has_any_permission(&user, &permission_list(at(step, 2))),
            _ => auth::has_all_permissions(&user, &permission_list(at(step, 2))),
        }))
    })
}

fn password(case: &Case) -> Value {
    let hasher = PasswordHasher;
    // A settled task's value: these steps take no other turn.
    each_step(case, |what, step| {
        let password = text(at(step, 1));
        if what == "hash" {
            let out = hasher.hash(&password).peek().expect("settled");
            out.map(s)
        } else {
            let out = hasher
                .verify(&password, &text(at(step, 2)))
                .peek()
                .expect("settled");
            out.map(Value::Bool)
        }
    })
}

fn jwt(case: &Case) -> Value {
    let manager = RefCell::new(
        JwtManager::new(config_in(case.input.get("config").unwrap_or(&NULL))).expect("a logger"),
    );
    each_step(case, |what, step| {
        Ok(match what {
            "gen" => s(manager
                .borrow()
                .generate_token(&user_in(at(step, 1)), purpose(at(step, 2)))?),
            "verify" => {
                let v = manager
                    .borrow()
                    .verify_token(&text(at(step, 1)), purpose(at(step, 2)));
                present([
                    ("valid", Some(Value::Bool(v.valid))),
                    ("payload", v.payload),
                    ("error", v.error.map(s)),
                ])
            }
            "revoke" => {
                let expires = Some(at(step, 2))
                    .filter(|v| !matches!(v, Value::Null))
                    .map(num);
                return unit(
                    manager
                        .borrow_mut()
                        .revoke_token(&text(at(step, 1)), expires),
                );
            }
            "cleanup" => return unit(manager.borrow_mut().cleanup_revoked_tokens()),
            _ => s(manager.borrow().generate_refresh_token()?),
        })
    })
}

fn mfa(case: &Case) -> Value {
    let mut manager = MfaManager::new();
    each_step(case, |what, step| {
        let (a, b, c) = (text(at(step, 1)), text(at(step, 2)), text(at(step, 3)));
        Ok(match what {
            "secret" => s(manager.generate_secret()?),
            "backup" => list(manager.generate_backup_codes(&a)?, s),
            "totp" => Value::Bool(manager.verify_totp(&a, &b)?),
            _ => {
                let r = manager.verify_mfa(&a, &b, &c)?;
                present([
                    ("success", Some(Value::Bool(r.success))),
                    ("error", r.error.map(s)),
                    ("remainingAttempts", r.remaining_attempts.map(number)),
                ])
            }
        })
    })
}

fn session(case: &Case) -> Value {
    let mut manager = SessionManager::new(config_in(case.input.get("config").unwrap_or(&NULL)))
        .expect("a logger");
    let undefined = || Value::Undefined;
    each_step(case, |what, step| {
        let (a, b, c, d, e) = (
            text(at(step, 1)),
            text(at(step, 2)),
            text(at(step, 3)),
            text(at(step, 4)),
            text(at(step, 5)),
        );
        Ok(match what {
            "create" => {
                let mut user = user_in(&NULL);
                user.id = a;
                session_out(&manager.create_session(&user, &b, &c, &d, &e)?)
            }
            "get" => manager
                .get_session(&a)
                .as_ref()
                .map_or_else(undefined, session_out),
            "kill" => {
                if let Some(session) = manager.get_session(&a) {
                    session.borrow_mut().is_valid = false;
                }
                Value::Null
            }
            "validate" => {
                let v = manager.validate_session(&a);
                present([
                    ("valid", Some(Value::Bool(v.valid))),
                    ("session", v.session.as_ref().map(session_out)),
                    ("error", v.error.map(s)),
                ])
            }
            "invalidate" => return unit(manager.invalidate_session(&a)),
            "invalidateUser" => number(manager.invalidate_user_sessions(&a) as f64),
            "cleanup" => number(manager.cleanup_expired_sessions() as f64),
            _ => list(&manager.get_user_sessions(&a), session_out),
        })
    })
}

fn registration_out(r: Registration) -> Value {
    present([
        ("success", Some(Value::Bool(r.success))),
        ("user", r.user.map(|u| user_out(&u.borrow()))),
        ("error", r.error.map(s)),
    ])
}

async fn register(manager: Rc<HardenedAuthManager>, a: Value) -> Result<Registration, Error> {
    let role_of = opt_text(at(&a, 3)).map(|r| role(&r));
    let options = RegisterUserOptions {
        allow_privileged_role_assignment: at(&a, 4).as_bool().unwrap_or(false),
    };
    let (u, e, p) = (text(at(&a, 0)), text(at(&a, 1)), text(at(&a, 2)));
    manager.register_user(&u, &e, &p, role_of, options).await
}

async fn login(manager: Rc<HardenedAuthManager>, a: Value) -> Result<AuthResult, Error> {
    let (u, p, ip, ua) = (
        text(at(&a, 0)),
        text(at(&a, 1)),
        text(at(&a, 2)),
        text(at(&a, 3)),
    );
    manager.authenticate(&u, &p, &ip, &ua).await
}

async fn manager_step(manager: &Rc<HardenedAuthManager>, step: &Value) -> Result<Value, Error> {
    let what = text(at(step, 0));
    let rest = Value::Array(
        step.as_array()
            .unwrap_or_default()
            .iter()
            .skip(1)
            .cloned()
            .collect(),
    );
    let (a, b, c, d) = (
        text(at(step, 1)),
        text(at(step, 2)),
        text(at(step, 3)),
        text(at(step, 4)),
    );
    Ok(match what.as_str() {
        "register" => registration_out(sb_rt::start(register(manager.clone(), rest)).await?),
        "registerBoth" => {
            let both: Vec<_> = (1..=2)
                .map(|i| sb_rt::start(register(manager.clone(), at(step, i).clone())))
                .collect();
            let both = sb_rt::try_all(both).await?;
            list(both, registration_out)
        }
        "login" => result_out(&sb_rt::start(login(manager.clone(), rest)).await?),
        "loginBoth" => {
            let both: Vec<_> = (1..=2)
                .map(|i| {
                    let manager = manager.clone();
                    let args = at(step, i).clone();
                    sb_rt::start(async move { login(manager, args).await.map(Rc::new) })
                })
                .collect();
            let both = sb_rt::try_all(both).await?;
            list(both, |r| result_out(&r))
        }
        "mfaLogin" => result_out(&manager.verify_mfa_and_authenticate(&a, &b, &c, &d)?),
        "refresh" => result_out(&manager.refresh_token(&a, &b)?),
        "logout" => Value::Bool(manager.logout(&a)),
        "logoutAll" => number(manager.logout_all(&a) as f64),
        "enableMfa" => {
            let r = manager.enable_mfa(&a)?;
            present([
                ("success", Some(Value::Bool(r.success))),
                ("secret", r.secret.as_ref().map(s)),
                ("backupCodes", r.backup_codes.map(|c| list(c, s))),
                ("error", r.error.map(s)),
            ])
        }
        "can" => {
            let user: Option<UserHandle> = manager.get_user(&a);
            let user = user.map_or_else(|| user_in(&NULL), |u| u.borrow().clone());
            Value::Bool(manager.has_permission(&user, permission(at(step, 2))))
        }
        "getUser" => manager
            .get_user(&a)
            .map_or(Value::Null, |u| user_out(&u.borrow())),
        "all" => list(manager.get_all_users(), |u| user_out(&u.borrow())),
        "cleanup" => object([("sessionsRemoved", number(manager.cleanup() as f64))]),
        "set" => {
            if let Some(user) = manager.get_user(&a) {
                let mut user = user.borrow_mut();
                match b.as_str() {
                    "passwordHash" => user.password_hash = Some(c),
                    other => panic!("no such field: {other}"),
                }
            }
            Value::Null
        }
        "grant" => {
            if let Some(user) = manager.get_user(&a) {
                let held = user.borrow().permissions.clone();
                held.borrow_mut().push(permission(at(step, 2)));
            }
            let matrix = auth::get_role_permissions(role(&c));
            let before = permissions_out(&matrix.borrow());
            matrix.borrow_mut().truncate(num(at(step, 4)) as usize);
            before
        }
        other => panic!("unknown step {other}"),
    })
}

fn manager(case: &Case) -> Value {
    let manager = Rc::new(
        HardenedAuthManager::new(config_in(case.input.get("config").unwrap_or(&NULL)))
            .expect("a logger"),
    );
    let steps = steps(case);
    sb_rt::run(async move {
        let mut out = Vec::new();
        for step in steps {
            if text(at(&step, 0)) == "advance" {
                advance(num(at(&step, 1)));
                out.push(Value::Null);
            } else {
                debug(MARK, None);
                out.push(entry(manager_step(&manager, &step).await));
            }
        }
        Value::Array(out)
    })
    .expect("a run")
}

fn singleton(case: &Case) -> Value {
    let steps = steps(case);
    sb_rt::run(async move {
        let mut seen: Vec<Rc<HardenedAuthManager>> = Vec::new();
        let mut out = Vec::new();
        for step in steps {
            let what = text(at(&step, 0));
            debug(MARK, None);
            let result: Result<Value, Error> = async {
                Ok(match what.as_str() {
                    "configure" => {
                        return unit(auth::configure_auth_manager(config_in(at(&step, 1))));
                    }
                    "reset" => return unit(auth::reset_auth_manager_for_tests()),
                    "jwt" => {
                        let user = user_in(&object([
                            ("id", s("i")),
                            ("username", s("n")),
                            ("role", s("viewer")),
                        ]));
                        s(JwtManager::new(config_in(at(&step, 1)))?
                            .generate_token(&user, JwtPurpose::Access)?)
                    }
                    "register" => {
                        let manager = auth::get_auth_manager()?;
                        let password = text(at(&step, 1));
                        let r = sb_rt::start(async move {
                            manager
                                .register_user(
                                    "s",
                                    "s@invented.test",
                                    &password,
                                    None,
                                    RegisterUserOptions::default(),
                                )
                                .await
                        })
                        .await?;
                        present([
                            ("success", Some(Value::Bool(r.success))),
                            ("error", r.error.map(s)),
                        ])
                    }
                    other => {
                        let manager = auth::get_auth_manager()?;
                        if !seen.iter().any(|m| Rc::ptr_eq(m, &manager)) {
                            seen.push(manager.clone());
                        }
                        if other == "proxy" {
                            number(manager.get_all_users().len() as f64)
                        } else {
                            let at = seen.iter().position(|m| Rc::ptr_eq(m, &manager));
                            number(at.unwrap_or_default() as f64)
                        }
                    }
                })
            }
            .await;
            out.push(entry(result));
        }
        Value::Array(out)
    })
    .expect("a run")
}

/// The bytes of a hex string.
fn from_hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .filter_map(|pair| std::str::from_utf8(pair).ok())
        .filter_map(|pair| u8::from_str_radix(pair, 16).ok())
        .collect()
}

fn tokens(case: &Case) -> Value {
    each_step(case, |what, step| {
        let a = text(at(step, 1));
        Ok(match what {
            "hash" => s(comm::hash_token(&a)),
            "compare" => Value::Bool(comm::compare_tokens(&a, &text(at(step, 2)))),
            "generate" => {
                let length = Some(at(step, 1))
                    .filter(|v| !matches!(v, Value::Null))
                    .map(num);
                s(comm::generate_secure_token(length)?)
            }
            "fingerprint" => s(comm::extract_public_key_fingerprint(&from_hex(&a))),
            _ => s(comm::generate_certificate_pin(&from_hex(&a))),
        })
    })
}

fn tls(case: &Case) -> Value {
    let dir = TempDir::new().expect("a folder");
    let root = PathBuf::from(dir.path());
    fs::write(root.join("cert.pem"), "invented certificate bytes\n").expect("written");
    fs::write(root.join("key.pem"), [0, 1, 2, 255]).expect("written");
    fs::write(root.join("ca.pem"), "invented ca\n").expect("written");
    fs::write(root.join("empty"), "").expect("written");
    fs::create_dir(root.join("folder")).expect("made");
    let root_text = root.to_string_lossy().into_owned();

    let config = case.input.get("config").unwrap_or(&NULL);
    let place = |k: &str| {
        field(config, k).map(text).map(|name| {
            if name.is_empty() {
                name
            } else {
                format!("{root_text}/{name}")
            }
        })
    };
    let version = |k: &str| {
        field(config, k).map(|v| match text(v).as_str() {
            "TLSv1.2" => TlsVersion::V12,
            _ => TlsVersion::V13,
        })
    };
    let mut manager = TlsSecurityManager::new(TlsConfig {
        cert_path: place("certPath"),
        key_path: place("keyPath"),
        ca_path: place("caPath"),
        cert_chain_path: field(config, "certChainPath").map(text),
        min_version: version("minVersion"),
        max_version: version("maxVersion"),
        cipher_suites: field(config, "cipherSuites")
            .map(|v| v.as_array().unwrap_or_default().iter().map(text).collect())
            .map(shared),
        request_cert: opt_bool(config, "requestCert"),
        reject_unauthorized: opt_bool(config, "rejectUnauthorized"),
        hsts_enabled: opt_bool(config, "hstsEnabled"),
        hsts_max_age: opt_num(config, "hstsMaxAge"),
        hsts_include_subdomains: opt_bool(config, "hstsIncludeSubdomains"),
        hsts_preload: opt_bool(config, "hstsPreload"),
    })
    .expect("a logger");

    let hex = |b: &[u8]| s(b.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let out = each_step(case, |what, step| {
        let a = text(at(step, 1));
        Ok(match what {
            "options" => {
                let o = manager.get_https_options()?;
                present([
                    ("minVersion", Some(s(o.min_version))),
                    ("maxVersion", o.max_version.map(s)),
                    ("cert", o.cert.as_deref().map(hex)),
                    ("key", o.key.as_deref().map(hex)),
                    ("ca", o.ca.as_deref().map(hex)),
                    ("ciphers", Some(s(&o.ciphers))),
                    ("requestCert", o.request_cert.map(Value::Bool)),
                    ("rejectUnauthorized", o.reject_unauthorized.map(Value::Bool)),
                ])
            }
            "hsts" => s(manager.get_hsts_header()),
            "headers" => list(manager.get_security_headers(), |(k, v)| {
                Value::Array(vec![s(k), s(v)])
            }),
            "version" => Value::Bool(manager.is_tls_version_acceptable(&a)),
            "cipher" => Value::Bool(manager.is_cipher_secure(&a)),
            "pin" => {
                let cert = at(step, 1);
                return unit(manager.pin_certificate(shared(PinnedCertificate {
                    fingerprint: cert.get("fingerprint").map(text).unwrap_or_default(),
                    hostname: cert.get("hostname").map(text).unwrap_or_default(),
                    expires_at: cert.get("expiresAt").map_or(f64::NAN, num),
                    issuer: None,
                    subject: None,
                })));
            }
            "unpin" => Value::Bool(manager.unpin_certificate(&a)),
            _ => {
                let r = manager.verify_certificate(&a, &from_hex(&text(at(step, 2))));
                present([
                    ("secure", Some(Value::Bool(r.secure))),
                    (
                        "certificate",
                        r.certificate.map(|c| {
                            object([
                                ("subject", s(&c.subject)),
                                ("issuer", s(&c.issuer)),
                                ("validFrom", number(c.valid_from)),
                                ("validTo", number(c.valid_to)),
                                ("fingerprint", s(&c.fingerprint)),
                            ])
                        }),
                    ),
                    ("error", r.error.map(s)),
                    ("pinned", r.pinned.map(Value::Bool)),
                ])
            }
        })
    });
    let written = sb_js::json::stringify(&out).expect("json");
    // As JSON writes it, each `\` twice.
    let root_text = root_text.replace('\\', "\\\\");
    // Node on Windows names a file by what it asked the system for.
    let written = match cfg!(windows) && !NATIVE.get() {
        true => written.replace(&format!("{root_text}\\\\"), "$D/"),
        false => written,
    };
    sb_js::json::parse(&written.replace(&root_text, "$D")).expect("json")
}

fn request_in(value: &Value) -> WebSocketConnectionRequest {
    let headers = value
        .get("headers")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(name, v)| {
                    let v = match v.as_array() {
                        Some(many) => HeaderValue::Many(many.iter().map(text).collect()),
                        None => HeaderValue::One(text(v)),
                    };
                    (name.to_string_lossy(), v)
                })
                .collect()
        })
        .unwrap_or_default();
    WebSocketConnectionRequest {
        secure: opt_bool(value, "secure").unwrap_or(false),
        origin: field(value, "origin").map(text),
        headers,
    }
}

fn ws(case: &Case) -> Value {
    let config = case.input.get("config").unwrap_or(&NULL);
    let validator = field(config, "validator").map(text).map(|kind| {
        let check: comm::AuthTokenValidator = Rc::new(move |token, request| {
            let mut meta = Meta::new();
            meta.insert("sent", token);
            meta.insert("secure", request.secure);
            debug("validator", Some(meta));
            match kind.as_str() {
                "throws" => Err(Error::Thrown("validator failed".to_owned())),
                "secure" => Ok(request.secure),
                _ => Ok(token == "good"),
            }
        });
        check
    });
    let manager = SecureWebSocketManager::new(WebSocketSecurityConfig {
        require_secure: opt_bool(config, "requireSecure"),
        allowed_origins: field(config, "allowedOrigins")
            .map(|v| v.as_array().unwrap_or_default().iter().map(text).collect())
            .map(shared),
        max_message_size: opt_num(config, "maxMessageSize"),
        rate_limit_per_minute: opt_num(config, "rateLimitPerMinute"),
        connection_timeout: opt_num(config, "connectionTimeout"),
        ping_interval: opt_num(config, "pingInterval"),
        require_auth: opt_bool(config, "requireAuth"),
        auth_token: field(config, "authToken").map(text),
        auth_token_validator: validator,
    })
    .expect("a logger");
    each_step(case, |what, step| {
        let id = text(at(step, 1));
        Ok(match what {
            "connect" => {
                let token = opt_text(at(step, 2));
                let r = manager.validate_connection(&request_in(at(step, 1)), token.as_deref())?;
                present([
                    ("allowed", Some(Value::Bool(r.allowed))),
                    ("error", r.error.map(s)),
                    ("connectionId", r.connection_id.map(s)),
                ])
            }
            "message" => {
                let (kind, body) = (text(at(step, 2)), text(at(step, 3)));
                let huge;
                let message = match kind.as_str() {
                    "text" => Message::Text(&body),
                    "bytes" => Message::Bytes(body.as_bytes()),
                    _ => {
                        huge = vec![0_u8; 10 * 1024 * 1024 + 1];
                        Message::Bytes(&huge)
                    }
                };
                let r = manager.validate_message(&id, message);
                present([
                    ("allowed", Some(Value::Bool(r.allowed))),
                    ("error", r.error.map(s)),
                ])
            }
            "health" => {
                let h = manager.check_connection_health(&id);
                present([
                    ("valid", Some(Value::Bool(h.valid))),
                    ("shouldPing", h.should_ping.map(Value::Bool)),
                ])
            }
            "close" => return unit(manager.close_connection(&id)),
            "stats" => {
                let x = manager.get_stats();
                object([
                    ("totalConnections", number(x.total_connections as f64)),
                    (
                        "authenticatedConnections",
                        number(x.authenticated_connections as f64),
                    ),
                    ("averageMessageRate", number(x.average_message_rate)),
                ])
            }
            _ => number(manager.cleanup() as f64),
        })
    })
}

fn exports(case: &Case) -> Value {
    each_step(case, |what, _| {
        Ok(match what {
            "lists" => Value::Array(vec![
                list(comm::TLS13_CIPHERS, s),
                list(comm::TLS12_CIPHERS, s),
                list(comm::FORBIDDEN_CIPHERS, s),
            ]),
            "tls" => {
                let tls = comm::tls_security()?;
                let tls = tls.borrow();
                Value::Array(vec![
                    s(tls.get_hsts_header()),
                    Value::Bool(tls.is_cipher_secure("ECDHE-RSA-CHACHA20-POLY1305")),
                ])
            }
            _ => {
                let ws = comm::ws_security()?;
                let r = ws.validate_connection(
                    &WebSocketConnectionRequest {
                        secure: true,
                        ..WebSocketConnectionRequest::default()
                    },
                    None,
                )?;
                present([
                    ("allowed", Some(Value::Bool(r.allowed))),
                    ("error", r.error.map(s)),
                    ("connectionId", r.connection_id.map(s)),
                ])
            }
        })
    })
}

fn chain(case: &Case) -> Value {
    let decode = |value: &Value| -> Vec<Vec<u8>> {
        value
            .as_array()
            .unwrap_or_default()
            .iter()
            .map(|b| openssl::base64::decode_block(&text(b)).expect("base64"))
            .collect()
    };
    each_step(case, |_, step| {
        let (certs, cas) = (decode(at(step, 1)), decode(at(step, 2)));
        let certs: Vec<&[u8]> = certs.iter().map(Vec::as_slice).collect();
        let cas: Vec<&[u8]> = cas.iter().map(Vec::as_slice).collect();
        let r = comm::validate_certificate_chain(&certs, &cas)?;
        Ok(present([
            ("valid", Some(Value::Bool(r.valid))),
            ("error", r.error.map(s)),
        ]))
    })
}

fn run(case: &Case) -> Outcome {
    reset();
    let value = match case.op.as_str() {
        "brute" => brute(case),
        "rbac" => rbac(case),
        "password" => password(case),
        "jwt" => jwt(case),
        "mfa" => mfa(case),
        "session" => session(case),
        "manager" => manager(case),
        "singleton" => singleton(case),
        "tokens" => tokens(case),
        "tls" => tls(case),
        "ws" => ws(case),
        "exports" => exports(case),
        "chain" => chain(case),
        other => return Outcome::error("Error", format!("unknown op {other}")),
    };
    Outcome::Ok(value)
}

thread_local! {
    /// The case being played was recorded on this system: its separators are compared as they are.
    static NATIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One file at a time: the process has one logger, and `since` reads its ring.
static ONE_FILE: Mutex<()> = Mutex::new(());

fn replay_file(path: PathBuf) {
    let _turn = ONE_FILE.lock().unwrap_or_else(PoisonError::into_inner);
    pin_world();
    if !cfg!(windows) {
        assert_replay(&path, run);
        return;
    }
    // Left out on Windows: the recorded answers with `ENOTDIR`, a path below a file. Windows says
    // `ENOENT` there, to Node too. Listed in sb-proc/RECORD-W10-WIN1.md.
    let mut cases = load_here(&path).expect("the fixture");
    cases.retain(|case| match &case.expect {
        Outcome::Ok(value) => !sb_js::json::stringify(value)
            .expect("json")
            .contains("ENOTDIR"),
        Outcome::Err { message, .. } => !message.contains("ENOTDIR"),
    });
    let here = sb_replay::recorded_here(&path).expect("this system's recording");
    let report = replay(&cases, |case| {
        NATIVE.set(here.contains(&case.name));
        run(case)
    });
    assert!(report.failed == 0, "{}: {report}", path.display());
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-security/W2-SEC3")
        .join(name)
}

#[test]
fn heldout_cases_replay() {
    replay_file(fixture("heldout.json"));
}

#[test]
fn recorded_cases_replay() {
    replay_file(fixture("cases.json"));
    if let Some(more) = std::env::var_os("SB_SECURITY_FIXTURE") {
        replay_file(PathBuf::from(more));
    }
}
