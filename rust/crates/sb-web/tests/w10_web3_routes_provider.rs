//! `src/dashboard/server-provider-routes.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::web::http;
use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{self, Value as Json};
use sb_providers::agents::providers::selection::owner_limits::CeilingFrom;
use sb_providers::agents::providers::selection::roster_view::{
    RosterCandidate, RosterSeat, RosterView, install_roster_view,
};
use sb_web::dashboard::server_provider_routes::handle_provider_routes;
use sb_web::dashboard::server_types::{
    DashboardProviderManager, DashboardProviderRouter, RouteContext,
};
use serde_json::{Value, json};
use w10_web3_routes_support::*;

fn value(text: &str) -> Json {
    json::parse(text).unwrap()
}

type Preference = (String, String, Option<String>, Option<String>);

#[derive(Default)]
struct Manager {
    asked: RefCell<Vec<String>>,
    preferences: Rc<RefCell<Vec<Preference>>>,
}

impl DashboardProviderManager for Manager {
    fn list_available(&self) -> Result<Vec<Json>, AppError> {
        Ok(vec![value(r#"{"name":"openai","configured":true}"#)])
    }
    fn get_active_info(&self, chat_id: &str) -> Result<Option<Json>, AppError> {
        self.asked.borrow_mut().push(chat_id.to_owned());
        Ok(Some(value(r#"{"provider":"openai","model":"gpt-4o"}"#)))
    }
    fn set_preference(
        &self,
        chat_id: sb_js::json::Value,
        provider: sb_js::JsString,
        model: sb_js::json::Value,
        selection_mode: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.preferences.borrow_mut().push((
            chat_id.as_str().expect("a chat id").to_string_lossy(),
            provider.to_string_lossy(),
            model.as_str().map(sb_js::JsString::to_string_lossy),
            selection_mode,
        ));
        Box::pin(std::future::ready(Ok(())))
    }
}

#[derive(Default)]
struct Router {
    presets: RefCell<Vec<String>>,
    dynamic: bool,
}

impl DashboardProviderRouter for Router {
    fn get_recent_decisions(&self, _: f64, _: Option<&str>) -> Result<Vec<Json>, AppError> {
        Ok(Vec::new())
    }
    fn has_dynamic_scores(&self) -> bool {
        self.dynamic
    }
    fn get_dynamic_model_rankings(
        &self,
        _: &str,
        _: Option<&std::collections::HashMap<String, Vec<String>>>,
    ) -> Option<Result<Vec<Json>, AppError>> {
        self.dynamic.then(|| Ok(Vec::new()))
    }
    fn get_dynamic_profile_snapshots(&self) -> Option<Result<Vec<Json>, AppError>> {
        self.dynamic.then(|| Ok(Vec::new()))
    }
    fn get_preset(&self) -> Result<String, AppError> {
        Ok("balanced".to_owned())
    }
    fn set_preset(&self, preset: &str) -> Result<(), AppError> {
        self.presets.borrow_mut().push(preset.to_owned());
        Ok(())
    }
}

fn routes(ctx: RouteContext) -> Routes {
    Routes::new(handle_provider_routes, ctx)
}

fn managed() -> (Routes, Rc<Manager>) {
    let manager = Rc::new(Manager::default());
    let mut ctx = context();
    ctx.provider_manager = Some(manager.clone());
    (routes(ctx), manager)
}

fn error(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap().to_owned()
}

#[test]
fn an_unmatched_url_is_not_handled() {
    run(async {
        let answer = routes(context()).get("/api/unknown").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}

#[test]
fn available_is_501_without_a_provider_manager() {
    run(async {
        let answer = routes(context()).get("/api/providers/available").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 501);
        assert_eq!(
            answer.json(),
            json!({"error": "Provider manager not available"})
        );
    });
}

#[test]
fn available_lists_the_providers() {
    run(async {
        let answer = managed().0.get("/api/providers/available").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json(),
            json!({"providers": [{"name": "openai", "configured": true}]})
        );
    });
}

#[test]
fn active_without_a_chat_id_is_400() {
    run(async {
        let answer = managed().0.get("/api/providers/active").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("chatId"));
    });
}

#[test]
fn active_with_a_chat_id_over_128_chars_is_400() {
    run(async {
        let url = format!("/api/providers/active?chatId={}", "a".repeat(129));
        let answer = managed().0.get(&url).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("Identity values too long"));
    });
}

#[test]
fn active_answers_the_provider_and_the_execution_pool() {
    run(async {
        let (routes, manager) = managed();
        let answer = routes.get("/api/providers/active?chatId=chat1").await;
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json(),
            json!({"active": {"provider": "openai", "model": "gpt-4o"}, "executionPool": null})
        );
        assert_eq!(*manager.asked.borrow(), ["chat1"]);
    });
}

async fn switch(body: Value) -> (Answer, Vec<Preference>) {
    let (routes, manager) = managed();
    let answer = routes.post("/api/providers/switch", &body).await;
    assert!(answer.handled);
    let preferences = manager.preferences.borrow().clone();
    (answer, preferences)
}

#[test]
fn a_switch_without_chat_id_and_provider_is_400() {
    run(async {
        let (answer, _) = switch(json!({})).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("Missing required fields"));
    });
}

#[test]
fn a_switch_to_an_invalid_model_name_is_400() {
    run(async {
        let body = json!({"chatId": "c", "provider": "openai", "model": "bad model!"});
        let (answer, _) = switch(body).await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json(), json!({"error": "Invalid model name"}));
    });
}

#[test]
fn a_switch_to_an_unknown_provider_is_400() {
    run(async {
        let (answer, _) = switch(json!({"chatId": "c", "provider": "nope"})).await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains(r#"Provider "nope" is not available"#));
    });
}

#[test]
fn a_switch_prefers_by_default() {
    run(async {
        let body = json!({"chatId": "c", "provider": "openai", "model": "gpt-4o"});
        let (answer, preferences) = switch(body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json(),
            json!({
                "success": true,
                "provider": "openai",
                "model": "gpt-4o",
                "selectionMode": "strada-preference-bias",
            })
        );
        let expected = (
            "c".to_owned(),
            "openai".to_owned(),
            Some("gpt-4o".to_owned()),
            Some("strada-preference-bias".to_owned()),
        );
        assert_eq!(preferences, [expected]);
    });
}

#[test]
fn a_hard_pin_selects_the_hard_pin_mode() {
    run(async {
        let body = json!({"chatId": "c", "provider": "openai", "hardPin": true});
        let (answer, _) = switch(body).await;
        assert_eq!(answer.json()["selectionMode"], "strada-hard-pin");
    });
}

#[test]
fn a_body_that_reads_as_nothing_is_not_answered() {
    run(async {
        let (routes, manager) = managed();
        let port = routes.port;
        let answered = Rc::new(Cell::new(false));
        let done = answered.clone();
        // The body reader gives `null` for this one, and the route then writes nothing.
        drop(sb_rt::start(async move {
            http(port, "POST", "/api/providers/switch", &[], b"null").await;
            done.set(true);
        }));
        sb_rt::sleep(300.0).await;
        assert!(!answered.get());
        assert!(manager.preferences.borrow().is_empty());
    });
}

#[test]
fn a_refresh_within_60_seconds_is_429() {
    run(async {
        let (routes, _) = managed();
        routes.ctx.last_model_refresh_ms.set(sb_rt::date_now());
        let answer = routes.send("POST", "/api/models/refresh", &[], "").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 429);
        let retry = answer
            .headers
            .iter()
            .find(|(name, _)| name == "retry-after")
            .unwrap();
        assert!(retry.1.parse::<f64>().unwrap() > 0.0);
        assert!(error(&answer).contains("Rate limit"));
    });
}

#[test]
fn a_refresh_without_a_refresh_catalog_is_501() {
    run(async {
        let (routes, _) = managed();
        let answer = routes.send("POST", "/api/models/refresh", &[], "").await;
        assert_eq!(answer.status, 501);
        assert_eq!(
            answer.json(),
            json!({"error": "Provider catalog refresh not available"})
        );
        assert!(routes.ctx.last_model_refresh_ms.get() > 0.0);
    });
}

fn with_router(router: Rc<Router>) -> Routes {
    let mut ctx = context();
    ctx.provider_router = Some(router);
    routes(ctx)
}

#[test]
fn a_preset_without_a_router_is_501() {
    run(async {
        let answer = routes(context())
            .post("/api/routing/preset", &json!({"preset": "budget"}))
            .await;
        assert!(answer.handled);
        assert_eq!(answer.status, 501);
        assert_eq!(
            answer.json(),
            json!({"error": "Provider router not available"})
        );
    });
}

#[test]
fn an_invalid_preset_is_400() {
    run(async {
        let answer = with_router(Rc::new(Router::default()))
            .post("/api/routing/preset", &json!({"preset": "turbo"}))
            .await;
        assert_eq!(answer.status, 400);
        assert!(error(&answer).contains("Invalid preset"));
    });
}

#[test]
fn a_valid_preset_is_applied() {
    run(async {
        let router = Rc::new(Router::default());
        let answer = with_router(router.clone())
            .post("/api/routing/preset", &json!({"preset": "budget"}))
            .await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"success": true, "preset": "budget"}));
        assert_eq!(*router.presets.borrow(), ["budget"]);
    });
}

