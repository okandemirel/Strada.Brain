//! What the recorded cases of `w3_prv2_wire.rs` cannot show: the spelling of a header's name
//! (the server of the recorder reads names in lower case), and a count of the wrong type, which
//! is a number in the port's contract.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::wire::*;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, IStreamingProvider};
use sb_js::JsString;
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::kimi;
use sb_rt::{Task, start};

fn hi() -> Vec<ConversationMessage> {
    vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text("Hi".into()),
    })]
}

/// Keeps the header names of each request, and answers none.
struct Names(Rc<RefCell<Vec<Vec<String>>>>);

impl Fetch for Names {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let names = init.headers.into_iter().map(|(name, _)| name).collect();
        self.0.borrow_mut().push(names);
        start(async { Err(Thrown::type_error("fetch failed")) })
    }
}

fn names_of(auth: ClaudeAuth) -> Vec<String> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let http = Rc::new(Names(seen.clone()));
    let provider = ClaudeProvider::new(auth, None, http, &Env::default());
    // The first request leaves before the call has to wait.
    let started = start(async move {
        let on_chunk: StreamCallback = Rc::new(|_| {});
        let system = JsString::from("");
        let sent = provider.chat_stream(&system, hi(), Vec::new(), on_chunk, None);
        sent.await.is_ok()
    });
    drop(started);
    let names = seen.borrow().first().cloned();
    names.unwrap()
}

/// As the original sends them: what its SDK passes through a `Headers` first is in lower case.
#[test]
fn claude_header_names_are_spelled_as_the_sdk_spells_them() {
    run(|| async {
        let head = "Accept,User-Agent,X-Stainless-Retry-Count,X-Stainless-Timeout,\
                    X-Stainless-Lang,X-Stainless-Package-Version,X-Stainless-OS,X-Stainless-Arch,\
                    X-Stainless-Runtime,X-Stainless-Runtime-Version,anthropic-version";
        let tail = "content-type,x-stainless-helper-method";
        assert_eq!(
            names_of(ClaudeAuth::ApiKey("key-1".to_owned())).join(","),
            format!("{head},x-api-key,{tail}")
        );
        assert_eq!(
            names_of(ClaudeAuth::Subscription("tok".to_owned())).join(","),
            format!("{head},authorization,anthropic-beta,{tail}")
        );
    });
}

#[test]
fn a_total_of_the_wrong_type_is_no_number() {
    run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"choices":[{"message":{"content":"a"}}],
                "usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":"9"}}"#,
        )]);
        let provider = kimi::new("k", "m-1", &server.origin(), server.deps()).unwrap();
        let reply = provider
            .chat(&"".into(), hi(), Vec::new(), None)
            .await
            .unwrap();
        assert!(reply.usage.unwrap().total_tokens.is_nan());
    });
}
