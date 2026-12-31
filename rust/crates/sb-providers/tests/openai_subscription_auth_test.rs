//! `src/common/openai-subscription-auth.test.ts`
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::rc::Rc;

use common::{Reply, jwt};
use sb_js::{json, path};
use sb_log::runtime_paths::{Env, home_dir};
use sb_providers::common::openai_subscription_auth::*;
use sb_replay::TempDir;
use sb_rt::{date_now, run};

const ISS: &str = "https://auth.openai.com";

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn uses_the_windows_user_profile_when_home_is_unset() {
    let expanded = expand_home_path(
        "~/.codex/auth.json",
        Some(&env(&[("USERPROFILE", "C:\\Users\\u")])),
        Some("win32"),
    );
    assert!(expanded.starts_with("C:\\Users\\u"), "{expanded}");
    assert!(expanded.contains(".codex"));
    assert!(expanded.ends_with("auth.json"));
}

#[test]
fn falls_back_to_the_os_home_instead_of_the_filesystem_root() {
    let expanded = expand_home_path("~/.codex/auth.json", Some(&Env::new()), Some("linux"));
    assert_eq!(expanded, path::join(&[&home_dir(), ".codex/auth.json"]));
}

#[test]
fn accepts_a_backslash_after_the_tilde() {
    let expanded = expand_home_path(
        "~\\auth.json",
        Some(&env(&[("HOME", "/home/u")])),
        Some("linux"),
    );
    assert_eq!(expanded, path::join(&["/home/u", "auth.json"]));
}

#[test]
fn follows_codex_home_for_the_default_auth_file_only() {
    let env = env(&[("HOME", "/home/u"), ("CODEX_HOME", "/srv/codex")]);
    // CODEX_HOME is resolved: on Windows "/srv/codex" is on the current drive.
    let codex_home = if cfg!(windows) {
        path::win32::resolve(&["/srv/codex"], || {
            std::env::current_dir()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        })
    } else {
        "/srv/codex".to_owned()
    };
    assert_eq!(
        expand_home_path(OPENAI_CHATGPT_AUTH_DEFAULT_FILE, Some(&env), Some("linux")),
        path::join(&[&codex_home, "auth.json"])
    );
    assert_eq!(
        expand_home_path("~/elsewhere/auth.json", Some(&env), Some("linux")),
        path::join(&["/home/u", "elsewhere/auth.json"])
    );
}

#[test]
fn decodes_jwt_expiry_timestamps() {
    let token = jwt(600, "");
    let expiry = decode_jwt_expiry_ms(&token.as_str().into()).unwrap();
    assert!(expiry > date_now());
}

#[test]
fn marks_expired_subscription_tokens_as_invalid() {
    let inspection = inspect_open_ai_subscription_auth(&InspectOpenAiSubscriptionAuthOptions {
        access_token: Some(jwt(-300, "").as_str().into()),
        account_id: Some("acct_test".into()),
        ..Default::default()
    })
    .unwrap();
    assert!(!inspection.ok);
    assert_eq!(inspection.issue.unwrap().as_str(), "expired-token");
}

struct Folder {
    _dir: TempDir,
    auth_file: String,
}

