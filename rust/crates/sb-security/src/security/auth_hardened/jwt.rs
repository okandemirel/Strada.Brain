//! `JwtManager`: HS256 tokens, and the revoked ones.

use std::cmp::Ordering;

use hashlink::LinkedHashMap;
use openssl::hash::MessageDigest;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::number::js_min;
use sb_log::{Logger, Meta, MetaValue, get_logger};

use super::config::{AuthConfig, AuthConfigPatch, resolve_auth_config};
use super::rbac::User;
use super::{base64_decode, base64url, hex, hmac};
use crate::Error;
use crate::security::entropy::{now, random_bytes};

/// SEC-14: lifetime of an MFA-pending token (it only buys the chance to enter a code).
const MFA_TOKEN_TTL_SECONDS: f64 = 5.0 * 60.0;

/// What a JWT is good for: an access token, or an MFA-pending token (SEC-14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JwtPurpose {
    #[default]
    Access,
    Mfa,
}

/// What `verifyToken` answers. `payload` is the token's JSON as it was parsed: `sub`,
/// `username`, `role`, `permissions`, `iat`, `exp`, `jti`, `iss` and `aud` in a token made here.
#[derive(Clone, Debug, PartialEq)]
pub struct Verification {
    pub valid: bool,
    pub payload: Option<Value>,
    pub error: Option<&'static str>,
}

/// A `jti` as a key of the revoked map: two objects are never the same key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Jti {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    String(JsString),
    Object(u64),
}

impl Jti {
    pub(super) fn of(value: Option<&Value>) -> Jti {
        match value {
            None | Some(Value::Undefined) => Jti::Undefined,
            Some(Value::Null) => Jti::Null,
            Some(Value::Bool(b)) => Jti::Bool(*b),
            // SameValueZero: -0 is 0.
            Some(Value::Number(n)) => Jti::Number((*n + 0.0).to_bits()),
            Some(Value::String(s)) => Jti::String(s.clone()),
            Some(_) => Jti::Object(0),
        }
    }
}

pub struct JwtManager {
    config: AuthConfig,
    /// jti -> expiresAt.
    revoked_tokens: LinkedHashMap<Jti, f64>,
    /// Sets `Jti::Object` keys apart.
    objects_revoked: u64,
    logger: &'static Logger,
}

fn refused(error: &'static str) -> Verification {
    Verification {
        valid: false,
        payload: None,
        error: Some(error),
    }
}

/// `object[key]`; `Err` where JavaScript throws on the object.
fn property<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, ()> {
    match value {
        Value::Null | Value::Undefined => Err(()),
        Value::Object(object) => Ok(object.get(key)),
        _ => Ok(None),
    }
}

/// `Number(value)` of parsed JSON; `Err` where an object cannot be turned into a primitive.
pub(super) fn to_number(value: Option<&Value>) -> Result<f64, ()> {
    Ok(match value {
        None | Some(Value::Undefined) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => *n,
        Some(Value::String(s)) => sb_js::number::to_number(&s.to_string_lossy()),
        Some(array @ Value::Array(_)) => {
            sb_js::number::to_number(&joined(array, &mut sb_js::DepthGuard::new(2000))?)
        }
        Some(Value::Object(object)) => {
            // Own `toString` and `valueOf` from JSON are not functions; with both there is none.
            if object.get("toString").is_some() && object.get("valueOf").is_some() {
                return Err(());
            }
            if object.get("toString").is_some() {
                return Err(());
            }
            f64::NAN
        }
    })
}

/// `String(value)` of parsed JSON, as far as `Number` can tell two apart.
fn joined(value: &Value, depth: &mut sb_js::DepthGuard) -> Result<String, ()> {
    Ok(match value {
        Value::Undefined | Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => sb_js::number::number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        Value::Array(items) => depth
            .enter(|depth| {
                let parts: Result<Vec<String>, ()> =
                    items.iter().map(|item| joined(item, depth)).collect();
                parts.map(|parts| parts.join(","))
            })
            .map_err(|_| ())??,
        Value::Object(object) => {
            if object.get("toString").is_some() {
                return Err(());
            }
            "[object Object]".to_owned()
        }
    })
}

impl JwtManager {
    pub fn new(config: AuthConfigPatch) -> Result<Self, Error> {
        let logger = get_logger()?;
        Ok(Self {
            config: resolve_auth_config(&config),
            revoked_tokens: LinkedHashMap::new(),
            objects_revoked: 0,
            logger,
        })
    }

    fn require_secret(&self) -> Result<&str, Error> {
        if self.config.jwt_secret.is_empty() {
            return Err(Error::JwtSecretRequired);
        }
        Ok(&self.config.jwt_secret)
    }

    /// SEC-14: the audience a token of this purpose carries. An MFA-pending token gets its own,
    /// so it never verifies as an access token.
    fn audience_for(&self, purpose: JwtPurpose) -> String {
        match purpose {
            JwtPurpose::Mfa => format!("{}#mfa-pending", self.config.audience),
            JwtPurpose::Access => self.config.audience.clone(),
        }
    }

    fn signature(&self, header: &str, payload: &str) -> Result<String, Error> {
        let secret = self.require_secret()?;
        let signed = format!("{header}.{payload}");
        Ok(base64url(&hmac(
            MessageDigest::sha256(),
            secret.as_bytes(),
            signed.as_bytes(),
        )?))
    }

