//! `src/dashboard/server-personality-routes.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value as Json;
use sb_memory::memory::unified::StoreError;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousModeStore, AutonomousState, SetFuture, StateFuture, UserProfile,
};
use sb_web::dashboard::server_personality_routes::handle_personality_routes;
use sb_web::dashboard::server_types::{
    DashboardSoulLoader, DashboardUserProfileStore, RouteContext,
};
use serde_json::{Value, json};
use w10_web3_routes_support::*;

struct Loader {
    profiles: Vec<&'static str>,
    deletes: bool,
}

impl Default for Loader {
    fn default() -> Self {
        Loader {
            profiles: vec!["default", "concise"],
            deletes: true,
        }
    }
}

fn done(value: bool) -> LocalFuture<'static, Result<bool, AppError>> {
    Box::pin(std::future::ready(Ok(value)))
}

impl DashboardSoulLoader for Loader {
    fn get_content(&self) -> Result<String, AppError> {
        Ok("You are Strada Brain.".to_owned())
    }
    fn get_active_profile(&self) -> Result<String, AppError> {
        Ok("default".to_owned())
    }
    fn get_profiles(&self) -> Result<Vec<String>, AppError> {
        Ok(self.profiles.iter().map(|p| (*p).to_owned()).collect())
    }
    fn get_channel_overrides(&self) -> Result<Vec<(String, String)>, AppError> {
        Ok(Vec::new())
    }
    fn switch_profile(&self, _: String) -> LocalFuture<'static, Result<bool, AppError>> {
        done(true)
    }
    fn save_profile(&self, _: String, _: String) -> LocalFuture<'static, Result<bool, AppError>> {
        done(true)
    }
    fn delete_profile(&self, _: String) -> LocalFuture<'static, Result<bool, AppError>> {
        done(self.deletes)
    }
}

#[derive(Default)]
struct Store {
    persona: Option<&'static str>,
    personas: RefCell<Vec<(String, String)>>,
}

impl AutonomousModeStore for Store {
    fn get_profile(&self, chat_id: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        Some(Ok(self.persona.map(|persona| UserProfile {
            chat_id: chat_id.to_owned(),
            display_name: None,
            language: "en".to_owned(),
            timezone: None,
            active_persona: persona.to_owned(),
            preferences: Json::Object(sb_js::json::Object::new()),
            context_summary: None,
            last_topics: Json::Array(Vec::new()),
            first_seen_at: 0.0,
            last_seen_at: 0.0,
        })))
    }
    fn set_autonomous_mode(&self, _: &str, _: bool, _: Option<f64>) -> SetFuture {
        Box::pin(std::future::ready(Ok(())))
    }
    fn is_autonomous_mode(&self, _: &str) -> StateFuture {
        Box::pin(std::future::ready(Ok(AutonomousState::default())))
    }
}

impl DashboardUserProfileStore for Store {
    fn set_active_persona(
        &self,
        chat_id: &sb_js::JsString,
        persona: &str,
    ) -> Option<Result<(), AppError>> {
        self.personas
            .borrow_mut()
            .push((chat_id.to_string_lossy(), persona.to_owned()));
        Some(Ok(()))
    }
}

fn wired(loader: Option<Loader>, store: Option<Rc<Store>>) -> RouteContext {
    let mut ctx = context();
    ctx.soul_loader = loader.map(|l| Rc::new(l) as Rc<dyn DashboardSoulLoader>);
    ctx.user_profile_store = store.map(|s| s as Rc<dyn DashboardUserProfileStore>);
    ctx
}

fn routes(ctx: RouteContext) -> Routes {
    Routes::new(handle_personality_routes, ctx)
}

fn error(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap().to_owned()
}

// ─── fall-through ────────────────────────────────────────────────────────────

#[test]
fn an_unrelated_url_is_not_handled() {
    run(async {
        let answer = routes(context()).get("/api/unknown").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}

#[test]
fn the_vaults_url_is_not_handled() {
    run(async {
        assert!(!routes(context()).get("/api/vaults").await.handled);
    });
}

// ─── GET /api/personality ────────────────────────────────────────────────────

#[test]
fn personality_is_null_without_a_soul_loader() {
    run(async {
        let answer = routes(context()).get("/api/personality").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"personality": null}));
    });
}

