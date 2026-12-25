//! `config/config-catalog.ts`: what each configuration key is, for the dashboard.

mod rules;

use sb_js::json::Object;
use sb_js::locale_compare;
use sb_values::common::capability_contract::{
    ConfigCatalogEntry, ConfigCatalogSummary, ConfigTier,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigDescriptor {
    pub category: &'static str,
    pub tier: ConfigTier,
    pub description: &'static str,
}

fn descriptor(&(_, category, tier, description): &rules::Rule) -> ConfigDescriptor {
    ConfigDescriptor {
        category,
        tier,
        description,
    }
}

/// The exact rule for `key`, else the first prefix rule, else `System`.
pub fn describe_config_entry(key: &str) -> ConfigDescriptor {
    rules::EXACT_RULES
        .iter()
        .find(|(exact, ..)| *exact == key)
        .or_else(|| {
            rules::PREFIX_RULES
                .iter()
                .find(|(prefix, ..)| key.starts_with(prefix))
        })
        .map_or(
            ConfigDescriptor {
                category: "System",
                tier: ConfigTier::Advanced,
                description: "General runtime configuration.",
            },
            descriptor,
        )
}

/// One entry for each property of `config`, in the order `localeCompare` puts the keys.
pub fn build_config_catalog_entries(config: &Object) -> Vec<ConfigCatalogEntry> {
    let mut entries: Vec<ConfigCatalogEntry> = config
        .iter()
        .map(|(key, value)| {
            let key = key.to_string_lossy();
            let found = describe_config_entry(&key);
            ConfigCatalogEntry {
                key,
                value: value.clone(),
                category: found.category.to_owned(),
                tier: found.tier,
                description: found.description.to_owned(),
            }
        })
        .collect();
    entries.sort_by(|a, b| locale_compare(&a.key, &b.key));
    entries
}

pub fn summarize_config_catalog(entries: &[ConfigCatalogEntry]) -> ConfigCatalogSummary {
    let mut summary = ConfigCatalogSummary {
        core: 0.0,
        advanced: 0.0,
        experimental: 0.0,
    };
    for entry in entries {
        *match entry.tier {
            ConfigTier::Core => &mut summary.core,
            ConfigTier::Advanced => &mut summary.advanced,
            ConfigTier::Experimental => &mut summary.experimental,
        } += 1.0;
    }
    summary
}
