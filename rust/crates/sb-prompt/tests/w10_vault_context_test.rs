//! `tests/vault/acceptance.test.ts` and `strada-knowledge-vault-path.test.ts`, on the vault
//! context the product builds. The originals call the object form of `buildProjectContext`, which
//! is not ported: see `fixtures/sb-retrieval/W10-VLT1/ported-tests.txt`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;
use std::time::Instant;

use sb_contracts::vault::vault_interface::{IVault, VaultId};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_prompt::agents::context::strada_knowledge::prompt_sections::project::build_project_context;
use sb_prompt::agents::context::strada_knowledge::{
    ContractVault, ProjectVault, RenderHit, VaultProjectContextInput, build_vault_project_context,
};
use sb_replay::TempDir;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{run, sleep};

struct Stub;

impl EmbeddingProvider for Stub {
    fn model(&self) -> String {
        "stub".to_owned()
    }

    fn dim(&self) -> f64 {
        4.0
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        let out = texts.iter().map(|_| vec![0.0; 4]).collect();
        Box::pin(async move { Ok(out) })
    }
}

/// A semantic store: `search` gives the first ten at 0.8.
#[derive(Default)]
struct Mem {
    next: Cell<f64>,
    items: RefCell<Vec<(f64, Value)>>,
}

impl VectorStore for Mem {
    fn add(&self, _: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        self.next.set(self.next.get() + 1.0);
        self.items.borrow_mut().push((self.next.get(), payload));
        Ok(self.next.get())
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        self.items.borrow_mut().retain(|e| e.0 != id);
        Ok(())
    }

    fn search(&self, _: Vec<f32>, _: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(self
            .items
            .borrow()
            .iter()
            .take(10)
            .map(|(id, payload)| VectorHit {
                id: *id,
                score: 0.8,
                payload: Some(payload.clone()),
            })
            .collect())
    }

    fn clear(&self) -> Result<(), AppError> {
        self.items.borrow_mut().clear();
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        Some(true)
    }
}

/// A copy of `tests/fixtures/unity-mini`; the folder goes when the first value does.
fn unity_mini() -> (TempDir, String) {
    let from = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-retrieval/W10-VLT1/unity-mini"
    );
    let dir = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(dir.path()).unwrap();
    for rel in [
        "Assets/Scripts/Controller.cs",
        "Assets/Scripts/Enemy.cs",
        "Assets/Scripts/Player.cs",
        "Packages/manifest.json",
        "ProjectSettings/ProjectVersion.txt",
    ] {
        let to = root.join(rel);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(format!("{from}/{rel}"), to).unwrap();
    }
    let root = root.to_str().unwrap().to_owned();
    (dir, root)
}

fn unity(root: &str) -> UnityProjectVault {
    UnityProjectVault::new(UnityVaultDeps {
        id: VaultId::from("unity:t".to_owned()),
        root_path: root.to_owned(),
        embedding: Rc::new(Stub),
        vector_store: Rc::new(Mem::default()),
        include_path: None,
        state_dir: None,
        db: sb_sqlite::Db::spawn().unwrap(),
        watch_backend: None,
    })
    .unwrap()
}

/// The context over every vault of the registry.
async fn context(registry: &VaultRegistry, message: &str, budget: f64) -> String {
    let vaults: Vec<Rc<dyn ProjectVault>> = registry
        .registered()
        .into_iter()
        .map(|v| Rc::new(ContractVault(v)) as Rc<dyn ProjectVault>)
        .collect();
    built(vaults, message, budget).await
}

async fn built(vaults: Vec<Rc<dyn ProjectVault>>, message: &str, budget: f64) -> String {
    build_vault_project_context(VaultProjectContextInput {
        vaults: Box::new(move || vaults.clone()),
        user_message: JsString::from(message),
        context_budget: Some(budget),
        focus_files: None,
    })
    .await
    .unwrap()
    .to_string_lossy()
}

#[test]
fn the_vault_context_holds_vault_backed_results() {
    let (_dir, root) = unity_mini();
    run(async move {
        let vault = unity(&root);
        vault.init().await.unwrap();
        let registry = VaultRegistry::new();
        registry.register(Rc::new(vault), None).unwrap();
        let text = context(&registry, "Player Move", 2000.0).await;
        assert!(text.contains("Player.cs"), "{text}");
        registry.dispose_all().await;
    })
    .unwrap();
}

#[test]
fn a_file_added_after_start_watch_is_picked_up() {
    let (_dir, root) = unity_mini();
    run(async move {
        let vault = unity(&root);
        vault.init().await.unwrap();
        let registry = VaultRegistry::new();
        registry.register(Rc::new(vault.clone()), None).unwrap();
        vault.clone().watch(Some(150.0)).await.unwrap();
        fs::write(
            format!("{root}/Assets/Scripts/Boss.cs"),
            "namespace Game { public class Boss : MonoBehaviour { public void Roar() {} } }",
        )
        .unwrap();
        let begun = Instant::now();
        let text = loop {
            sleep(50.0).await;
            let text = context(&registry, "Boss", 2000.0).await;
            if text.contains("Boss") || begun.elapsed().as_secs() >= 10 {
                break text;
            }
        };
        assert!(text.contains("Boss"), "{text}");
        vault.stop_watch().await;
        registry.dispose_all().await;
    })
    .unwrap();
}

/// A vault that records what it was asked and answers with one hit.
struct Asked(Rc<Cell<usize>>);

impl ProjectVault for Asked {
    fn id(&self) -> String {
        "a".to_owned()
    }

    fn query(
        &self,
        _: sb_contracts::vault::vault_interface::VaultQuery,
    ) -> LocalFuture<'static, Result<Vec<RenderHit>, sb_prompt::PromptError>> {
        self.0.set(self.0.get() + 1);
        Box::pin(async {
            Ok(vec![RenderHit {
                path: "Player.cs".to_owned(),
                content: JsString::from("class Player {}"),
                start_line: Some(1.0),
                end_line: Some(5.0),
            }])
        })
    }
}

#[test]
fn the_vault_context_asks_the_vault() {
    run(async {
        let asked = Rc::new(Cell::new(0));
        let vaults: Vec<Rc<dyn ProjectVault>> = vec![Rc::new(Asked(asked.clone()))];
        let text = built(vaults, "how does Player work", 2000.0).await;
        assert_eq!(asked.get(), 1);
        assert!(text.contains("Player.cs"), "{text}");
    })
    .unwrap();
}

#[test]
fn the_string_form_names_the_project_path() {
    let text = build_project_context("/some/path");
    assert!(text.contains("/some/path"));
    assert!(text.contains("Current Project"));
}