impl Folder {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let auth_file = dir.join("auth.json");
        Self {
            _dir: dir,
            auth_file,
        }
    }

    fn write(&self, access_seconds: i64, refresh_token: Option<&str>) {
        let access = jwt(
            access_seconds,
            &format!(r#","iss":"{ISS}","client_id":"app_TESTclient""#),
        );
        let id = jwt(
            access_seconds,
            &format!(r#","iss":"{ISS}","aud":["app_TESTclient"]"#),
        );
        let refresh =
            refresh_token.map_or_else(String::new, |t| format!(r#","refresh_token":"{t}""#));
        let text = format!(
            r#"{{"tokens":{{"access_token":"{access}","id_token":"{id}","account_id":"acct_test"{refresh}}},"last_refresh":"2026-01-01T00:00:00.000Z"}}"#
        );
        fs::write(&self.auth_file, text).unwrap();
    }

    fn read(&self) -> String {
        fs::read_to_string(&self.auth_file).unwrap()
    }

    fn refresh(&self, fetch: &Rc<Reply>) -> OpenAiSubscriptionRefreshResult {
        let (auth_file, fetch) = (self.auth_file.clone(), fetch.clone());
        run(async move {
            refresh_open_ai_subscription_token(RefreshOptions {
                auth_file: Some(auth_file),
                env: None,
                fetch,
                now_ms: None,
            })
            .await
            .unwrap()
        })
        .unwrap()
    }

    fn ensure(&self, fetch: &Rc<Reply>) -> OpenAiSubscriptionAuthInspection {
        let options = InspectOpenAiSubscriptionAuthOptions {
            auth_file: Some(self.auth_file.clone()),
            ..Default::default()
        };
        let fetch = fetch.clone();
        run(async move {
            ensure_open_ai_subscription_auth(options, fetch)
                .await
                .unwrap()
        })
        .unwrap()
    }
}

fn member(value: &json::Value, path: &[&str]) -> Option<String> {
    let found = path.iter().try_fold(value, |v, key| v.get(key))?;
    found.as_str().map(sb_js::JsString::to_string_lossy)
}

#[test]
fn refreshes_an_expired_token_using_the_stored_refresh_token_and_writes_it_back() {
    let folder = Folder::new();
    folder.write(-300, Some("rt_original"));
    let fresh = jwt(
        3600,
        &format!(r#","iss":"{ISS}","client_id":"app_TESTclient""#),
    );
    let fetch = Reply::new(
        true,
        200.0,
        &format!(r#"{{"access_token":"{fresh}","refresh_token":"rt_rotated"}}"#),
    );

    let result = folder.refresh(&fetch);
    assert!(result.ok);
    assert_eq!(result.rotated_refresh_token, Some(true));

    let (url, body) = fetch.calls.borrow()[0].clone();
    assert_eq!(url, format!("{ISS}/oauth/token"));
    let body = json::parse(&body).unwrap();
    assert_eq!(
        member(&body, &["client_id"]).as_deref(),
        Some("app_TESTclient")
    );
    assert_eq!(
        member(&body, &["grant_type"]).as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        member(&body, &["refresh_token"]).as_deref(),
        Some("rt_original")
    );

    let saved = json::parse(&folder.read()).unwrap();
    assert_eq!(member(&saved, &["tokens", "access_token"]), Some(fresh));
    assert_eq!(
        member(&saved, &["tokens", "refresh_token"]).as_deref(),
        Some("rt_rotated")
    );
    assert_ne!(
        member(&saved, &["last_refresh"]).as_deref(),
        Some("2026-01-01T00:00:00.000Z")
    );
}

#[test]
fn sends_the_refresh_token_only_to_a_known_openai_issuer() {
    let folder = Folder::new();
    let access = jwt(
        -300,
        r#","iss":"http://attacker.invalid","client_id":"app_TESTclient""#,
    );
    fs::write(
        &folder.auth_file,
        format!(r#"{{"tokens":{{"access_token":"{access}","refresh_token":"rt_original","account_id":"acct_test"}}}}"#),
    )
    .unwrap();
    let fresh = jwt(3600, &format!(r#","iss":"{ISS}""#));
    let fetch = Reply::new(true, 200.0, &format!(r#"{{"access_token":"{fresh}"}}"#));
    folder.refresh(&fetch);
    assert_eq!(fetch.calls.borrow()[0].0, format!("{ISS}/oauth/token"));
}

#[test]
fn fails_to_refresh_when_no_refresh_token_is_present() {
    let folder = Folder::new();
    folder.write(-300, None);
    let fetch = Reply::new(true, 200.0, "{}");
    assert!(!folder.refresh(&fetch).ok);
    assert!(fetch.calls.borrow().is_empty());
}

#[test]
fn fails_to_refresh_on_an_http_error_and_leaves_the_auth_file_untouched() {
    let folder = Folder::new();
    folder.write(-300, Some("rt_original"));
    let before = folder.read();
    let result = folder.refresh(&Reply::new(false, 401.0, "{}"));
    assert!(!result.ok);
    assert!(result.error.unwrap().contains("401"));
    assert_eq!(folder.read(), before);
}

#[test]
fn ensure_auto_refreshes_an_expired_session_and_returns_ok() {
    let folder = Folder::new();
    folder.write(-300, Some("rt_original"));
    let fresh = jwt(
        3600,
        &format!(r#","iss":"{ISS}","client_id":"app_TESTclient""#),
    );
    let fetch = Reply::new(true, 200.0, &format!(r#"{{"access_token":"{fresh}"}}"#));
    let inspection = folder.ensure(&fetch);
    assert_eq!(fetch.calls.borrow().len(), 1);
    assert!(inspection.ok);
    assert_eq!(inspection.access_token.unwrap().to_string_lossy(), fresh);
    assert_eq!(inspection.account_id, Some(json::Value::from("acct_test")));
}

#[test]
fn ensure_does_not_refresh_a_still_valid_session() {
    let folder = Folder::new();
    folder.write(3600, Some("rt_original"));
    let fetch = Reply::new(true, 200.0, "{}");
    assert!(folder.ensure(&fetch).ok);
    assert!(fetch.calls.borrow().is_empty());
}

#[test]
fn ensure_surfaces_a_failure_when_refresh_is_rejected() {
    let folder = Folder::new();
    folder.write(-300, Some("rt_original"));
    let inspection = folder.ensure(&Reply::new(false, 403.0, "{}"));
    assert!(!inspection.ok);
    assert_eq!(inspection.issue.unwrap().as_str(), "expired-token");
}
