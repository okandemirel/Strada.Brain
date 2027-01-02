//! The original's workspace refusals of closed permission bits, and the query its vault search
//! hands a vault for filters holding half of a character
//! (`fixtures/sb-web/W12-WEB1/routes.ts`).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;
mod w10_web2_ws_support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;

use common::TempDir;
use sb_js::json::{self, Value};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_web::dashboard::workspace_routes::handle_workspace_route;
use w10_web2_vault_support::query::described;
use w10_web2_vault_support::{Routes, fake_vault, with_registry};
use w10_web2_ws_support::{request, route};

fn recorded(part: &str) -> Vec<Value> {
    let text = sb_replay::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-web/W12-WEB1/routes.json"
    ))
    .unwrap();
    let all = json::parse(&text).unwrap();
    all.get(part).unwrap().as_array().unwrap().to_vec()
}

fn text(case: &Value, key: &str) -> String {
    case.get(key).unwrap().as_str().unwrap().to_string_lossy()
}

fn close(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A user the permission bits do not hold (root) cannot replay these: nothing is refused it.
#[test]
fn closed_permission_bits_are_refused_as_the_original_refuses_them() {
    let root = TempDir::new("sb-web12-");
    let dir = fs::canonicalize(root.path()).unwrap();
    fs::create_dir(dir.join("locked")).unwrap();
    fs::write(dir.join("locked.txt"), "x\n").unwrap();
    fs::write(dir.join("open.txt"), "y\n").unwrap();
    close(&dir.join("locked"), 0);
    close(&dir.join("locked.txt"), 0);
    if fs::read(dir.join("locked.txt")).is_ok() {
        return;
    }
    let project = dir.to_str().unwrap().to_owned();
    sb_rt::run(async move {
        let server = route(move |exchange| {
            handle_workspace_route(&exchange.req.url, "GET", exchange, Some(&project))
        });
        for case in recorded("locked") {
            let url = text(&case, "url");
            let reply = request(&server, "GET", &url, &[]).await;
            let answer = case.get("answer").unwrap().as_array().unwrap();
            assert_eq!(
                Some(f64::from(reply.status)),
                answer[0].as_number(),
                "{url}"
            );
            let body = answer[1].as_str().unwrap().to_string_lossy();
            assert_eq!(String::from_utf8_lossy(&reply.body), body, "{url}");
        }
    })
    .unwrap();
    close(&dir.join("locked"), 0o755);
}

#[test]
fn the_vault_is_asked_with_the_filters_as_written() {
    sb_rt::run(async {
        let vault = Rc::new(fake_vault("generic:11111111"));
        let registry = VaultRegistry::new();
        registry.register(vault.clone(), None).unwrap();
        let routes = Routes::new(with_registry(&registry));
        for (index, case) in recorded("vault").into_iter().enumerate() {
            let url = "/api/vaults/generic%3A11111111/search";
            let answer = routes.send("POST", url, &[], &text(&case, "body")).await;
            assert_eq!(
                Some(f64::from(answer.status)),
                case.get("status").unwrap().as_number()
            );
            let asked = vault.query.calls();
            assert_eq!(described(&asked[index]), text(&case, "asked"));
        }
    })
    .unwrap();
}
