//! The numeric `code` of what the pinned transport throws when a request is stopped: the cases of
//! `fixtures/sb-net/F1-DIFF/record-pinned-code.ts`, recorded from the original's transport.

#![allow(clippy::unwrap_used)]

use std::net::TcpListener;

use sb_js::json::{self, Object, Value};
use sb_js::whatwg_url::parse_url;
use sb_net::net::{SocketTransport, Thrown, TlsTrust};
use sb_rt::{AbortController, AbortSignal, set_timeout};
use sb_security::security::browser_security::{
    FetchRequest, PinnedLookup, PinnedTransport, ResolvedAddress, ResolvedTarget,
};

#[test]
fn a_stopped_request_keeps_its_numeric_code() {
    // Connections wait in the backlog: nothing is ever answered.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://pinned.test:{}/",
        listener.local_addr().unwrap().port()
    );
    let cases = json::parse(include_str!(
        "../../../fixtures/sb-net/F1-DIFF/pinned-code.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let text = |key| {
            case.get(key)
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy()
        };
        let (stopped, url) = (text("stopped"), url.clone());
        let error = sb_rt::run(async move {
            let transport = SocketTransport::new(TlsTrust::default());
            let dispatcher = transport.agent(PinnedLookup::new(&ResolvedTarget {
                url: parse_url("http://pinned.test/", None).unwrap(),
                hostname: "pinned.test".to_owned(),
                addresses: vec![ResolvedAddress {
                    address: "127.0.0.1".to_owned(),
                    family: 4,
                }],
            }));
            let controller = AbortController::new();
            let signal = match stopped.as_str() {
                "timeout" => AbortSignal::timeout(20.0).unwrap(),
                "aborted before" => {
                    controller.abort(sb_rt::AbortReason::Aborted);
                    controller.signal().clone()
                }
                _ => {
                    let stop = controller.clone();
                    set_timeout(20.0, move || stop.abort(sb_rt::AbortReason::Aborted));
                    controller.signal().clone()
                }
            };
            let request = FetchRequest {
                signal: Some(signal),
                method: "GET".to_owned(),
                headers: Object::new(),
                body: None,
                redirect: "manual",
                dispatcher: dispatcher.clone(),
            };
            let error = transport.fetch(&url, request).await.err().unwrap();
            dispatcher.destroy().await.unwrap();
            error
        })
        .unwrap();
        assert_eq!(
            (error.name.clone(), error.message.clone()),
            (text("name"), text("message"))
        );
        let Thrown::Error(info) = Thrown::from(error) else {
            panic!("an error")
        };
        assert_eq!(info.code.as_ref(), case.get("code"), "{}", text("stopped"));
    }
}
