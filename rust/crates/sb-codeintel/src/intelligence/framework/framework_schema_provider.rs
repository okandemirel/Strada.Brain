//! `intelligence/framework/framework-schema-provider.ts`: the live Core API for the tools, with
//! the static `STRADA_API` where the store has nothing.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::{JsString, to_lower_case};

use super::framework_store::{FrameworkKnowledgeStore, StoreError};
use super::framework_types::{FrameworkApiSnapshot, FrameworkSourceBinding};
use super::text::remove_first;
use crate::intelligence::strada_drift_validator::{api, texts};

type Cached = Option<Option<Rc<FrameworkApiSnapshot>>>;

pub struct FrameworkSchemaProvider {
    store: Rc<FrameworkKnowledgeStore>,
    source_binding: Option<FrameworkSourceBinding>,
    cached: RefCell<Cached>,
}

impl FrameworkSchemaProvider {
    /// `source_binding` names this project and the trees it resolved.
    pub fn new(
        store: Rc<FrameworkKnowledgeStore>,
        source_binding: Option<FrameworkSourceBinding>,
    ) -> Self {
        Self {
            store,
            source_binding,
            cached: RefCell::new(None),
        }
    }

    /// Forgets the snapshot read. Call after a sync.
    pub fn invalidate_cache(&self) {
        *self.cached.borrow_mut() = None;
    }

    fn core_snapshot(&self) -> Result<Option<Rc<FrameworkApiSnapshot>>, StoreError> {
        if let Some(cached) = self.cached.borrow().as_ref() {
            return Ok(cached.clone());
        }
        let snapshot = match &self.source_binding {
            Some(binding) => self.store.get_project_snapshot("core", binding)?,
            None => self.store.get_latest_snapshot("core", None)?,
        }
        .map(Rc::new);
        *self.cached.borrow_mut() = Some(snapshot.clone());
        Ok(snapshot)
    }

    /// The system base classes, for the tool that creates systems.
    ///
    /// # Errors
    ///
    /// What reading the store throws.
    pub fn get_system_base_classes(&self) -> Result<Vec<JsString>, StoreError> {
        let fallback = || api(&["baseClasses", "systems"]).map(|v| texts(&v));
        let Some(snapshot) = self.core_snapshot()? else {
            return Ok(fallback()?);
        };
        let suffix: Vec<u16> = "SystemBase".encode_utf16().collect();
        let prefix: Vec<u16> = "BurstSystem".encode_utf16().collect();
        let bases: Vec<JsString> = snapshot
            .classes
            .iter()
            .filter(|c| {
                c.is_abstract
                    && (c.name.units().ends_with(&suffix) || c.name.units().starts_with(&prefix))
            })
            .map(|c| c.name.clone())
            .collect();
        Ok(if bases.is_empty() { fallback()? } else { bases })
    }

    /// The `BurstSystem` generic variants.
    ///
    /// # Errors
    ///
    /// What reading the store throws.
    pub fn get_burst_system_variants(&self) -> Result<Vec<JsString>, StoreError> {
        let fallback = || api(&["baseClasses", "burstSystemVariants"]).map(|v| texts(&v));
        let Some(snapshot) = self.core_snapshot()? else {
            return Ok(fallback()?);
        };
        let prefix: Vec<u16> = "BurstSystem<".encode_utf16().collect();
        let variants: Vec<JsString> = snapshot
            .classes
            .iter()
            .filter(|c| c.name.units().starts_with(&prefix))
            .map(|c| c.name.clone())
            .collect();
        Ok(if variants.is_empty() {
            fallback()?
        } else {
            variants
        })
    }

    /// The pattern base classes (Controller, Service, View, Model, …).
    ///
    /// # Errors
    ///
    /// What reading the store throws.
    pub fn get_pattern_base_classes(&self) -> Result<Vec<JsString>, StoreError> {
        let fallback = || api(&["baseClasses", "patterns"]).map(|v| texts(&v));
        let Some(snapshot) = self.core_snapshot()? else {
            return Ok(fallback()?);
        };
        let mut names = Vec::new();
        for pattern in fallback()? {
            names.push(remove_first("<.*>", &pattern)?);
        }
        let mut found = Vec::new();
        for class in &snapshot.classes {
            if names.contains(&remove_first("<.*>", &class.name)?) {
                found.push(class.name.clone());
            }
        }
        Ok(if found.is_empty() { fallback()? } else { found })
    }

    /// The name of the component interface.
    ///
    /// # Errors
    ///
    /// What reading the store throws.
    pub fn get_component_interface(&self) -> Result<JsString, StoreError> {
        let fallback = || -> Result<JsString, StoreError> {
            Ok(api(&["componentApi", "interface"])?
                .as_str()
                .cloned()
                .unwrap_or_default())
        };
        let Some(snapshot) = self.core_snapshot()? else {
            return fallback();
        };
        let wanted = JsString::from("IComponent");
        match snapshot.interfaces.iter().find(|i| i.name == wanted) {
            Some(found) => Ok(found.name.clone()),
            None => fallback(),
        }
    }

    /// The namespaces, each under the last part of its name in lower case.
    ///
    /// # Errors
    ///
    /// What reading the store throws.
    pub fn get_namespaces(&self) -> Result<Object, StoreError> {
        let Some(snapshot) = self.core_snapshot()? else {
            return Ok(match api(&["namespaces"])? {
                Value::Object(ref namespaces) => namespaces.clone(),
                _ => Object::new(),
            });
        };
        let mut result = Object::new();
        for namespace in &snapshot.namespaces {
            let text = namespace.to_string_lossy();
            let key = to_lower_case(text.rsplit('.').next().unwrap_or(&text));
            // Setting `__proto__` to a text makes no property.
            if key != "__proto__" {
                result.insert(key.as_str(), namespace.clone());
            }
        }
        Ok(result)
    }
}

thread_local! {
    static PROVIDER: RefCell<Option<Rc<FrameworkSchemaProvider>>> = const { RefCell::new(None) };
}

/// The provider of the process, once one was made.
pub fn get_framework_schema_provider() -> Option<Rc<FrameworkSchemaProvider>> {
    PROVIDER.with_borrow(Clone::clone)
}

/// Makes the provider of the process. Called at boot.
pub fn initialize_framework_schema_provider(
    store: Rc<FrameworkKnowledgeStore>,
    source_binding: Option<FrameworkSourceBinding>,
) {
    PROVIDER.set(Some(Rc::new(FrameworkSchemaProvider::new(
        store,
        source_binding,
    ))));
}
