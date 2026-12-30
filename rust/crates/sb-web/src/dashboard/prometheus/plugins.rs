//! Owner list W10-31: `strada_plugins_loaded`, a count the product never supplies.

use std::rc::Rc;

use super::super::plugins_stats::GetPluginsStats;
use super::registry::{Kind, Metric, Scalar};

pub struct PluginsLoaded {
    gauge: Rc<Scalar>,
    stats: Option<GetPluginsStats>,
}

impl PluginsLoaded {
    pub fn register(registry: &mut Vec<Metric>, stats: Option<GetPluginsStats>) -> Self {
        let gauge = Scalar::new(
            Kind::Gauge,
            "strada_plugins_loaded",
            "Number of loaded plugins",
            false,
        );
        registry.push(Metric::Scalar(gauge.clone()));
        Self { gauge, stats }
    }

    pub fn update(&self) {
        if let Some(stats) = self.stats.as_ref().and_then(|stats| stats()) {
            self.gauge.set(&[], stats.loaded);
        }
    }
}
