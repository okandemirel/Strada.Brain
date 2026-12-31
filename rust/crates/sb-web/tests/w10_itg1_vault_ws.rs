//! `tests/vault/vault-ws.test.ts`. A vault here stops calling a listener once it is removed,
//! as the original's event emitter does.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
mod w10_web2_vault_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{IVault, VaultUpdate};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_web::dashboard::server_vault_routes::{WsBroadcaster, wire_vault_updates_to_ws};
use serde_json::{Value, json};
use w10_web2_vault_support::fake_vault;

type Listeners = Rc<RefCell<Vec<Rc<dyn Fn(VaultUpdate)>>>>;

fn emitter(id: &str) -> (Rc<dyn IVault>, Listeners) {
    let vault = fake_vault(id);
    let listeners = Listeners::default();
    let kept = listeners.clone();
    vault.on_update.mock_implementation(move |listener| {
        kept.borrow_mut().push(listener.clone());
        let (from, own) = (kept.clone(), listener.clone());
        Ok(Rc::new(move || {
            from.borrow_mut().retain(|have| !Rc::ptr_eq(have, &own));
        }) as Rc<dyn Fn()>)
    });
    (Rc::new(vault), listeners)
}

fn emit(listeners: &Listeners, id: &str, path: &str) {
    let now = listeners.borrow().clone();
    for listener in now {
        listener(VaultUpdate {
            vault_id: id.to_owned(),
            changed_paths: vec![path.to_owned()],
        });
    }
}

#[derive(Default)]
struct Sent(RefCell<Vec<String>>);

impl WsBroadcaster for Sent {
    fn broadcast(&self, message: &str) -> Result<(), AppError> {
        self.0.borrow_mut().push(message.to_owned());
        Ok(())
    }
}

fn parsed(sent: &Sent) -> Value {
    serde_json::from_str(&sent.0.borrow()[0]).unwrap()
}

#[test]
fn broadcasts_when_a_vault_emits_update() {
    let registry = VaultRegistry::new();
    let (vault, listeners) = emitter("unity:abc");
    registry.register(vault, None).unwrap();
    let sent = Rc::new(Sent::default());
    let _off = wire_vault_updates_to_ws(&registry, sent.clone()).unwrap();
    emit(&listeners, "unity:abc", "a.cs");
    assert_eq!(sent.0.borrow().len(), 1);
    assert_eq!(parsed(&sent)["type"], "vault:update");
    assert_eq!(parsed(&sent)["payload"]["changedPaths"], json!(["a.cs"]));
}

#[test]
fn returns_an_unsubscribe_function() {
    let registry = VaultRegistry::new();
    let (vault, listeners) = emitter("v1");
    registry.register(vault, None).unwrap();
    let sent = Rc::new(Sent::default());
    let off = wire_vault_updates_to_ws(&registry, sent.clone()).unwrap();
    off();
    emit(&listeners, "v1", "x");
    assert!(sent.0.borrow().is_empty());
}

#[test]
fn subscribes_to_vaults_registered_after_wiring() {
    let registry = VaultRegistry::new();
    let sent = Rc::new(Sent::default());
    let _off = wire_vault_updates_to_ws(&registry, sent.clone()).unwrap();
    let (vault, listeners) = emitter("late-vault");
    registry.register(vault, None).unwrap();
    emit(&listeners, "late-vault", "late.md");
    assert_eq!(sent.0.borrow().len(), 1);
    assert_eq!(parsed(&sent)["type"], "vault:update");
    assert_eq!(
        parsed(&sent)["payload"],
        json!({"vaultId": "late-vault", "changedPaths": ["late.md"]})
    );
}