#[test]
fn personality_has_the_content_and_profiles() {
    run(async {
        let answer = routes(wired(Some(Loader::default()), None))
            .get("/api/personality")
            .await;
        assert!(answer.handled);
        let personality = answer.json()["personality"].clone();
        assert_eq!(personality["content"], "You are Strada Brain.");
        assert_eq!(personality["activeProfile"], "default");
        assert_eq!(personality["profiles"], json!(["default", "concise"]));
    });
}

async fn active_profile(persona: &'static str) -> Value {
    let store = Rc::new(Store {
        persona: Some(persona),
        ..Store::default()
    });
    let answer = routes(wired(Some(Loader::default()), Some(store)))
        .get("/api/personality?chatId=user123")
        .await;
    assert!(answer.handled);
    answer.json()["personality"]["activeProfile"].clone()
}

#[test]
fn a_users_persona_overrides_the_active_profile() {
    run(async {
        assert_eq!(active_profile("concise").await, "concise");
    });
}

#[test]
fn the_default_persona_overrides_nothing() {
    run(async {
        assert_eq!(active_profile("default").await, "default");
    });
}

// ─── POST /api/personality/profiles ──────────────────────────────────────────

async fn create(loader: Option<Loader>, body: Value) -> Answer {
    routes(wired(loader, None))
        .post("/api/personality/profiles", &body)
        .await
}

#[test]
fn a_profile_cannot_be_created_without_a_soul_loader() {
    run(async {
        assert_eq!(create(None, json!({})).await.status, 501);
    });
}

#[test]
fn a_profile_name_with_special_characters_is_400() {
    run(async {
        let body = json!({"name": "my profile!", "content": "..."});
        let answer = create(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("Invalid profile name"));
    });
}

#[test]
fn an_empty_profile_name_is_400() {
    run(async {
        let body = json!({"name": "", "content": "hello"});
        assert_eq!(create(Some(Loader::default()), body).await.status, 400);
    });
}

#[test]
fn a_system_profile_cannot_be_created() {
    run(async {
        let body = json!({"name": "default", "content": "override"});
        let answer = create(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("system profile"));
    });
}

#[test]
fn a_valid_profile_is_saved() {
    run(async {
        let body = json!({"name": "custom-tone", "content": "Be concise."});
        let answer = create(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json()["success"], true);
        assert_eq!(answer.json()["profile"], "custom-tone");
    });
}

// ─── DELETE /api/personality/profiles/:name ──────────────────────────────────

async fn delete(loader: Option<Loader>, name: &str) -> Answer {
    let url = format!("/api/personality/profiles/{name}");
    routes(wired(loader, None))
        .send("DELETE", &url, &[], "")
        .await
}

#[test]
fn a_profile_cannot_be_deleted_without_a_soul_loader() {
    run(async {
        assert_eq!(delete(None, "myprofile").await.status, 501);
    });
}

#[test]
fn a_system_profile_cannot_be_deleted() {
    run(async {
        let answer = delete(Some(Loader::default()), "default").await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("system profile"));
    });
}

#[test]
fn a_custom_profile_is_deleted() {
    run(async {
        let answer = delete(Some(Loader::default()), "custom-tone").await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json()["success"], true);
    });
}

#[test]
fn a_delete_that_fails_is_404() {
    run(async {
        let loader = Loader {
            deletes: false,
            ..Loader::default()
        };
        assert_eq!(delete(Some(loader), "nonexistent").await.status, 404);
    });
}

// ─── POST /api/personality/switch ────────────────────────────────────────────

async fn switch(loader: Option<Loader>, body: Value) -> (Answer, Vec<(String, String)>) {
    let store = Rc::new(Store::default());
    let answer = routes(wired(loader, Some(store.clone())))
        .post("/api/personality/switch", &body)
        .await;
    let personas = store.personas.borrow().clone();
    (answer, personas)
}

fn persona(chat_id: &str) -> [(String, String); 1] {
    [(chat_id.to_owned(), "concise".to_owned())]
}

#[test]
fn a_switch_without_a_soul_loader_is_501() {
    run(async {
        let (answer, _) = switch(None, json!({"profile": "concise"})).await;
        assert_eq!(answer.status, 501);
    });
}

#[test]
fn a_switch_to_an_invalid_name_is_400() {
    run(async {
        let body = json!({"profile": "my bad name!"});
        let (answer, _) = switch(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 400);
    });
}

