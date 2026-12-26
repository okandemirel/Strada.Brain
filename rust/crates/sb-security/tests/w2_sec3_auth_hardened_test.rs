//! `src/security/auth-hardened.test.ts`.

use std::cell::Cell;
use std::rc::Rc;

use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::sign::Signer;
use sb_security::security::auth_hardened::*;
use sb_security::security::entropy::hooks;

const TEST_JWT_SECRET: &str = "test-secret-minimum-length-for-jwt-signing-purposes";

/// `getLogger` mocked to nothing: the logger of this process writes into a throwaway folder.
fn quiet() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().expect("a folder"));
    sb_log::create_logger("error", &format!("{}/log", dir.path())).expect("a logger");
    hooks::set_clock(None);
    reset_auth_manager_for_tests();
}

/// `vi.useFakeTimers()`: the clock stands where the handle says.
fn fake_timers(start: f64) -> Rc<Cell<f64>> {
    let at = Rc::new(Cell::new(start));
    let read = at.clone();
    hooks::set_clock(Some(Box::new(move || read.get())));
    at
}

fn advance(clock: &Cell<f64>, ms: f64) {
    clock.set(clock.get() + ms);
}

/// `new Date("2026-03-17T12:00:00Z").getTime()`.
const MARCH: f64 = 1_773_748_800_000.0;

fn user() -> User {
    User {
        id: "user-1".into(),
        username: "testuser".into(),
        email: "test@example.com".into(),
        role: UserRole::Developer,
        permissions: get_role_permissions(UserRole::Developer),
        mfa_enabled: false,
        mfa_secret: None,
        password_hash: None,
        failed_login_attempts: 0.0,
        locked_until: None,
        last_login_at: None,
        created_at: 0.0,
    }
}

