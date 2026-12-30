//! `src/dashboard/server-settings-routes.test.ts`. The settings are kept in the real daemon
//! storage, on a file of the test's own.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use common::TempDir;
use sb_contracts::AppError;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimitSettingField, RateLimiter};
use sb_web::dashboard::server_settings_routes::{
    LiveRateLimiter, SettingsOverrideStore, commit_rate_limit_patch, handle_settings_routes,
};
use sb_web::dashboard::server_types::RouteContext;
use serde_json::{Value, json};
use w10_web3_routes_support::budget::{Ledger, budget_manager};
use w10_web3_routes_support::*;

const RATE: &str = "/api/settings/rate-limits";
const VOICE: &str = "/api/settings/voice";
const PER_MINUTE: &str = "rate_limit_messages_per_minute";
const PER_HOUR: &str = "rate_limit_messages_per_hour";
const PER_DAY: &str = "rate_limit_tokens_per_day";

struct Store {
    storage: Rc<DaemonStorage>,
    dir: TempDir,
}

fn open(path: &str) -> Rc<DaemonStorage> {
    let storage = Rc::new(DaemonStorage::new(sb_sqlite::Db::spawn().unwrap(), path));
    storage.initialize().unwrap();
    storage
}

impl Store {
    fn new() -> Self {
        let dir = TempDir::new("strada-settings-routes");
        Store {
            storage: open(&dir.join("daemon.db")),
            dir,
        }
    }

    fn get(&self, key: &str, scope: Option<&str>) -> Option<String> {
        self.storage.get_settings_override(key, scope).unwrap()
    }

    fn set(&self, key: &str, value: &str, scope: Option<&str>) {
        self.storage
            .set_settings_override(key, value, scope)
            .unwrap();
    }

    /// The three rate limit rows.
    fn rates(&self) -> [Option<String>; 3] {
        [PER_MINUTE, PER_HOUR, PER_DAY].map(|key| self.get(key, None))
    }

    fn routes(&self, limiter: Option<&Rc<RateLimiter>>) -> Routes {
        let mut ctx = context();
        ctx.daemon_storage = Some(self.storage.clone());
        ctx.rate_limiter = limiter.cloned();
        routes(ctx)
    }
}

fn routes(ctx: RouteContext) -> Routes {
    Routes::new(handle_settings_routes, ctx)
}

fn limiter(per_minute: f64, per_hour: f64, per_day: f64) -> Rc<RateLimiter> {
    let options = RateLimitOptions {
        messages_per_minute: Some(per_minute),
        messages_per_hour: Some(per_hour),
        tokens_per_day: Some(per_day),
        ..RateLimitOptions::default()
    };
    Rc::new(RateLimiter::new(options, None).unwrap())
}

fn limits(limiter: &RateLimiter) -> (f64, f64, f64) {
    let config = limiter.get_config();
    (
        config.messages_per_minute,
        config.messages_per_hour,
        config.tokens_per_day,
    )
}

fn allowed(limiter: &RateLimiter, user: &str) -> bool {
    limiter.check_message_rate(user).unwrap().allowed
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn nothing_stored(chat_id: &str) -> Value {
    json!({
        "enabled": null,
        "language": null,
        "speed": null,
        "inputEnabled": null,
        "outputEnabled": null,
        "browserSttEnabled": null,
        "chatId": chat_id,
    })
}

async fn put(routes: &Routes) -> Answer {
    routes.send("PUT", VOICE, &[], "").await
}

async fn rates_of(routes: &Routes) -> Value {
    routes.get(RATE).await.json()
}

fn rate_body(per_minute: f64, per_hour: f64, per_day: f64) -> Value {
    json!({
        "messagesPerMinute": per_minute as i64,
        "messagesPerHour": per_hour as i64,
        "tokensPerDay": per_day as i64,
    })
}

// ─── /api/settings/voice ─────────────────────────────────────────────────────

#[test]
fn voice_get_of_an_empty_storage_is_null_fields_and_the_global_scope() {
    run(async {
        let store = Store::new();
        let answer = store.routes(None).get(VOICE).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), nothing_stored("global"));
    });
}

