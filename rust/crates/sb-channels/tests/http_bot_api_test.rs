//! `HttpBotApi` and a channel on it, against a Telegram server of the test's own on loopback:
//! what arrives there, and what each kind of answer becomes.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_channels::channels::telegram::channel::{TelegramChannel, TelegramDeps, TelegramRateLimit};
use sb_channels::channels::telegram::client::{ApiError, BotApi, HttpBotApi};
use sb_channels::channels::telegram::polling::object;
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::sink::{Body, Reply, Request, Sink};
use sb_rt::{AbortController, AbortReason, set_timeout, use_virtual_time};
use sb_security::security::auth::{AuthManager, AuthOptions};

fn server(replies: Vec<Reply>) -> Sink {
    let mut replies = replies.into_iter();
    Sink::start(Box::new(move |_: &Request| replies.next())).unwrap()
}

fn answer(body: &str) -> Reply {
    Reply::json(200, body)
}

fn api(sink: &Sink) -> HttpBotApi {
    HttpBotApi::new("123:T", sink.origin()).unwrap()
}

fn sent(request: &Request) -> String {
    String::from_utf8(request.body.clone()).unwrap()
}

#[test]
fn a_call_is_a_json_post_to_the_method_of_the_bot() {
    let sink = server(vec![answer(r#"{"ok":true,"result":{"message_id":7}}"#)]);
    sb_rt::run(async move {
        let payload = object([
            ("chat_id", Value::Number(123.0)),
            ("text", Value::from("a")),
            ("parse_mode", Value::Undefined),
            ("reply_markup", Value::Null),
        ]);
        let result = api(&sink).call("sendMessage", payload, None).await.unwrap();
        assert_eq!(json::stringify(&result).unwrap(), r#"{"message_id":7}"#);
        let requests = sink.take();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.target, "/bot123:T/sendMessage");
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.header("accept"), Some("*/*"));
        assert_eq!(
            request.header("user-agent"),
            Some("node-fetch/1.0 (+https://github.com/bitinn/node-fetch)")
        );
        assert_eq!(sent(request), r#"{"chat_id":123,"text":"a"}"#);
    })
    .unwrap();
}

#[test]
fn a_refusal_carries_the_code_the_description_and_the_wait() {
    let sink = server(vec![Reply::json(
        429,
        r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":3}}"#,
    )]);
    sb_rt::run(async move {
        let error = api(&sink)
            .call("getMe", object([]), None)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Call to 'getMe' failed! (429: Too Many Requests)"
        );
        let ApiError::Telegram { retry_after, .. } = error else {
            panic!("not a refusal");
        };
        assert_eq!(retry_after.as_deref(), Some(&Value::Number(3.0)));
    })
    .unwrap();
}

#[test]
fn a_dropped_connection_is_a_network_failure() {
    let sink = server(vec![Reply {
        status: 200,
        headers: Vec::new(),
        body: Body::Nothing,
    }]);
    sb_rt::run(async move {
        let error = api(&sink)
            .call("getMe", object([]), None)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Network request for 'getMe' failed!");
    })
    .unwrap();
}

#[test]
fn a_body_that_is_not_json_is_named_with_its_address() {
    let sink = server(vec![answer("<html>")]);
    sb_rt::run(async move {
        let url = format!("{}/bot123:T/getMe", sink.origin());
        let error = api(&sink)
            .call("getMe", object([]), None)
            .await
            .unwrap_err();
        let shown = error.to_string();
        let start = format!("invalid json response body at {url} reason: ");
        assert!(shown.starts_with(&start), "{shown}");
    })
    .unwrap();
}

/// An answer that does not come while the test runs.
fn late() -> Reply {
    Reply {
        status: 200,
        headers: Vec::new(),
        body: Body::Paced(vec![(400, br#"{"ok":true,"result":true}"#.to_vec())]),
    }
}

#[test]
fn an_abort_ends_the_request_as_a_network_failure() {
    let sink = server(vec![late()]);
    sb_rt::run(async move {
        let controller = AbortController::new();
        let signal = controller.signal().clone();
        let _timer = set_timeout(20.0, move || controller.abort(AbortReason::TimedOut));
        let error = api(&sink)
            .call("getUpdates", object([]), Some(signal))
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Network request for 'getUpdates' failed!"
        );
    })
    .unwrap();
}

#[test]
fn a_call_is_given_up_after_500_seconds() {
    let sink = server(vec![late()]);
    sb_rt::run(async move {
        // The clock jumps to the deadline while the server says nothing.
        use_virtual_time();
        let error = api(&sink)
            .call("getMe", object([]), None)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Request to 'getMe' timed out after 500 seconds"
        );
    })
    .unwrap();
}

#[test]
fn a_channel_sends_its_frames_to_the_server() {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::logger::create_logger("info", &dir.join("test.log")).unwrap();
    let ok = r#"{"ok":true,"result":{"message_id":1}}"#;
    let refused = r#"{"ok":false,"error_code":400,"description":"Bad Request: can't parse"}"#;
    let sink = server(vec![answer(ok), answer(refused), answer(ok)]);
    sb_rt::run(async move {
        let mut deps = TelegramDeps::process("123:T").unwrap();
        deps.api = Rc::new(api(&sink));
        let channel = TelegramChannel::new(
            "123:T",
            Rc::new(AuthManager::new(&[123], AuthOptions::default())),
            TelegramRateLimit::default(),
            deps,
        )
        .unwrap();
        channel
            .send_text("123", &JsString::from("plain"))
            .await
            .unwrap();
        channel
            .send_markdown("123", &JsString::from("*open"), None)
            .await
            .unwrap();
        let bodies: Vec<String> = sink.take().iter().map(sent).collect();
        assert_eq!(
            bodies,
            [
                r#"{"chat_id":123,"text":"plain"}"#,
                r#"{"chat_id":123,"text":"*open","parse_mode":"Markdown"}"#,
                r#"{"chat_id":123,"text":"*open"}"#,
            ]
        );
    })
    .unwrap();
}
