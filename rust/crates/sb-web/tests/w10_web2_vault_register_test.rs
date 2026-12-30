//! `tests/vault/server-vault-routes.register.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;

use std::rc::Rc;

use common::TempDir;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use serde_json::{Value, json};
use w10_web2_vault_support::*;

struct World {
    tmp: TempDir,
    registry: VaultRegistry,
    factory: Rc<Factory>,
    routes: Routes,
}

fn world(with_factory: bool) -> World {
    let registry = VaultRegistry::new();
    let factory = Factory::fakes();
    let mut ctx = with_registry(&registry);
    if with_factory {
        ctx.vault_factory = Some(factory.clone());
    }
    World {
        tmp: TempDir::new("vault-register-test-"),
        registry,
        factory,
        routes: Routes::new(ctx),
    }
}

impl World {
    async fn post(&self, name: &str, root: &str) -> Answer {
        let body = json!({"name": name, "rootPath": root, "kind": "generic"});
        self.routes.post("/api/vaults", &body).await
    }
}

fn error(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap().to_owned()
}

#[test]
fn happy_path_creates_a_vault_when_root_path_exists() {
    sb_rt::run(async {
        let w = world(true);
        let answer = w.post("My Project", &w.tmp.path()).await;
        assert_eq!(answer.status, 201);
        let body = answer.json();
        let hash = body["id"]
            .as_str()
            .unwrap()
            .strip_prefix("generic:")
            .unwrap();
        assert!(hash.len() == 8 && hash.bytes().all(|b| b"0123456789abcdef".contains(&b)));
        assert_eq!(body["status"], "indexing");
        assert_eq!(body.get("rootPath"), None::<&Value>);
        assert_eq!(w.factory.calls.borrow().len(), 1);
        assert_eq!(w.registry.registered().len(), 1);
    })
    .unwrap();
}

#[test]
fn rejects_invalid_non_existent_path() {
    sb_rt::run(async {
        let w = world(true);
        let answer = w.post("X", "/does/not/exist/abcdef123").await;
        assert_eq!(answer.status, 400);
        assert_eq!(error(&answer), "path does not exist");
        assert_eq!(w.registry.registered().len(), 0);
    })
    .unwrap();
}

#[test]
fn rejects_relative_path() {
    sb_rt::run(async {
        let answer = world(true).post("X", "./relative").await;
        assert_eq!(answer.status, 400);
        assert_eq!(error(&answer), "rootPath must be absolute");
    })
    .unwrap();
}

#[test]
fn rejects_invalid_name() {
    sb_rt::run(async {
        let w = world(true);
        let answer = w.post("bad<>name", &w.tmp.path()).await;
        assert_eq!(answer.status, 400);
        assert_eq!(error(&answer), "invalid name");
    })
    .unwrap();
}

#[test]
fn rejects_duplicate_registration() {
    sb_rt::run(async {
        let w = world(true);
        let first = w.post("Proj", &w.tmp.path()).await;
        assert!(first.json()["id"].is_string());
        let second = w.post("Proj", &w.tmp.path()).await;
        assert_eq!(second.status, 409);
        assert_eq!(error(&second), "vault already registered");
    })
    .unwrap();
}

#[test]
fn responds_with_503_message_when_no_factory_is_wired() {
    sb_rt::run(async {
        let w = world(false);
        let answer = w.post("Proj", &w.tmp.path()).await;
        assert_eq!(answer.status, 503);
        assert!(error(&answer).starts_with("VaultFactory not installed"));
    })
    .unwrap();
}
