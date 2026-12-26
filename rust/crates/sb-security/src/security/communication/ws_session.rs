//! `SecureWebSocketManager`: who may connect, how much may be sent and when a connection dies.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::Regex;
use sb_log::{Logger, Meta, MetaValue, get_logger};

use super::tokens::compare_tokens;
use crate::Error;
use crate::security::bytes::hex;
use crate::security::entropy::{now, random_bytes};

/// A header of a connection request: a value, or the values of a repeated header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderValue {
    One(String),
    Many(Vec<String>),
}

#[derive(Clone, Debug, Default)]
pub struct WebSocketConnectionRequest {
    pub secure: bool,
    pub origin: Option<String>,
    /// By name as it is written; the first of a name counts.
    pub headers: Vec<(String, HeaderValue)>,
}

/// `authTokenValidator`; an `Err` is what it throws. It may call the manager that asks it.
pub type AuthTokenValidator = Rc<dyn Fn(&str, &WebSocketConnectionRequest) -> Result<bool, Error>>;

/// `Partial<WebSocketSecurityConfig>`: a field that is `None` takes the default.
#[derive(Clone, Default)]
pub struct WebSocketSecurityConfig {
    /// Require wss://.
    pub require_secure: Option<bool>,
    /// The caller's own list: what it adds later counts.
    pub allowed_origins: Option<Rc<RefCell<Vec<String>>>>,
    /// Bytes.
    pub max_message_size: Option<f64>,
    /// Messages per minute and connection.
    pub rate_limit_per_minute: Option<f64>,
    /// Milliseconds.
    pub connection_timeout: Option<f64>,
    /// Milliseconds.
    pub ping_interval: Option<f64>,
    pub require_auth: Option<bool>,
    /// Used when there is no validator.
    pub auth_token: Option<String>,
    pub auth_token_validator: Option<AuthTokenValidator>,
}

#[derive(Clone, Copy, Debug)]
struct Connection {
    last_activity: f64,
    message_count: f64,
    rate_limit_window: f64,
    is_authenticated: bool,
}

/// What `validateConnection` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionDecision {
    pub allowed: bool,
    pub error: Option<&'static str>,
    pub connection_id: Option<String>,
}

/// What `validateMessage` answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageDecision {
    pub allowed: bool,
    pub error: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    pub valid: bool,
    pub should_ping: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub total_connections: usize,
    pub authenticated_connections: usize,
    pub average_message_rate: f64,
}

