//! Security.

#[derive(Clone, Debug, PartialEq)]
pub struct SystemAuthConfig {
    pub jwt_secret: Option<String>,
    pub require_mfa: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SecurityConfig {
    pub require_edit_confirmation: bool,
    pub read_only_mode: bool,
    pub system_auth: SystemAuthConfig,
}
