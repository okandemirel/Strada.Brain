//! Two and three clients over one home's link file, started together, against a token endpoint
//! that refuses a refresh token it has already taken: against the original.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_rt::{Task, sleep, start};
use sb_security::security::browser_security::FetchBody;
use sb_unity::agents::tools::unity::asset_store_cloud::{
    UnityAssetStoreClient, UnityAssetStoreLink,
};
use sb_unity::assets_local::test_hooks::set_env;

struct Chunk(RefCell<Option<Vec<u8>>>);

impl BodyStream for Chunk {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let read = self.0.borrow_mut().take();
        start(async move { Ok(read) })
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        start(async { Ok(()) })
    }
}

struct Endpoint {
    valid: RefCell<String>,
    next: Cell<u32>,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl Fetch for Endpoint {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let reply = |status: u32, body: String| {
            let chunk = Chunk(RefCell::new(Some(body.into_bytes())));
            Response::new(f64::from(status), Headers::default(), Some(Rc::new(chunk)))
        };
        if !url.contains("oauth2/token") {
            let none = reply(200, "[]".to_owned());
            return start(async move { Ok(none) });
        }
        let Some(FetchBody::Text(body)) = init.body else {
            panic!("a token request has a text body");
        };
        let sent = body
            .split('&')
            .find_map(|pair| pair.strip_prefix("refresh_token="))
            .unwrap()
            .to_owned();
        if sent != *self.valid.borrow() {
            self.calls
                .borrow_mut()
                .push(format!("refused {sent}").into());
            let refused = reply(412, String::new());
            return start(async move { Ok(refused) });
        }
        self.calls.borrow_mut().push(format!("took {sent}").into());
        let next = self.next.get() + 1;
        self.next.set(next);
        let rotated = format!("rt-rotated-{next}000");
        let answer = format!(
            r#"{{"access_token":"at-{next}","refresh_token":"{rotated}","expires_in":3600}}"#
        );
        self.valid.replace(rotated);
        let answer = reply(200, answer);
        start(async move {
            // The other client is at the lock while this one waits for its answer.
            sleep(100.0).await;
            Ok(answer)
        })
    }
}

#[test]
fn clients_over_one_link_file_send_each_refresh_token_once() {
    let fixture = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/rotation.json"
    ));
    assert_replay(fixture, |case| {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        std::fs::create_dir(tmp.join(".strada")).unwrap();
        let file = tmp.join(".strada/unity-asset-store.json");
        let link = case.input.get("link").unwrap();
        std::fs::write(&file, json::stringify(link).unwrap()).unwrap();
        set_env(Some(vec![("HOME".to_owned(), home)]));
        let count = case
            .input
            .get("clients")
            .and_then(Value::as_number)
            .unwrap() as usize;
        let calls = Rc::new(RefCell::new(Vec::new()));
        let endpoint = Rc::new(Endpoint {
            valid: RefCell::new("rt-first-1234567".to_owned()),
            next: Cell::new(0),
            calls: Rc::clone(&calls),
        });
        let object_of_link = link.as_object().unwrap().clone();
        let outcomes = sb_rt::run(async move {
            let running: Vec<_> = (0..count)
                .map(|_| {
                    let client = UnityAssetStoreClient::with_sync(
                        UnityAssetStoreLink::from_object(object_of_link.clone()),
                        Rc::clone(&endpoint) as Rc<dyn Fetch>,
                        true,
                    );
                    start(async move {
                        let listed = client.list_purchases(50.0, 0.0).await;
                        if listed.is_ok() {
                            "fulfilled"
                        } else {
                            "rejected"
                        }
                    })
                })
                .collect();
            let mut outcomes = Vec::new();
            for one in running {
                outcomes.push(Value::from(one.await));
            }
            outcomes
        })
        .unwrap();
        set_env(None);
        let calls = calls.borrow().clone();
        Outcome::ok(object([
            ("outcomes", Value::Array(outcomes)),
            ("calls", Value::Array(calls)),
            ("file", std::fs::read_to_string(&file).unwrap().into()),
        ]))
    });
}
