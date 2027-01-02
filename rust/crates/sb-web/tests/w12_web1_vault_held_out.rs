//! The query the vault search route hands a vault for filters of odd strings and values
//! (`fixtures/sb-web/W12-WEB1/vault-held-out.ts`).

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;

use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use w10_web2_vault_support::query::described;
use w10_web2_vault_support::{Routes, fake_vault, with_registry};

#[test]
fn the_route_hands_on_odd_filters_as_the_original_does() {
    let text = sb_replay::fixture_str!("sb-web/W12-WEB1/vault-held-out.json");
    let cases = json::parse(text).unwrap();
    sb_rt::run(async move {
        let vault = Rc::new(fake_vault("generic:22222222"));
        let registry = VaultRegistry::new();
        registry.register(vault.clone(), None).unwrap();
        let routes = Routes::new(with_registry(&registry));
        for (index, case) in cases.as_array().unwrap().iter().enumerate() {
            let text = |key: &str| {
                case.get(key)
                    .and_then(Value::as_str)
                    .unwrap()
                    .to_string_lossy()
            };
            let url = "/api/vaults/generic%3A22222222/search";
            let body = text("body");
            let answer = routes.send("POST", url, &[], &body).await;
            let status = case.get("status").and_then(Value::as_number);
            assert_eq!(Some(f64::from(answer.status)), status, "{body}");
            let asked = vault.query.calls();
            assert_eq!(described(&asked[index]), text("route"), "{body}");
        }
    })
    .unwrap();
}
