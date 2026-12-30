//! `vault/vault-registry.ts`. `VaultInitState` is in `sb-contracts`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::{IVault, VaultId};
use sb_contracts::vault::vault_registry::{VaultInitState, VaultInitStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, all, start};
use sb_security::vault::path_policy::canonical_vault_path;

use super::node;
use super::path_policy::{
    is_vault_root_allowed, redact_paths_in_message, resolve_existing_vault_root,
};

/// Makes the vault of a root.
pub trait VaultFactory {
    fn create_vault(
        &self,
        root_path: String,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>>;

    /// `allowedRootPaths?`.
    fn allowed_root_paths(&self) -> Option<Vec<String>> {
        None
    }
}

/// Told of every registration.
pub type RegisterListener = Rc<dyn Fn(Rc<dyn IVault>) -> Result<(), AppError>>;

/// In UTF-16 code units.
const MAX_INIT_ERROR_CHARS: i64 = 200;

fn same(a: &Rc<dyn IVault>, b: &Rc<dyn IVault>) -> bool {
    std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
}

/// `void v.dispose().catch(() => undefined)`.
fn dispose_and_forget(vault: Rc<dyn IVault>) {
    start(async move {
        let _ = vault.dispose().await;
    });
}

/// `Map.set`: a key that is there keeps its place.
fn set<V>(map: &mut LinkedHashMap<String, V>, key: String, value: V) {
    match map.get_mut(&key) {
        Some(slot) => *slot = value,
        None => {
            map.insert(key, value);
        }
    }
}

/// The set of listeners: each has a number that only grows, which is its place.
#[derive(Default)]
struct Listeners {
    all: RefCell<Vec<(u64, RegisterListener)>>,
    next: Cell<u64>,
}

impl Listeners {
    fn add(&self, listener: RegisterListener) {
        let mut all = self.all.borrow_mut();
        if !all.iter().any(|(_, l)| Rc::ptr_eq(l, &listener)) {
            let id = self.next.get() + 1;
            self.next.set(id);
            all.push((id, listener));
        }
    }

    fn remove(&self, listener: &RegisterListener) {
        self.all
            .borrow_mut()
            .retain(|(_, l)| !Rc::ptr_eq(l, listener));
    }

    /// Iterates the live set: a listener added during the walk is called too.
    fn notify(&self, vault: &Rc<dyn IVault>) -> Result<(), AppError> {
        let mut after = 0;
        loop {
            let next = self
                .all
                .borrow()
                .iter()
                .find(|(id, _)| *id > after)
                .map(|(id, l)| (*id, l.clone()));
            let Some((id, listener)) = next else {
                return Ok(());
            };
            after = id;
            listener(vault.clone())?;
        }
    }
}

#[derive(Default)]
struct State {
    vaults: LinkedHashMap<VaultId, Rc<dyn IVault>>,
    factory: Option<Rc<dyn VaultFactory>>,
    /// The real path of each root, by the root as given.
    root_realpaths: LinkedHashMap<String, String>,
    init_states: LinkedHashMap<VaultId, VaultInitState>,
    /// Names given at registration, held in memory only.
    names: LinkedHashMap<VaultId, String>,
}

#[derive(Default)]
struct Inner {
    state: RefCell<State>,
    listeners: Listeners,
    pending_registrations: std::rc::Rc<RefCell<std::collections::HashSet<String>>>,
}

/// `VaultRegistry`. Clones are one registry.
#[derive(Clone, Default)]
pub struct VaultRegistry(Rc<Inner>);

impl VaultRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The ids a `POST /api/vaults` is registering, which the vault routes keep per registry.
    pub fn pending_registrations(&self) -> Rc<RefCell<std::collections::HashSet<String>>> {
        self.0.pending_registrations.clone()
    }

    fn set_init_state(&self, id: VaultId, state: VaultInitState) {
        set(&mut self.0.state.borrow_mut().init_states, id, state);
    }

    pub fn init_state(&self, id: &str) -> Option<VaultInitState> {
        self.0.state.borrow().init_states.get(id).cloned()
    }

    /// Follows an init that nobody else awaits. Its error is redacted and capped, safe to show.
    pub fn track_init(&self, vault: &Rc<dyn IVault>, init: Task<Result<(), AppError>>) {
        let id = vault.id();
        self.set_init_state(
            id,
            VaultInitState {
                status: VaultInitStatus::Indexing,
                error: None,
            },
        );
        let (registry, vault) = (self.clone(), vault.clone());
        start(async move {
            let state = match init.await {
                Ok(()) => VaultInitState {
                    status: VaultInitStatus::Ready,
                    error: None,
                },
                Err(error) => {
                    let safe = redact_paths_in_message(&error.message, &vault.root_path(), None);
                    VaultInitState {
                        status: VaultInitStatus::Error,
                        error: Some(
                            sb_js::slice16(&safe, 0, Some(MAX_INIT_ERROR_CHARS)).into_owned(),
                        ),
                    }
                }
            };
            registry.set_init_state(vault.id(), state);
        });
    }

