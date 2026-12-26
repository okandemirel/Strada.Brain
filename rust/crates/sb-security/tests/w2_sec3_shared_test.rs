//! What a caller keeps in its hands, and a validator that calls the manager asking it. The
//! expected values were read from the original with Node 26.15.0.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use sb_js::json::{Value, stringify};
use sb_security::Error;
use sb_security::security::communication::{
    Message, PinnedCertificate, SecureWebSocketManager, Stats, TlsConfig, TlsSecurityManager,
    WebSocketConnectionRequest, WebSocketSecurityConfig,
};

fn with_logger() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().expect("a folder"));
    sb_log::create_logger("error", &format!("{}/log", dir.path())).expect("a logger");
}

fn shared<T>(value: T) -> Rc<RefCell<T>> {
    Rc::new(RefCell::new(value))
}

fn request(origin: Option<&str>) -> WebSocketConnectionRequest {
    WebSocketConnectionRequest {
        secure: true,
        origin: origin.map(str::to_owned),
        ..WebSocketConnectionRequest::default()
    }
}

fn stats(total: usize, rate: f64) -> Stats {
    Stats {
        total_connections: total,
        authenticated_connections: total,
        average_message_rate: rate,
    }
}

#[test]
fn a_validator_may_call_the_manager_that_asks_it() {
    with_logger();
    let cell: Rc<OnceCell<Rc<SecureWebSocketManager>>> = Rc::default();
    let seen = shared(Vec::new());
    let (asked, noted) = (Rc::clone(&cell), Rc::clone(&seen));
    let config = WebSocketSecurityConfig {
        auth_token_validator: Some(Rc::new(move |token, request| {
            if token == "inner" {
                return Ok(true);
            }
            let manager = asked.get().expect("the manager");
            let inner = manager.validate_connection(request, Some("inner"))?;
            let id = inner.connection_id.expect("an id");
            assert!(manager.validate_message(&id, Message::Text("x")).allowed);
            assert!(manager.check_connection_health(&id).valid);
            assert_eq!(manager.cleanup(), 0);
            noted.borrow_mut().push(manager.get_stats());
            if token == "close" {
                manager.close_connection(&id);
            }
            Ok::<bool, Error>(true)
        })),
        ..WebSocketSecurityConfig::default()
    };
    let manager = Rc::new(SecureWebSocketManager::new(config).expect("a manager"));
    assert!(cell.set(Rc::clone(&manager)).is_ok());

    for token in ["outer", "close"] {
        let answer = manager.validate_connection(&request(None), Some(token));
        assert!(answer.expect("an answer").allowed);
    }
    assert_eq!(*seen.borrow(), [stats(1, 1.0), stats(3, 2.0 / 3.0)]);
    assert_eq!(manager.get_stats(), stats(3, 1.0 / 3.0));
}

#[test]
fn a_later_change_of_the_allowed_origins_counts() {
    with_logger();
    let origins = shared(vec!["https://a.test".to_owned()]);
    let manager = SecureWebSocketManager::new(WebSocketSecurityConfig {
        require_auth: Some(false),
        allowed_origins: Some(Rc::clone(&origins)),
        ..WebSocketSecurityConfig::default()
    })
    .expect("a manager");
    let allowed = |origin| {
        let answer = manager.validate_connection(&request(Some(origin)), None);
        answer.expect("an answer").allowed
    };
    assert!(!allowed("https://b.test"));
    origins.borrow_mut().push("https://b.test".to_owned());
    assert!(allowed("https://b.test"));
    origins.borrow_mut().clear();
    assert!(allowed("https://c.test"));
}

#[test]
fn a_later_change_of_the_cipher_suites_counts() {
    with_logger();
    let suites = shared(vec!["CHACHA".to_owned()]);
    let manager = TlsSecurityManager::new(TlsConfig {
        cipher_suites: Some(Rc::clone(&suites)),
        ..TlsConfig::default()
    })
    .expect("a manager");
    assert!(!manager.is_cipher_secure("AES-CCM"));
    suites.borrow_mut().push("AES-CCM".to_owned());
    assert!(manager.is_cipher_secure("AES-CCM"));
    let options = manager.get_https_options().expect("options");
    assert_eq!(options.ciphers, "CHACHA:AES-CCM");
}

#[test]
fn a_later_change_of_a_pin_counts() {
    with_logger();
    let pin = shared(PinnedCertificate {
        fingerprint: "00".to_owned(),
        hostname: "a.test".to_owned(),
        expires_at: 4e12,
        issuer: None,
        subject: None,
    });
    let mut manager = TlsSecurityManager::new(TlsConfig::default()).expect("a manager");
    manager.pin_certificate(Rc::clone(&pin));
    assert!(!manager.verify_certificate("a.test", b"cert").secure);
    {
        let mut pin = pin.borrow_mut();
        "06298432e8066b29e2223bcc23aa9504b56ae508fabf3435508869b9c3190e22"
            .clone_into(&mut pin.fingerprint);
        "b.test".clone_into(&mut pin.hostname);
    }
    // The host it was pinned for stays.
    assert!(manager.verify_certificate("a.test", b"cert").secure);
    let other = manager.verify_certificate("b.test", b"cert");
    assert_eq!(other.pinned, Some(false));
    assert!(!manager.unpin_certificate("b.test"));
}

#[test]
fn a_path_with_a_nul_is_logged_as_node_s_type_error() {
    with_logger();
    let manager = TlsSecurityManager::new(TlsConfig {
        ca_path: Some("nul\0x".to_owned()),
        ..TlsConfig::default()
    })
    .expect("a manager");
    assert_eq!(manager.get_https_options().expect("options").ca, None);
    let ring = sb_log::get_logger().expect("a logger").ring_buffer();
    let line = ring
        .iter()
        .rfind(|e| e.message == "Failed to load CA certificate");
    let meta = line.and_then(|e| e.meta.clone()).expect("a line");
    assert_eq!(
        stringify(&Value::Object(meta)).expect("json"),
        r#"{"error":{"name":"TypeError","message":"The argument 'path' must be a string, Uint8Array, or URL without null bytes. Received 'nul\\x00x'","code":"ERR_INVALID_ARG_VALUE"}}"#
    );
}
