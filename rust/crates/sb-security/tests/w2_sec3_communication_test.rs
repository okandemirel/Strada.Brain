//! `src/security/communication.test.ts`. The two certificates are the test file's own.

use std::rc::Rc;

use sb_security::security::communication::{
    ConnectionDecision, HeaderValue, SecureWebSocketManager, WebSocketConnectionRequest,
    WebSocketSecurityConfig, validate_certificate_chain,
};

const TEST_CA_CERT: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIDEzCCAfugAwIBAgIUJaHDRvQfMLqB8qkE3bwBm4K9abIwDQYJKoZIhvcNAQEL
BQAwGTEXMBUGA1UEAwwOU3RyYWRhIFRlc3QgQ0EwHhcNMjYwMzE3MTEzNTA1WhcN
MjcwMzE3MTEzNTA1WjAZMRcwFQYDVQQDDA5TdHJhZGEgVGVzdCBDQTCCASIwDQYJ
KoZIhvcNAQEBBQADggEPADCCAQoCggEBAN/jGGssk3hy4f4Q4XQ7RDmdLzdSFsX4
UbVD04Qo35gSZiDTnvPpnH17P4WrCV4ZEz6lFOROwSQdRYH/BJPm6XsuR6ayspU/
vaUuXmUcFh8FWEYShHy21HcfXl7726r7P6CheWg5HoX68ihRL+3hGppW8alxhFCh
v0hauLIL2VdW7uTmajfu662PPu4E0P8tpazeZdBKWn/P9hGl/pkdYMwlQ2GNPBiW
meqar8JNCw98JtYcwbv74nIGasl4cZjgHIr4f+vx6iZUDjKGTuysCuMUvhDUzk/h
HGnPqsGFH7rjTfI69SI29za6u6ljmuHkQVAPArnWkk3JM+GZapdLzXMCAwEAAaNT
MFEwHQYDVR0OBBYEFDDcKUMAuSZ8Vs+JywmvMm8PTaunMB8GA1UdIwQYMBaAFDDc
KUMAuSZ8Vs+JywmvMm8PTaunMA8GA1UdEwEB/wQFMAMBAf8wDQYJKoZIhvcNAQEL
BQADggEBAEGjwi4vzyg7mGPtXgAApIYxKI9UlXlEbf0okW8WKPkVLNuiUXB0kEEQ
PE6Aeaewmmpm+7K4N2blOvi8mcFQInTtn21QJ+k2k8IHusEilh7RDnIhAyp4F3Jf
DyiKRM2cbt4d8r8Vw3PszzdNQ85tPyyKpV8DmWzsScxNb+X77gMuKosnd/Pk7ARB
8kyeWSkEuZXhFBEfUIqwyOSSSzGQrCQCWeetefq2mnlt7XbzQxX/VqXf7xEPsPO5
Q4oPTHz43biyRGAL6SNR0qyS88n+xD5zQhoDFY0fZOeDN3Sja5U2z5xdhwd9z79W
KSrtPHFW+1FUEFEI8ueVdFh4vU2Vf0w=
-----END CERTIFICATE-----
";