const PORTAL: [&str; 3] = [
    "voice_input_enabled",
    "voice_output_enabled",
    "voice_browser_stt_enabled",
];

fn portal_body(input: bool, output: bool, stt: bool) -> Value {
    json!({"inputEnabled": input, "outputEnabled": output, "browserSttEnabled": stt})
}

#[test]
fn voice_post_persists_the_portal_fields_globally() {
    run(async {
        let store = Store::new();
        let answer = store
            .routes(None)
            .post(VOICE, &portal_body(false, true, true))
            .await;
        assert!(answer.handled);
        assert_eq!(answer.json(), json!({"success": true}));
        let stored = PORTAL.map(|key| store.get(key, None));
        assert_eq!(stored, [some("false"), some("true"), some("true")]);
    });
}

fn assert_portal(body: &Value, fields: (Value, Value, Value), chat_id: &str) {
    assert_eq!(body["inputEnabled"], fields.0);
    assert_eq!(body["outputEnabled"], fields.1);
    assert_eq!(body["browserSttEnabled"], fields.2);
    assert_eq!(body["chatId"], chat_id);
}

#[test]
fn voice_get_after_post_has_the_portal_fields() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        routes.post(VOICE, &portal_body(false, true, true)).await;
        let body = routes.get(VOICE).await.json();
        assert_portal(&body, (json!(false), json!(true), json!(true)), "global");
    });
}

#[test]
fn voice_post_with_a_chat_id_stays_in_its_scope() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        let url = format!("{VOICE}?chatId=abc");
        routes.post(&url, &portal_body(true, false, true)).await;
        assert_eq!(store.get("voice_input_enabled", Some("abc")), some("true"));
        assert_eq!(store.get("voice_input_enabled", None), None);

        let scoped = routes.get(&url).await.json();
        assert_portal(&scoped, (json!(true), json!(false), json!(true)), "abc");
        let global = routes.get(VOICE).await.json();
        assert_portal(&global, (json!(null), json!(null), json!(null)), "global");
    });
}

#[test]
fn voice_legacy_fields_persist_and_read_back() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        let body = json!({"enabled": true, "language": "tr", "speed": 1.25});
        routes.post(VOICE, &body).await;
        assert_eq!(store.get("voice_enabled", None), some("true"));
        assert_eq!(store.get("voice_language", None), some("tr"));
        assert_eq!(store.get("voice_speed", None), some("1.25"));

        let read = routes.get(VOICE).await.json();
        assert_eq!(read["enabled"], true);
        assert_eq!(read["language"], "tr");
        assert_eq!(read["speed"], 1.25);
    });
}

#[test]
fn voice_ignores_non_boolean_portal_fields() {
    run(async {
        let store = Store::new();
        let body = json!({"inputEnabled": "yes", "outputEnabled": 1, "browserSttEnabled": null});
        let answer = store.routes(None).post(VOICE, &body).await;
        assert_eq!(answer.json(), json!({"success": true}));
        assert_eq!(PORTAL.map(|key| store.get(key, None)), [None, None, None]);
    });
}

#[test]
fn voice_put_is_405() {
    run(async {
        let store = Store::new();
        let answer = put(&store.routes(None)).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 405);
        assert_eq!(answer.json(), json!({"error": "Method not allowed"}));
    });
}

#[test]
fn voice_is_503_without_storage() {
    run(async {
        let answer = routes(context()).get(VOICE).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
    });
}

// ─── fall-through, budget, rate limits ───────────────────────────────────────