    /// `register(v, name?)`. Another instance under the id is disposed.
    pub fn register(&self, v: Rc<dyn IVault>, name: Option<&str>) -> Result<(), AppError> {
        let id = v.id();
        let previous = self.0.state.borrow().vaults.get(&id).cloned();
        if let Some(previous) = previous
            && !same(&previous, &v)
        {
            self.0
                .state
                .borrow_mut()
                .root_realpaths
                .remove(&previous.root_path());
            dispose_and_forget(previous);
        }
        set(&mut self.0.state.borrow_mut().vaults, v.id(), v.clone());
        let root = v.root_path();
        let real = canonical_vault_path(&root);
        {
            let mut state = self.0.state.borrow_mut();
            set(&mut state.root_realpaths, root, real);
            if let Some(name) = name {
                set(&mut state.names, v.id(), name.to_owned());
            }
        }
        self.0.listeners.notify(&v)
    }

    pub fn name(&self, id: &str) -> Option<String> {
        self.0.state.borrow().names.get(id).cloned()
    }

    /// Gives the function that removes the listener.
    pub fn on_register(&self, listener: RegisterListener) -> Box<dyn Fn()> {
        self.0.listeners.add(listener.clone());
        let inner = self.0.clone();
        Box::new(move || inner.listeners.remove(&listener))
    }

    pub fn set_factory(&self, factory: Rc<dyn VaultFactory>) {
        self.0.state.borrow_mut().factory = Some(factory);
    }

    fn factory(&self) -> Result<Rc<dyn VaultFactory>, AppError> {
        self.0
            .state
            .borrow()
            .factory
            .clone()
            .ok_or_else(|| AppError::new("vault factory unavailable"))
    }

    pub async fn create_and_register(&self, root_path: &str) -> Result<Rc<dyn IVault>, AppError> {
        self.factory()?;
        let requested = root_path.to_owned();
        let root = start(async move { resolve_existing_vault_root(&requested).await })
            .await
            .map_err(AppError::new)?;
        let allowed = self.factory()?.allowed_root_paths().unwrap_or_default();
        let outside = || AppError::new("vault root is outside the allowed project roots");
        if allowed.is_empty() {
            return Err(outside());
        }
        let real = root.clone();
        if !start(async move { is_vault_root_allowed(&real, &allowed).await }).await {
            return Err(outside());
        }
        // One vault to a root: another would open the index a second time.
        if let Some(existing) = self.find_by_real_root(&root) {
            return Ok(existing);
        }
        let vault = start(self.factory()?.create_vault(root)).await?;
        self.register(vault.clone(), None)?;
        Ok(vault)
    }

    fn real_root_of(&self, vault: &Rc<dyn IVault>) -> String {
        let root = vault.root_path();
        let cached = self.0.state.borrow().root_realpaths.get(&root).cloned();
        cached.unwrap_or_else(|| canonical_vault_path(&root))
    }

    fn find_by_real_root(&self, real_root: &str) -> Option<Rc<dyn IVault>> {
        self.all_vaults()
            .into_iter()
            .find(|v| self.real_root_of(v) == real_root)
    }

    fn all_vaults(&self) -> Vec<Rc<dyn IVault>> {
        self.0.state.borrow().vaults.values().cloned().collect()
    }

    /// Takes the vault out and disposes it.
    pub fn unregister(&self, id: &str) {
        let v = self.0.state.borrow().vaults.get(id).cloned();
        let root = v.as_ref().map(|v| v.root_path());
        {
            let mut state = self.0.state.borrow_mut();
            if let Some(root) = root {
                state.root_realpaths.remove(&root);
            }
            state.vaults.remove(id);
            state.init_states.remove(id);
            state.names.remove(id);
        }
        if let Some(v) = v {
            dispose_and_forget(v);
        }
    }

    pub fn get(&self, id: &str) -> Option<Rc<dyn IVault>> {
        self.0.state.borrow().vaults.get(id).cloned()
    }