#[test]
fn a_switch_to_a_profile_that_is_not_listed_is_400() {
    run(async {
        let loader = Loader {
            profiles: vec!["default"],
            ..Loader::default()
        };
        let (answer, _) = switch(Some(loader), json!({"profile": "concise"})).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("not found"));
    });
}

#[test]
fn a_switch_persists_the_users_persona() {
    run(async {
        let body = json!({"profile": "concise", "chatId": "chat-1"});
        let (answer, personas) = switch(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json()["success"], true);
        assert_eq!(answer.json()["activeProfile"], "concise");
        assert_eq!(personas, persona("chat-1"));
    });
}

#[test]
fn a_switch_resolves_the_identity_from_the_user_id() {
    run(async {
        let body = json!({"profile": "concise", "userId": "user-7"});
        let (answer, personas) = switch(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(personas, persona("user-7"));
    });
}

#[test]
fn a_switch_without_an_identity_is_400_not_a_silent_success() {
    run(async {
        let body = json!({"profile": "concise"});
        let (answer, personas) = switch(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 400);
        assert_ne!(answer.json()["success"], true);
        assert!(error(&answer).contains("persistable identity"));
        assert!(personas.is_empty());
    });
}

#[test]
fn a_switch_with_an_oversized_identity_is_400() {
    run(async {
        let body = json!({"profile": "concise", "chatId": "x".repeat(200)});
        let (answer, _) = switch(Some(Loader::default()), body).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("too long"));
    });
}

// ─── /api/user/autonomous ────────────────────────────────────────────────────

async fn read_mode(store: bool, url: &str) -> Answer {
    let store = store.then(|| Rc::new(Store::default()));
    let answer = routes(wired(None, store)).get(url).await;
    assert!(answer.handled);
    answer
}

#[test]
fn reading_the_mode_without_a_store_is_501() {
    run(async {
        let answer = read_mode(false, "/api/user/autonomous?chatId=c1").await;
        assert_eq!(answer.status, 501);
    });
}

#[test]
fn reading_the_mode_without_a_chat_id_is_400() {
    run(async {
        let answer = read_mode(true, "/api/user/autonomous").await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("chatId"));
    });
}

#[test]
fn reading_the_mode_with_an_oversized_chat_id_is_400() {
    run(async {
        let url = format!("/api/user/autonomous?chatId={}", "a".repeat(1000));
        let answer = read_mode(true, &url).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("too long"));
    });
}

#[test]
fn reads_the_mode_of_a_chat() {
    run(async {
        let answer = read_mode(true, "/api/user/autonomous?chatId=chat-1").await;
        assert_eq!(answer.status, 200);
        assert!(answer.json()["enabled"].is_boolean());
    });
}

async fn set_mode(store: bool, url: &str, body: Value) -> Answer {
    let store = store.then(|| Rc::new(Store::default()));
    routes(wired(None, store)).post(url, &body).await
}

#[test]
fn setting_the_mode_without_a_store_is_501() {
    run(async {
        let url = "/api/user/autonomous?chatId=c1";
        let answer = set_mode(false, url, json!({"enabled": true})).await;
        assert_eq!(answer.status, 501);
    });
}

#[test]
fn setting_the_mode_without_a_chat_id_is_400() {
    run(async {
        let answer = set_mode(true, "/api/user/autonomous", json!({"enabled": true})).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("chatId"));
    });
}

const SET: &str = "/api/user/autonomous?chatId=c1";

#[test]
fn a_body_without_enabled_is_400() {
    run(async {
        let answer = set_mode(true, SET, json!({"hours": 2})).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("enabled"));
    });
}

#[test]
fn hours_out_of_range_are_400() {
    run(async {
        let answer = set_mode(true, SET, json!({"enabled": true, "durationHours": 999})).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("hours"));
    });
}

#[test]
fn sets_the_mode_with_an_expiry() {
    run(async {
        let answer = set_mode(true, SET, json!({"enabled": true, "durationHours": 4})).await;
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(body["success"], true);
        assert_eq!(body["enabled"], true);
        assert!(body["expiresAt"].is_number());
    });
}

#[test]
fn sets_the_mode_without_an_expiry_when_no_hours_are_given() {
    run(async {
        let answer = set_mode(true, SET, json!({"enabled": false})).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json()["expiresAt"], Value::Null);
    });
}