/// A message as it came: text, or bytes.
#[derive(Clone, Copy, Debug)]
pub enum Message<'a> {
    Text(&'a str),
    Bytes(&'a [u8]),
}

pub struct SecureWebSocketManager {
    config: WebSocketSecurityConfig,
    connections: RefCell<LinkedHashMap<String, Connection>>,
    logger: &'static Logger,
}

fn refused(error: &'static str) -> Result<ConnectionDecision, Error> {
    Ok(ConnectionDecision {
        allowed: false,
        error: Some(error),
        connection_id: None,
    })
}

fn connection_meta(connection_id: &str) -> Meta {
    let mut meta = Meta::new();
    meta.insert("connectionId", connection_id);
    meta
}

impl SecureWebSocketManager {
    pub fn new(config: WebSocketSecurityConfig) -> Result<Self, Error> {
        let logger = get_logger()?;
        Ok(Self {
            config,
            connections: RefCell::new(LinkedHashMap::new()),
            logger,
        })
    }

    // A transport that fails to take a line fails nothing here.
    fn info(&self, message: &str, meta: Meta) {
        let _ = self.logger.info(message, Some(meta));
    }

    fn warn(&self, message: &str, meta: Meta) {
        let _ = self.logger.warn(message, Some(meta));
    }

    fn connection_timeout(&self) -> f64 {
        self.config.connection_timeout.unwrap_or(30000.0)
    }

    /// Validate a connection request.
    pub fn validate_connection(
        &self,
        request: &WebSocketConnectionRequest,
        auth_token: Option<&str>,
    ) -> Result<ConnectionDecision, Error> {
        // Check the secure connection requirement.
        if self.config.require_secure.unwrap_or(true) && !request.secure {
            return refused("Secure WebSocket (wss://) required");
        }

        // Validate origin.
        if let Some(allowed_origins) = &self.config.allowed_origins {
            let allowed_origins = allowed_origins.borrow();
            let origin = request.origin.as_deref().unwrap_or_default();
            if !allowed_origins.is_empty() && !allowed_origins.iter().any(|a| a == origin) {
                let mut meta = Meta::new();
                meta.insert("origin", MetaValue::from(origin));
                self.warn("WebSocket connection from unauthorized origin", meta);
                return refused("Origin not allowed");
            }
        }

        let resolved = match auth_token {
            Some(token) => Some(token.to_owned()),
            None => extract_auth_token(&request.headers)?,
        };
        let token = resolved.as_deref().filter(|t| !t.is_empty());

        // Validate authentication.
        if self.config.require_auth.unwrap_or(true) {
            let Some(token) = token else {
                return refused("Authentication required");
            };
            if !self.verify_auth_token(token, request)? {
                return refused("Invalid authentication token");
            }
        }
        let is_authenticated = token.is_some();

        let connection_id = generate_connection_id()?;

        // `createdAt`, which nothing reads.
        now();
        let last_activity = now();
        let rate_limit_window = now();
        self.connections.borrow_mut().replace(
            connection_id.clone(),
            Connection {
                last_activity,
                message_count: 0.0,
                rate_limit_window,
                is_authenticated,
            },
        );

        self.info(
            "WebSocket connection validated",
            connection_meta(&connection_id),
        );

        Ok(ConnectionDecision {
            allowed: true,
            error: None,
            connection_id: Some(connection_id),
        })
    }

    /// Validate an incoming message.
    pub fn validate_message(&self, connection_id: &str, message: Message<'_>) -> MessageDecision {
        let refuse = |error| MessageDecision {
            allowed: false,
            error: Some(error),
        };
        let max_size = self
            .config
            .max_message_size
            .unwrap_or(10.0 * 1024.0 * 1024.0);
        if !self.connections.borrow().contains_key(connection_id) {
            return refuse("Connection not found");
        }

        // Check the message size, in bytes.
        #[allow(clippy::needless_as_bytes)]
        let size = match message {
            Message::Text(text) => text.as_bytes().len(),
            Message::Bytes(bytes) => bytes.len(),
        } as f64;

        if size > max_size {
            let mut meta = connection_meta(connection_id);
            meta.insert("size", size);
            meta.insert("maxSize", max_size);
            self.warn("WebSocket message too large", meta);
            return refuse("Message too large");
        }

        // Check the rate limit.
        let now = now();
        let window_start = (now / 60000.0).floor() * 60000.0; // The current minute.
        let limit = self.config.rate_limit_per_minute.unwrap_or(60.0);
        let mut connections = self.connections.borrow_mut();
        let Some(connection) = connections.get_mut(connection_id) else {
            return refuse("Connection not found");
        };

        if connection.rate_limit_window != window_start {
            connection.rate_limit_window = window_start;
            connection.message_count = 0.0;
        }

        connection.message_count += 1.0;

        if connection.message_count > limit {
            self.warn(
                "WebSocket rate limit exceeded",
                connection_meta(connection_id),
            );
            return refuse("Rate limit exceeded");
        }

        // Update activity.
        connection.last_activity = now;

        MessageDecision {
            allowed: true,
            error: None,
        }
    }

    /// Check if a connection is still valid (timeout check).
    pub fn check_connection_health(&self, connection_id: &str) -> Health {
        let gone = Health {
            valid: false,
            should_ping: None,
        };
        let Some(connection) = self.connections.borrow().get(connection_id).copied() else {
            return gone;
        };

        let inactive = now() - connection.last_activity;

        // Check timeout.
        if inactive > self.connection_timeout() {
            self.info(
                "WebSocket connection timed out",
                connection_meta(connection_id),
            );
            self.connections.borrow_mut().remove(connection_id);
            return gone;
        }

        // Should a ping be sent?
        Health {
            valid: true,
            should_ping: Some(inactive > self.config.ping_interval.unwrap_or(30000.0)),
        }
    }

    /// Close a connection.
    pub fn close_connection(&self, connection_id: &str) {
        self.connections.borrow_mut().remove(connection_id);
        self.info(
            "WebSocket connection closed",
            connection_meta(connection_id),
        );
    }

    /// Connection statistics.
    pub fn get_stats(&self) -> Stats {
        let connections = self.connections.borrow();
        let total = connections.len();
        let messages: f64 = connections
            .values()
            .fold(0.0, |sum, c| sum + c.message_count);
        Stats {
            total_connections: total,
            authenticated_connections: connections.values().filter(|c| c.is_authenticated).count(),
            average_message_rate: if total > 0 {
                messages / total as f64
            } else {
                0.0
            },
        }
    }

    /// Remove stale connections; how many.
    pub fn cleanup(&self) -> usize {
        let now = now();
        let stale_after = self.connection_timeout() * 2.0;
        let mut connections = self.connections.borrow_mut();
        let before = connections.len();

        connections.retain(|_, c| {
            (now - c.last_activity).partial_cmp(&stale_after) != Some(Ordering::Greater)
        });
        let removed = before - connections.len();

        if removed > 0 {
            let mut meta = Meta::new();
            meta.insert("removed", removed as f64);
            self.info("Cleaned up stale WebSocket connections", meta);
        }

        removed
    }

    fn verify_auth_token(
        &self,
        token: &str,
        request: &WebSocketConnectionRequest,
    ) -> Result<bool, Error> {
        if let Some(validator) = &self.config.auth_token_validator {
            return validator(token, request);
        }

        let Some(expected) = self.config.auth_token.as_deref().filter(|t| !t.is_empty()) else {
            let _ = self.logger.error(
                "WebSocket authentication is required but no validator is configured",
                None,
            );
            return Ok(false);
        };

        Ok(compare_tokens(token, expected))
    }
}

fn generate_connection_id() -> Result<String, Error> {
    let at = sb_js::number::number_to_string(now());
    Ok(format!("{at}-{}", hex(&random_bytes(8)?)))
}

fn extract_auth_token(headers: &[(String, HeaderValue)]) -> Result<Option<String>, Error> {
    let header = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v);
    let value = match header("authorization").or_else(|| header("Authorization")) {
        Some(HeaderValue::One(value)) => Some(value),
        Some(HeaderValue::Many(values)) => values.first(),
        None => None,
    };

    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Ok(None);
    };

    let mut bearer = Regex::new(r"^Bearer\s+(.+)$", "i")?;
    let token = bearer
        .exec(value)?
        .and_then(|found| found.groups.get(1).cloned().flatten())
        .unwrap_or_else(|| value.clone());
    let token = sb_js::trim(&token);
    Ok((!token.is_empty()).then(|| token.to_owned()))
}