    /// The vault a caller meant: the exact id, else the only one of that kind, of that id
    /// prefix, of that id suffix, or of that name (case ignored).
    pub fn resolve_requested(&self, requested: &str) -> Option<Rc<dyn IVault>> {
        if let Some(exact) = self.get(requested) {
            return Some(exact);
        }
        let all = self.all_vaults();
        let only = |wanted: &dyn Fn(&Rc<dyn IVault>) -> bool| {
            let mut found = all.iter().filter(|v| wanted(v));
            let first = found.next();
            found.next().is_none().then_some(first).flatten().cloned()
        };
        let count =
            |wanted: &dyn Fn(&Rc<dyn IVault>) -> bool| all.iter().filter(|v| wanted(v)).count();
        let by_kind = |v: &Rc<dyn IVault>| v.kind().as_str() == requested;
        if count(&by_kind) == 1 {
            return only(&by_kind);
        }
        let prefix = format!("{requested}:");
        let by_prefix = |v: &Rc<dyn IVault>| v.id().starts_with(&prefix);
        if count(&by_prefix) == 1 {
            return only(&by_prefix);
        }
        // A bare hash, as copied from a log line without its kind.
        let suffix = format!(":{requested}");
        let by_suffix = |v: &Rc<dyn IVault>| v.id().ends_with(&suffix);
        if count(&by_suffix) == 1 {
            return only(&by_suffix);
        }
        let wanted = sb_js::to_lower_case(requested);
        only(&|v: &Rc<dyn IVault>| {
            self.name(&v.id())
                .is_some_and(|n| sb_js::to_lower_case(&n) == wanted)
        })
    }

    pub fn registered_ids(&self) -> Vec<VaultId> {
        self.0.state.borrow().vaults.keys().cloned().collect()
    }

    pub fn registered(&self) -> Vec<Rc<dyn IVault>> {
        self.all_vaults()
    }

    /// The vault whose root holds the path, the longest root when several do. Roots and the path
    /// are compared as the file system spells them.
    pub fn vault_for_path(
        &self,
        abs_or_rel_path: &str,
        cwd: Option<&str>,
    ) -> Option<Rc<dyn IVault>> {
        let resolved = if node::is_absolute(abs_or_rel_path) {
            abs_or_rel_path.to_owned()
        } else {
            let base = cwd.map_or_else(node::cwd, str::to_owned);
            node::resolve(&[&base, abs_or_rel_path])
        };
        let with_sep = |mut path: String| {
            if !path.ends_with(node::SEP) {
                path.push(node::SEP);
            }
            path
        };
        let candidate = with_sep(canonical_vault_path(&resolved));
        let mut best = None;
        let mut best_len = 0;
        for v in self.all_vaults() {
            let root = with_sep(self.real_root_of(&v));
            if candidate.starts_with(&root) && sb_js::len16(&root) > best_len {
                best_len = sb_js::len16(&root);
                best = Some(v);
            }
        }
        best
    }

    /// Disposes every vault, one that fails only with a warning, and clears the registry.
    pub async fn dispose_all(&self) {
        // Out of the map first: a dispose waits for a background index, whose continuation
        // asks the registry whether the vault is still here.
        let vaults = self.all_vaults();
        self.0.state.borrow_mut().vaults.clear();
        let disposing = vaults
            .iter()
            .map(|v| {
                let v = v.clone();
                start(async move { v.dispose().await })
            })
            .collect();
        let settled = all(disposing).await;
        for (vault, result) in vaults.iter().zip(settled) {
            if let Err(error) = result {
                let mut meta = Meta::new();
                meta.insert("vaultId", vault.id());
                meta.insert("err", error.message);
                let _ = get_logger_safe().warn(
                    "[VaultRegistry] vault dispose failed during shutdown",
                    Some(meta),
                );
            }
        }
        {
            let mut state = self.0.state.borrow_mut();
            state.vaults.clear();
            state.root_realpaths.clear();
            state.names.clear();
            state.init_states.clear();
        }
        self.0.listeners.all.borrow_mut().clear();
    }
}

#[async_trait::async_trait(?Send)]
impl VaultDirectory for VaultRegistry {
    fn get_init_state(&self, id: String) -> Result<Option<VaultInitState>, AppError> {
        Ok(self.init_state(&id))
    }

    fn resolve(&self, requested: String) -> Result<Option<Rc<dyn IVault>>, AppError> {
        Ok(self.resolve_requested(&requested))
    }

    fn ids(&self) -> Result<Vec<String>, AppError> {
        Ok(self.registered_ids())
    }

    fn list(&self) -> Result<Vec<Rc<dyn IVault>>, AppError> {
        Ok(self.registered())
    }

    fn resolve_vault_for_path(
        &self,
        abs_or_rel_path: String,
        cwd: Option<String>,
    ) -> Result<Option<Rc<dyn IVault>>, AppError> {
        Ok(self.vault_for_path(&abs_or_rel_path, cwd.as_deref()))
    }
}