const TEST_LEAF_CERT: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIC/TCCAeWgAwIBAgIUXSN+nWRXZd9lRvZY4haQaakp2nwwDQYJKoZIhvcNAQEL
BQAwGTEXMBUGA1UEAwwOU3RyYWRhIFRlc3QgQ0EwHhcNMjYwMzE3MTEzNTA1WhcN
MjcwMzE3MTEzNTA1WjAUMRIwEAYDVQQDDAlsZWFmLnRlc3QwggEiMA0GCSqGSIb3
DQEBAQUAA4IBDwAwggEKAoIBAQC131FVdlJJpCgrnervcj91+yNzHBqbbft5QJpj
YhruLxR6HYi5P8emCzueCZlA407iiISH4xjeXd4B/Eo3z6YPjdlyFB3ptoBV+Gjz
sSfkAq3WVc5fdvHpSwtv1OTVZNnbjOFcP2jtSj68WdB7xjo1iqmBNaUBmGValtsY
Ef70zvQfGW851R0d5L1XAPsyVU28B/VYmZUbUvBVZJ7UT1JCDqX1kOQDdkmxN3MY
TT4bPuycHiCAVTCb+qUmzNIO1hUTfXi6EnD1ButDkVoUW8Y2GBN+az2gTNPwAMTH
HXIgTvL2TbWOLxV21ytBt8ulnFMDu1SJhbKv+Vas23aKI5FDAgMBAAGjQjBAMB0G
A1UdDgQWBBSjiKzen60SGbnjEJUMGZ9qG/gIhjAfBgNVHSMEGDAWgBQw3ClDALkm
fFbPicsJrzJvD02rpzANBgkqhkiG9w0BAQsFAAOCAQEALUySAvoF0kJoKXYCEPPp
ydzX/5bfYI7NH3gk67lGniN6C9z5GPosUE4e9ENgdcn5ys3AYgUHVCwymEkNCuUf
dbx0W1fLqxyDuRCqwECQ6+eGCmBiUccT1FdMXCEh6YxvtSq7UMUQs7Jx/kbzVNYL
hJSj6Vb1H5pxCp3PvOqPIFplyw44Dl9+Xkng5Nw6ClCUnVWpD8OKU7MOC4j6Q2HB
q8ekDKq/HXGRDH8YuqHlSlwxhPxQyrTicG+l2moWb/bZs0R/G0/rsYZF6TIySOAH
JZKBitqPfBUTHce58T7qmlc8NQmexd4NsTFca4TkdQiD5Jvpi6UNpZgI3MezvhVt
eg==
-----END CERTIFICATE-----
";

fn connect(
    config: WebSocketSecurityConfig,
    header: Option<&str>,
    token: Option<&str>,
) -> ConnectionDecision {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().expect("a folder"));
    sb_log::create_logger("error", &format!("{}/log", dir.path())).expect("a logger");
    let request = WebSocketConnectionRequest {
        secure: true,
        origin: None,
        headers: header
            .map(|h| ("authorization".to_owned(), HeaderValue::One(h.to_owned())))
            .into_iter()
            .collect(),
    };
    SecureWebSocketManager::new(config)
        .expect("a manager")
        .validate_connection(&request, token)
        .expect("an answer")
}

fn with_validator() -> WebSocketSecurityConfig {
    WebSocketSecurityConfig {
        require_secure: Some(false),
        auth_token_validator: Some(Rc::new(|token, _| Ok(token == "valid-token"))),
        ..WebSocketSecurityConfig::default()
    }
}

#[test]
fn rejects_invalid_non_empty_auth_tokens() {
    let result = connect(with_validator(), None, Some("wrong-token"));
    assert!(!result.allowed);
    assert_eq!(result.error, Some("Invalid authentication token"));
}

#[test]
fn accepts_bearer_auth_headers_when_the_validator_approves_them() {
    let result = connect(with_validator(), Some("Bearer valid-token"), None);
    assert!(result.allowed);
    assert!(result.connection_id.is_some_and(|id| !id.is_empty()));
}

#[test]
fn falls_back_to_a_configured_auth_token_when_no_custom_validator_is_configured() {
    let config = WebSocketSecurityConfig {
        require_secure: Some(false),
        auth_token: Some("configured-token".to_owned()),
        ..WebSocketSecurityConfig::default()
    };
    let result = connect(config, Some("Bearer configured-token"), None);
    assert!(result.allowed);
    assert!(result.connection_id.is_some_and(|id| !id.is_empty()));
}

#[test]
fn accepts_a_valid_leaf_root_chain_signed_by_a_trusted_ca() {
    let result = validate_certificate_chain(&[TEST_LEAF_CERT, TEST_CA_CERT], &[TEST_CA_CERT]);
    assert!(result.expect("an answer").valid);
}

#[test]
fn rejects_chains_whose_issuer_does_not_match_the_next_certificate() {
    let result = validate_certificate_chain(&[TEST_LEAF_CERT, TEST_LEAF_CERT], &[TEST_CA_CERT])
        .expect("an answer");
    assert!(!result.valid);
    assert!(
        result
            .error
            .expect("an error")
            .contains("issuer does not match")
    );
}

#[test]
fn rejects_chains_without_a_trusted_root() {
    let result =
        validate_certificate_chain(&[TEST_LEAF_CERT, TEST_CA_CERT], &[]).expect("an answer");
    assert!(!result.valid);
    assert_eq!(
        result.error.as_deref(),
        Some("No trusted CA certificates configured")
    );
}