#[test]
fn an_unmatched_url_is_not_handled() {
    run(async {
        let answer = routes(context()).get("/api/unknown").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}

/// The routes with a budget manager over `ledger`.
fn budgeted(ledger: &Rc<Ledger>) -> Routes {
    let mut ctx = context();
    ctx.unified_budget_manager = Some(budget_manager(ledger));
    routes(ctx)
}

#[test]
fn budget_is_503_without_a_budget_manager() {
    run(async {
        let answer = routes(context()).get("/api/budget").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
        assert_eq!(
            answer.json(),
            json!({"error": "Budget manager not available"})
        );
    });
}

#[test]
fn budget_merges_the_snapshot_with_the_config() {
    run(async {
        let ledger = Rc::new(Ledger::default());
        ledger.spent.set(1.5);
        ledger
            .rows
            .borrow_mut()
            .push(("dailyLimitUsd".to_owned(), "10".to_owned()));
        let answer = budgeted(&ledger).get("/api/budget").await;
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(body["global"]["monthly"]["usedUsd"], 1.5);
        assert_eq!(body["config"]["dailyLimitUsd"], 10);
        for member in ["breakdown", "subLimitStatus"] {
            assert!(body[member].is_object(), "{member}: {body}");
        }
    });
}

#[test]
fn a_budget_snapshot_failure_is_500() {
    run(async {
        let ledger = Rc::new(Ledger::default());
        ledger.fail_sum.set(Some("snapshot boom"));
        let answer = budgeted(&ledger).get("/api/budget").await;
        assert_eq!(answer.status, 500);
        assert_eq!(answer.json(), json!({"error": "snapshot boom"}));
    });
}

/// The history route asks the storage for this many days.
async fn history_asks_for(url: &str, days: f64) {
    let ledger = Rc::new(Ledger::default());
    let routes = budgeted(&ledger);
    let before = sb_rt::date_now();
    let answer = routes.get(url).await;
    assert!(answer.handled);
    assert_eq!(answer.status, 200);
    let reads = ledger.history_reads.borrow();
    assert_eq!(reads.len(), 1);
    assert_eq!(((before - reads[0]) / 86_400_000.0).round(), days);
    assert_eq!(answer.json(), json!({"entries": []}));
}

#[test]
fn budget_history_clamps_99_days_to_30() {
    run(history_asks_for("/api/budget/history?days=99", 30.0));
}

#[test]
fn budget_history_clamps_0_days_to_1() {
    run(history_asks_for("/api/budget/history?days=0", 1.0));
}

#[test]
fn budget_history_defaults_to_7_days() {
    run(history_asks_for("/api/budget/history", 7.0));
}

#[test]
fn budget_config_post_updates_and_echoes_the_stored_config() {
    run(async {
        let ledger = Rc::new(Ledger::default());
        let answer = budgeted(&ledger)
            .post("/api/budget/config", &json!({"dailyLimitUsd": 25}))
            .await;
        assert_eq!(
            *ledger.rows.borrow(),
            [("dailyLimitUsd".to_owned(), "25".to_owned())]
        );
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(body["success"], true);
        assert_eq!(body["config"]["dailyLimitUsd"], 25);
    });
}

#[test]
fn a_budget_config_failure_is_400() {
    run(async {
        let ledger = Rc::new(Ledger::default());
        ledger.fail_config_read.set(Some("invalid config"));
        let answer = budgeted(&ledger)
            .post("/api/budget/config", &json!({}))
            .await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json(), json!({"error": "invalid config"}));
    });
}

#[test]
fn rate_limits_get_is_503_without_storage() {
    run(async {
        let answer = routes(context()).get(RATE).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
        assert_eq!(answer.json(), json!({"error": "Storage not available"}));
    });
}

#[test]
fn rate_limits_get_is_numeric_zeros_without_overrides() {
    run(async {
        let store = Store::new();
        let answer = store.routes(None).get(RATE).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), rate_body(0.0, 0.0, 0.0));
    });
}

