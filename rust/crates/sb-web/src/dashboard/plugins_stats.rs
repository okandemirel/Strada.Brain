//! Owner list W10-31: the plugin count both servers publish and nothing fills.
//! `getPluginsStats?: () => { loaded: number; directories: string[] } | undefined`.

use std::rc::Rc;

use sb_js::json::{Object, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct PluginsStats {
    pub loaded: f64,
    pub directories: Vec<String>,
}

pub type GetPluginsStats = Rc<dyn Fn() -> Option<PluginsStats>>;

impl PluginsStats {
    pub fn to_value(&self) -> Value {
        let directories = self.directories.iter().map(|d| Value::from(d.as_str()));
        let mut out = Object::new();
        out.insert("loaded", self.loaded);
        out.insert("directories", Value::Array(directories.collect()));
        Value::Object(out)
    }
}
