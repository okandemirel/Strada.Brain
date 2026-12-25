//! `skills/bundled/web-search/web-search.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use ext2::{Web, call, named, on_runtime, strings_input};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::{self, Value};
use sb_security::security::browser_security::{LookupAnswer, LookupOptions, ResolvedAddress};

const PUBLIC_V4: &str = "93.184.216.34";

/// The tools over a network that answers `case`, written as JSON.
fn web(case: &str) -> Web {
    Web::new(&json::parse(case).unwrap())
}

/// A network with these responses, in order.
fn responding(responses: &[&str]) -> Web {
    web(&format!(r#"{{"responses":[{}]}}"#, responses.join(",")))
}

/// A 200 response whose body is `text`.
fn ok(text: &str) -> String {
    let text = json::stringify(&Value::from(text)).unwrap();
    format!(r#"{{"status":200,"statusText":"OK","chunks":[{text}]}}"#)
}

fn redirect(status: u16, location: &str) -> String {
    format!(r#"{{"status":{status},"statusText":"Redirect","location":"{location}"}}"#)
}

async fn run(web: &Web, name: &str, input: &[(&str, &str)]) -> (String, bool) {
    let tool = named(web.tools.clone(), name);
    call(&tool, strings_input(input), ToolContext::default()).await
}

async fn fetch(web: &Web, url: &str) -> (String, bool) {
    run(web, "web_fetch_url", &[("url", url)]).await
}

async fn search(web: &Web, query: &str) -> (String, bool) {
    run(web, "web_search", &[("query", query)]).await
}

/// The trace's entries of one kind, each without its kind.
fn entries(web: &Web, kind: &str) -> Vec<Vec<Value>> {
    web.trace()
        .iter()
        .map(|e| e.as_array().unwrap().to_vec())
        .filter(|e| e[0] == Value::from(kind))
        .map(|e| e[1..].to_vec())
        .collect()
}

/// The first member of each entry of one kind: hostnames, URLs.
fn firsts(web: &Web, kind: &str) -> Vec<String> {
    entries(web, kind)
        .iter()
        .map(|e| e[0].as_str().unwrap().to_string_lossy())
        .collect()
}

fn fetched(web: &Web) -> usize {
    entries(web, "fetch").len() + entries(web, "plain-fetch").len()
}

fn failed(result: &(String, bool)) -> bool {
    result.0.contains("Error") && result.1
}

#[test]
fn fetches_url_and_returns_text_content() {
    on_runtime(async {
        let web = responding(&[&ok("Hello, World!")]);
        let (content, _) = fetch(&web, "https://example.com").await;
        assert_eq!(content, "Hello, World!");
        let request = &entries(&web, "fetch")[0];
        assert_eq!(request[0], Value::from("https://example.com"));
        let headers = json::stringify(&request[3]).unwrap();
        assert_eq!(headers, r#"{"User-Agent":"StradaBrain/1.0"}"#);
    });
}

#[test]
fn truncates_content_longer_than_8000_characters() {
    on_runtime(async {
        let web = responding(&[&ok(&"x".repeat(10_000))]);
        let (content, _) = fetch(&web, "https://example.com/long").await;
        assert!(content.contains("[Truncated") && content.contains("10000 chars total"));
        assert!(content.starts_with(&"x".repeat(8000)));
    });
}

#[test]
fn stops_reading_a_huge_body_at_the_byte_cap_and_cancels_the_transfer() {
    on_runtime(async {
        let chunk = r#"{"repeat":"a","times":65536}"#;
        let chunks = vec![chunk; 1024].join(",");
        let web = responding(&[&format!(
            r#"{{"status":200,"statusText":"OK","chunks":[{chunks}]}}"#
        )]);
        let (content, _) = fetch(&web, "https://example.com/huge").await;
        assert!(content.starts_with(&"a".repeat(8000)));
        assert!(content.contains("[Truncated — response larger than 1048576 bytes]"));
        assert!(entries(&web, "read").len() <= 18);
        assert_eq!(entries(&web, "cancel-reader").len(), 1);
    });
}

#[test]
fn rejects_urls_without_http_https_scheme() {
    on_runtime(async {
        let web = web("{}");
        let first = fetch(&web, "file:///etc/passwd").await;
        assert!(failed(&first) && first.0.contains("http://"));
        assert!(failed(&fetch(&web, "data:text/html,<h1>test</h1>").await));
        assert!(failed(&fetch(&web, "javascript:alert(1)").await));
        assert_eq!(fetched(&web), 0);
    });
}

#[test]
fn rejects_empty_or_missing_url() {
    on_runtime(async {
        let web = web("{}");
        let first = run(&web, "web_fetch_url", &[]).await;
        assert!(failed(&first) && first.0.contains("required"));
        assert!(failed(&fetch(&web, "").await));
        assert_eq!(fetched(&web), 0);
    });
}

#[test]
fn returns_error_on_http_failure_status() {
    on_runtime(async {
        let web = responding(&[r#"{"status":404,"statusText":"Not Found"}"#]);
        let result = fetch(&web, "https://example.com/missing").await;
        assert!(failed(&result) && result.0.contains("404"));
    });
}

#[test]
fn returns_timeout_error_when_fetch_is_aborted() {
    on_runtime(async {
        let web = responding(&[r#"{"error":"The operation was aborted"}"#]);
        let result = fetch(&web, "https://slow.example.com").await;
        assert!(failed(&result) && result.0.contains("timed out"));
    });
}

#[test]
fn returns_error_on_network_failure() {
    on_runtime(async {
        let web = responding(&[r#"{"error":"ECONNREFUSED"}"#]);
        let result = fetch(&web, "https://unreachable.example.com").await;
        assert!(failed(&result) && result.0.contains("ECONNREFUSED"));
    });
}

#[test]
fn accepts_http_urls() {
    on_runtime(async {
        let web = responding(&[&ok("plain http")]);
        assert_eq!(fetch(&web, "http://example.com").await.0, "plain http");
    });
}

#[test]
fn returns_promptly_on_a_404_whose_body_is_unfinished() {
    on_runtime(async {
        let web = responding(&[r#"{"status":404,"statusText":"Not Found","then":"stall"}"#]);
        web.hold_close_until_cancel();
        let started = sb_rt::date_now();
        let result = fetch(&web, "https://example.com/missing").await;
        assert!(result.0.contains("HTTP 404") && result.1);
        assert_eq!(entries(&web, "cancel-body").len(), 1);
        assert_eq!(web.lookups().len(), 1);
        assert_eq!(entries(&web, "close").len(), 1);
        // A graceful close, not the destroy backstop.
        assert!(entries(&web, "destroy").is_empty());
        assert!(sb_rt::date_now() - started < 500.0);
    });
}

#[test]
fn refuses_a_public_looking_hostname_that_resolves_to_a_private_address() {
    on_runtime(async {
        let web = web(r#"{"dns":{"public-looking.example":[["10.0.0.1",4]]}}"#);
        let result = fetch(&web, "https://public-looking.example/secret").await;
        assert!(failed(&result) && result.0.contains("blocked") && result.0.contains("10.0.0.1"));
        assert_eq!(fetched(&web), 0);
    });
}

#[test]
fn refuses_a_hostname_resolving_to_a_forbidden_address() {
    on_runtime(async {
        for (address, family, reason) in [
            ("127.0.0.1", 4, "loopback"),
            ("169.254.169.254", 4, "link-local"),
            ("fd00::1", 6, "unique-local"),
            ("::ffff:192.168.1.1", 6, "private"),
        ] {
            let web = web(&format!(
                r#"{{"dns":{{"meta.example":[["{address}",{family}]]}}}}"#
            ));
            let result = fetch(&web, "http://meta.example/latest/meta-data/").await;
            assert!(failed(&result) && result.0.contains(reason), "{address}");
            assert_eq!(fetched(&web), 0);
        }
    });
}

#[test]
fn refuses_when_any_resolved_address_is_forbidden() {
    on_runtime(async {
        let web = web(&format!(
            r#"{{"dns":{{"dual.example":[["{PUBLIC_V4}",4],["fe80::1",6]]}}}}"#
        ));
        assert!(failed(&fetch(&web, "https://dual.example/").await));
        assert_eq!(fetched(&web), 0);
    });
}

#[test]
fn refuses_ip_literal_spellings_without_dns_and_without_fetching() {
    on_runtime(async {
        for url in [
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://127.1/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:7f00:1]/",
            "http://0xa9.0xfe.0xa9.0xfe/",
            "http://169.254.169.254/",
            "http://[fd00::1]/",
            "http://100.64.0.1/",
            "http://0/",
        ] {
            let web = web("{}");
            let result = fetch(&web, url).await;
            assert!(failed(&result) && result.0.contains("blocked"), "{url}");
            assert!(entries(&web, "resolve").is_empty(), "{url}");
            assert_eq!(fetched(&web), 0, "{url}");
        }
    });
}

#[test]
fn refuses_an_unresolvable_hostname() {
    on_runtime(async {
        let web = web(r#"{"dns":{"nxdomain.example":"getaddrinfo ENOTFOUND"}}"#);
        let result = fetch(&web, "https://nxdomain.example/").await;
        assert!(failed(&result) && result.0.contains("could not be resolved"));
        assert_eq!(fetched(&web), 0);
    });
}

#[test]
fn re_resolves_immediately_before_the_request() {
    on_runtime(async {
        let web = responding(&[&ok("first")]);
        assert_eq!(fetch(&web, "https://rebind.example/").await.0, "first");
        assert_eq!(fetched(&web), 1);
        web.set_dns(json::parse(r#"{"rebind.example":[["127.0.0.1",4]]}"#).unwrap());
        let second = fetch(&web, "https://rebind.example/").await;
        assert!(failed(&second) && second.0.contains("127.0.0.1"));
        assert_eq!(fetched(&web), 1);
    });
}

#[test]
fn follows_redirects_manually_and_refuses_a_public_to_private_redirect() {
    on_runtime(async {
        let web = web(&format!(
            r#"{{"dns":{{"internal.corp":[["10.1.2.3",4]]}},"responses":[{},{}]}}"#,
            redirect(302, "http://internal.corp/admin-api"),
            ok("SHOULD NOT BE FETCHED")
        ));
        let result = fetch(&web, "https://example.com/start").await;
        assert!(failed(&result) && result.0.contains("10.1.2.3"));
        assert!(!result.0.contains("SHOULD NOT BE FETCHED"));
        assert_eq!(fetched(&web), 1);
        assert_eq!(entries(&web, "fetch")[0][2], Value::from("manual"));
    });
}

#[test]
fn refuses_a_redirect_to_an_ip_literal_internal_address() {
    on_runtime(async {
        let web = responding(&[&redirect(301, "http://169.254.169.254/latest/meta-data/")]);
        let result = fetch(&web, "https://example.com/start").await;
        assert!(failed(&result) && result.0.contains("169.254.169.254"));
        assert_eq!(fetched(&web), 1);
    });
}

#[test]
fn follows_a_public_redirect_chain_and_returns_the_final_body() {
    on_runtime(async {
        let web = web(&format!(
            r#"{{"dns":{{"cdn.example":[["151.101.1.1",4]]}},"responses":[{},{},{}]}}"#,
            redirect(302, "/moved"),
            redirect(307, "https://cdn.example/final"),
            ok("final body")
        ));
        assert_eq!(
            fetch(&web, "https://example.com/start").await.0,
            "final body"
        );
        assert_eq!(
            firsts(&web, "fetch"),
            [
                "https://example.com/start",
                "https://example.com/moved",
                "https://cdn.example/final"
            ]
        );
        assert_eq!(
            firsts(&web, "resolve"),
            ["example.com", "example.com", "cdn.example"]
        );
    });
}

#[test]
fn stops_after_the_redirect_hop_bound() {
    on_runtime(async {
        let hop = redirect(302, "https://example.com/loop");
        let web = responding(&[hop.as_str(); 7]);
        let result = fetch(&web, "https://example.com/start").await;
        assert!(failed(&result) && result.0.contains("Too many redirects"));
        assert_eq!(fetched(&web), 6);
    });
}

#[test]
fn pins_the_connection_to_the_vetted_addresses() {
    on_runtime(async {
        const V6: &str = "2606:2800:220:1:248:1893:25c8:1946";
        let web = web(&format!(
            r#"{{"dns":{{"example.com":[["{PUBLIC_V4}",4],["{V6}",6]]}},"responses":[{}]}}"#,
            ok("pinned")
        ));
        fetch(&web, "https://example.com/").await;
        assert_eq!(web.lookups().len(), 1);
        let lookup = web.lookups().remove(0);
        let address = |address: &str, family| ResolvedAddress {
            address: address.to_owned(),
            family,
        };
        // all:true (happy eyeballs): the vetted list, nothing else.
        let all = LookupOptions {
            all: true,
            family: None,
        };
        assert_eq!(
            lookup.lookup("example.com", all).unwrap(),
            LookupAnswer::All(vec![address(PUBLIC_V4, 4), address(V6, 6)])
        );
        // The single-address form.
        let one = LookupOptions {
            all: false,
            family: Some(4),
        };
        assert_eq!(
            lookup.lookup("example.com", one).unwrap(),
            LookupAnswer::One(address(PUBLIC_V4, 4))
        );
        // Any other hostname is refused at connect time.
        assert!(lookup.lookup("evil.example", all).is_err());
        // The agent is closed once the body has been read.
        assert_eq!(entries(&web, "close").len(), 1);
    });
}

/// A results page.
fn page(html: &str) -> Web {
    responding(&[&ok(html)])
}

#[test]
fn returns_parsed_search_results_from_duckduckgo_html() {
    on_runtime(async {
        let html: String = ["First", "Second", "Third"]
            .iter()
            .map(|n| {
                format!(
                    "<div class=\"result\">\n<a class=\"result__snippet\" href=\"#\">{n} result snippet</a>\n</div>\n"
                )
            })
            .collect();
        let web = page(&html);
        let (content, _) = search(&web, "typescript tutorial").await;
        for part in [
            "Search results for",
            "1. First result snippet",
            "2. Second result snippet",
            "3. Third result snippet",
        ] {
            assert!(content.contains(part), "{content}");
        }
        assert!(firsts(&web, "plain-fetch")[0].contains("duckduckgo.com"));
    });
}

#[test]
fn falls_back_to_result_titles_when_no_snippets_found() {
    on_runtime(async {
        let web = page(
            r##"<a class="result__a" href="#">Title One</a><a class="result__a" href="#">Title Two</a>"##,
        );
        let (content, _) = search(&web, "test query").await;
        assert!(content.contains("1. Title One") && content.contains("2. Title Two"));
    });
}

#[test]
fn returns_no_results_message_when_html_has_no_matches() {
    on_runtime(async {
        let web = page("<html><body>No results</body></html>");
        assert_eq!(search(&web, "asdfqwertyuiop").await.0, "No results found.");
    });
}

#[test]
fn limits_results_to_5() {
    on_runtime(async {
        let html: String = (1..=10)
            .map(|i| format!("<a class=\"result__snippet\" href=\"#\">Result {i}</a>\n"))
            .collect();
        let (content, _) = search(&page(&html), "many results").await;
        assert!(content.contains("5. Result 5") && !content.contains("6."));
    });
}

#[test]
fn rejects_empty_query() {
    on_runtime(async {
        let web = web("{}");
        let first = run(&web, "web_search", &[]).await;
        assert!(failed(&first) && first.0.contains("required"));
        assert!(failed(&search(&web, "   ").await));
        assert_eq!(fetched(&web), 0);
    });
}

#[test]
fn encodes_query_parameters_in_the_url() {
    on_runtime(async {
        let web = page("<html></html>");
        search(&web, "hello world & more").await;
        assert!(firsts(&web, "plain-fetch")[0].contains("q=hello%20world%20%26%20more"));
    });
}

#[test]
fn returns_error_on_search_request_failure() {
    on_runtime(async {
        let web = responding(&[r#"{"status":503,"statusText":"Service Unavailable"}"#]);
        let result = search(&web, "test").await;
        assert!(failed(&result) && result.0.contains("503"));
    });
}

#[test]
fn returns_timeout_error_when_search_fetch_is_aborted() {
    on_runtime(async {
        let web = responding(&[r#"{"error":"The operation was aborted"}"#]);
        let result = search(&web, "timeout test").await;
        assert!(failed(&result) && result.0.contains("timed out"));
    });
}

#[test]
fn times_out_a_results_page_that_stalls_after_the_headers() {
    on_runtime(async {
        sb_rt::use_virtual_time();
        let web = responding(&[r#"{"status":200,"statusText":"OK","then":"stall"}"#]);
        let started = sb_rt::date_now();
        let result = search(&web, "stall").await;
        assert!(result.0.contains("timed out") && result.1);
        assert!(sb_rt::date_now() - started <= 11_000.0);
    });
}

#[test]
fn flags_a_search_that_could_not_connect_as_a_failure() {
    on_runtime(async {
        let web = responding(&[r#"{"error":"getaddrinfo ENOTFOUND html.duckduckgo.com"}"#]);
        let (content, error) = search(&web, "offline").await;
        assert!(content.contains("ENOTFOUND") && error);
    });
}

#[test]
fn strips_html_tags_from_snippets() {
    on_runtime(async {
        let web = page(
            r##"<a class="result__snippet" href="#">This is <b>bold</b> and <em>italic</em> text</a>"##,
        );
        let (content, _) = search(&web, "html strip").await;
        assert!(content.contains("This is bold and italic text"));
        assert!(!content.contains("<b>") && !content.contains("<em>"));
    });
}
