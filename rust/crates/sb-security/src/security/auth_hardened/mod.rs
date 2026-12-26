//! `src/security/auth-hardened.ts`: passwords, JWT, MFA, sessions, lockouts and roles.

mod auth_service;
mod brute_force;
mod config;
mod jwt;
mod mfa;
mod password;
mod rbac;
mod session;
mod totp;

#[cfg(any(test, feature = "test-hooks"))]
pub use auth_service::reset_auth_manager_for_tests;
pub use auth_service::{
    AuthResult, AuthUser, HardenedAuthManager, MfaEnrolment, RegisterUserOptions, Registration,
    Tokens, UserHandle, configure_auth_manager, get_auth_manager,
};
pub use brute_force::{Attempt, BruteForceOptions, BruteForceProtection};
pub use config::{AuthConfig, AuthConfigPatch};
pub use jwt::{JwtManager, JwtPurpose, Verification};
pub use mfa::{MfaManager, MfaVerifyResult};
pub use password::PasswordHasher;
pub use rbac::{
    Permission, Permissions, User, UserRole, get_role_permissions, has_all_permissions,
    has_any_permission, has_permission, permissions,
};
pub use session::{Session, SessionHandle, SessionManager, Validation};

pub(crate) use super::bytes::{base64_decode, base64url, hex, hmac};
