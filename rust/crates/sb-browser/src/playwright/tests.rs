//! The client side against a driver that is only messages.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::json::{Value, parse, stringify};
use sb_rt::{Hooks, Task, set_immediate, start};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::connection::Connection;
use super::objects::BrowserHandle;
use super::protocol::{all_headers, parse_value, text_at};
use crate::agents::tools::browser_automation::{
    Browser, BrowserContext, ContextOptions, Fulfillment, JsValue, Page, PolicyRoute, Reply,
};

const CLOSED: &str = "Target page, context or browser has been closed";

struct Driver {
    connection: Rc<Connection>,
    sent: RefCell<UnboundedReceiver<String>>,
}

fn json(text: &str) -> Value {
    parse(text).expect("JSON")
}

impl Driver {
    fn new() -> Self {
        let (outgoing, sent) = unbounded_channel();
        let driver = Self {
            connection: Connection::new(outgoing),
            sent: RefCell::new(sent),
        };
        driver.create("", "Browser", "browser", "{}");
        driver
    }

    fn event(&self, guid: &str, method: &str, params: &str) {
        self.connection.receive(&json(&format!(
            r#"{{"guid":"{guid}","method":"{method}","params":{params}}}"#
        )));
    }

    fn create(&self, parent: &str, kind: &str, guid: &str, initializer: &str) {
        let params = format!(r#"{{"type":"{kind}","guid":"{guid}","initializer":{initializer}}}"#);
        self.event(parent, "__create__", &params);
    }

    /// The next message the client sent, as `<guid>.<method> <params>`, and its id.
    fn next(&self) -> Option<(String, String)> {
        let text = self.sent.borrow_mut().try_recv().ok()?;
        let message = json(&text);
        let at = |name: &str| text_at(&message, name).expect(name);
        let params = stringify(message.get("params").expect("params")).expect("JSON");
        Some((
            format!("{}.{} {params}", at("guid"), at("method")),
            at("id"),
        ))
    }

    /// Checks the next message and answers it.
    async fn answer(&self, call: &str, answer: &str) {
        let (sent, id) = self.next().expect("a call");
        assert_eq!(sent, call);
        self.connection
            .receive(&json(&format!(r#"{{"id":"{id}",{answer}}}"#)));
        set_immediate().await;
    }

    fn browser(&self) -> BrowserHandle {
        BrowserHandle::launched(&self.connection, &json(r#"{"browser":{"guid":"browser"}}"#))
            .expect("the browser")
    }

    async fn context(&self) -> Rc<dyn BrowserContext> {
        self.create("browser", "APIRequestContext", "requests", "{}");
        let initializer = r#"{"requestContext":{"guid":"requests"}}"#;
        self.create("browser", "BrowserContext", "context", initializer);
        let made = self.browser().new_context(ContextOptions {
            viewport: json(r#"{"width":-1.5,"height":[]}"#),
            user_agent: "ua".to_owned(),
            service_workers: "block",
        });
        let call = r#"browser.newContext {"viewport":{"width":-1.5,"height":[]},"userAgent":"ua","serviceWorkers":"block","noDefaultViewport":false,"acceptDownloads":"accept"}"#;
        self.answer(call, r#""result":{"context":{"guid":"context"}}"#)
            .await;
        made.await.expect("the context")
    }

    fn page_objects(&self) {
        let frame = r#"{"url":"about:blank","name":"","loadStates":["load"]}"#;
        self.create("context", "Frame", "frame", frame);
        let page = r#"{"mainFrame":{"guid":"frame"},"isClosed":false}"#;
        self.create("context", "Page", "page", page);
    }

    async fn page(&self, context: &Rc<dyn BrowserContext>) -> Rc<dyn Page> {
        self.page_objects();
        let made = context.new_page();
        let result = r#""result":{"page":{"guid":"page"}}"#;
        self.answer("context.newPage {}", result).await;
        made.await.expect("the page")
    }

    /// A route of a request of the page.
    fn route(&self, name: &str) {
        let request = format!(
            r#"{{"url":"http://a.example/{name}","frame":{{"guid":"frame"}},"isNavigationRequest":true,"resourceType":"document","method":"POST","postData":"Yj0x"}}"#
        );
        self.create("context", "Request", &format!("request-{name}"), &request);
        let route = format!(r#"{{"request":{{"guid":"request-{name}"}}}}"#);
        self.create("context", "Route", &format!("route-{name}"), &route);
        let params = format!(r#"{{"route":{{"guid":"route-{name}"}}}}"#);
        self.event("context", "route", &params);
    }
}

fn run(test: impl AsyncFnOnce(Driver) + 'static) -> Vec<String> {
    let unhandled: Rc<RefCell<Vec<String>>> = Rc::default();
    let held = unhandled.clone();
    let hooks = Hooks {
        rejection: Box::new(move |_, thrown| held.borrow_mut().push(thrown.0.clone())),
        ..Hooks::default()
    };
    sb_rt::run_with(hooks, async move { test(Driver::new()).await }).expect("a runtime");
    unhandled.take()
}

fn message<T: Clone + 'static>(reply: &Reply<T>) -> Option<String> {
    reply.peek()?.err().map(|error| error.message)
}

fn timeout(ms: f64) -> Value {
    Value::Number(ms)
}

type Routes = Rc<RefCell<Vec<Rc<dyn PolicyRoute>>>>;

/// Routes the context to a handler that keeps the routes and never settles.
async fn keep_routes(driver: &Driver, context: &Rc<dyn BrowserContext>) -> Routes {
    let routes = Routes::default();
    let held = routes.clone();
    let routed = context.route(
        "**/*",
        Rc::new(move |route| {
            held.borrow_mut().push(route);
            Task::pending()
        }),
    );
    let call = r#"context.setNetworkInterceptionPatterns {"patterns":[{"glob":"**/*"}]}"#;
    driver.answer(call, r#""result":{}"#).await;
    routed.await.expect("routed");
    routes
}

#[test]
fn a_load_state_is_the_frames_own() {
    run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        let has = page.wait_for_load_state("load", &timeout(0.0));
        let waits = page.wait_for_load_state("networkidle", &timeout(0.0));
        set_immediate().await;
        assert_eq!(has.peek(), Some(Ok(())));
        assert_eq!(waits.peek(), None);
        driver.event("frame", "loadstate", r#"{"add":"domcontentloaded"}"#);
        set_immediate().await;
        assert_eq!(waits.peek(), None);
        driver.event("frame", "loadstate", r#"{"add":"networkidle"}"#);
        set_immediate().await;
        assert_eq!(waits.peek(), Some(Ok(())));
        driver.event("frame", "loadstate", r#"{"remove":"networkidle"}"#);
        let again = page.wait_for_load_state("networkidle", &timeout(0.0));
        set_immediate().await;
        assert_eq!(again.peek(), None);
        assert_eq!(driver.next(), None);
    });
}

#[test]
fn a_wait_for_a_load_state_ends_with_its_time_or_the_page() {
    run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        let late = page.wait_for_load_state("networkidle", &timeout(-5.0));
        driver.event("frame", "loadstate", r#"{"add":"domcontentloaded"}"#);
        let late = late.await.expect_err("too late");
        assert_eq!(late.name, "TimeoutError");
        assert_eq!(
            late.message,
            "page.waitForLoadState: Timeout -5ms exceeded.\n\
             =========================== logs ===========================\n  \
             \"domcontentloaded\" event fired\n\
             ============================================================"
        );
        let crashed = page.wait_for_load_state("networkidle", &Value::Undefined);
        driver.event("page", "crash", "{}");
        assert_eq!(
            crashed.await.expect_err("crashed").message,
            "page.waitForLoadState: Navigation failed because page crashed!"
        );
        let closed = page.wait_for_load_state("networkidle", &Value::Undefined);
        driver.event("page", "close", "{}");
        let expected = format!("page.waitForLoadState: {CLOSED}");
        assert_eq!(closed.await.expect_err("closed").message, expected);
        let after = page.wait_for_load_state("networkidle", &Value::Undefined);
        assert_eq!(after.await.expect_err("closed").message, expected);
    });
}

#[test]
fn a_download_answers_only_who_waits() {
    run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        driver.create("page", "Artifact", "artifact", "{}");
        let event = |name: &str| {
            let params = format!(
                r#"{{"url":"u","suggestedFilename":"{name}","artifact":{{"guid":"artifact"}}}}"#
            );
            driver.event("page", "download", &params);
        };
        event("before");
        let waits = page.wait_for_download();
        set_immediate().await;
        assert!(waits.peek().is_none());
        event("after");
        let download = waits.await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(download.suggested_filename(), "after");

        let opened = download.create_read_stream();
        driver.create("artifact", "Stream", "stream", "{}");
        let result = r#""result":{"stream":{"guid":"stream"}}"#;
        driver.answer("artifact.stream {}", result).await;
        let stream = opened.await.unwrap_or_else(|e| panic!("{e}"));
        let call = r#"stream.read {"size":1048576}"#;
        let first = stream.read();
        driver.answer(call, r#""result":{"binary":"AAEC"}"#).await;
        assert_eq!(first.peek(), Some(Ok(Some(vec![0, 1, 2]))));
        let last = stream.read();
        driver.answer(call, r#""result":{"binary":""}"#).await;
        assert_eq!(last.peek(), Some(Ok(None)));
        driver.answer("stream.close {}", r#""result":{}"#).await;
        drop(stream);
        assert_eq!(driver.next(), None);

        let logs = "\n=========================== logs ===========================\n\
                    waiting for event \"download\"\n\
                    ============================================================";
        let crashed = page.wait_for_download();
        driver.event("page", "crash", "{}");
        set_immediate().await;
        let expected = format!("page.waitForEvent: Page crashed{logs}");
        assert_eq!(message(&crashed), Some(expected));
        let closed = page.wait_for_download();
        driver.event("page", "close", "{}");
        set_immediate().await;
        let expected = format!("page.waitForEvent: {CLOSED}{logs}");
        assert_eq!(message(&closed), Some(expected));
    });
}

#[test]
fn a_stream_that_fails_is_an_unhandled_rejection_and_never_answers() {
    let unhandled = run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        driver.create("page", "Artifact", "artifact", "{}");
        let waits = page.wait_for_download();
        let params = r#"{"url":"u","suggestedFilename":"f","artifact":{"guid":"artifact"}}"#;
        driver.event("page", "download", params);
        let download = waits.await.unwrap_or_else(|e| panic!("{e}"));
        let opened = download.create_read_stream();
        driver.create("artifact", "Stream", "stream", "{}");
        let result = r#""result":{"stream":{"guid":"stream"}}"#;
        driver.answer("artifact.stream {}", result).await;
        let stream = opened.await.unwrap_or_else(|e| panic!("{e}"));
        let read = stream.read();
        let error = r#""error":{"error":{"name":"Error","message":"gone"}}"#;
        driver
            .answer(r#"stream.read {"size":1048576}"#, error)
            .await;
        assert!(read.peek().is_none());
        drop(stream);
        driver.answer("stream.close {}", r#""result":{}"#).await;
    });
    assert_eq!(unhandled, ["stream.read: gone"]);
}

#[test]
fn a_route_is_answered_by_its_handler_alone() {
    let unhandled = run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        let routes = keep_routes(&driver, &context).await;
        driver.route("one");
        let route = routes.borrow()[0].clone();
        let request = route.request();
        assert_eq!(request.url(), "http://a.example/one");
        assert_eq!(request.method(), "POST");
        assert_eq!(request.post_data_buffer().as_deref(), Some(&b"b=1"[..]));
        let fulfilled = route.fulfill(Fulfillment {
            status: 201.0,
            headers: vec![
                ("X-B".to_owned(), "b".to_owned()),
                ("1".to_owned(), "one".to_owned()),
                ("__proto__".to_owned(), "none".to_owned()),
            ],
            body: Some(Rc::from(&b"hi"[..])),
            ..Fulfillment::default()
        });
        let call = r#"route-one.fulfill {"status":201,"headers":[{"name":"1","value":"one"},{"name":"x-b","value":"b"},{"name":"content-length","value":"2"}],"isBase64":true,"body":"aGk="}"#;
        driver.answer(call, r#""result":{}"#).await;
        assert_eq!(fulfilled.peek(), Some(Ok(())));
        let again = route.abort("failed");
        set_immediate().await;
        assert_eq!(
            message(&again).as_deref(),
            Some("Route is already handled!")
        );

        // The page goes before the driver answers: no error.
        driver.route("two");
        let route = routes.borrow()[1].clone();
        let aborted = route.abort("failed");
        set_immediate().await;
        assert_eq!(aborted.peek(), None);
        driver.event("page", "close", "{}");
        set_immediate().await;
        assert_eq!(aborted.peek(), Some(Ok(())));
        let (call, id) = driver.next().expect("the abort");
        assert_eq!(call, r#"route-two.abort {"errorCode":"failed"}"#);
        driver.connection.receive(&json(&format!(
            r#"{{"id":"{id}","error":{{"error":{{"name":"TargetClosedError","message":"{CLOSED}"}}}}}}"#
        )));
        set_immediate().await;

        // Once the page is being closed, no handler is asked.
        drop(page.close());
        driver.route("three");
        assert_eq!(routes.borrow().len(), 2);
        assert_eq!(driver.next().map(|c| c.0).as_deref(), Some("page.close {}"));
        assert_eq!(driver.next(), None);
    });
    assert!(unhandled.is_empty());
}

#[test]
fn a_handler_that_throws_leaves_the_route_unanswered() {
    let unhandled = run(async |driver| {
        let context = driver.context().await;
        driver.page_objects();
        drop(context.route(
            "**/*",
            Rc::new(|route| {
                start(async move {
                    route.request().all_headers().await?;
                    Ok(())
                })
            }),
        ));
        let call = r#"context.setNetworkInterceptionPatterns {"patterns":[{"glob":"**/*"}]}"#;
        driver.answer(call, r#""result":{}"#).await;
        for (name, error, message) in [
            ("one", "TargetClosedError", CLOSED),
            ("two", "Error", "no headers"),
        ] {
            driver.route(name);
            let error =
                format!(r#""error":{{"error":{{"name":"{error}","message":"{message}"}}}}"#);
            driver
                .answer(&format!("request-{name}.rawRequestHeaders {{}}"), &error)
                .await;
            assert_eq!(driver.next(), None);
        }
    });
    assert_eq!(
        unhandled,
        [
            &format!(
                "\"request.allHeaders: {CLOSED}\" while running route callback.\n\
                 Consider awaiting `await page.unrouteAll({{ behavior: 'ignoreErrors' }})`\n\
                 before the end of the test to ignore remaining routes in flight."
            ),
            "request.allHeaders: no headers"
        ]
    );
}

#[test]
fn a_navigation_is_told_of_attached_frames_and_only_when_it_worked() {
    run(async |driver| {
        let context = driver.context().await;
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let held = seen.clone();
        context.on_page(Rc::new(move |page| {
            let held = held.clone();
            page.on_frame_navigated(Rc::new(move |url| held.borrow_mut().push(url)));
        }));
        driver.page_objects();
        // The listener is there before the next message.
        driver.event("context", "page", r#"{"page":{"guid":"page"}}"#);
        driver.event("frame", "navigated", r#"{"url":"http://a/","name":""}"#);
        let failed = r#"{"url":"http://b/","name":"","error":"net::ERR_ABORTED"}"#;
        driver.event("frame", "navigated", failed);
        let child = r#"{"url":"","name":"","parentFrame":{"guid":"frame"},"loadStates":[]}"#;
        driver.create("page", "Frame", "child", child);
        driver.event("page", "frameAttached", r#"{"frame":{"guid":"child"}}"#);
        driver.event("child", "navigated", r#"{"url":"http://c/","name":""}"#);
        assert_eq!(*seen.borrow(), ["http://a/", "http://c/"]);
    });
}

#[test]
fn a_popup_announced_late_is_told_of_its_first_navigations() {
    run(async |driver| {
        let context = driver.context().await;
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let held = seen.clone();
        context.on_page(Rc::new(move |page| {
            let held = held.clone();
            page.on_frame_navigated(Rc::new(move |url| held.borrow_mut().push(url)));
        }));
        let frame = r#"{"url":"","name":"","loadStates":[]}"#;
        driver.create("context", "Frame", "frame", frame);
        let blocked = r#"{"url":"","name":"","error":"net::ERR_BLOCKED_BY_CLIENT"}"#;
        driver.event("frame", "navigated", blocked);
        let shown = r#"{"url":"chrome-error://chromewebdata/","name":""}"#;
        driver.event("frame", "navigated", shown);
        let page = r#"{"mainFrame":{"guid":"frame"},"isClosed":false}"#;
        driver.create("context", "Page", "page", page);
        driver.event("frame", "navigated", r#"{"url":"http://a/","name":""}"#);
        assert!(seen.borrow().is_empty());
        driver.event("context", "page", r#"{"page":{"guid":"page"}}"#);
        assert_eq!(
            *seen.borrow(),
            ["chrome-error://chromewebdata/", "http://a/"]
        );
        driver.event("frame", "navigated", r#"{"url":"http://b/","name":""}"#);
        assert_eq!(seen.borrow().len(), 3);
    });
}

#[test]
fn a_context_closes_once_and_waits_for_its_event() {
    run(async |driver| {
        let context = driver.context().await;
        let routes = keep_routes(&driver, &context).await;
        driver.page_objects();
        let closed = context.close();
        let again = context.close();
        set_immediate().await;
        assert_eq!(again.peek(), Some(Ok(())));
        driver.route("late");
        assert!(routes.borrow().is_empty());
        let error =
            format!(r#""error":{{"error":{{"name":"TargetClosedError","message":"{CLOSED}"}}}}"#);
        driver.answer("requests.dispose {}", &error).await;
        driver.answer("context.close {}", r#""result":{}"#).await;
        assert_eq!(closed.peek(), None);
        driver.event("context", "close", "{}");
        set_immediate().await;
        assert_eq!(closed.peek(), Some(Ok(())));
        assert_eq!(driver.next(), None);
    });
}

#[test]
fn a_browser_that_is_gone_closes_without_an_error() {
    run(async |driver| {
        let error =
            format!(r#""error":{{"error":{{"name":"TargetClosedError","message":"{CLOSED}"}}}}"#);
        let closed = driver.browser().close();
        driver.answer("browser.close {}", &error).await;
        assert_eq!(closed.peek(), Some(Ok(())));
        let closed = driver.browser().close();
        driver.answer("browser.close {}", r#""result":{}"#).await;
        assert_eq!(closed.peek(), None);
        driver.event("browser", "close", "{}");
        set_immediate().await;
        assert_eq!(closed.peek(), Some(Ok(())));
    });
}

#[test]
fn a_driver_that_goes_leaves_nobody_waiting() {
    run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        let title = page.title();
        let loaded = page.wait_for_load_state("networkidle", &timeout(0.0));
        let closing = context.close();
        set_immediate().await;
        driver.connection.close();
        for _ in 0..3 {
            set_immediate().await;
        }
        assert_eq!(message(&title), Some(format!("page.title: {CLOSED}")));
        let expected = format!("page.waitForLoadState: {CLOSED}");
        assert_eq!(message(&loaded), Some(expected));
        assert!(closing.peek().is_some());
        let after = page.content().await.expect_err("closed");
        assert_eq!(after.message, format!("page.content: {CLOSED}"));
        assert_eq!(driver.browser_after_close(), None);
    });
}

impl Driver {
    /// Nothing is held of the browser once the driver has gone.
    fn browser_after_close(&self) -> Option<()> {
        self.connection.node("browser").map(|_| ())
    }
}

#[test]
fn a_socket_is_opened_after_its_handler_and_its_close_never_fails() {
    run(async |driver| {
        let context = driver.context().await;
        let closed = Rc::new(Cell::new(false));
        let held = closed.clone();
        drop(context.route_web_socket(
            "**/*",
            Rc::new(move |socket| {
                let held = held.clone();
                start(async move {
                    assert_eq!(socket.url(), "ws://a.example/");
                    socket.close(1008.0, "blocked").await?;
                    held.set(true);
                    Ok(())
                })
            }),
        ));
        let call = r#"context.setWebSocketInterceptionPatterns {"patterns":[{"glob":"**/*"}]}"#;
        driver.answer(call, r#""result":{}"#).await;
        let initializer = r#"{"url":"ws://a.example/","protocols":[]}"#;
        driver.create("context", "WebSocketRoute", "socket", initializer);
        let params = r#"{"webSocketRoute":{"guid":"socket"}}"#;
        driver.event("context", "webSocketRoute", params);
        let call = r#"socket.closePage {"code":1008,"reason":"blocked","wasClean":true}"#;
        let error = r#""error":{"error":{"name":"Error","message":"no"}}"#;
        driver.answer(call, error).await;
        assert!(closed.get());
        driver
            .answer("socket.ensureOpened {}", r#""result":{}"#)
            .await;
    });
}

#[test]
fn a_collected_object_is_not_called() {
    run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        driver.event("frame", "__dispose__", r#"{"reason":"gc"}"#);
        assert_eq!(
            page.title().await.expect_err("collected").message,
            "page.title: The object has been collected to prevent unbounded heap growth."
        );
        assert_eq!(driver.next(), None);
    });
}

#[test]
fn an_error_keeps_its_message_its_name_and_its_log() {
    run(async |driver| {
        let context = driver.context().await;
        let page = driver.page(&context).await;
        let failed = page.evaluate(
            crate::agents::tools::browser_automation::Script::InnerText,
            Value::Undefined,
        );
        let (_, id) = driver.next().expect("the call");
        driver.connection.receive(&json(&format!(
            r#"{{"id":"{id}","error":{{"error":{{"name":"TimeoutError","message":"a \n b","stack":"s"}}}},"log":["",""]}}"#
        )));
        let error = failed.await.expect_err("thrown");
        assert_eq!(error.message, "page.evaluate: a \n b");
        assert_eq!(error.name, "TimeoutError");
    });
}

#[test]
fn values_the_page_can_return() {
    let text = |wire: &str| {
        let value = parse_value(&json(wire)).expect("a value");
        value.to_json().map(|v| stringify(&v).expect("JSON"))
    };
    let typed =
        |kind: &str, bytes: &str| text(&format!(r#"{{"ta":{{"b":"{bytes}","k":"{kind}"}}}}"#));
    assert_eq!(typed("i8", "/wE=").expect("i8"), r#"{"0":-1,"1":1}"#);
    assert_eq!(typed("ui8c", "/wE=").expect("ui8c"), r#"{"0":255,"1":1}"#);
    assert_eq!(typed("ui16", "/wE=").expect("ui16"), r#"{"0":511}"#);
    assert_eq!(typed("f32", "AADAPw==").expect("f32"), r#"{"0":1.5}"#);
    assert_eq!(typed("bi64", "").expect("empty"), "{}");
    assert_eq!(
        typed("bui64", "AQAAAAAAAAA=")
            .expect_err("BigInt")
            .to_string(),
        "Do not know how to serialize a BigInt"
    );
    let object = r#"{"o":[{"k":"__proto__","v":{"n":1}},{"k":"a","v":{"n":2}}],"id":1}"#;
    assert_eq!(text(object).expect("an object"), r#"{"a":2}"#);
    let lone = parse_value(&json(r#"{"s":"\ud800"}"#)).expect("a value");
    assert_eq!(
        lone,
        JsValue::String(sb_js::JsString::from_units(vec![0xd800]))
    );
}

#[test]
fn headers_of_one_name_are_joined() {
    let wire = json(
        r#"[{"name":"Cookie","value":"a=1"},{"name":"cookie","value":"b=2"},{"name":"Set-Cookie","value":"x"},
            {"name":"set-cookie","value":"y"},{"name":"__proto__","value":"p"},{"name":"7","value":"n"}]"#,
    );
    let headers = all_headers(wire.as_array().expect("a list"));
    let shown: Vec<String> = headers.iter().map(|(n, v)| format!("{n}={v}")).collect();
    assert_eq!(shown, ["7=n", "cookie=a=1, b=2", "set-cookie=x\ny"]);
}