fn generate_totp(secret: &str, timestamp_ms: f64) -> String {
    let mut bits = 0_u32;
    let mut value = 0_u32;
    let mut bytes = Vec::new();
    for c in secret.chars() {
        let index = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
            .find(c)
            .expect("a base32 character");
        value = (value << 5) | index as u32;
        bits += 5;
        if bits >= 8 {
            bytes.push((value >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    let counter = ((timestamp_ms / 1000.0 / 30.0).floor() as u64).to_be_bytes();
    let key = PKey::hmac(&bytes).expect("a key");
    let mut signer = Signer::new(MessageDigest::sha1(), &key).expect("a signer");
    signer.update(&counter).expect("signed");
    let digest = signer.sign_to_vec().expect("a digest");
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let word = u32::from_be_bytes(digest[offset..offset + 4].try_into().expect("four bytes"));
    format!("{:06}", (word & 0x7fff_ffff) % 1_000_000)
}

// ── PasswordHasher ─────────────────────────────────────────────────────────

fn hash(password: &str) -> String {
    PasswordHasher
        .hash(password)
        .peek()
        .expect("settled")
        .expect("a hash")
}

fn verify(password: &str, stored: &str) -> bool {
    PasswordHasher
        .verify(password, stored)
        .peek()
        .expect("settled")
        .expect("an answer")
}

#[test]
fn should_hash_a_password_and_return_scrypt_format() {
    let hash = hash("my-secure-password");
    let parts: Vec<&str> = hash.split(':').collect();
    assert_eq!(parts[0], "scrypt");
    assert_eq!(sb_js::len16(parts[1]), 64);
    assert_eq!(sb_js::len16(parts[2]), 128);
}

#[test]
fn should_verify_a_correct_password() {
    let password = "correct-horse-battery-staple";
    assert!(verify(password, &hash(password)));
}

#[test]
fn should_reject_an_incorrect_password() {
    assert!(!verify("wrong-password", &hash("real-password")));
}

#[test]
fn should_produce_different_hashes_for_the_same_password() {
    assert_ne!(hash("same-password"), hash("same-password"));
}

#[test]
fn should_return_false_for_malformed_hash_strings() {
    assert!(!verify("password", "not-a-valid-hash"));
}

#[test]
fn should_return_false_for_empty_salt_or_hash_part() {
    assert!(!verify("password", ":"));
}

#[test]
fn should_use_timing_safe_comparison() {
    let hash = hash("test-password");
    assert!(verify("test-password", &hash));
    assert!(!verify("wrong-password", &hash));
}

// ── JwtManager ─────────────────────────────────────────────────────────────

fn config() -> AuthConfigPatch {
    AuthConfigPatch {
        jwt_secret: Some(TEST_JWT_SECRET.into()),
        ..AuthConfigPatch::default()
    }
}

fn jwt_with(patch: impl FnOnce(&mut AuthConfigPatch)) -> JwtManager {
    let mut config = config();
    patch(&mut config);
    JwtManager::new(config).expect("a manager")
}

fn jwt() -> JwtManager {
    quiet();
    jwt_with(|_| {})
}

fn token(manager: &JwtManager) -> String {
    let mut user = user();
    user.permissions = permissions([Permission::SystemRead, Permission::FilesRead]);
    manager
        .generate_token(&user, JwtPurpose::Access)
        .expect("a token")
}

fn claim(verification: &Verification, key: &str) -> String {
    verification
        .payload
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(|v| v.as_str())
        .expect("a claim")
        .to_string_lossy()
}

fn check(manager: &JwtManager, token: &str) -> Verification {
    manager.verify_token(token, JwtPurpose::Access)
}

#[test]
fn should_generate_a_valid_jwt_token_with_three_parts() {
    assert_eq!(token(&jwt()).split('.').count(), 3);
}

#[test]
fn should_verify_a_valid_token() {
    let jwt = jwt();
    let result = check(&jwt, &token(&jwt));
    assert!(result.valid);
    assert_eq!(claim(&result, "sub"), "user-1");
    assert_eq!(claim(&result, "username"), "testuser");
    assert_eq!(claim(&result, "role"), "developer");
}

#[test]
fn should_reject_an_expired_token() {
    quiet();
    let short = jwt_with(|c| c.jwt_expires_in = Some(-1.0));
    let result = check(&short, &token(&short));
    assert!(!result.valid);
    assert_eq!(result.error, Some("Token expired"));
}

#[test]
fn should_reject_a_tampered_token() {
    let jwt = jwt();
    let token = token(&jwt);
    let parts: Vec<&str> = token.split('.').collect();
    // `{"sub":"hacker"}` in base64url.
    let tampered = format!("{}.eyJzdWIiOiJoYWNrZXIifQ.{}", parts[0], parts[2]);
    let result = check(&jwt, &tampered);
    assert!(!result.valid);
    assert_eq!(result.error, Some("Invalid signature"));
}

#[test]
fn should_reject_a_token_with_wrong_issuer() {
    let jwt = jwt();
    let other = jwt_with(|c| c.issuer = Some("other-issuer".into()));
    let result = check(&jwt, &token(&other));
    assert!(!result.valid);
    assert_eq!(result.error, Some("Invalid issuer"));
}

#[test]
fn should_reject_a_token_with_wrong_audience() {
    let jwt = jwt();
    let other = jwt_with(|c| c.audience = Some("other-audience".into()));
    let result = check(&jwt, &token(&other));
    assert!(!result.valid);
    assert_eq!(result.error, Some("Invalid audience"));
}

#[test]
fn should_revoke_a_token_by_jti() {
    let mut jwt = jwt();
    let token = token(&jwt);
    let before = check(&jwt, &token);
    assert!(before.valid);
    jwt.revoke_token(&claim(&before, "jti"), None);
    let after = check(&jwt, &token);
    assert!(!after.valid);
    assert_eq!(after.error, Some("Token revoked"));
}

#[test]
fn should_throw_when_jwt_secret_is_empty() {
    quiet();
    let none = jwt_with(|c| c.jwt_secret = Some(String::new()));
    let error = none
        .generate_token(&user(), JwtPurpose::Access)
        .expect_err("no secret");
    assert!(error.to_string().contains("JWT secret is required"));
}

#[test]
fn should_reject_invalid_token_format() {
    let result = check(&jwt(), "not-a-jwt");
    assert!(!result.valid);
    assert_eq!(result.error, Some("Invalid token format"));
}

#[test]
fn should_reject_token_with_only_two_parts() {
    let result = check(&jwt(), "only.two");
    assert!(!result.valid);
    assert_eq!(result.error, Some("Invalid token format"));
}

#[test]
fn should_generate_a_refresh_token_as_64_char_hex_string() {
    let refresh = jwt().generate_refresh_token().expect("a token");
    assert_eq!(sb_js::len16(&refresh), 64);
    assert!(
        refresh
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
}

#[test]
fn should_cleanup_only_expired_revoked_tokens() {
    let mut jwt = jwt();
    let clock = fake_timers(MARCH);
    let token = token(&jwt);
    let jti = claim(&check(&jwt, &token), "jti");
    jwt.revoke_token(&jti, None);
    assert!(!check(&jwt, &token).valid);
    jwt.cleanup_revoked_tokens();
    assert!(!check(&jwt, &token).valid);
    advance(&clock, 2.0 * 60.0 * 60.0 * 1000.0);
    jwt.cleanup_revoked_tokens();
    assert!(!check(&jwt, &token).valid);
}

// ── BruteForceProtection ───────────────────────────────────────────────────

const KEY: &str = "user@192.168.1.1";

fn protection(max: f64, lockout: f64) -> BruteForceProtection {
    hooks::set_clock(None);
    BruteForceProtection::new(Some(max), Some(lockout), BruteForceOptions::default())
}

#[test]
fn should_allow_initial_attempts() {
    let result = protection(3.0, 60_000.0).can_attempt(KEY);
    assert!(result.allowed);
    assert_eq!(result.retry_after, None);
}

#[test]
fn should_track_failures_and_return_count() {
    let mut guard = protection(3.0, 60_000.0);
    assert_eq!(guard.get_attempt_count(KEY), 0.0);
    guard.record_failure(KEY);
    assert_eq!(guard.get_attempt_count(KEY), 1.0);
    guard.record_failure(KEY);
    assert_eq!(guard.get_attempt_count(KEY), 2.0);
}

#[test]
fn should_allow_attempts_below_the_max_threshold() {
    let mut guard = protection(3.0, 60_000.0);
    guard.record_failure(KEY);
    guard.record_failure(KEY);
    assert!(guard.can_attempt(KEY).allowed);
}

#[test]
fn should_lock_after_max_failed_attempts() {
    let mut guard = protection(3.0, 60_000.0);
    for _ in 0..3 {
        guard.record_failure(KEY);
    }
    let result = guard.can_attempt(KEY);
    assert!(!result.allowed);
    assert!(result.retry_after.is_some_and(|s| s > 0.0));
}

#[test]
fn should_allow_after_lockout_expires() {
    let mut guard = protection(2.0, 5000.0);
    let clock = fake_timers(MARCH);
    guard.record_failure(KEY);
    guard.record_failure(KEY);
    assert!(!guard.can_attempt(KEY).allowed);
    advance(&clock, 5001.0);
    assert!(guard.can_attempt(KEY).allowed);
}

#[test]
fn should_reset_on_successful_login() {
    let mut guard = protection(3.0, 60_000.0);
    guard.record_failure(KEY);
    guard.record_failure(KEY);
    guard.record_success(KEY);
    assert_eq!(guard.get_attempt_count(KEY), 0.0);
    assert!(guard.can_attempt(KEY).allowed);
}

#[test]
fn should_reset_via_the_reset_method() {
    let mut guard = protection(3.0, 60_000.0);
    guard.record_failure(KEY);
    guard.record_failure(KEY);
    guard.reset(KEY);
    assert_eq!(guard.get_attempt_count(KEY), 0.0);
}

#[test]
fn escalates_across_lock_cycles() {
    let base = 1000.0;
    let mut guard = protection(2.0, base);
    let clock = fake_timers(MARCH);
    let key = "203.0.113.7";
    let mut fail = || {
        assert!(guard.can_attempt(key).allowed);
        guard.record_failure(key);
        guard.can_attempt(key).retry_after
    };
    assert_eq!(fail(), None);
    assert_eq!(fail(), Some(1.0));
    advance(&clock, base + 1.0);
    assert_eq!(fail(), Some(1.0));
    advance(&clock, base + 1.0);
    assert_eq!(fail(), Some(2.0));
    advance(&clock, 2.0 * base + 1.0);
    assert_eq!(fail(), Some(2.0));
    advance(&clock, 2.0 * base + 1.0);
    assert_eq!(fail(), Some(4.0));
    assert_eq!(guard.get_attempt_count(key), 6.0);
}

#[test]
fn locks_on_the_first_failure_when_max_attempts_is_1() {
    let mut guard = protection(1.0, 60_000.0);
    guard.record_failure("k");
    assert!(!guard.can_attempt("k").allowed);
}

#[test]
fn forgets_a_key_after_a_long_quiet_period_and_keeps_the_map_bounded() {
    let mut guard = BruteForceProtection::new(
        Some(5.0),
        Some(1000.0),
        BruteForceOptions {
            max_tracked_keys: Some(100.0),
            ..BruteForceOptions::default()
        },
    );
    let clock = fake_timers(MARCH);
    guard.record_failure("quiet");
    advance(&clock, 32.0 * 1000.0);
    assert!(guard.can_attempt("quiet").allowed);
    assert_eq!(guard.get_attempt_count("quiet"), 0.0);
    for i in 0..10_000 {
        guard.record_failure(&format!("2001:db8::{i:x}"));
    }
    assert!(guard.tracked_key_count() <= 100);
    assert_eq!(
        guard.get_attempt_count(&format!("2001:db8::{:x}", 9_999)),
        1.0
    );
}

// ── MfaManager ─────────────────────────────────────────────────────────────

fn mfa() -> MfaManager {
    hooks::set_clock(None);
    MfaManager::new()
}

fn attempt(mfa: &mut MfaManager, user: &str, secret: &str, code: &str) -> MfaVerifyResult {
    mfa.verify_mfa(user, secret, code).expect("an answer")
}

#[test]
fn should_generate_a_secret_as_a_non_empty_string() {
    assert!(!mfa().generate_secret().expect("a secret").is_empty());
}

#[test]
fn should_generate_10_backup_codes() {
    let codes = mfa().generate_backup_codes("user-1").expect("codes");
    assert_eq!(codes.len(), 10);
    for code in codes {
        assert_eq!(sb_js::len16(&code), 8);
        assert!(code.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')));
    }
}

#[test]
fn should_verify_a_backup_code_successfully_one_time_use() {
    let mut mfa = mfa();
    let codes = mfa.generate_backup_codes("user-1").expect("codes");
    assert!(attempt(&mut mfa, "user-1", "any-secret", &codes[0]).success);
    assert!(!attempt(&mut mfa, "user-1", "any-secret", &codes[0]).success);
}

#[test]
fn should_rate_limit_mfa_attempts() {
    let mut mfa = mfa();
    let user = "user-rate-limit";
    mfa.generate_backup_codes(user).expect("codes");
    for _ in 0..5 {
        attempt(&mut mfa, user, "secret", "INVALID!");
    }
    let result = attempt(&mut mfa, user, "secret", "INVALID!");
    assert!(!result.success);
    assert!(
        result
            .error
            .is_some_and(|e| e.contains("Too many attempts"))
    );
    assert_eq!(result.remaining_attempts, Some(0.0));
}

#[test]
fn limits_attempts_again_in_every_later_window() {
    let mut mfa = mfa();
    let clock = fake_timers(MARCH);
    let user = "user-windows";
    for _ in 0..3 {
        for _ in 0..5 {
            assert_eq!(
                attempt(&mut mfa, user, "secret", "000000").error,
                Some("Invalid code")
            );
        }
        let limited = attempt(&mut mfa, user, "secret", "000000");
        assert!(
            limited
                .error
                .is_some_and(|e| e.contains("Too many attempts"))
        );
        advance(&clock, 5.0 * 60.0 * 1000.0 + 1.0);
    }
}

#[test]
fn should_report_remaining_attempts_on_failure() {
    let result = attempt(&mut mfa(), "user-attempts", "secret", "INVALID!");
    assert!(!result.success);
    assert_eq!(result.remaining_attempts, Some(4.0));
}

#[test]
fn should_verify_a_valid_totp_code() {
    let mut mfa = mfa();
    fake_timers(MARCH);
    let secret = mfa.generate_secret().expect("a secret");
    let code = generate_totp(&secret, MARCH);
    assert!(attempt(&mut mfa, "user-totp", &secret, &code).success);
}

#[test]
fn should_accept_a_totp_code_within_the_allowed_clock_skew_window() {
    let mut mfa = mfa();
    fake_timers(MARCH + 30_000.0);
    let secret = mfa.generate_secret().expect("a secret");
    let code = generate_totp(&secret, MARCH);
    assert!(attempt(&mut mfa, "user-totp-window", &secret, &code).success);
}

#[test]
fn should_reject_invalid_code_format() {
    let mut mfa = mfa();
    let secret = mfa.generate_secret().expect("a secret");
    assert!(!attempt(&mut mfa, "user-totp", &secret, "abc").success);
}

// ── SessionManager ─────────────────────────────────────────────────────────

fn sessions(timeout: f64) -> SessionManager {
    quiet();
    SessionManager::new(AuthConfigPatch {
        session_timeout: Some(timeout),
        ..AuthConfigPatch::default()
    })
    .expect("a manager")
}

fn half_hour() -> SessionManager {
    sessions(30.0 * 60.0 * 1000.0)
}

fn create(manager: &mut SessionManager, token: &str) -> SessionHandle {
    manager
        .create_session(&user(), token, "refresh", "127.0.0.1", "Agent")
        .expect("a session")
}

#[test]
fn should_create_a_session_with_correct_fields() {
    let mut manager = half_hour();
    let session = manager
        .create_session(
            &user(),
            "token-abc",
            "refresh-xyz",
            "127.0.0.1",
            "TestAgent/1.0",
        )
        .expect("a session");
    let session = session.borrow();
    assert!(!session.id.is_empty());
    assert_eq!(session.user_id, "user-1");
    assert_eq!(session.token, "token-abc");
    assert_eq!(session.refresh_token, "refresh-xyz");
    assert_eq!(session.ip_address, "127.0.0.1");
    assert_eq!(session.user_agent, "TestAgent/1.0");
    assert!(session.is_valid);
}

#[test]
fn should_validate_an_active_session() {
    let mut manager = half_hour();
    let id = create(&mut manager, "token").borrow().id.clone();
    let result = manager.validate_session(&id);
    assert!(result.valid);
    assert!(result.session.is_some());
}

#[test]
fn should_return_error_for_nonexistent_session() {
    let result = half_hour().validate_session("nonexistent-id");
    assert!(!result.valid);
    assert_eq!(result.error, Some("Session not found"));
}

#[test]
fn should_invalidate_a_session() {
    let mut manager = half_hour();
    let id = create(&mut manager, "token").borrow().id.clone();
    manager.invalidate_session(&id);
    let result = manager.validate_session(&id);
    assert!(!result.valid);
    assert_eq!(result.error, Some("Session not found"));
}

#[test]
fn should_return_active_sessions_for_a_user() {
    let mut manager = half_hour();
    create(&mut manager, "t1");
    create(&mut manager, "t2");
    assert_eq!(manager.get_user_sessions("user-1").len(), 2);
}

#[test]
fn should_return_empty_array_for_user_with_no_sessions() {
    assert!(half_hour().get_user_sessions("nonexistent-user").is_empty());
}

#[test]
fn should_invalidate_all_sessions_for_a_user() {
    let mut manager = half_hour();
    for token in ["t1", "t2", "t3"] {
        create(&mut manager, token);
    }
    assert_eq!(manager.invalidate_user_sessions("user-1"), 3);
    assert!(manager.get_user_sessions("user-1").is_empty());
}

#[test]
fn should_cleanup_expired_sessions() {
    let mut manager = sessions(5000.0);
    let clock = fake_timers(MARCH);
    create(&mut manager, "t1");
    assert_eq!(manager.cleanup_expired_sessions(), 0);
    advance(&clock, 5001.0);
    assert_eq!(manager.cleanup_expired_sessions(), 1);
}

#[test]
fn should_get_session_by_id() {
    let mut manager = half_hour();
    let id = create(&mut manager, "token").borrow().id.clone();
    let found = manager.get_session(&id).expect("found");
    assert_eq!(found.borrow().id, id);
}

#[test]
fn should_return_undefined_for_unknown_session_id() {
    assert!(half_hour().get_session("unknown").is_none());
}

#[test]
fn should_update_last_activity_at_on_validate() {
    let mut manager = half_hour();
    let session = create(&mut manager, "token");
    let (id, before) = {
        let s = session.borrow();
        (s.id.clone(), s.last_activity_at)
    };
    let result = manager.validate_session(&id);
    assert!(result.valid);
    assert!(result.session.expect("a session").borrow().last_activity_at >= before);
}

// ── HardenedAuthManager ────────────────────────────────────────────────────

fn manager() -> HardenedAuthManager {
    quiet();
    HardenedAuthManager::new(AuthConfigPatch {
        password_min_length: Some(8.0),
        max_login_attempts: Some(3.0),
        lockout_duration: Some(60_000.0),
        ..config()
    })
    .expect("a manager")
}

async fn register(
    auth: &HardenedAuthManager,
    name: &str,
    email: &str,
    password: &str,
    role: Option<UserRole>,
) -> Registration {
    let options = RegisterUserOptions {
        allow_privileged_role_assignment: role.is_some_and(|r| r != UserRole::Viewer),
    };
    auth.register_user(name, email, password, role, options)
        .await
        .expect("an answer")
}

fn on_spine<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(future).expect("a run")
}

fn name_of(user: &Option<UserHandle>) -> String {
    user.as_ref().expect("a user").borrow().username.clone()
}

#[test]
fn should_register_a_privileged_user_when_explicit_approval_is_provided() {
    let auth = manager();
    on_spine(async move {
        let result = register(
            &auth,
            "alice",
            "alice@example.com",
            "strong-password-123",
            Some(UserRole::Developer),
        )
        .await;
        assert!(result.success);
        assert_eq!(name_of(&result.user), "alice");
        let user = result.user.expect("a user");
        assert_eq!(user.borrow().role, UserRole::Developer);
        assert!(user.borrow().password_hash.is_some());
    });
}

#[test]
fn should_reject_privileged_role_assignment_without_explicit_approval() {
    let auth = manager();
    on_spine(async move {
        let result = auth
            .register_user(
                "elevated",
                "elevated@example.com",
                "strong-password-123",
                Some(UserRole::Admin),
                RegisterUserOptions::default(),
            )
            .await
            .expect("an answer");
        assert!(!result.success);
        assert_eq!(
            result.error.as_deref(),
            Some("Privileged role assignment requires explicit approval")
        );
    });
}

#[test]
fn should_reject_a_password_shorter_than_minimum_length() {
    let auth = manager();
    on_spine(async move {
        let result = register(
            &auth,
            "bob",
            "bob@example.com",
            "short",
            Some(UserRole::Viewer),
        )
        .await;
        assert!(!result.success);
        assert!(
            result
                .error
                .expect("an error")
                .contains("Password must be at least")
        );
    });
}

fn rejects_second(name: &'static str, email: &'static str) {
    let auth = manager();
    on_spine(async move {
        register(
            &auth,
            "alice",
            "alice@example.com",
            "strong-password-123",
            None,
        )
        .await;
        let result = register(&auth, name, email, "another-password-1", None).await;
        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("User already exists"));
    });
}

#[test]
fn should_reject_duplicate_username() {
    rejects_second("alice", "alice2@example.com");
}

#[test]
fn should_reject_duplicate_email() {
    rejects_second("alice2", "alice@example.com");
}

#[test]
fn should_default_to_viewer_role() {
    let auth = manager();
    on_spine(async move {
        let result = register(
            &auth,
            "charlie",
            "charlie@example.com",
            "strong-password-123",
            None,
        )
        .await;
        assert!(result.success);
        assert_eq!(result.user.expect("a user").borrow().role, UserRole::Viewer);
    });
}

async fn with_test_user(auth: &HardenedAuthManager) {
    register(
        auth,
        "testuser",
        "test@example.com",
        "correct-password",
        Some(UserRole::Developer),
    )
    .await;
}

async fn log_in(auth: &HardenedAuthManager, name: &str, password: &str) -> AuthResult {
    auth.authenticate(name, password, "127.0.0.1", "TestAgent")
        .await
        .expect("an answer")
}

/// Runs a case on a manager that holds `testuser`.
fn authenticating(case: impl AsyncFnOnce(Rc<HardenedAuthManager>) + 'static) {
    let auth = Rc::new(manager());
    on_spine(async move {
        with_test_user(&auth).await;
        case(auth).await;
    });
}

#[test]
fn should_authenticate_with_correct_credentials() {
    authenticating(async |auth| {
        let result = log_in(&auth, "testuser", "correct-password").await;
        assert!(result.success);
        assert!(result.user.is_some());
        assert!(result.session.is_some());
        let tokens = result.tokens.expect("tokens");
        assert!(!tokens.access_token.is_empty());
        assert!(!tokens.refresh_token.is_empty());
    });
}

#[test]
fn should_reject_wrong_password() {
    authenticating(async |auth| {
        let result = log_in(&auth, "testuser", "wrong-password").await;
        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("Invalid credentials"));
    });
}

#[test]
fn should_reject_unknown_user() {
    authenticating(async |auth| {
        let result = log_in(&auth, "nonexistent", "some-password").await;
        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("Invalid credentials"));
    });
}

#[test]
fn should_lock_account_after_max_failed_attempts() {
    authenticating(async |auth| {
        for _ in 0..3 {
            log_in(&auth, "testuser", "wrong-password").await;
        }
        let result = log_in(&auth, "testuser", "correct-password").await;
        assert!(!result.success);
        let error = result.error.expect("an error");
        assert!(error.contains("locked") || error.contains("Too many"));
    });
}

fn full(user: &Option<AuthUser>) -> UserHandle {
    match user {
        Some(AuthUser::Full(user)) => user.clone(),
        other => panic!("no whole user: {other:?}"),
    }
}

#[test]
fn should_reset_failed_attempts_on_successful_login() {
    authenticating(async |auth| {
        log_in(&auth, "testuser", "wrong-password").await;
        log_in(&auth, "testuser", "wrong-password").await;
        let result = log_in(&auth, "testuser", "correct-password").await;
        assert!(result.success);
        let id = full(&result.user).borrow().id.clone();
        let user = auth.get_user(&id).expect("a user");
        assert_eq!(user.borrow().failed_login_attempts, 0.0);
    });
}

/// A registered user with MFA on; its secret.
async fn with_mfa(auth: &HardenedAuthManager, name: &str) -> String {
    let registered = register(
        auth,
        name,
        &format!("{name}@example.com"),
        "correct-password",
        Some(UserRole::Developer),
    )
    .await;
    let id = registered.user.expect("a user").borrow().id.clone();
    auth.enable_mfa(&id)
        .expect("enabled")
        .secret
        .expect("a secret")
}

fn complete(auth: &HardenedAuthManager, token: &str, code: &str) -> AuthResult {
    auth.verify_mfa_and_authenticate(token, code, "127.0.0.1", "TestAgent")
        .expect("an answer")
}

#[test]
fn requires_mfa_for_enabled_users_and_completes_with_a_valid_totp() {
    authenticating(async |auth| {
        fake_timers(MARCH);
        let secret = with_mfa(&auth, "totp-user").await;
        let first = log_in(&auth, "totp-user", "correct-password").await;
        assert!(!first.success);
        assert_eq!(first.requires_mfa, Some(true));
        let token = first.mfa_token.expect("a token");
        let completed = complete(&auth, &token, &generate_totp(&secret, MARCH));
        assert!(completed.success);
        assert!(completed.session.is_some());
        assert!(completed.tokens.is_some_and(|t| !t.access_token.is_empty()));
    });
}

#[test]
fn rejects_mfa_completion_when_the_totp_code_is_wrong() {
    authenticating(async |auth| {
        with_mfa(&auth, "totp-fail-user").await;
        let first = log_in(&auth, "totp-fail-user", "correct-password").await;
        let completed = complete(&auth, &first.mfa_token.expect("a token"), "000000");
        assert!(!completed.success);
        assert_eq!(completed.error.as_deref(), Some("Invalid code"));
    });
}

#[test]
fn issues_an_mfa_pending_token_that_completes_one_login_only() {
    authenticating(async |auth| {
        let clock = fake_timers(MARCH);
        let secret = with_mfa(&auth, "totp-once").await;
        let first = log_in(&auth, "totp-once", "correct-password").await;
        let pending = first.mfa_token.expect("a token");

        let verifier = jwt_with(|_| {});
        assert!(!check(&verifier, &pending).valid);
        assert!(verifier.verify_token(&pending, JwtPurpose::Mfa).valid);

        let code = generate_totp(&secret, clock.get());
        assert!(complete(&auth, &pending, &code).success);
        let replay = complete(&auth, &pending, &code);
        assert!(!replay.success);
        assert_eq!(replay.error.as_deref(), Some("Invalid MFA token"));

        let second = log_in(&auth, "totp-once", "correct-password").await;
        advance(&clock, 5.0 * 60.0 * 1000.0 + 1000.0);
        let late = complete(
            &auth,
            &second.mfa_token.expect("a token"),
            &generate_totp(&secret, clock.get()),
        );
        assert!(!late.success);
        assert_eq!(late.error.as_deref(), Some("Invalid MFA token"));
    });
}

async fn registered(auth: &HardenedAuthManager, name: &str, role: UserRole) -> UserHandle {
    register(
        auth,
        name,
        &format!("{name}@example.com"),
        "password-12345",
        Some(role),
    )
    .await
    .user
    .expect("a user")
}

#[test]
fn method_should_return_true_when_user_has_the_permission() {
    let auth = manager();
    on_spine(async move {
        let user = registered(&auth, "dev", UserRole::Developer).await;
        assert!(auth.has_permission(&user.borrow(), Permission::SystemRead));
        assert!(auth.has_permission(&user.borrow(), Permission::FilesRead));
    });
}

#[test]
fn method_should_return_false_when_user_lacks_the_permission() {
    let auth = manager();
    on_spine(async move {
        let user = registered(&auth, "viewer", UserRole::Viewer).await;
        assert!(!auth.has_permission(&user.borrow(), Permission::FilesWrite));
        assert!(!auth.has_permission(&user.borrow(), Permission::ShellExecute));
    });
}

#[test]
fn method_should_grant_all_permissions_to_superadmin_via_system_full() {
    let auth = manager();
    on_spine(async move {
        let user = registered(&auth, "admin", UserRole::Superadmin).await;
        for p in [
            Permission::FilesDelete,
            Permission::UsersManage,
            Permission::ShellExecute,
        ] {
            assert!(auth.has_permission(&user.borrow(), p));
        }
    });
}

#[test]
fn should_logout_a_session() {
    authenticating(async |auth| {
        let result = log_in(&auth, "testuser", "correct-password").await;
        let id = result.session.expect("a session").borrow().id.clone();
        assert!(auth.logout(&id));
    });
}

#[test]
fn should_return_false_for_nonexistent_session() {
    assert!(!manager().logout("nonexistent"));
}

#[test]
fn should_enable_mfa_for_an_existing_user() {
    let auth = manager();
    on_spine(async move {
        let user = registered(&auth, "mfauser", UserRole::Developer).await;
        let id = user.borrow().id.clone();
        let result = auth.enable_mfa(&id).expect("an answer");
        assert!(result.success);
        assert!(result.secret.is_some_and(|s| !s.is_empty()));
        assert_eq!(result.backup_codes.expect("codes").len(), 10);
    });
}

#[test]
fn should_return_error_for_nonexistent_user() {
    let result = manager()
        .enable_mfa("nonexistent-user-id")
        .expect("an answer");
    assert!(!result.success);
    assert_eq!(result.error, Some("User not found"));
}

#[test]
fn should_return_a_user_by_id() {
    let auth = manager();
    on_spine(async move {
        let id = registered(&auth, "lookup", UserRole::Viewer)
            .await
            .borrow()
            .id
            .clone();
        assert_eq!(name_of(&auth.get_user(&id)), "lookup");
    });
}

#[test]
fn should_return_undefined_for_unknown_user() {
    assert!(manager().get_user("unknown-id").is_none());
}

#[test]
fn should_return_all_registered_users() {
    let auth = manager();
    on_spine(async move {
        registered(&auth, "user1", UserRole::Viewer).await;
        registered(&auth, "user2", UserRole::Viewer).await;
        assert_eq!(auth.get_all_users().len(), 2);
    });
}

#[test]
fn should_return_cleanup_result() {
    assert_eq!(manager().cleanup(), 0);
}

// ── The singleton ──────────────────────────────────────────────────────────

#[test]
fn fails_closed_when_system_auth_has_not_been_configured() {
    quiet();
    let error = get_auth_manager().err().expect("refused");
    assert_eq!(
        error.to_string(),
        "JWT secret is required. Configure system authentication before starting the application."
    );
}

#[test]
fn creates_a_singleton_from_configured_auth_defaults() {
    quiet();
    configure_auth_manager(AuthConfigPatch {
        require_mfa: Some(true),
        password_min_length: Some(10.0),
        ..config()
    });
    let auth = get_auth_manager().expect("a manager");
    let same = get_auth_manager().expect("a manager");
    assert!(Rc::ptr_eq(&auth, &same));
}

#[test]
fn rebuilds_the_singleton_when_configuration_changes() {
    quiet();
    on_spine(async {
        configure_auth_manager(AuthConfigPatch {
            password_min_length: Some(8.0),
            ..config()
        });
        let first = get_auth_manager().expect("a manager");
        assert!(
            register(&first, "first", "first@example.com", "password-123", None)
                .await
                .success
        );
        configure_auth_manager(AuthConfigPatch {
            jwt_secret: Some(format!("{TEST_JWT_SECRET}-rotated")),
            password_min_length: Some(14.0),
            ..AuthConfigPatch::default()
        });
        let second = get_auth_manager().expect("a manager");
        assert!(!Rc::ptr_eq(&first, &second));
        let short = register(&second, "second", "second@example.com", "short-pass", None).await;
        assert!(!short.success);
        assert!(
            short
                .error
                .expect("an error")
                .contains("Password must be at least 14 characters")
        );
    });
}

// ── RBAC ───────────────────────────────────────────────────────────────────

fn with_role(role: UserRole) -> User {
    User {
        role,
        permissions: get_role_permissions(role),
        ..user()
    }
}

#[test]
fn should_return_true_when_user_has_the_permission() {
    assert!(has_permission(
        &with_role(UserRole::Developer),
        Permission::FilesRead
    ));
}

#[test]
fn should_return_false_when_user_lacks_the_permission() {
    assert!(!has_permission(
        &with_role(UserRole::Viewer),
        Permission::FilesWrite
    ));
}

#[test]
fn should_return_true_for_superadmin_with_system_full_on_any_permission() {
    let superadmin = with_role(UserRole::Superadmin);
    for p in [
        Permission::FilesDelete,
        Permission::UsersManage,
        Permission::ShellExecute,
        Permission::AuditRead,
        Permission::AgentsManage,
    ] {
        assert!(has_permission(&superadmin, p));
    }
}

#[test]
fn should_return_true_when_user_has_at_least_one_permission() {
    let wanted = [Permission::FilesDelete, Permission::FilesRead];
    assert!(has_any_permission(&with_role(UserRole::Developer), &wanted));
}

#[test]
fn should_return_false_when_user_has_none_of_the_permissions() {
    let wanted = [Permission::FilesWrite, Permission::FilesDelete];
    assert!(!has_any_permission(&with_role(UserRole::Viewer), &wanted));
}

#[test]
fn any_should_return_true_for_superadmin_regardless() {
    let wanted = [Permission::FilesDelete, Permission::UsersManage];
    assert!(has_any_permission(
        &with_role(UserRole::Superadmin),
        &wanted
    ));
}

#[test]
fn should_return_true_when_user_has_all_permissions() {
    let wanted = [Permission::SystemRead, Permission::FilesRead];
    assert!(has_all_permissions(
        &with_role(UserRole::Developer),
        &wanted
    ));
}

#[test]
fn should_return_false_when_user_is_missing_one_permission() {
    let wanted = [Permission::SystemRead, Permission::UsersManage];
    assert!(!has_all_permissions(
        &with_role(UserRole::Developer),
        &wanted
    ));
}

#[test]
fn all_should_return_true_for_superadmin_regardless() {
    let wanted = [
        Permission::FilesDelete,
        Permission::UsersManage,
        Permission::ShellExecute,
    ];
    assert!(has_all_permissions(
        &with_role(UserRole::Superadmin),
        &wanted
    ));
}

#[test]
fn should_return_true_for_empty_permission_list() {
    assert!(has_all_permissions(&with_role(UserRole::Viewer), &[]));
}

#[test]
fn should_return_correct_permissions_for_each_role() {
    let holds = |role, p| get_role_permissions(role).borrow().contains(&p);
    assert!(holds(UserRole::Superadmin, Permission::SystemFull));
    assert!(holds(UserRole::Admin, Permission::UsersManage));
    assert!(holds(UserRole::Developer, Permission::ShellExecute));
    assert!(holds(UserRole::Viewer, Permission::SystemRead));
    assert!(!holds(UserRole::Viewer, Permission::ShellExecute));
    assert!(holds(UserRole::Service, Permission::ConfigRead));
}