#[test]
fn rate_limits_post_persists_only_the_given_keys() {
    run(async {
        let store = Store::new();
        let answer = store
            .routes(None)
            .post(RATE, &json!({"messagesPerMinute": 5}))
            .await;
        assert_eq!(answer.json(), json!({"success": true}));
        assert_eq!(store.rates(), [some("5"), None, None]);
        let rows: i64 = rusqlite::Connection::open(store.dir.join("daemon.db"))
            .unwrap()
            .query_row("SELECT COUNT(*) FROM settings_overrides", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    });
}

// ─── against the real database ───────────────────────────────────────────────

#[test]
fn an_unrelated_url_is_not_handled_with_storage() {
    run(async {
        let store = Store::new();
        let answer = store.routes(None).get("/api/metrics").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}

async fn storage_unavailable(url: &str) {
    let answer = routes(context()).get(url).await;
    assert!(answer.handled);
    assert_eq!(answer.status, 503);
    assert_eq!(answer.json(), json!({"error": "Storage not available"}));
}

#[test]
fn rate_limits_get_says_the_storage_is_not_available() {
    run(storage_unavailable(RATE));
}

#[test]
fn voice_get_says_the_storage_is_not_available() {
    run(storage_unavailable(VOICE));
}

#[test]
fn rate_limits_get_is_zeros_when_nothing_was_written() {
    run(async {
        let store = Store::new();
        let answer = store.routes(None).get(RATE).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), rate_body(0.0, 0.0, 0.0));
    });
}

#[test]
fn rate_limits_round_trip_through_the_database() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        let body = rate_body(30.0, 500.0, 100_000.0);
        let answer = routes.post(RATE, &body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"success": true}));
        assert_eq!(store.rates(), [some("30"), some("500"), some("100000")]);
        let read = routes.get(RATE).await;
        assert_eq!(read.status, 200);
        assert_eq!(read.json(), body);
    });
}

#[test]
fn rate_limits_post_updates_only_the_fields_in_the_body() {
    run(async {
        let store = Store::new();
        for (key, value) in [(PER_MINUTE, "10"), (PER_HOUR, "20"), (PER_DAY, "30")] {
            store.set(key, value, None);
        }
        store
            .routes(None)
            .post(RATE, &json!({"messagesPerMinute": 99}))
            .await;
        assert_eq!(store.rates(), [some("99"), some("20"), some("30")]);
    });
}

#[test]
fn tokens_per_day_round_trips_through_the_key_get_reads() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        routes.post(RATE, &json!({"tokensPerDay": 250_000})).await;
        assert_eq!(rates_of(&routes).await["tokensPerDay"], 250_000);
    });
}

async fn invalid_json(url: &str, body: &str) {
    let store = Store::new();
    let answer = store.routes(None).send("POST", url, &[], body).await;
    assert_eq!(answer.status, 400);
    assert_eq!(answer.json(), json!({"error": "Invalid JSON body"}));
}

#[test]
fn rate_limits_post_of_invalid_json_is_400() {
    run(invalid_json(RATE, "not-json{{{"));
}

#[test]
fn voice_db_get_is_null_fields_when_nothing_is_stored() {
    run(async {
        let store = Store::new();
        let answer = store.routes(None).get(VOICE).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), nothing_stored("global"));
    });
}

#[test]
fn voice_settings_round_trip_through_the_database() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        let url = format!("{VOICE}?chatId=chat-alice");
        let body = json!({"enabled": true, "language": "tr", "speed": 1.25});
        let answer = routes.post(&url, &body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"success": true}));
        let stored = ["voice_enabled", "voice_language", "voice_speed"]
            .map(|key| store.get(key, Some("chat-alice")));
        assert_eq!(stored, [some("true"), some("tr"), some("1.25")]);

        let read = routes.get(&url).await;
        assert_eq!(read.status, 200);
        let mut expected = nothing_stored("chat-alice");
        expected["enabled"] = json!(true);
        expected["language"] = json!("tr");
        expected["speed"] = json!(1.25);
        assert_eq!(read.json(), expected);
    });
}

#[test]
fn voice_settings_are_apart_per_chat() {
    run(async {
        let store = Store::new();
        let routes = store.routes(None);
        let alice = format!("{VOICE}?chatId=chat-alice");
        let bob = format!("{VOICE}?chatId=chat-bob");
        routes
            .post(&alice, &json!({"enabled": true, "language": "tr"}))
            .await;
        routes
            .post(&bob, &json!({"enabled": false, "language": "en"}))
            .await;
        for (url, enabled, language, chat_id) in [
            (&alice, true, "tr", "chat-alice"),
            (&bob, false, "en", "chat-bob"),
        ] {
            let body = routes.get(url).await.json();
            assert_eq!(body["enabled"], enabled);
            assert_eq!(body["language"], language);
            assert_eq!(body["chatId"], chat_id);
        }
        assert_eq!(routes.get(VOICE).await.json(), nothing_stored("global"));
    });
}

