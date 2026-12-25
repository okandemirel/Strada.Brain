//! `skills/skill-env-injector.ts`: per-skill environment variables as overlays, so that removing
//! one owner recomputes each variable from those that remain, whatever the removal order.

use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::DepthGuard;
use sb_js::json::{Object, Value};
use sb_js::template_string;

use crate::env::ProcessEnv;
use crate::error::SkillError;

struct VariableState {
    /// The value before the first owner touched it; `None` = not set.
    original: Option<String>,
    /// `(owner, value)` in injection order; the last one is what shows.
    overlays: Vec<(String, String)>,
}

pub struct SkillEnvInjector {
    env: Rc<ProcessEnv>,
    variables: LinkedHashMap<String, VariableState>,
    /// Owner to the keys it overlays, in injection order.
    owners: LinkedHashMap<String, Vec<String>>,
}

impl SkillEnvInjector {
    pub fn new(env: Rc<ProcessEnv>) -> Self {
        SkillEnvInjector {
            env,
            variables: LinkedHashMap::new(),
            owners: LinkedHashMap::new(),
        }
    }

    /// Overlays `env` for `owner`, replacing what that owner had before. A value that is not
    /// text is set as `process.env` would stringify it.
    pub fn inject(&mut self, owner: &str, env: &Object) -> Result<(), SkillError> {
        if self.owners.contains_key(owner) {
            self.restore(owner);
        }
        let mut keys = Vec::new();
        for (key, value) in env.iter() {
            let key = key.to_string_lossy();
            let value = env_text(value)?;
            let state = self
                .variables
                .entry(key.clone())
                .or_insert_with(|| VariableState {
                    original: self.env.get(&key),
                    overlays: Vec::new(),
                });
            state.overlays.push((owner.to_owned(), value.clone()));
            self.env.set(&key, &value);
            keys.push(key);
        }
        self.owners.insert(owner.to_owned(), keys);
        Ok(())
    }

    /// Removes `owner`'s overlays; a variable with none left goes back to what it was.
    pub fn restore(&mut self, owner: &str) {
        let Some(keys) = self.owners.get(owner) else {
            return;
        };
        for key in keys.clone() {
            let Some(state) = self.variables.get_mut(&key) else {
                continue;
            };
            state.overlays.retain(|(o, _)| o != owner);
            if let Some((_, value)) = state.overlays.last() {
                self.env.set(&key, value);
                continue;
            }
            match &state.original {
                Some(original) => self.env.set(&key, original),
                None => self.env.remove(&key),
            }
            self.variables.remove(&key);
        }
        self.owners.remove(owner);
    }

    /// Whether `owner` has variables injected.
    pub fn has_snapshot(&self, owner: &str) -> bool {
        self.owners.contains_key(owner)
    }
}

fn env_text(value: &Value) -> Result<String, SkillError> {
    Ok(template_string(value, &mut DepthGuard::new(2000))?)
}