fn view() -> RosterView {
    RosterView {
        mode: ModelSelectionMode::Auto,
        price_ceiling: 3.0,
        ceiling_from: CeilingFrom::ConfiguredModels,
        probes_per_day: 3.0,
        probes_last_day: 1.0,
        pins: Vec::new(),
        seats: vec![RosterSeat {
            seat: "openai".to_owned(),
            configured_model: "m".to_owned(),
            listed: true,
        }],
        candidates: vec![RosterCandidate {
            seat: "openai".to_owned(),
            model: "n".to_owned(),
            state: "found".to_owned(),
            price: None,
            reason: Some("price unknown".into()),
            ..RosterCandidate::default()
        }],
        records: None,
    }
}

/// The scores carry what model selection knows.
async fn roster_of_scores(ctx: RouteContext) {
    let uninstall = install_roster_view(Rc::new(|| Ok(view())));
    let answer = routes(ctx).get("/api/models/scores").await;
    uninstall();
    let roster = &answer.json()["roster"];
    assert_eq!(roster["mode"], "auto");
    assert_eq!(roster["priceCeiling"], 3);
    assert_eq!(roster["ceilingFrom"], "configured models");
    assert_eq!(roster["probesPerDay"], 3);
    assert_eq!(roster["probesLastDay"], 1);
    assert_eq!(
        roster["seats"],
        json!([{"seat": "openai", "configuredModel": "m", "listed": true}])
    );
    assert_eq!(
        roster["candidates"],
        json!([{
            "seat": "openai",
            "model": "n",
            "state": "found",
            "price": "unknown",
            "reason": "price unknown",
        }])
    );
}

#[test]
fn scores_carry_the_roster_without_router_rankings() {
    run(async {
        roster_of_scores(context()).await;
    });
}

#[test]
fn scores_carry_the_roster_with_router_rankings() {
    run(async {
        let mut ctx = context();
        ctx.provider_router = Some(Rc::new(Router {
            dynamic: true,
            ..Router::default()
        }));
        roster_of_scores(ctx).await;
    });
}