#[test]
fn voice_post_updates_only_the_fields_in_the_body() {
    run(async {
        let store = Store::new();
        let scope = Some("chat-alice");
        store.set("voice_enabled", "true", scope);
        store.set("voice_language", "tr", scope);
        store.set("voice_speed", "1.0", scope);
        store
            .routes(None)
            .send(
                "POST",
                &format!("{VOICE}?chatId=chat-alice"),
                &[],
                r#"{"speed":2.0}"#,
            )
            .await;
        assert_eq!(store.get("voice_speed", scope), some("2"));
        assert_eq!(store.get("voice_enabled", scope), some("true"));
        assert_eq!(store.get("voice_language", scope), some("tr"));
    });
}

#[test]
fn voice_enabled_is_stored_as_a_boolean_string() {
    run(async {
        let store = Store::new();
        store
            .routes(None)
            .post(&format!("{VOICE}?chatId=chat-x"), &json!({"enabled": 1}))
            .await;
        assert_eq!(store.get("voice_enabled", Some("chat-x")), some("true"));
    });
}

#[test]
fn voice_put_is_405_with_the_database() {
    run(async {
        let store = Store::new();
        let answer = put(&store.routes(None)).await;
        assert_eq!(answer.status, 405);
        assert_eq!(answer.json(), json!({"error": "Method not allowed"}));
    });
}

#[test]
fn voice_post_of_invalid_json_is_400() {
    run(invalid_json("/api/settings/voice?chatId=chat-x", "nope{{{"));
}

#[test]
fn rate_limit_overrides_survive_a_close_and_reopen() {
    run(async {
        let store = Store::new();
        store
            .routes(None)
            .post(RATE, &json!({"messagesPerMinute": 77, "tokensPerDay": 888}))
            .await;
        store.storage.close().unwrap();
        let mut ctx = context();
        ctx.daemon_storage = Some(open(&store.dir.join("daemon.db")));
        let answer = routes(ctx).get(RATE).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json()["messagesPerMinute"], 77);
        assert_eq!(answer.json()["tokensPerDay"], 888);
    });
}

// ─── validated, and driving the live limiter ─────────────────────────────────

async fn refused(body: Value, field: &str) {
    let store = Store::new();
    let limiter = limiter(4.0, 40.0, 400.0);
    let before = limits(&limiter);
    let answer = store.routes(Some(&limiter)).post(RATE, &body).await;
    assert_eq!(answer.status, 400);
    assert!(answer.json()["error"].as_str().unwrap().contains(field));
    assert_eq!(store.rates(), [None, None, None]);
    assert_eq!(limits(&limiter), before);
}

#[test]
fn refuses_a_negative_limit() {
    run(refused(
        json!({"messagesPerMinute": -5}),
        "messagesPerMinute",
    ));
}

#[test]
fn refuses_a_non_numeric_limit() {
    run(refused(json!({"tokensPerDay": "abc"}), "tokensPerDay"));
}

#[test]
fn refuses_an_absurd_limit() {
    run(refused(json!({"messagesPerHour": 1e15}), "messagesPerHour"));
}

#[test]
fn refuses_a_fractional_limit() {
    run(refused(
        json!({"messagesPerMinute": 2.5}),
        "messagesPerMinute",
    ));
}

#[test]
fn refuses_a_boolean_limit() {
    run(refused(
        json!({"messagesPerMinute": true}),
        "messagesPerMinute",
    ));
}

#[test]
fn refuses_nan() {
    run(refused(json!({"tokensPerDay": "NaN"}), "tokensPerDay"));
}

#[test]
fn refuses_a_bad_value_with_no_limiter_wired() {
    run(async {
        let store = Store::new();
        let body = json!({"messagesPerMinute": -5, "tokensPerDay": "abc"});
        let answer = store.routes(None).post(RATE, &body).await;
        assert_eq!(answer.status, 400);
        assert!(
            answer.json()["error"]
                .as_str()
                .unwrap()
                .contains("messagesPerMinute")
        );
        assert_eq!(store.rates(), [None, None, None]);
    });
}

