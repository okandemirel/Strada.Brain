//! `dashboard/canvas-routes.test.ts` ([`dashboard`]), `tests/unit/canvas-routes.test.ts`
//! ([`unit`]) and `dashboard/canvas-routes.ownership.test.ts` ([`ownership`]). The requests are
//! real ones on a loopback socket, and the store is a real one: where the original mocks it,
//! the database is put into the state that gives the mocked outcome.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;
mod w10_webt2_support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::canvas_routes::handle_canvas_route;
use sb_web::dashboard::server_types::RouteContext;
use serde_json::{Value, json};
use w10_web3_routes_support::*;
use w10_webt2_support::*;

fn canvas(
    url: &str,
    method: &str,
    exchange: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    Ok(handle_canvas_route(
        url,
        method,
        exchange,
        ctx.canvas_storage.as_ref(),
    ))
}

/// The canvas routes over a fresh in-memory store, on an instance nobody has an identity on.
fn served() -> (Routes, Store) {
    let store = Store::memory();
    let mut ctx = context();
    ctx.canvas_storage = Some(store.storage.clone());
    (Routes::new(canvas, ctx), store)
}

fn without_storage() -> Routes {
    Routes::new(canvas, context())
}

/// The status and body of a request.
async fn call(routes: &Routes, method: &str, url: &str) -> (u16, Value) {
    let answer = routes.send(method, url, &[], "").await;
    (answer.status, answer.json())
}

async fn put(routes: &Routes, url: &str, body: &str) -> (u16, Value) {
    let answer = routes.send("PUT", url, &[], body).await;
    (answer.status, answer.json())
}

fn error(text: &str) -> Value {
    json!({ "error": text })
}

fn saved(session: &str, version: u32) -> Value {
    json!({ "status": "saved", "sessionId": session, "version": version })
}

/// A row for `session`, so that a lookup under exactly that id finds it.
fn seed(store: &Store, session: &str, fingerprint: &str) {
    let mut s = state(session, session);
    s.project_fingerprint = Some(fingerprint.into());
    store.save(s);
}

mod dashboard {
    use std::cell::RefCell;

    use sb_rt::{sleep, start};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    const URL: &str = "/api/canvas/session-abc";
    const EXPORT: &str = "/api/canvas/session-abc/export";
    const SHAPES: &str = r#"[{"id":"shape-1","type":"rect","x":0,"y":0,"w":100,"h":100}]"#;
    const VIEWPORT: &str = r#"{"x":0,"y":0,"zoom":1}"#;

    fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
        run(body);
    }

    /// `sampleCanvas`, stored.
    fn sample(store: &Store, shapes: &str, viewport: Option<&str>) {
        let mut s = state("canvas-1", "session-abc");
        s.user_id = Some("user-1".to_owned());
        s.project_fingerprint = Some("proj-xyz".into());
        s.shapes = shapes.to_owned();
        s.viewport = viewport.map(Into::into);
        s.created_at = sb_js::json::Value::Number(1000.0);
        s.updated_at = 2000.0;
        store.save(s);
    }

    /// `sampleCanvas` as it is read back: a stored row always holds `connections`.
    fn sample_read() -> Value {
        json!({
            "id": "canvas-1", "sessionId": "session-abc", "userId": "user-1",
            "projectFingerprint": "proj-xyz", "shapes": SHAPES, "connections": "[]",
            "viewport": VIEWPORT, "version": 1, "createdAt": 1000, "updatedAt": 2000,
        })
    }

    /// The logger the original mocks: `getLogger()` must not throw.
    fn logger() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let file = std::env::temp_dir().join(format!("w10-webt2-{}.log", std::process::id()));
            sb_log::create_logger("error", &file.to_string_lossy()).unwrap();
        });
    }

    /// A PUT sent in the pieces given, a pause after each; all that came back.
    async fn upload(port: u16, path: &str, pieces: Vec<Vec<u8>>) -> String {
        let length: usize = pieces.iter().map(Vec::len).sum();
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let head = format!(
            "PUT {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n"
        );
        let reply: Rc<RefCell<Vec<u8>>> = Rc::default();
        let sink = reply.clone();
        let reading = start(async move {
            let mut chunk = [0_u8; 1024];
            loop {
                match read.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.borrow_mut().extend_from_slice(&chunk[..n]),
                }
            }
        });
        let _ = write.write_all(head.as_bytes()).await;
        for piece in pieces {
            sleep(20.0).await;
            // The server may have closed already.
            let _ = write.write_all(&piece).await;
            let _ = write.flush().await;
        }
        reading.await;
        drop(write);
        String::from_utf8_lossy(&reply.borrow()).into_owned()
    }

    // ─── route matching ──────────────────────────────────────────────────────

    #[test]
    fn returns_false_for_other_urls() {
        case(async {
            let (routes, _store) = served();
            assert!(!routes.send("GET", "/api/metrics", &[], "").await.handled);
        });
    }

    #[test]
    fn returns_true_for_any_canvas_url() {
        case(async {
            let (routes, _store) = served();
            assert!(routes.send("GET", "/api/canvas", &[], "").await.handled);
        });
    }

    #[test]
    fn answers_503_without_a_storage() {
        case(async {
            let routes = without_storage();
            let answer = routes.send("GET", "/api/canvas/session-1", &[], "").await;
            assert!(answer.handled);
            assert_eq!(answer.status, 503);
            assert_eq!(answer.json(), error("Canvas storage not available"));
        });
    }

    #[test]
    fn answers_404_for_an_unmatched_sub_path() {
        case(async {
            let (routes, _store) = served();
            let got = call(&routes, "GET", "/api/canvas/a/b/c/d").await;
            assert_eq!(got, (404, error("Canvas endpoint not found")));
        });
    }

    // ─── GET ─────────────────────────────────────────────────────────────────

    #[test]
    fn get_returns_the_canvas_of_a_session() {
        case(async {
            let (routes, store) = served();
            sample(&store, SHAPES, Some(VIEWPORT));
            let got = call(&routes, "GET", URL).await;
            assert_eq!(got, (200, json!({ "canvas": sample_read() })));
        });
    }

    #[test]
    fn get_returns_a_null_canvas_for_an_unknown_session() {
        case(async {
            let (routes, _store) = served();
            let got = call(&routes, "GET", "/api/canvas/nonexistent").await;
            assert_eq!(got, (200, json!({ "canvas": null })));
        });
    }

    #[test]
    fn get_answers_500_when_the_storage_fails() {
        case(async {
            let (routes, store) = served();
            store.exec("DROP TABLE canvas_states");
            let got = call(&routes, "GET", URL).await;
            assert_eq!(got, (500, error("Failed to retrieve canvas")));
        });
    }

    #[test]
    fn get_decodes_an_url_encoded_session_id() {
        case(async {
            let (routes, store) = served();
            seed(&store, "session abc", "fp");
            let (_, body) = call(&routes, "GET", "/api/canvas/session%20abc").await;
            assert_eq!(body["canvas"]["sessionId"], "session abc");
        });
    }

    #[test]
    fn get_handles_query_parameters() {
        case(async {
            let (routes, store) = served();
            seed(&store, "session-abc", "fp");
            let (status, body) = call(&routes, "GET", "/api/canvas/session-abc?foo=bar").await;
            assert_eq!(status, 200);
            assert_eq!(body["canvas"]["sessionId"], "session-abc");
        });
    }

    // ─── PUT ─────────────────────────────────────────────────────────────────

    #[test]
    fn put_saves_the_canvas() {
        case(async {
            let (routes, store) = served();
            let body = json!({
                "shapes": [{ "id": "s1", "type": "circle", "cx": 50, "cy": 50, "r": 25 }],
                "viewport": { "x": 10, "y": 20, "zoom": 1.5 },
                "userId": "user-1",
                "projectFingerprint": "proj-xyz",
            });
            let answer = routes.send("PUT", URL, &[], &body.to_string()).await;
            assert!(answer.handled);
            assert_eq!(
                (answer.status, answer.json()),
                (200, saved("session-abc", 1))
            );

            let row = store.row("session-abc").unwrap();
            // The owner is the identity the request proves, never the body's claim.
            assert_eq!(row.user_id, None);
            assert_eq!(text(row.project_fingerprint.as_ref().unwrap()), "proj-xyz");
            assert_eq!(parsed(&row.shapes), body["shapes"]);
        });
    }

    #[test]
    fn put_takes_shapes_that_are_a_string() {
        case(async {
            let (routes, store) = served();
            let shapes = json!([{ "id": "r1", "type": "rect" }]);
            let body = json!({ "shapes": shapes.to_string() });
            assert_eq!(put(&routes, URL, &body.to_string()).await.0, 200);
            assert_eq!(parsed(&store.row("session-abc").unwrap().shapes), shapes);
        });
    }

    #[test]
    fn put_takes_a_viewport_that_is_a_string() {
        case(async {
            let (routes, store) = served();
            let body = json!({ "shapes": [], "viewport": VIEWPORT });
            put(&routes, URL, &body.to_string()).await;
            let row = store.row("session-abc").unwrap();
            assert_eq!(text(row.viewport.as_ref().unwrap()), VIEWPORT);
        });
    }

    #[test]
    fn put_defaults_the_shapes_to_an_empty_array() {
        case(async {
            let (routes, store) = served();
            put(&routes, URL, r#"{"userId":"user-1"}"#).await;
            let row = store.row("session-abc").unwrap();
            assert_eq!(parsed(&row.shapes), json!([]));
        });
    }

    #[test]
    fn put_sets_updated_at_to_now() {
        case(async {
            let (routes, store) = served();
            let before = sb_rt::date_now();
            put(&routes, URL, r#"{"shapes":[]}"#).await;
            let updated = number(&store.row("session-abc").unwrap().updated_at);
            assert!(updated >= before && updated <= sb_rt::date_now());
        });
    }

    #[test]
    fn put_ignores_a_body_id_and_keys_the_row_by_the_session() {
        case(async {
            let (routes, store) = served();
            put(&routes, URL, r#"{"id":"custom-id","shapes":[]}"#).await;
            assert_eq!(text(&store.row("session-abc").unwrap().id), "session-abc");

            put(&routes, URL, r#"{"shapes":[]}"#).await;
            assert_eq!(text(&store.row("session-abc").unwrap().id), "session-abc");
            assert_eq!(store.row_count(), 1.0);
        });
    }

    #[test]
    fn put_keeps_a_character_the_socket_cut_in_two() {
        case(async {
            let (routes, store) = served();
            let shapes = json!([
                { "id": "n1", "type": "note", "text": "Başlangıç sahnesi → oyuncu girişi; 日本語のメモ" }
            ]);
            let body = json!({ "shapes": shapes }).to_string().into_bytes();
            let mut pieces = Vec::new();
            let mut from = 0;
            for character in ["ş", "→", "日"] {
                let at = body
                    .windows(character.len())
                    .position(|w| w == character.as_bytes())
                    .unwrap();
                pieces.push(body[from..=at].to_vec());
                from = at + 1;
            }
            pieces.push(body[from..].to_vec());

            let reply = upload(routes.port, URL, pieces).await;
            assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
            let row = store.row("session-abc").unwrap();
            assert!(!text(&row.shapes).contains('\u{fffd}'));
            assert_eq!(parsed(&row.shapes), shapes);
        });
    }

    #[test]
    fn put_answers_400_for_a_body_that_is_not_json() {
        case(async {
            let (routes, store) = served();
            let got = put(&routes, URL, "not-valid-json{{{").await;
            assert_eq!(got, (400, error("Invalid JSON body")));
            assert_eq!(store.row_count(), 0.0);
        });
    }

    /// The reader destroys the request with its socket, so on a real socket the 413 reaches
    /// nobody (the original reads it off a response whose `destroy` does nothing).
    #[test]
    fn put_refuses_an_oversized_body() {
        case(async {
            let (routes, store) = served();
            let reply = upload(routes.port, URL, vec![vec![b'x'; 1_048_577 + 100]]).await;
            assert_eq!(reply, "");
            assert_eq!(store.row_count(), 0.0);
        });
    }

    #[test]
    fn put_reads_an_empty_body_as_an_empty_object() {
        case(async {
            let (routes, store) = served();
            assert_eq!(put(&routes, URL, "").await.0, 200);
            let row = store.row("session-abc").unwrap();
            assert_eq!(parsed(&row.shapes), json!([]));
        });
    }

    #[test]
    fn put_answers_500_when_the_save_fails() {
        case(async {
            let (routes, store) = served();
            store.exec(
                "CREATE TRIGGER no_insert BEFORE INSERT ON canvas_states
                 BEGIN SELECT RAISE(ABORT, 'DB write failure'); END",
            );
            let got = put(&routes, URL, r#"{"shapes":[]}"#).await;
            assert_eq!(got, (500, error("Failed to save canvas")));
        });
    }

    // ─── DELETE ──────────────────────────────────────────────────────────────

    #[test]
    fn delete_answers_deleted() {
        case(async {
            let (routes, store) = served();
            seed(&store, "session-abc", "fp");
            let got = call(&routes, "DELETE", URL).await;
            let want = json!({ "status": "deleted", "sessionId": "session-abc" });
            assert_eq!(got, (200, want));
            assert_eq!(store.row("session-abc"), None);
        });
    }

    #[test]
    fn delete_answers_not_found() {
        case(async {
            let (routes, _store) = served();
            let got = call(&routes, "DELETE", URL).await;
            let want = json!({ "status": "not_found", "sessionId": "session-abc" });
            assert_eq!(got, (200, want));
        });
    }

    #[test]
    fn delete_answers_500_when_the_storage_fails() {
        case(async {
            let (routes, store) = served();
            seed(&store, "session-abc", "fp");
            store.exec(
                "CREATE TRIGGER no_delete BEFORE DELETE ON canvas_states
                 BEGIN SELECT RAISE(ABORT, 'DB failure'); END",
            );
            let got = call(&routes, "DELETE", URL).await;
            assert_eq!(got, (500, error("Failed to delete canvas")));
        });
    }

    // ─── project listing ─────────────────────────────────────────────────────

    #[test]
    fn lists_the_canvases_of_a_project() {
        case(async {
            let (routes, store) = served();
            sample(&store, SHAPES, Some(VIEWPORT));
            let got = call(&routes, "GET", "/api/canvas/project/proj-xyz").await;
            assert_eq!(got, (200, json!({ "canvases": [sample_read()] })));
        });
    }

    #[test]
    fn lists_nothing_for_a_project_without_canvases() {
        case(async {
            let (routes, _store) = served();
            let got = call(&routes, "GET", "/api/canvas/project/proj-xyz").await;
            assert_eq!(got, (200, json!({ "canvases": [] })));
        });
    }

    #[test]
    fn listing_decodes_an_url_encoded_fingerprint() {
        case(async {
            let (routes, store) = served();
            seed(&store, "s1", "proj xyz");
            let (_, body) = call(&routes, "GET", "/api/canvas/project/proj%20xyz").await;
            assert_eq!(body["canvases"][0]["projectFingerprint"], "proj xyz");
        });
    }

    #[test]
    fn listing_handles_query_parameters() {
        case(async {
            let (routes, store) = served();
            seed(&store, "s1", "proj-xyz");
            let (status, body) =
                call(&routes, "GET", "/api/canvas/project/proj-xyz?limit=10").await;
            assert_eq!(status, 200);
            assert_eq!(body["canvases"][0]["sessionId"], "s1");
        });
    }

    #[test]
    fn listing_answers_500_when_the_storage_fails() {
        case(async {
            let (routes, store) = served();
            store.exec("DROP TABLE canvas_states");
            let got = call(&routes, "GET", "/api/canvas/project/proj-xyz").await;
            assert_eq!(got, (500, error("Failed to list canvases")));
        });
    }

    // ─── export ──────────────────────────────────────────────────────────────

    #[test]
    fn exports_the_shapes_as_json() {
        case(async {
            let (routes, store) = served();
            sample(&store, SHAPES, Some(VIEWPORT));
            let (status, body) = call(&routes, "POST", EXPORT).await;
            assert_eq!(status, 200);
            assert_eq!(body["sessionId"], "session-abc");
            assert_eq!(
                body["shapes"],
                serde_json::from_str::<Value>(SHAPES).unwrap()
            );
            assert_eq!(body["viewport"], json!({ "x": 0, "y": 0, "zoom": 1 }));
            assert!(body["exportedAt"].is_number());
        });
    }

    #[test]
    fn export_answers_404_without_a_canvas() {
        case(async {
            let (routes, _store) = served();
            let got = call(&routes, "POST", EXPORT).await;
            assert_eq!(got, (404, error("Canvas not found")));
        });
    }

    #[test]
    fn export_answers_500_for_corrupted_shapes() {
        logger();
        case(async {
            let (routes, store) = served();
            sample(&store, "not-valid-json{{{", Some(VIEWPORT));
            let got = call(&routes, "POST", EXPORT).await;
            let want = json!({ "error": "Corrupted canvas state", "sessionId": "session-abc" });
            assert_eq!(got, (500, want));
        });
    }

    #[test]
    fn export_gives_a_null_viewport_when_there_is_none() {
        case(async {
            let (routes, store) = served();
            sample(&store, SHAPES, None);
            let (status, body) = call(&routes, "POST", EXPORT).await;
            assert_eq!(status, 200);
            assert_eq!(body["viewport"], Value::Null);
        });
    }

    #[test]
    fn export_answers_500_when_the_storage_fails() {
        case(async {
            let (routes, store) = served();
            store.exec("DROP TABLE canvas_states");
            let got = call(&routes, "POST", EXPORT).await;
            assert_eq!(got, (500, error("Failed to export canvas")));
        });
    }

    // ─── session id validation ───────────────────────────────────────────────

    /// `url` is answered 400 with `refusal`, and the row under `id` is neither given nor
    /// touched.
    fn refuses(method: &'static str, url: &'static str, id: &'static str, refusal: &'static str) {
        case(async move {
            let (routes, store) = served();
            seed(&store, id, id);
            let before = store.row(id);
            let body = if method == "PUT" {
                r#"{"shapes":[{"id":"x","type":"y"}]}"#
            } else {
                ""
            };
            let answer = routes.send(method, url, &[], body).await;
            assert_eq!((answer.status, answer.json()), (400, error(refusal)));
            assert_eq!(store.row(id), before);
            assert_eq!(store.row_count(), 1.0);
        });
    }

    #[test]
    fn a_path_traversal_in_the_url_is_not_a_canvas_endpoint() {
        case(async {
            let (routes, _store) = served();
            assert_eq!(
                call(&routes, "GET", "/api/canvas/../etc/passwd").await.0,
                404
            );
        });
    }

    #[test]
    fn rejects_an_encoded_forward_slash() {
        refuses("GET", "/api/canvas/a%2Fb", "a/b", "Invalid session id");
    }

    #[test]
    fn rejects_an_encoded_backslash() {
        refuses("GET", "/api/canvas/a%5Cb", "a\\b", "Invalid session id");
    }

    #[test]
    fn rejects_a_null_byte() {
        refuses(
            "GET",
            "/api/canvas/session%00abc",
            "session\0abc",
            "Invalid session id",
        );
    }

    #[test]
    fn rejects_two_dots() {
        refuses(
            "GET",
            "/api/canvas/foo..bar",
            "foo..bar",
            "Invalid session id",
        );
    }

    #[test]
    fn rejects_more_than_128_characters() {
        case(async {
            let (routes, _store) = served();
            let url = format!("/api/canvas/{}", "a".repeat(129));
            let got = call(&routes, "GET", &url).await;
            assert_eq!(got, (400, error("Invalid session id")));
        });
    }

    #[test]
    fn accepts_128_characters() {
        case(async {
            let (routes, store) = served();
            let id = "a".repeat(128);
            seed(&store, &id, "fp");
            let (status, body) = call(&routes, "GET", &format!("/api/canvas/{id}")).await;
            assert_eq!(status, 200);
            assert_eq!(body["canvas"]["sessionId"], id.as_str());
        });
    }

    #[test]
    fn put_rejects_an_invalid_session_id() {
        refuses(
            "PUT",
            "/api/canvas/foo..bar",
            "foo..bar",
            "Invalid session id",
        );
    }

    #[test]
    fn delete_rejects_an_invalid_session_id() {
        refuses(
            "DELETE",
            "/api/canvas/foo%5Cbar",
            "foo\\bar",
            "Invalid session id",
        );
    }

    #[test]
    fn listing_rejects_an_invalid_fingerprint() {
        refuses(
            "GET",
            "/api/canvas/project/foo..bar",
            "foo..bar",
            "Invalid project fingerprint",
        );
    }

    #[test]
    fn export_rejects_an_invalid_session_id() {
        refuses(
            "POST",
            "/api/canvas/foo%00bar/export",
            "foo\0bar",
            "Invalid session id",
        );
    }

    // ─── security ────────────────────────────────────────────────────────────

    fn content_type(answer: &Answer) -> &str {
        answer
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, value)| value)
    }

    #[test]
    fn answers_with_a_json_content_type() {
        case(async {
            let (routes, _store) = served();
            let answer = routes.send("GET", URL, &[], "").await;
            assert_eq!(answer.status, 200);
            assert_eq!(content_type(&answer), "application/json");
        });
    }

    #[test]
    fn does_not_reflect_a_script_tag() {
        case(async {
            let (routes, _store) = served();
            let url = "/api/canvas/%3Cscript%3Ealert(1)%3C%2Fscript%3E";
            let answer = routes.send("GET", url, &[], "").await;
            assert!(!answer.text.contains("<script>"), "{}", answer.text);
        });
    }

    #[test]
    fn exports_stored_markup_as_json() {
        case(async {
            let (routes, store) = served();
            let shapes =
                r#"[{"id":"xss-1","type":"text","label":"<script>alert('xss')</script>"}]"#;
            sample(&store, shapes, Some(VIEWPORT));
            let answer = routes.send("POST", EXPORT, &[], "").await;
            assert_eq!(answer.status, 200);
            assert_eq!(content_type(&answer), "application/json");
        });
    }

    #[test]
    fn accepts_hyphens_underscores_and_single_dots() {
        case(async {
            let (routes, store) = served();
            seed(&store, "session-abc_def.123", "fp");
            let (status, body) = call(&routes, "GET", "/api/canvas/session-abc_def.123").await;
            assert_eq!(status, 200);
            assert_eq!(body["canvas"]["sessionId"], "session-abc_def.123");
        });
    }

    // ─── method routing ──────────────────────────────────────────────────────

    fn no_endpoint(method: &'static str, url: &'static str) {
        case(async move {
            let (routes, _store) = served();
            let got = call(&routes, method, url).await;
            assert_eq!(got, (404, error("Canvas endpoint not found")));
        });
    }

    #[test]
    fn post_on_a_session_is_no_endpoint() {
        no_endpoint("POST", URL);
    }

    #[test]
    fn delete_on_the_project_listing_is_no_endpoint() {
        no_endpoint("DELETE", "/api/canvas/project/proj-xyz");
    }

    #[test]
    fn get_on_the_export_is_no_endpoint() {
        no_endpoint("GET", EXPORT);
    }

    #[test]
    fn patch_is_no_endpoint() {
        no_endpoint("PATCH", URL);
    }

    // ─── response format ─────────────────────────────────────────────────────

    #[test]
    fn a_successful_answer_is_json() {
        case(async {
            let (routes, store) = served();
            sample(&store, SHAPES, Some(VIEWPORT));
            let answer = routes.send("GET", URL, &[], "").await;
            answer.json();
            assert_eq!(content_type(&answer), "application/json");
        });
    }

    #[test]
    fn an_error_answer_is_json() {
        case(async {
            let routes = without_storage();
            let answer = routes.send("GET", URL, &[], "").await;
            answer.json();
            assert_eq!(content_type(&answer), "application/json");
        });
    }

    // ─── preconditions and acks ──────────────────────────────────────────────

    /// A row for the session at `version`.
    fn at_version(store: &Store, version: u32) {
        for _ in 0..version {
            seed(store, "session-abc", "fp");
        }
    }

    #[test]
    fn acks_the_version_of_its_own_write() {
        case(async {
            let (routes, store) = served();
            at_version(&store, 2);
            // Another writer moves the row on right after this write. `RETURNING` does not
            // see what a trigger does, so the ack must still be this write's.
            store.exec(
                "CREATE TRIGGER other_writer AFTER UPDATE ON canvas_states
                 BEGIN UPDATE canvas_states SET version = 4 WHERE id = NEW.id; END",
            );
            let got = put(&routes, URL, r#"{"shapes":[],"version":2}"#).await;
            assert_eq!(got, (200, saved("session-abc", 3)));
            assert_eq!(number(&store.row("session-abc").unwrap().version), 4.0);
        });
    }

    #[test]
    fn answers_409_when_the_store_refuses_the_write() {
        case(async {
            let (routes, store) = served();
            at_version(&store, 1);
            let got = put(&routes, URL, r#"{"shapes":[],"version":2}"#).await;
            let want = json!({ "error": "Version conflict", "sessionId": "session-abc" });
            assert_eq!(got, (409, want));
        });
    }

    #[test]
    fn answers_409_when_a_canvas_thought_absent_exists() {
        case(async {
            let (routes, store) = served();
            at_version(&store, 1);
            let got = put(&routes, URL, r#"{"shapes":[],"version":0}"#).await;
            let want = json!({ "error": "Canvas already exists", "sessionId": "session-abc" });
            assert_eq!(got, (409, want));
        });
    }

    #[test]
    fn two_first_saves_are_one_success_and_one_conflict() {
        case(async {
            let (routes, store) = served();
            let body = |id: &str| {
                json!({ "shapes": [{ "id": id, "type": "note-block" }], "version": 0 }).to_string()
            };
            let first = put(&routes, URL, &body("w1")).await;
            assert_eq!(first, (200, saved("session-abc", 1)));
            assert_eq!(put(&routes, URL, &body("w2")).await.0, 409);
            assert_eq!(
                parsed(&store.row("session-abc").unwrap().shapes),
                json!([{ "id": "w1", "type": "note-block" }])
            );
        });
    }

    #[test]
    fn rejects_a_version_that_is_not_a_whole_count() {
        case(async {
            let (routes, store) = served();
            // `JSON.stringify` writes NaN as null.
            for version in [r#""2""#, "-1", "1.5", "null", "null"] {
                let got = put(
                    &routes,
                    URL,
                    &format!(r#"{{"shapes":[],"version":{version}}}"#),
                )
                .await;
                let want = json!({ "error": "Invalid version", "sessionId": "session-abc" });
                assert_eq!(got, (400, want), "version {version}");
            }
            assert_eq!(store.row_count(), 0.0);
        });
    }

    #[test]
    fn saves_a_versioned_revision_and_acks_the_new_version() {
        case(async {
            let (routes, store) = served();
            let first = json!({ "shapes": [{ "id": "s1", "type": "note-block" }], "version": 0 });
            put(&routes, URL, &first.to_string()).await;
            let second = json!({
                "shapes": [{ "id": "s1", "type": "note-block" }, { "id": "s2", "type": "note-block" }],
                "connections": [{ "id": "c1", "from": "s1", "to": "s2" }],
                "version": 1,
            });
            let got = put(&routes, URL, &second.to_string()).await;
            assert_eq!(got, (200, saved("session-abc", 2)));
            let row = store.row("session-abc").unwrap();
            assert_eq!(parsed(&row.connections), second["connections"]);
            assert_eq!(number(&row.version), 2.0);
        });
    }

    #[test]
    fn still_upserts_a_body_without_a_version() {
        case(async {
            let (routes, store) = served();
            at_version(&store, 3);
            let body = r#"{"shapes":[{"id":"s1","type":"note-block"}]}"#;
            assert_eq!(
                put(&routes, URL, body).await,
                (200, saved("session-abc", 4))
            );
        });
    }
}

mod unit {
    use super::*;

    #[test]
    fn returns_false_for_non_canvas_routes() {
        run(async {
            let (routes, _store) = served();
            assert!(!routes.send("GET", "/api/config", &[], "").await.handled);
        });
    }

    #[test]
    fn answers_503_without_a_storage() {
        run(async {
            let routes = without_storage();
            let answer = routes.send("GET", "/api/canvas/sess-1", &[], "").await;
            assert!(answer.handled);
            assert_eq!(answer.status, 503);
            assert!(
                answer.json()["error"]
                    .as_str()
                    .unwrap()
                    .contains("not available")
            );
        });
    }

    #[test]
    fn get_returns_a_null_canvas_for_a_missing_session() {
        run(async {
            let (routes, _store) = served();
            let got = call(&routes, "GET", "/api/canvas/sess-1").await;
            assert_eq!(got, (200, json!({ "canvas": null })));
        });
    }

    #[test]
    fn get_returns_the_canvas_when_present() {
        run(async {
            let (routes, store) = served();
            let mut s = state("c1", "sess-1");
            s.shapes = r#"[{"type":"rect"}]"#.to_owned();
            s.viewport = Some(r#"{"x":0}"#.into());
            store.save(s);
            let (status, body) = call(&routes, "GET", "/api/canvas/sess-1").await;
            assert_eq!(status, 200);
            assert_eq!(body["canvas"]["sessionId"], "sess-1");
            assert_eq!(body["canvas"]["shapes"], r#"[{"type":"rect"}]"#);
        });
    }

    #[test]
    fn get_rejects_a_session_id_that_is_too_long() {
        run(async {
            let (routes, _store) = served();
            let url = format!("/api/canvas/{}", "a".repeat(200));
            let got = call(&routes, "GET", &url).await;
            assert_eq!(got, (400, error("Invalid session id")));
        });
    }

    #[test]
    fn get_rejects_a_path_traversal() {
        run(async {
            let (routes, _store) = served();
            assert_eq!(
                call(&routes, "GET", "/api/canvas/..%2F..%2Fetc").await.0,
                400
            );
        });
    }

    #[test]
    fn put_saves_a_new_canvas() {
        run(async {
            let (routes, store) = served();
            let shapes = r#"[{"id":"s1","type":"circle"}]"#;
            let body = json!({ "shapes": shapes, "viewport": "{}" });
            let (status, answer) = put(&routes, "/api/canvas/sess-put", &body.to_string()).await;
            assert_eq!((status, &answer["status"]), (200, &json!("saved")));
            assert_eq!(text(&store.row("sess-put").unwrap().shapes), shapes);
        });
    }

    #[test]
    fn put_upserts_an_existing_canvas() {
        run(async {
            let (routes, store) = served();
            store.save(state("sess-up", "sess-up"));
            let shapes = r#"[{"id":"s1","type":"note","new":true}]"#;
            let body = json!({ "id": "sess-up", "shapes": shapes });
            let (status, _) = put(&routes, "/api/canvas/sess-up", &body.to_string()).await;
            assert_eq!(status, 200);
            assert_eq!(text(&store.row("sess-up").unwrap().shapes), shapes);
        });
    }

    #[test]
    fn put_rejects_an_invalid_session_id() {
        run(async {
            let (routes, store) = served();
            let url = format!("/api/canvas/{}", "x".repeat(200));
            assert_eq!(put(&routes, &url, r#"{"shapes":"[]"}"#).await.0, 400);
            assert_eq!(store.row_count(), 0.0);
        });
    }

    #[test]
    fn delete_removes_an_existing_canvas() {
        run(async {
            let (routes, store) = served();
            store.save(state("del1", "del1"));
            let (status, body) = call(&routes, "DELETE", "/api/canvas/del1").await;
            assert_eq!((status, &body["status"]), (200, &json!("deleted")));
            assert_eq!(store.row("del1"), None);
        });
    }

    #[test]
    fn delete_answers_not_found_for_a_missing_canvas() {
        run(async {
            let (routes, _store) = served();
            let (status, body) = call(&routes, "DELETE", "/api/canvas/nope").await;
            assert_eq!((status, &body["status"]), (200, &json!("not_found")));
        });
    }

    #[test]
    fn project_listing_is_empty_for_an_unknown_fingerprint() {
        run(async {
            let (routes, _store) = served();
            let got = call(&routes, "GET", "/api/canvas/project/fp-unknown").await;
            assert_eq!(got, (200, json!({ "canvases": [] })));
        });
    }

    #[test]
    fn project_listing_returns_the_canvases_of_a_fingerprint() {
        run(async {
            let (routes, store) = served();
            seed(&store, "s1", "fp1");
            seed(&store, "s2", "fp1");
            let (status, body) = call(&routes, "GET", "/api/canvas/project/fp1").await;
            assert_eq!(status, 200);
            assert_eq!(body["canvases"].as_array().unwrap().len(), 2);
        });
    }

    #[test]
    fn export_answers_404_for_a_missing_canvas() {
        run(async {
            let (routes, _store) = served();
            assert_eq!(
                call(&routes, "POST", "/api/canvas/no-sess/export").await.0,
                404
            );
        });
    }

    #[test]
    fn export_returns_the_parsed_shapes() {
        run(async {
            let (routes, store) = served();
            let mut s = state("exp1", "exp1");
            s.shapes = r#"[{"type":"rect","id":"s1"}]"#.to_owned();
            s.viewport = Some(r#"{"x":10,"y":20,"zoom":1}"#.into());
            store.save(s);
            let (status, body) = call(&routes, "POST", "/api/canvas/exp1/export").await;
            assert_eq!(status, 200);
            assert_eq!(body["sessionId"], "exp1");
            assert_eq!(body["shapes"], json!([{ "type": "rect", "id": "s1" }]));
            assert_eq!(body["viewport"], json!({ "x": 10, "y": 20, "zoom": 1 }));
            assert!(body["exportedAt"].is_number());
        });
    }

    #[test]
    fn answers_404_for_an_unknown_sub_path() {
        run(async {
            let (routes, _store) = served();
            let answer = routes.send("PATCH", "/api/canvas/sess-1", &[], "").await;
            assert!(answer.handled);
            assert_eq!(answer.status, 404);
        });
    }
}

mod ownership {
    use sb_security::channels::web::instance_authorization::{
        InstanceIdentityStoreView, set_instance_identity_store,
    };

    use super::*;

    const OWNER: &str = "owner-profile";
    const GUEST: &str = "guest-profile";
    const PLAN: &str = "the owner's plan";

    /// The canvas routes on an instance with an owner and one guest.
    fn instance() -> (Routes, Store) {
        let served = served();
        pin_identities(&[OWNER, GUEST]);
        served
    }

    /// `call`, with the verified pair of `profile` when one is given.
    async fn as_profile(
        routes: &Routes,
        profile: Option<&str>,
        method: &str,
        url: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let token = profile.map(|id| format!("token-{id}"));
        let headers: Vec<(&str, &str)> = match (profile, &token) {
            (Some(id), Some(token)) => vec![
                ("x-strada-profile-id", id),
                ("x-strada-profile-token", token),
            ],
            _ => Vec::new(),
        };
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let answer = routes.send(method, url, &headers, &body).await;
        assert!(answer.handled);
        (answer.status, answer.json())
    }

    fn session(id: &str) -> String {
        format!("/api/canvas/{id}")
    }

    /// The owner's canvas, saved the way the portal saves it.
    async fn owner_canvas(routes: &Routes) {
        let body = json!({ "shapes": [{ "id": "s1", "type": "note", "text": PLAN }] });
        let (status, _) = as_profile(routes, Some(OWNER), "PUT", &session(OWNER), Some(body)).await;
        assert_eq!(status, 200);
    }

    fn shapes_of(store: &Store, id: &str) -> String {
        text(&store.row(id).unwrap().shapes)
    }

    #[test]
    fn refuses_a_guest_delete_of_the_owners_canvas() {
        run(async {
            let (routes, store) = instance();
            owner_canvas(&routes).await;

            let (status, body) =
                as_profile(&routes, Some(GUEST), "DELETE", &session(OWNER), None).await;
            assert_eq!(status, 403);
            assert!(body["reason"].as_str().unwrap().contains(GUEST), "{body}");
            assert!(store.row(OWNER).is_some());

            let (status, _) =
                as_profile(&routes, Some(OWNER), "DELETE", &session(OWNER), None).await;
            assert_eq!(status, 200);
            assert_eq!(store.row(OWNER), None);
        });
    }

    #[test]
    fn refuses_a_guest_put_over_the_owners_canvas() {
        run(async {
            let (routes, store) = instance();
            owner_canvas(&routes).await;

            let body = json!({ "shapes": [{ "id": "s2", "type": "note", "text": "the guest's overwrite" }] });
            let (status, _) =
                as_profile(&routes, Some(GUEST), "PUT", &session(OWNER), Some(body)).await;
            assert_eq!(status, 403);
            assert!(shapes_of(&store, OWNER).contains(PLAN));
        });
    }

    #[test]
    fn refuses_a_guest_reading_or_exporting_the_owners_canvas() {
        run(async {
            let (routes, _store) = instance();
            owner_canvas(&routes).await;

            let export = format!("{}/export", session(OWNER));
            for (method, url) in [("GET", session(OWNER)), ("POST", export)] {
                let (status, body) = as_profile(&routes, Some(GUEST), method, &url, None).await;
                assert_eq!(status, 403, "{method}");
                assert!(!body.to_string().contains(PLAN));
            }
        });
    }

    #[test]
    fn records_the_verified_identity_as_the_owner_not_the_bodys_claim() {
        run(async {
            let (routes, store) = instance();
            let body = json!({
                "shapes": [{ "id": "s1", "type": "note", "text": "mine" }],
                "userId": OWNER,
            });
            let (status, _) =
                as_profile(&routes, Some(GUEST), "PUT", &session(GUEST), Some(body)).await;
            assert_eq!(status, 200);
            let row = store.row(GUEST).unwrap();
            assert_eq!(text(row.user_id.as_ref().unwrap()), GUEST);
        });
    }

    #[test]
    fn refuses_an_unattributed_mutation_once_there_is_an_owner() {
        run(async {
            let (routes, store) = instance();
            owner_canvas(&routes).await;
            let (status, _) = as_profile(&routes, None, "DELETE", &session(OWNER), None).await;
            assert_eq!(status, 403);
            assert!(store.row(OWNER).is_some());
        });
    }

    #[test]
    fn keeps_the_guests_own_canvas_usable() {
        run(async {
            let (routes, _store) = instance();
            let url = session(GUEST);
            let body =
                json!({ "shapes": [{ "id": "g1", "type": "note", "text": "the guest's plan" }] });
            let guest = Some(GUEST);
            assert_eq!(
                as_profile(&routes, guest, "PUT", &url, Some(body)).await.0,
                200
            );

            let (status, read) = as_profile(&routes, guest, "GET", &url, None).await;
            assert_eq!(status, 200);
            assert!(read.to_string().contains("the guest's plan"));

            let export = format!("{url}/export");
            assert_eq!(
                as_profile(&routes, guest, "POST", &export, None).await.0,
                200
            );
            assert_eq!(
                as_profile(&routes, guest, "DELETE", &url, None).await.0,
                200
            );
        });
    }

    #[test]
    fn lists_only_the_callers_own_canvases() {
        run(async {
            let (routes, _store) = instance();
            owner_canvas(&routes).await;
            let guest = json!({
                "shapes": [{ "id": "g1", "type": "note" }], "projectFingerprint": "fp-1",
            });
            as_profile(&routes, Some(GUEST), "PUT", &session(GUEST), Some(guest)).await;
            let owner = json!({
                "shapes": [{ "id": "s1", "type": "note" }], "projectFingerprint": "fp-1",
                "version": 1,
            });
            as_profile(&routes, Some(OWNER), "PUT", &session(OWNER), Some(owner)).await;

            let url = "/api/canvas/project/fp-1";
            let (status, listed) = as_profile(&routes, Some(GUEST), "GET", url, None).await;
            assert_eq!(status, 200);
            let sessions: Vec<&Value> = listed["canvases"]
                .as_array()
                .unwrap()
                .iter()
                .map(|canvas| &canvas["sessionId"])
                .collect();
            assert_eq!(sessions, [&json!(GUEST)]);
        });
    }

    #[test]
    fn keeps_an_instance_without_identities_working_without_headers() {
        run(async {
            let (routes, _store) = served();
            let url = "/api/canvas/whoever";
            let body = json!({ "shapes": [{ "id": "s1", "type": "note" }] });
            assert_eq!(
                as_profile(&routes, None, "PUT", url, Some(body)).await.0,
                200
            );
            assert_eq!(as_profile(&routes, None, "GET", url, None).await.0, 200);
            assert_eq!(as_profile(&routes, None, "DELETE", url, None).await.0, 200);
        });
    }

    struct Unreadable;

    fn boom<T>() -> Result<T, AppError> {
        Err(AppError::new(
            "SQLITE_CORRUPT: database disk image is malformed",
        ))
    }

    impl InstanceIdentityStoreView for Unreadable {
        fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
            boom()
        }
        fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
            boom()
        }
        fn has(&self, _: &str) -> Result<bool, AppError> {
            boom()
        }
        fn count(&self) -> Result<f64, AppError> {
            boom()
        }
    }

    #[test]
    fn answers_503_when_the_identity_state_cannot_be_read() {
        run(async {
            let (routes, store) = instance();
            owner_canvas(&routes).await;
            set_instance_identity_store(Some(Rc::new(Unreadable)));

            let (status, _) =
                as_profile(&routes, Some(OWNER), "DELETE", &session(OWNER), None).await;
            assert_eq!(status, 503);
            pin_identities(&[OWNER, GUEST]);
            assert!(store.row(OWNER).is_some());
        });
    }

    #[test]
    fn a_body_id_does_not_retarget_the_write_to_another_row() {
        run(async {
            let (routes, store) = instance();
            owner_canvas(&routes).await;
            let before = store.row(OWNER).unwrap();

            let body = json!({
                "id": OWNER,
                "version": number(&before.version),
                "shapes": [{ "id": "g1", "type": "note", "text": "the guest's overwrite" }],
            });
            let (status, _) =
                as_profile(&routes, Some(GUEST), "PUT", &session(GUEST), Some(body)).await;
            assert_eq!(status, 200);

            let after = store.row(OWNER).unwrap();
            assert!(text(&after.shapes).contains(PLAN));
            assert!(!text(&after.shapes).contains("the guest's overwrite"));
            assert_eq!(text(after.user_id.as_ref().unwrap()), OWNER);
            assert_eq!(after.version, before.version);
            assert_ne!(text(&store.row(GUEST).unwrap().id), OWNER);
        });
    }

    #[test]
    fn keeps_the_owners_own_save_working_body_id_or_not() {
        run(async {
            let (routes, store) = instance();
            owner_canvas(&routes).await;
            let first = store.row(OWNER).unwrap();

            let body = json!({
                "id": "something-else-entirely",
                "version": number(&first.version),
                "shapes": [{ "id": "s2", "type": "note", "text": "the owner's second plan" }],
            });
            let (status, _) =
                as_profile(&routes, Some(OWNER), "PUT", &session(OWNER), Some(body)).await;
            assert_eq!(status, 200);
            let after = store.row(OWNER).unwrap();
            assert!(text(&after.shapes).contains("the owner's second plan"));
            assert_eq!(after.id, first.id);
        });
    }

    #[test]
    fn refuses_an_anonymous_read_on_a_one_identity_instance() {
        run(async {
            let (routes, _store) = served();
            pin_identities(&[OWNER]);
            owner_canvas(&routes).await;

            let url = session(OWNER);
            let (status, read) = as_profile(&routes, None, "GET", &url, None).await;
            assert_eq!(status, 403);
            assert!(!read.to_string().contains(PLAN));

            let export = format!("{url}/export");
            assert_eq!(
                as_profile(&routes, None, "POST", &export, None).await.0,
                403
            );

            let (status, own) = as_profile(&routes, Some(OWNER), "GET", &url, None).await;
            assert_eq!(status, 200);
            assert!(own.to_string().contains(PLAN));
        });
    }
}
