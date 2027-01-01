//! `src/vault/vault-registry.test.ts` and `vault-registry-short-names.test.ts`. The two `query()`
//! cases belong to another unit.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultId, VaultKind, VaultQuery, VaultQueryResult, VaultStats,
    VaultSyncResult, VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_replay::TempDir;
use sb_retrieval::vault::vault_registry::{VaultFactory, VaultRegistry};

/// `symlinkSync`, on either system.
fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    sb_log::node_fs::symlink(
        target.as_ref().to_str().unwrap(),
        link.as_ref().to_str().unwrap(),
    )
}

type Vault = Rc<dyn IVault>;

/// `createFakeVault`.
struct Fake {
    id: String,
    root: String,
    disposed: Cell<usize>,
    dispose_fails: bool,
    /// Run inside `dispose`.
    on_dispose: RefCell<Option<Box<dyn Fn()>>>,
}

fn fake(id: &str, root: &str) -> Rc<Fake> {
    failing_or_not(id, root, false)
}

fn failing_or_not(id: &str, root: &str, dispose_fails: bool) -> Rc<Fake> {
    Rc::new(Fake {
        id: id.to_owned(),
        root: root.to_owned(),
        disposed: Cell::new(0),
        dispose_fails,
        on_dispose: RefCell::new(None),
    })
}

#[async_trait(?Send)]
impl IVault for Fake {
    fn id(&self) -> VaultId {
        self.id.as_str().into()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::parse("unity-project").unwrap()
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        unreachable!("the registry does not call sync")
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        unreachable!("query belongs to another unit")
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        unreachable!("the registry does not call stats")
    }
    async fn dispose(&self) -> Result<(), AppError> {
        self.disposed.set(self.disposed.get() + 1);
        if let Some(seen) = self.on_dispose.borrow().as_ref() {
            seen();
        }
        if self.dispose_fails {
            return Err(AppError::new("dispose exploded"));
        }
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(Vec::new())
    }
    async fn read_file(&self, _: &str) -> Result<String, AppError> {
        Ok("body".to_owned())
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
}

/// `toBe`: the same instance.
fn same(a: &Vault, b: &Rc<Fake>) -> bool {
    std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
}

fn assert_vaults(listed: &[Vault], expected: &[&Rc<Fake>]) {
    assert_eq!(listed.len(), expected.len());
    for (a, b) in listed.iter().zip(expected) {
        assert!(same(a, b));
    }
}

/// Makes a fake with a fixed id at the root asked for, and records each.
struct Factory {
    id: &'static str,
    allowed: Vec<String>,
    made: Rc<RefCell<Vec<Rc<Fake>>>>,
}

impl VaultFactory for Factory {
    fn create_vault(&self, root_path: String) -> LocalFuture<'static, Result<Vault, AppError>> {
        let vault = fake(self.id, &root_path);
        self.made.borrow_mut().push(vault.clone());
        Box::pin(async move { Ok(vault as Vault) })
    }

    fn allowed_root_paths(&self) -> Option<Vec<String>> {
        Some(self.allowed.clone())
    }
}

/// Sets a factory and gives the list of what it makes.
fn set_factory(
    registry: &VaultRegistry,
    id: &'static str,
    allowed: Vec<String>,
) -> Rc<RefCell<Vec<Rc<Fake>>>> {
    let made = Rc::new(RefCell::new(Vec::new()));
    registry.set_factory(Rc::new(Factory {
        id,
        allowed,
        made: made.clone(),
    }));
    made
}

fn register(registry: &VaultRegistry, vault: &Rc<Fake>) {
    registry.register(vault.clone(), None).unwrap();
}

fn run(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
}

/// The error of a `createAndRegister` that must fail.
async fn rejection(registry: &VaultRegistry, root: &str) -> String {
    match registry.create_and_register(root).await {
        Ok(vault) => panic!("made a vault at {}", vault.root_path()),
        Err(error) => error.message,
    }
}

const OUTSIDE: &str = "vault root is outside the allowed project roots";