#[test]
fn refuses_the_whole_body_when_one_field_is_bad() {
    run(async {
        let store = Store::new();
        let limiter = limiter(4.0, 0.0, 0.0);
        let body = json!({"messagesPerMinute": 9, "tokensPerDay": -1});
        let answer = store.routes(Some(&limiter)).post(RATE, &body).await;
        assert_eq!(answer.status, 400);
        assert_eq!(store.get(PER_MINUTE, None), None);
        assert_eq!(limits(&limiter).0, 4.0);
    });
}

/// POST `body` with `limiter` wired; the answer is a success.
async fn posted(store: &Store, limiter: Option<&Rc<RateLimiter>>, body: Value) -> Answer {
    let answer = store.routes(limiter).post(RATE, &body).await;
    assert_eq!(answer.status, 200, "{}", answer.text);
    answer
}

#[test]
fn a_good_post_changes_what_the_limiter_enforces() {
    run(async {
        let store = Store::new();
        let limiter = limiter(0.0, 0.0, 0.0);
        let answer = posted(&store, Some(&limiter), json!({"messagesPerMinute": 2})).await;
        assert_eq!(answer.json()["success"], true);
        assert!(allowed(&limiter, "u1"));
        assert!(allowed(&limiter, "u1"));
        let third = limiter.check_message_rate("u1").unwrap();
        assert!(!third.allowed);
        assert!(third.reason.unwrap().contains("2 messages/minute"));
    });
}

#[test]
fn a_good_post_relaxes_a_limit_on_the_live_limiter() {
    run(async {
        let store = Store::new();
        let limiter = limiter(1.0, 0.0, 0.0);
        assert!(allowed(&limiter, "u2"));
        assert!(!allowed(&limiter, "u2"));
        posted(&store, Some(&limiter), json!({"messagesPerMinute": 5})).await;
        assert!(allowed(&limiter, "u2"));
    });
}

#[test]
fn a_valid_post_persists_every_field_with_no_limiter_wired() {
    run(async {
        let store = Store::new();
        posted(&store, None, rate_body(30.0, 500.0, 100_000.0)).await;
        assert_eq!(store.rates(), [some("30"), some("500"), some("100000")]);
    });
}

#[test]
fn zero_stays_legal_as_unlimited() {
    run(async {
        let store = Store::new();
        let limiter = limiter(3.0, 0.0, 0.0);
        posted(&store, Some(&limiter), rate_body(0.0, 0.0, 0.0)).await;
        assert_eq!(store.get(PER_MINUTE, None), some("0"));
        assert_eq!(limits(&limiter).0, 0.0);
        for _ in 0..10 {
            assert!(allowed(&limiter, "u3"));
        }
    });
}

#[test]
fn a_numeric_string_is_the_number_it_is() {
    run(async {
        let store = Store::new();
        let limiter = limiter(0.0, 0.0, 0.0);
        posted(&store, Some(&limiter), json!({"messagesPerMinute": "7"})).await;
        assert_eq!(store.get(PER_MINUTE, None), some("7"));
        assert_eq!(limits(&limiter).0, 7.0);
    });
}

// ─── report and commit as one ────────────────────────────────────────────────

#[test]
fn get_reports_the_limits_the_running_limiter_enforces() {
    run(async {
        let store = Store::new();
        let limiter = limiter(10.0, 100.0, 500_000.0);
        let body = rates_of(&store.routes(Some(&limiter))).await;
        assert_eq!(body, rate_body(10.0, 100.0, 500_000.0));
    });
}

#[test]
fn editing_one_field_leaves_every_other_limit_enforced() {
    run(async {
        let store = Store::new();
        let limiter = limiter(10.0, 100.0, 0.0);
        // As the portal does: load the form, change one field, send it all back.
        let mut loaded = rates_of(&store.routes(Some(&limiter))).await;
        loaded["tokensPerDay"] = json!(250_000);
        posted(&store, Some(&limiter), loaded).await;
        assert_eq!(limits(&limiter), (10.0, 100.0, 250_000.0));
        assert_eq!(store.get(PER_MINUTE, None), some("10"));
        assert_eq!(store.get(PER_HOUR, None), some("100"));
    });
}