    /// Generate a JWT: an access token, or (purpose "mfa") a short-lived MFA-pending token that
    /// only `verify_token(token, JwtPurpose::Mfa)` accepts.
    pub fn generate_token(&self, user: &User, purpose: JwtPurpose) -> Result<String, Error> {
        let now = (now() / 1000.0).floor();
        let ttl = match purpose {
            JwtPurpose::Mfa => js_min(MFA_TOKEN_TTL_SECONDS, self.config.jwt_expires_in),
            JwtPurpose::Access => self.config.jwt_expires_in,
        };
        let permissions = user
            .permissions
            .borrow()
            .iter()
            .map(|p| Value::String(p.as_str().into()))
            .collect();
        let text = |s: &str| Value::String(s.into());
        let mut payload = Object::new();
        payload.insert("sub", text(&user.id));
        payload.insert("username", text(&user.username));
        payload.insert("role", text(user.role.as_str()));
        payload.insert("permissions", Value::Array(permissions));
        payload.insert("iat", Value::Number(now));
        payload.insert("exp", Value::Number(now + ttl));
        payload.insert("jti", text(&hex(&random_bytes(16)?)));
        payload.insert("iss", text(&self.config.issuer));
        payload.insert("aud", text(&self.audience_for(purpose)));

        let header_b64 = base64url(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload_b64 = base64url(json::stringify(&Value::Object(payload))?.as_bytes());
        let signature = self.signature(&header_b64, &payload_b64)?;

        Ok(format!("{header_b64}.{payload_b64}.{signature}"))
    }

    /// Verify a JWT of the given purpose.
    pub fn verify_token(&self, token: &str, purpose: JwtPurpose) -> Verification {
        self.verify(token, purpose)
            .unwrap_or_else(|()| refused("Token verification failed"))
    }

    fn verify(&self, token: &str, purpose: JwtPurpose) -> Result<Verification, ()> {
        let parts: Vec<&str> = token.split('.').collect();
        let [header_b64, payload_b64, signature] = parts.as_slice() else {
            return Ok(refused("Invalid token format"));
        };
        if signature.is_empty() || payload_b64.is_empty() {
            return Ok(refused("Invalid token format"));
        }

        let expected = self.signature(header_b64, payload_b64).map_err(|_| ())?;

        let given = base64_decode(signature);
        let expected = base64_decode(&expected);
        if given.len() != expected.len() || !openssl::memcmp::eq(&given, &expected) {
            return Ok(refused("Invalid signature"));
        }

        let text = String::from_utf8_lossy(&base64_decode(payload_b64)).into_owned();
        let payload = json::parse(&text).map_err(|_| ())?;

        // Check expiration.
        let now = (now() / 1000.0).floor();
        if to_number(property(&payload, "exp")?)? < now {
            return Ok(refused("Token expired"));
        }

        let is = |key: &str, wanted: &str| -> Result<bool, ()> {
            Ok(matches!(property(&payload, key)?, Some(Value::String(s)) if *s == *wanted))
        };
        if !is("iss", &self.config.issuer)? {
            return Ok(refused("Invalid issuer"));
        }
        if !is("aud", &self.audience_for(purpose))? {
            return Ok(refused("Invalid audience"));
        }

        if self
            .revoked_tokens
            .contains_key(&Jti::of(property(&payload, "jti")?))
        {
            return Ok(refused("Token revoked"));
        }

        Ok(Verification {
            valid: true,
            payload: Some(payload),
            error: None,
        })
    }

    /// Generate refresh token.
    pub fn generate_refresh_token(&self) -> Result<String, Error> {
        Ok(hex(&random_bytes(32)?))
    }

    /// Revoke a token.
    pub fn revoke_token(&mut self, jti: &str, expires_at: Option<f64>) {
        self.revoke(Some(&Value::String(jti.into())), expires_at);
    }

    /// `revokeToken` of whatever the payload holds as `jti`.
    pub(super) fn revoke(&mut self, jti: Option<&Value>, expires_at: Option<f64>) {
        let key = match Jti::of(jti) {
            Jti::Object(_) => {
                self.objects_revoked += 1;
                Jti::Object(self.objects_revoked)
            }
            key => key,
        };
        let expires_at = expires_at.unwrap_or_else(|| now() + self.config.jwt_expires_in * 1000.0);
        // `Map.set` of a key that is there keeps its place.
        match self.revoked_tokens.get_mut(&key) {
            Some(at) => *at = expires_at,
            None => {
                self.revoked_tokens.insert(key, expires_at);
            }
        }
        let meta: Meta = [(
            "jti",
            MetaValue::Data(jti.cloned().unwrap_or(Value::Undefined)),
        )]
        .into_iter()
        .collect();
        // A transport that fails to take the line fails nothing here.
        let _ = self.logger.info("Token revoked", Some(meta));
    }

    /// Clean up expired revoked tokens (time-based, not full clear).
    pub fn cleanup_revoked_tokens(&mut self) {
        let now = now();
        self.revoked_tokens
            .retain(|_, expires_at| now.partial_cmp(expires_at) != Some(Ordering::Greater));
    }
}
