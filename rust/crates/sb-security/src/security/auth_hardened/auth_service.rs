//! `HardenedAuthManager`, and the singleton of the module.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_log::{Logger, Meta, MetaValue, get_logger};

use super::brute_force::{BruteForceOptions, BruteForceProtection};
use super::config::{AuthConfig, AuthConfigPatch, resolve_auth_config, set_configured_defaults};
use super::hex;
use super::jwt::{JwtManager, JwtPurpose, to_number};
use super::mfa::MfaManager;
use super::password::PasswordHasher;
use super::rbac::{
    Permission, User, UserRole, get_role_permissions, has_permission, permissions,
    self_registerable,
};
use super::session::{SessionHandle, SessionManager};
use crate::Error;
use crate::security::entropy::{now, random_bytes};

/// A user as its callers hold it: the manager changes it under their hands.
pub type UserHandle = Rc<RefCell<User>>;

/// `AuthResult.user`: the user, or the four fields an MFA-pending answer shows.
#[derive(Clone, Debug)]
pub enum AuthUser {
    Full(UserHandle),
    Pending {
        id: String,
        username: String,
        email: String,
        role: UserRole,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

#[derive(Clone, Debug, Default)]
pub struct AuthResult {
    pub success: bool,
    pub user: Option<AuthUser>,
    pub session: Option<SessionHandle>,
    pub tokens: Option<Tokens>,
    pub requires_mfa: Option<bool>,
    pub mfa_token: Option<String>,
    pub error: Option<String>,
    pub retry_after: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RegisterUserOptions {
    pub allow_privileged_role_assignment: bool,
}

#[derive(Clone, Debug)]
pub struct Registration {
    pub success: bool,
    pub user: Option<UserHandle>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MfaEnrolment {
    pub success: bool,
    pub secret: Option<String>,
    pub backup_codes: Option<Vec<String>>,
    pub error: Option<&'static str>,
}

fn failed(error: impl Into<String>) -> AuthResult {
    AuthResult {
        success: false,
        error: Some(error.into()),
        ..AuthResult::default()
    }
}

pub struct HardenedAuthManager {
    users: RefCell<LinkedHashMap<String, UserHandle>>,
    sessions: RefCell<SessionManager>,
    jwt: RefCell<JwtManager>,
    mfa: RefCell<MfaManager>,
    brute_force: RefCell<BruteForceProtection>,
    password_hasher: PasswordHasher,
    config: AuthConfig,
    logger: &'static Logger,
}

impl HardenedAuthManager {
    pub fn new(config: AuthConfigPatch) -> Result<Self, Error> {
        let logger = get_logger()?;
        let resolved = resolve_auth_config(&config);
        Ok(Self {
            users: RefCell::new(LinkedHashMap::new()),
            sessions: RefCell::new(SessionManager::new(config.clone())?),
            jwt: RefCell::new(JwtManager::new(config)?),
            mfa: RefCell::new(MfaManager::new()),
            brute_force: RefCell::new(BruteForceProtection::new(
                Some(resolved.max_login_attempts),
                Some(resolved.lockout_duration),
                BruteForceOptions::default(),
            )),
            password_hasher: PasswordHasher,
            config: resolved,
            logger,
        })
    }

    fn info(&self, message: &str, meta: Meta) {
        // A transport that fails to take the line fails nothing here.
        let _ = self.logger.info(message, Some(meta));
    }

    fn warn(&self, message: &str, meta: Meta) {
        let _ = self.logger.warn(message, Some(meta));
    }

    fn user_named(&self, matches: impl Fn(&User) -> bool) -> Option<UserHandle> {
        self.users
            .borrow()
            .values()
            .find(|u| matches(&u.borrow()))
            .cloned()
    }

    /// Register a new user; `role` defaults to viewer.
    pub async fn register_user(
        &self,
        username: &str,
        email: &str,
        password: &str,
        role: Option<UserRole>,
        options: RegisterUserOptions,
    ) -> Result<Registration, Error> {
        let role = role.unwrap_or(UserRole::Viewer);
        let refuse = |error: String| {
            Ok(Registration {
                success: false,
                user: None,
                error: Some(error),
            })
        };
        if (sb_js::len16(password) as f64) < self.config.password_min_length {
            return refuse(format!(
                "Password must be at least {} characters",
                number_to_string(self.config.password_min_length)
            ));
        }

        if self
            .user_named(|u| u.username == username || u.email == email)
            .is_some()
        {
            return refuse("User already exists".to_owned());
        }

        if !self_registerable(role) && !options.allow_privileged_role_assignment {
            let meta: Meta = [
                ("username", username),
                ("email", email),
                ("requestedRole", role.as_str()),
            ]
            .into_iter()
            .map(|(k, v)| (k, MetaValue::from(v)))
            .collect();
            self.warn(
                "Rejected privileged role assignment during registration",
                meta,
            );
            return refuse("Privileged role assignment requires explicit approval".to_owned());
        }

        let id = hex(&random_bytes(16)?);
        let role_permissions = get_role_permissions(role);
        let password_hash = self.password_hasher.hash(password).await?;
        let user = Rc::new(RefCell::new(User {
            id: id.clone(),
            username: username.to_owned(),
            email: email.to_owned(),
            role,
            permissions: role_permissions,
            mfa_enabled: false,
            mfa_secret: None,
            password_hash: Some(password_hash),
            failed_login_attempts: 0.0,
            locked_until: None,
            last_login_at: None,
            created_at: now(),
        }));

        self.users
            .borrow_mut()
            .replace(id.clone(), Rc::clone(&user));
        let meta: Meta = [
            ("userId", id.as_str()),
            ("username", username),
            ("role", role.as_str()),
        ]
        .into_iter()
        .map(|(k, v)| (k, MetaValue::from(v)))
        .collect();
        self.info("User registered", meta);

        Ok(Registration {
            success: true,
            user: Some(user),
            error: None,
        })
    }

    /// Authenticate a user with brute-force protection.
    pub async fn authenticate(
        &self,
        username: &str,
        password: &str,
        ip_address: &str,
        user_agent: &str,
    ) -> Result<AuthResult, Error> {
        let brute_key = format!("{ip_address}:{username}");
        let brute_check = self.brute_force.borrow_mut().can_attempt(&brute_key);

        if !brute_check.allowed {
            let mut meta: Meta = [("username", username), ("ipAddress", ip_address)]
                .into_iter()
                .map(|(k, v)| (k, MetaValue::from(v)))
                .collect();
            meta.insert(
                "retryAfter",
                MetaValue::Data(
                    brute_check
                        .retry_after
                        .map_or(Value::Undefined, Value::Number),
                ),
            );
            self.warn("Brute force protection triggered", meta);
            return Ok(AuthResult {
                retry_after: brute_check.retry_after,
                ..failed("Too many failed attempts")
            });
        }

        let found = self
            .user_named(|u| u.username == username)
            .and_then(|user| {
                let hash = user.borrow().password_hash.clone();
                hash.filter(|h| !h.is_empty()).map(|hash| (user, hash))
            });

        let Some((user, password_hash)) = found else {
            self.brute_force.borrow_mut().record_failure(&brute_key);
            return Ok(failed("Invalid credentials"));
        };

        // Check if user is locked.
        let locked_until = user.borrow().locked_until;
        if let Some(locked_until) = locked_until
            && locked_until != 0.0
            && !locked_until.is_nan()
            && now() < locked_until
        {
            return Ok(AuthResult {
                retry_after: Some(((locked_until - now()) / 1000.0).ceil()),
                ..failed("Account locked")
            });
        }

        let password_valid = self
            .password_hasher
            .verify(password, &password_hash)
            .await?;

        if !password_valid {
            self.brute_force.borrow_mut().record_failure(&brute_key);
            user.borrow_mut().failed_login_attempts += 1.0;

            let attempts = user.borrow().failed_login_attempts;
            if attempts >= self.config.max_login_attempts {
                let until = now() + self.config.lockout_duration;
                user.borrow_mut().locked_until = Some(until);
                let mut meta = Meta::new();
                meta.insert("userId", user.borrow().id.as_str());
                meta.insert("username", username);
                self.warn("User account locked", meta);
            }

            return Ok(failed("Invalid credentials"));
        }

        self.brute_force.borrow_mut().record_success(&brute_key);
        {
            let mut user = user.borrow_mut();
            user.failed_login_attempts = 0.0;
            user.locked_until = None;
            user.last_login_at = Some(now());
        }

        let needs_mfa = self.config.require_mfa || user.borrow().mfa_enabled;
        if needs_mfa {
            let pending = User {
                // No permissions until MFA is verified.
                permissions: permissions([]),
                ..user.borrow().clone()
            };
            let mfa_token = self
                .jwt
                .borrow()
                .generate_token(&pending, JwtPurpose::Mfa)?;

            return Ok(AuthResult {
                success: false,
                requires_mfa: Some(true),
                mfa_token: Some(mfa_token),
                user: Some(AuthUser::Pending {
                    id: pending.id,
                    username: pending.username,
                    email: pending.email,
                    role: pending.role,
                }),
                ..AuthResult::default()
            });
        }

        self.create_authenticated_session(&user, ip_address, user_agent)
    }

    /// Verify MFA and complete authentication.
    pub fn verify_mfa_and_authenticate(
        &self,
        mfa_token: &str,
        code: &str,
        ip_address: &str,
        user_agent: &str,
    ) -> Result<AuthResult, Error> {
        let token_result = self.jwt.borrow().verify_token(mfa_token, JwtPurpose::Mfa);

        let payload = match token_result.payload {
            Some(payload) if token_result.valid && sb_js::json::truthy(&payload) => payload,
            _ => return Ok(failed("Invalid MFA token")),
        };
        let claim = |key: &str| match &payload {
            Value::Object(object) => object.get(key).cloned(),
            _ => None,
        };
        let (jti, exp) = (claim("jti"), claim("exp"));

        let user = match &claim("sub") {
            Some(Value::String(sub)) => sub.to_utf8().and_then(|sub| self.get_user(&sub)),
            _ => None,
        };

        let found = user.and_then(|user| {
            let secret = user.borrow().mfa_secret.clone();
            secret
                .filter(|s| !s.is_empty())
                .map(|secret| (user, secret))
        });
        let Some((user, secret)) = found else {
            return Ok(failed("User not found or MFA not configured"));
        };

        let user_id = user.borrow().id.clone();
        let mfa_result = self.mfa.borrow_mut().verify_mfa(&user_id, &secret, code)?;

        if !mfa_result.success {
            return Ok(failed(
                mfa_result.error.unwrap_or("MFA verification failed"),
            ));
        }

        // SEC-14: an MFA-pending token completes one login, never a second.
        let exp = to_number(exp.as_ref()).map_err(|()| {
            Error::TypeError("Cannot convert object to primitive value".to_owned())
        })?;
        self.jwt
            .borrow_mut()
            .revoke(jti.as_ref(), Some(exp * 1000.0));
        self.create_authenticated_session(&user, ip_address, user_agent)
    }

    /// Refresh the access token.
    pub fn refresh_token(
        &self,
        refresh_token: &str,
        session_id: &str,
    ) -> Result<AuthResult, Error> {
        let session = self.sessions.borrow().get_session(session_id);

        let Some(session) = session.filter(|s| s.borrow().refresh_token == refresh_token) else {
            return Ok(failed("Invalid refresh token"));
        };

        if now() > session.borrow().refresh_expires_at {
            self.sessions.borrow_mut().invalidate_session(session_id);
            return Ok(failed("Refresh token expired"));
        }

        let validation = self.sessions.borrow_mut().validate_session(session_id);
        if !validation.valid {
            return Ok(AuthResult {
                success: false,
                error: validation.error.map(str::to_owned),
                ..AuthResult::default()
            });
        }

        let user_id = session.borrow().user_id.clone();
        let Some(user) = self.get_user(&user_id) else {
            return Ok(failed("User not found"));
        };

        let new_token = self
            .jwt
            .borrow()
            .generate_token(&user.borrow(), JwtPurpose::Access)?;
        let new_refresh_token = self.jwt.borrow().generate_refresh_token()?;

        {
            let mut session = session.borrow_mut();
            session.token.clone_from(&new_token);
            session.refresh_token.clone_from(&new_refresh_token);
        }

        Ok(AuthResult {
            success: true,
            user: Some(AuthUser::Full(user)),
            session: Some(session),
            tokens: Some(Tokens {
                access_token: new_token,
                refresh_token: new_refresh_token,
            }),
            ..AuthResult::default()
        })
    }

    /// Logout user.
    pub fn logout(&self, session_id: &str) -> bool {
        let found = self.sessions.borrow().get_session(session_id).is_some();
        if found {
            self.sessions.borrow_mut().invalidate_session(session_id);
        }
        found
    }

    /// Logout all sessions of a user.
    pub fn logout_all(&self, user_id: &str) -> usize {
        self.sessions.borrow_mut().invalidate_user_sessions(user_id)
    }

    /// Check if a user has a permission.
    pub fn has_permission(&self, user: &User, permission: Permission) -> bool {
        has_permission(user, permission)
    }

    /// Enable MFA for a user.
    pub fn enable_mfa(&self, user_id: &str) -> Result<MfaEnrolment, Error> {
        let Some(user) = self.get_user(user_id) else {
            return Ok(MfaEnrolment {
                success: false,
                secret: None,
                backup_codes: None,
                error: Some("User not found"),
            });
        };

        let secret = self.mfa.borrow().generate_secret()?;
        let backup_codes = self.mfa.borrow_mut().generate_backup_codes(user_id)?;

        {
            let mut user = user.borrow_mut();
            user.mfa_enabled = true;
            user.mfa_secret = Some(secret.clone());
        }

        let mut meta = Meta::new();
        meta.insert("userId", user_id);
        self.info("MFA enabled", meta);

        Ok(MfaEnrolment {
            success: true,
            secret: Some(secret),
            backup_codes: Some(backup_codes),
            error: None,
        })
    }

    /// Get a user by ID.
    pub fn get_user(&self, user_id: &str) -> Option<UserHandle> {
        self.users.borrow().get(user_id).cloned()
    }

    /// Get all users.
    pub fn get_all_users(&self) -> Vec<UserHandle> {
        self.users.borrow().values().cloned().collect()
    }

    /// Clean up expired sessions; how many were removed.
    pub fn cleanup(&self) -> usize {
        self.sessions.borrow_mut().cleanup_expired_sessions()
    }

    fn create_authenticated_session(
        &self,
        user: &UserHandle,
        ip_address: &str,
        user_agent: &str,
    ) -> Result<AuthResult, Error> {
        let token = self
            .jwt
            .borrow()
            .generate_token(&user.borrow(), JwtPurpose::Access)?;
        let refresh_token = self.jwt.borrow().generate_refresh_token()?;
        let session = self.sessions.borrow_mut().create_session(
            &user.borrow(),
            &token,
            &refresh_token,
            ip_address,
            user_agent,
        )?;

        let mut meta = Meta::new();
        meta.insert("userId", user.borrow().id.as_str());
        meta.insert("username", user.borrow().username.as_str());
        meta.insert("sessionId", session.borrow().id.as_str());
        meta.insert("ipAddress", ip_address);
        self.info("User authenticated", meta);

        Ok(AuthResult {
            success: true,
            user: Some(AuthUser::Full(Rc::clone(user))),
            session: Some(session),
            tokens: Some(Tokens {
                access_token: token,
                refresh_token,
            }),
            ..AuthResult::default()
        })
    }
}

thread_local! {
    static AUTH_MANAGER: RefCell<Option<Rc<HardenedAuthManager>>> = const { RefCell::new(None) };
}

/// Configure module-wide defaults for the hardened auth singleton.
pub fn configure_auth_manager(config: AuthConfigPatch) {
    set_configured_defaults(config);
    AUTH_MANAGER.set(None);
}

/// Test helper to clear singleton state and configured defaults.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_auth_manager_for_tests() {
    set_configured_defaults(AuthConfigPatch::default());
    AUTH_MANAGER.set(None);
}

/// Lazy singleton, created on the first call. Fails until configured with a JWT secret. The
/// original's deprecated `authManager` forwards every access to this.
pub fn get_auth_manager() -> Result<Rc<HardenedAuthManager>, Error> {
    if let Some(manager) = AUTH_MANAGER.with_borrow(Clone::clone) {
        return Ok(manager);
    }

    let config = resolve_auth_config(&AuthConfigPatch::default());
    if config.jwt_secret.is_empty() {
        return Err(Error::JwtSecretRequiredAtStart);
    }

    let manager = Rc::new(HardenedAuthManager::new(config.into())?);
    AUTH_MANAGER.set(Some(Rc::clone(&manager)));
    Ok(manager)
}