#[test]
fn register_get_list_unregister_round_trips_and_listeners() {
    run(async {
        let registry = VaultRegistry::new();
        let heard: Rc<RefCell<Vec<Vault>>> = Rc::default();
        let log = heard.clone();
        let off = registry.on_register(Rc::new(move |vault| {
            log.borrow_mut().push(vault);
            Ok(())
        }));

        let a = fake("a", "/tmp/vault-a");
        register(&registry, &a);
        assert_vaults(&heard.borrow(), &[&a]);

        off();
        let b = fake("b", "/tmp/vault-b");
        register(&registry, &b);
        assert_eq!(heard.borrow().len(), 1);

        assert!(same(&registry.get("a").unwrap(), &a));
        assert_vaults(&registry.registered(), &[&a, &b]);

        registry.unregister("a");
        assert!(registry.get("a").is_none());
        assert_vaults(&registry.registered(), &[&b]);
    });
}

#[test]
fn resolve_vault_for_path_picks_the_longest_matching_root() {
    run(async {
        let root = TempDir::new().unwrap();
        fs::create_dir(root.join("inner")).unwrap();

        let registry = VaultRegistry::new();
        let outer = fake("outer", &root.path());
        let inner = fake("inner", &root.join("inner"));
        register(&registry, &outer);
        register(&registry, &inner);

        let found = |path: &str| registry.vault_for_path(path, None);
        assert!(same(&found(&root.join("inner/note.md")).unwrap(), &inner));
        assert!(same(&found(&root.join("other.md")).unwrap(), &outer));
        assert!(found("/definitely/unrelated/path.md").is_none());
    });
}

#[test]
fn create_and_register_enforces_the_allow_list() {
    run(async {
        let allowed = TempDir::new().unwrap();
        let project = sb_js::path::join(&[&allowed.path(), "proj"]);
        fs::create_dir(&project).unwrap();
        let outside = TempDir::new().unwrap();

        let registry = VaultRegistry::new();
        set_factory(&registry, "created", vec![allowed.path()]);

        let vault = registry.create_and_register(&project).await.unwrap();
        assert_eq!(vault.root_path(), project);
        assert!(
            registry
                .registered()
                .iter()
                .any(|v| std::ptr::addr_eq(Rc::as_ptr(v), Rc::as_ptr(&vault)))
        );

        assert_eq!(rejection(&registry, &outside.path()).await, OUTSIDE);
    });
}

#[test]
fn create_and_register_rejects_everything_when_the_allow_list_is_empty() {
    run(async {
        let dir = TempDir::new().unwrap();
        let registry = VaultRegistry::new();
        set_factory(&registry, "created", Vec::new());
        assert_eq!(rejection(&registry, &dir.path()).await, OUTSIDE);
    });
}

#[test]
fn create_and_register_returns_the_vault_already_registered_for_the_root() {
    run(async {
        let allowed = TempDir::new().unwrap();
        let registry = VaultRegistry::new();
        let made = set_factory(&registry, "generic:x", vec![allowed.path()]);

        let first = registry.create_and_register(&allowed.path()).await.unwrap();
        let second = registry.create_and_register(&allowed.path()).await.unwrap();

        assert!(std::ptr::addr_eq(Rc::as_ptr(&second), Rc::as_ptr(&first)));
        assert_eq!(made.borrow().len(), 1);
        assert_eq!(made.borrow()[0].disposed.get(), 0);
    });
}

#[test]
fn register_disposes_a_different_instance_it_replaces() {
    run(async {
        let registry = VaultRegistry::new();
        let older = fake("same", "/tmp/vault-same");
        let newer = fake("same", "/tmp/vault-same");
        register(&registry, &older);
        register(&registry, &older); // the same instance is not a replacement
        assert_eq!(older.disposed.get(), 0);

        register(&registry, &newer);
        assert_eq!(older.disposed.get(), 1);
        assert!(same(&registry.get("same").unwrap(), &newer));
    });
}

#[test]
fn create_and_register_rejects_when_no_factory_is_configured() {
    run(async {
        let dir = TempDir::new().unwrap();
        let registry = VaultRegistry::new();
        assert_eq!(
            rejection(&registry, &dir.path()).await,
            "vault factory unavailable"
        );
    });
}

// -- disposal -----------------------------------------------------------------------------------

#[test]
fn unregister_disposes_the_vault() {
    run(async {
        let registry = VaultRegistry::new();
        let vault = fake("leaky", "/tmp/vault-leaky");
        register(&registry, &vault);

        registry.unregister("leaky");

        sb_rt::sleep(20.0).await;
        assert_eq!(vault.disposed.get(), 1);
        assert!(registry.get("leaky").is_none());
    });
}