#[test]
fn get_falls_back_to_the_stored_override_without_a_limiter() {
    run(async {
        let store = Store::new();
        store.set(PER_MINUTE, "30", None);
        assert_eq!(
            rates_of(&store.routes(None)).await,
            rate_body(30.0, 0.0, 0.0)
        );
    });
}

#[test]
fn get_ignores_a_corrupt_stored_override() {
    run(async {
        let store = Store::new();
        store.set(PER_HOUR, "not-a-number", None);
        assert_eq!(rates_of(&store.routes(None)).await["messagesPerHour"], 0);
    });
}

#[test]
fn a_failure_part_way_leaves_the_store_and_the_live_policy_unchanged() {
    run(async {
        let store = Store::new();
        let limiter = limiter(4.0, 40.0, 400.0);
        let before = limits(&limiter);
        // The second row refuses to be written.
        rusqlite::Connection::open(store.dir.join("daemon.db"))
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER refuse BEFORE INSERT ON settings_overrides \
                 WHEN NEW.key = '{PER_HOUR}' \
                 BEGIN SELECT RAISE(ABORT, 'database is locked'); END;"
            ))
            .unwrap();
        let body = json!({"messagesPerMinute": 30, "messagesPerHour": 500});
        let answer = store.routes(Some(&limiter)).post(RATE, &body).await;
        assert!(answer.status >= 400);
        assert!(
            answer.text.contains("database is locked"),
            "{}",
            answer.text
        );
        assert_eq!(store.rates(), [None, None, None]);
        assert_eq!(limits(&limiter), before);
    });
}

/// A store without transactions whose second write fails.
struct Flaky {
    rows: RefCell<HashMap<String, String>>,
    writes: Cell<usize>,
}

impl SettingsOverrideStore for Flaky {
    fn get_settings_override(
        &self,
        key: &str,
        _: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        Ok(self.rows.borrow().get(key).cloned())
    }
    fn set_settings_override(
        &self,
        key: &str,
        value: &str,
        _: Option<&str>,
    ) -> Result<(), AppError> {
        self.writes.set(self.writes.get() + 1);
        if self.writes.get() == 2 {
            return Err(AppError::new("database is locked"));
        }
        self.rows
            .borrow_mut()
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }
}

/// The route takes the daemon storage itself, so this goes to the commit the route calls.
#[test]
fn a_store_without_transactions_puts_back_what_each_row_said() {
    run(async {
        let limiter = limiter(4.0, 40.0, 0.0);
        let flaky = Flaky {
            rows: RefCell::new(HashMap::from([
                (PER_MINUTE.to_owned(), "11".to_owned()),
                (PER_HOUR.to_owned(), "22".to_owned()),
            ])),
            writes: Cell::new(0),
        };
        let patch = [
            (RateLimitSettingField::MessagesPerMinute, 30.0),
            (RateLimitSettingField::MessagesPerHour, 500.0),
        ];
        let live: &dyn LiveRateLimiter = limiter.as_ref();
        let error = commit_rate_limit_patch(&flaky, &patch, Some(live)).unwrap_err();
        assert_eq!(error.message, "database is locked");
        assert_eq!(flaky.rows.borrow()[PER_MINUTE], "11");
        assert_eq!(flaky.rows.borrow()[PER_HOUR], "22");
        assert_eq!(limits(&limiter), (4.0, 40.0, 0.0));
    });
}

#[test]
fn a_good_post_commits_and_takes_effect() {
    run(async {
        let store = Store::new();
        let limiter = limiter(4.0, 40.0, 400.0);
        let body = json!({"messagesPerMinute": 30, "messagesPerHour": 500});
        posted(&store, Some(&limiter), body).await;
        assert_eq!(store.get(PER_MINUTE, None), some("30"));
        assert_eq!(store.get(PER_HOUR, None), some("500"));
        assert_eq!(limits(&limiter), (30.0, 500.0, 400.0));
        assert_eq!(
            rates_of(&store.routes(Some(&limiter))).await,
            rate_body(30.0, 500.0, 400.0)
        );
    });
}
