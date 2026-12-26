//! `src/security/communication.ts`: TLS settings, certificate pins and chains, WebSocket
//! connections and tokens.

mod cert_chain;
mod cert_pinning;
mod openssl_calls;
mod tls_config;
mod tokens;
mod ws_session;

use std::cell::OnceCell;
use std::cell::RefCell;
use std::rc::Rc;

pub use cert_chain::{ChainValidation, validate_certificate_chain};
pub use cert_pinning::{
    CertificateInfo, PinnedCertificate, SecureConnectionResult, extract_public_key_fingerprint,
    generate_certificate_pin,
};
pub use tls_config::{
    FORBIDDEN_CIPHERS, HttpsOptions, TLS12_CIPHERS, TLS13_CIPHERS, TlsConfig, TlsSecurityManager,
    TlsVersion,
};
pub use tokens::{compare_tokens, generate_secure_token, hash_token};
pub use ws_session::{
    AuthTokenValidator, ConnectionDecision, HeaderValue, Health, Message, MessageDecision,
    SecureWebSocketManager, Stats, WebSocketConnectionRequest, WebSocketSecurityConfig,
};

use crate::Error;

thread_local! {
    static TLS_SECURITY: OnceCell<Rc<RefCell<TlsSecurityManager>>> = const { OnceCell::new() };
    static WS_SECURITY: OnceCell<Rc<RefCell<SecureWebSocketManager>>> = const { OnceCell::new() };
}

/// `tlsSecurity`, the module's own manager, made at the first use.
pub fn tls_security() -> Result<Rc<RefCell<TlsSecurityManager>>, Error> {
    TLS_SECURITY.with(|cell| {
        if let Some(manager) = cell.get() {
            return Ok(Rc::clone(manager));
        }
        let manager = TlsSecurityManager::new(TlsConfig::default())?;
        Ok(Rc::clone(
            cell.get_or_init(|| Rc::new(RefCell::new(manager))),
        ))
    })
}

/// `wsSecurity`, the module's own manager, made at the first use.
pub fn ws_security() -> Result<Rc<RefCell<SecureWebSocketManager>>, Error> {
    WS_SECURITY.with(|cell| {
        if let Some(manager) = cell.get() {
            return Ok(Rc::clone(manager));
        }
        let manager = SecureWebSocketManager::new(WebSocketSecurityConfig::default())?;
        Ok(Rc::clone(
            cell.get_or_init(|| Rc::new(RefCell::new(manager))),
        ))
    })
}