#[test]
fn dispose_all_disposes_every_vault_even_when_one_fails() {
    run(async {
        let registry = VaultRegistry::new();
        let first = fake("first", "/tmp/v-d1");
        let broken = failing_or_not("broken", "/tmp/v-d2", true);
        let last = fake("last", "/tmp/v-d3");
        register(&registry, &first);
        register(&registry, &broken);
        register(&registry, &last);

        registry.dispose_all().await;

        assert_eq!(first.disposed.get(), 1);
        assert_eq!(broken.disposed.get(), 1);
        assert_eq!(last.disposed.get(), 1);
        assert!(registry.registered().is_empty());
        assert!(registry.registered_ids().is_empty());
    });
}

#[test]
fn dispose_all_takes_each_vault_out_before_disposing_it() {
    run(async {
        let registry = VaultRegistry::new();
        let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
        let vault = fake("indexing", "/tmp/v-indexing");
        let (log, asked) = (seen.clone(), registry.clone());
        *vault.on_dispose.borrow_mut() = Some(Box::new(move || {
            log.borrow_mut().push(asked.get("indexing").is_some());
        }));
        register(&registry, &vault);

        registry.dispose_all().await;

        assert_eq!(vault.disposed.get(), 1);
        assert_eq!(*seen.borrow(), [false]);
    });
}

// -- a bare id ----------------------------------------------------------------------------------

#[test]
fn resolves_the_hash_without_its_kind_prefix_when_unambiguous() {
    run(async {
        let registry = VaultRegistry::new();
        register(&registry, &fake("unity:7d3e0b91", "/tmp/v-unity"));
        register(&registry, &fake("self:strada-brain", "/tmp/v-self"));
        let found = registry.resolve_requested("7d3e0b91").map(|v| v.id());
        assert_eq!(found, Some(VaultId::from("unity:7d3e0b91")));
    });
}

#[test]
fn refuses_an_ambiguous_bare_id() {
    run(async {
        let registry = VaultRegistry::new();
        register(&registry, &fake("unity:abc", "/tmp/v1"));
        register(&registry, &fake("generic:abc", "/tmp/v2"));
        assert!(registry.resolve_requested("abc").is_none());
        assert!(registry.resolve_requested("nope").is_none());
    });
}

// -- a second spelling of a root ----------------------------------------------------------------

/// The original mocks `realpathSync.native` to expand a Windows 8.3 short name. Here the short
/// name is a link to the long one, which the file system expands.
fn set_up() -> (TempDir, String, String) {
    let base = TempDir::new().unwrap();
    let long = base.join("project-with-a-long-name");
    fs::create_dir_all(format!("{long}/src")).unwrap();
    let short = base.join("PROJEC~1");
    // Windows may have given the folder this short name itself, which is then the real thing.
    if !cfg!(windows) || !std::path::Path::new(&short).exists() {
        symlink(&long, &short).unwrap();
    }
    (base, short, long)
}

#[test]
fn a_short_name_root_owns_the_files_named_in_the_long_spelling() {
    run(async {
        let (_base, short, long) = set_up();
        let registry = VaultRegistry::new();
        let vault = fake("unity:short", &short);
        register(&registry, &vault);

        let owned = |root: &str| {
            let found = registry.vault_for_path(&format!("{root}/src/a.ts"), None);
            assert!(found.is_some_and(|v| same(&v, &vault)), "{root}");
        };
        owned(&long);
        // Unlike the mock, the file system expands only what exists (in the original too), so
        // for this spelling the file is written.
        fs::write(format!("{long}/src/a.ts"), "").unwrap();
        owned(&short);
    });
}

#[test]
fn a_short_name_root_is_returned_for_the_long_spelling() {
    run(async {
        let (base, short, long) = set_up();
        let registry = VaultRegistry::new();
        let vault = fake("unity:short", &short);
        register(&registry, &vault);
        let made = set_factory(&registry, "generic:new", vec![base.path()]);

        let found = registry.create_and_register(&long).await.unwrap();
        assert!(same(&found, &vault));
        assert!(made.borrow().is_empty());
    });
}
