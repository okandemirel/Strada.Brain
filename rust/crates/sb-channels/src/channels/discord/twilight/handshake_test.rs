//! A TLS handshake that ends, as `fixtures/sb-net/W12-NET1/tls.json` recorded it of the
//! `https.request` that `ws` makes. Its code is one `@discordjs/ws` takes for the network's.

use sb_js::json::{self, Value};
use tokio::io::AsyncReadExt as _;

use super::socket::connect;

#[test]
fn a_handshake_that_ends_is_an_error_of_the_network() {
    let fixture = json::parse(sb_replay::fixture_str!("sb-net/W12-NET1/tls.json")).unwrap();
    let cases = fixture.get("cases").and_then(Value::as_array).unwrap();
    let raw = |case: &&Value| case.get("raw") == Some(&Value::from("nothing at all"));
    let recorded = cases.iter().find(raw).and_then(|case| case.get("request"));
    let recorded = recorded.and_then(|said| said.get("error")).unwrap();
    assert_eq!(recorded.get("code"), Some(&Value::from("ECONNRESET")));

    let told = sb_rt::run(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        sb_rt::detach("the server", async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await;
            Ok(())
        });
        let refused = connect(format!("wss://localhost:{port}/")).await.err();
        refused.map(|error| (error.to_string(), error.is_network()))
    });
    let (told, is_network) = told.unwrap().unwrap();
    assert_eq!(Some(&Value::from(told.as_str())), recorded.get("message"));
    assert!(is_network);
}
