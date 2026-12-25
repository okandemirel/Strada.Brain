//! `config/config-catalog.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_config::config::config_catalog::{
    build_config_catalog_entries, describe_config_entry, summarize_config_catalog,
};
use sb_js::json::{self, Object, Value};
use sb_values::common::capability_contract::{ConfigCatalogSummary, ConfigTier};

fn config(text: &str) -> Object {
    json::parse(text).unwrap().as_object().unwrap().clone()
}

fn summary(text: &str) -> ConfigCatalogSummary {
    summarize_config_catalog(&build_config_catalog_entries(&config(text)))
}

fn counts(core: f64, advanced: f64, experimental: f64) -> ConfigCatalogSummary {
    ConfigCatalogSummary {
        core,
        advanced,
        experimental,
    }
}

fn is(key: &str, category: Option<&str>, tier: ConfigTier) {
    let found = describe_config_entry(key);
    if let Some(category) = category {
        assert_eq!(found.category, category);
    }
    assert_eq!(found.tier, tier);
}

#[test]
fn returns_category_core_and_tier_core_for_exact_key_unityprojectpath() {
    is("unityProjectPath", Some("Core"), ConfigTier::Core);
}

#[test]
fn returns_category_security_and_tier_core_for_exact_key_security_readonlymode() {
    is("security.readOnlyMode", Some("Security"), ConfigTier::Core);
}

#[test]
fn returns_category_security_and_tier_core_for_exact_key_security_requireeditconfirmation() {
    is(
        "security.requireEditConfirmation",
        Some("Security"),
        ConfigTier::Core,
    );
}

#[test]
fn returns_category_operations_and_tier_advanced_for_exact_key_loglevel() {
    is("logLevel", Some("Operations"), ConfigTier::Advanced);
}

#[test]
fn returns_category_operations_and_tier_advanced_for_exact_key_logfile() {
    is("logFile", Some("Operations"), ConfigTier::Advanced);
}

#[test]
fn returns_category_channels_and_tier_experimental_for_prefix_key_telegram_bottoken() {
    is(
        "telegram.botToken",
        Some("Channels"),
        ConfigTier::Experimental,
    );
}

#[test]
fn returns_category_knowledge_and_tier_advanced_for_prefix_key_memory_dbpath() {
    is("memory.dbPath", Some("Knowledge"), ConfigTier::Advanced);
}

#[test]
fn returns_category_multi_agent_and_tier_experimental_for_prefix_key_agent_maxconcurrent() {
    is(
        "agent.maxConcurrent",
        Some("Multi-Agent"),
        ConfigTier::Experimental,
    );
}

#[test]
fn returns_category_multi_agent_and_tier_experimental_for_prefix_key_delegation_maxdepth() {
    is(
        "delegation.maxDepth",
        Some("Multi-Agent"),
        ConfigTier::Experimental,
    );
}

#[test]
fn returns_category_system_and_tier_advanced_for_unknown_key_someunknownkey() {
    is("someUnknownKey", Some("System"), ConfigTier::Advanced);
}

#[test]
fn returns_category_system_and_tier_advanced_for_unknown_key_xyz_randomfield() {
    is("xyz.randomField", Some("System"), ConfigTier::Advanced);
}

#[test]
fn dashboard_enabled_exact_rule_wins_over_dashboard_prefix_rule_tier_is_core_not_advanced() {
    is("dashboard.enabled", Some("Core"), ConfigTier::Core);
}

#[test]
fn dashboard_port_falls_through_to_prefix_rule_tier_is_advanced_and_category_operations() {
    is("dashboard.port", Some("Operations"), ConfigTier::Advanced);
}

#[test]
fn returns_tier_core_for_exact_key_providerchain() {
    is("providerChain", None, ConfigTier::Core);
}

#[test]
fn returns_tier_core_for_exact_key_language() {
    is("language", None, ConfigTier::Core);
}

#[test]
fn returns_tier_core_for_exact_key_streamingenabled() {
    is("streamingEnabled", None, ConfigTier::Core);
}

#[test]
fn returns_tier_core_for_exact_key_shellenabled() {
    is("shellEnabled", None, ConfigTier::Core);
}

#[test]
fn returns_category_core_and_tier_core_for_exact_key_web_port() {
    is("web.port", Some("Core"), ConfigTier::Core);
}

#[test]
fn returns_category_channels_and_tier_experimental_for_discord_guildid() {
    is(
        "discord.guildId",
        Some("Channels"),
        ConfigTier::Experimental,
    );
}

#[test]
fn returns_category_multi_agent_and_tier_experimental_for_deployment_target() {
    is(
        "deployment.target",
        Some("Deployment"),
        ConfigTier::Experimental,
    );
}

#[test]
fn returns_category_knowledge_and_tier_advanced_for_rag_chunksize() {
    is("rag.chunkSize", Some("Knowledge"), ConfigTier::Advanced);
}
#[test]
fn returns_empty_array_for_empty_config() {
    assert!(build_config_catalog_entries(&config("{}")).is_empty());
}

#[test]
fn returns_entries_with_correct_tier_and_category_for_known_keys() {
    let entries = build_config_catalog_entries(&config(
        r#"{"unityProjectPath":"/path/to/unity","logLevel":"info"}"#,
    ));
    assert_eq!(entries.len(), 2);
    let find = |key: &str| entries.iter().find(|e| e.key == key).unwrap();
    assert_eq!(find("unityProjectPath").category, "Core");
    assert_eq!(find("unityProjectPath").tier, ConfigTier::Core);
    assert_eq!(find("logLevel").category, "Operations");
    assert_eq!(find("logLevel").tier, ConfigTier::Advanced);
}

#[test]
fn returns_tier_advanced_and_category_system_for_unknown_key() {
    let entries = build_config_catalog_entries(&config(r#"{"unknownSetting":"value"}"#));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tier, ConfigTier::Advanced);
    assert_eq!(entries[0].category, "System");
}

fn value_of(text: &str) -> Value {
    build_config_catalog_entries(&config(text))[0].value.clone()
}

#[test]
fn preserves_the_value_as_is_for_string() {
    assert_eq!(value_of(r#"{"logLevel":"debug"}"#), Value::from("debug"));
}

#[test]
fn preserves_the_value_as_is_for_boolean() {
    assert_eq!(
        value_of(r#"{"streamingEnabled":false}"#),
        Value::Bool(false)
    );
}

#[test]
fn preserves_the_value_as_is_for_object() {
    let object = json::parse(r#"{"nested":{"a":1}}"#).unwrap();
    assert_eq!(value_of(r#"{"someObj":{"nested":{"a":1}}}"#), object);
}

#[test]
fn preserves_the_value_as_is_for_null() {
    assert_eq!(value_of(r#"{"nullKey":null}"#), Value::Null);
}

#[test]
fn preserves_the_value_as_is_for_number() {
    assert_eq!(value_of(r#"{"web.port":3000}"#), Value::Number(3000.0));
}

fn keys(text: &str) -> Vec<String> {
    let entries = build_config_catalog_entries(&config(text));
    entries.into_iter().map(|e| e.key).collect()
}

#[test]
fn sorts_entries_alphabetically_by_key() {
    assert_eq!(
        keys(r#"{"zebra":"z","apple":"a","mango":"m"}"#),
        ["apple", "mango", "zebra"]
    );
}

#[test]
fn sorts_entries_correctly_when_keys_have_dotted_paths_mixed_with_plain_keys() {
    assert_eq!(
        keys(r#"{"telegram.botToken":"tok","logLevel":"info","agent.maxConcurrent":4}"#),
        ["agent.maxConcurrent", "logLevel", "telegram.botToken"]
    );
}

#[test]
fn each_entry_includes_key_value_category_tier_and_description_fields() {
    let entries = build_config_catalog_entries(&config(r#"{"language":"en"}"#));
    let entry = &entries[0];
    assert_eq!(entry.key, "language");
    assert_eq!(entry.value, Value::from("en"));
    assert!(!entry.category.is_empty());
    assert_eq!(entry.tier, ConfigTier::Core);
    assert!(!entry.description.is_empty());
}

#[test]
fn prefix_rule_experimental_applies_correctly_inside_build_config_catalog_entries() {
    let entries = build_config_catalog_entries(&config(r#"{"telegram.chatId":"123"}"#));
    assert_eq!(entries[0].tier, ConfigTier::Experimental);
    assert_eq!(entries[0].category, "Channels");
}

#[test]
fn exact_rule_takes_priority_over_prefix_inside_build_config_catalog_entries() {
    let entries = build_config_catalog_entries(&config(r#"{"dashboard.enabled":true}"#));
    assert_eq!(entries[0].tier, ConfigTier::Core);
}

#[test]
fn returns_all_zero_summary_for_empty_array() {
    assert_eq!(summarize_config_catalog(&[]), counts(0.0, 0.0, 0.0));
}

#[test]
fn counts_a_single_core_entry_correctly() {
    assert_eq!(
        summary(r#"{"unityProjectPath":"/path"}"#),
        counts(1.0, 0.0, 0.0)
    );
}

#[test]
fn counts_a_single_advanced_entry_correctly() {
    assert_eq!(summary(r#"{"logLevel":"info"}"#), counts(0.0, 1.0, 0.0));
}

#[test]
fn counts_a_single_experimental_entry_correctly() {
    assert_eq!(
        summary(r#"{"telegram.botToken":"tok"}"#),
        counts(0.0, 0.0, 1.0)
    );
}

#[test]
fn counts_mixed_entries_correctly() {
    let text = r#"{"unityProjectPath":"/path","language":"en","logLevel":"info",
        "memory.dbPath":"./db","someUnknown":"x","telegram.botToken":"tok",
        "agent.maxConcurrent":4}"#;
    assert_eq!(summary(text), counts(2.0, 3.0, 2.0));
}

#[test]
fn summary_counts_sum_to_total_number_of_config_keys_round_trip() {
    let text = r#"{"unityProjectPath":"/path","providerChain":["openai"],"logLevel":"debug",
        "memory.dbPath":"./db","unknownKey":"value","telegram.token":"tok",
        "discord.guildId":"guild","agent.pool":2}"#;
    let found = summary(text);
    assert_eq!(found.core + found.advanced + found.experimental, 8.0);
}

#[test]
fn summary_counts_sum_to_total_for_a_larger_config() {
    let found = summary(r#"{"core0":0,"core1":1,"core2":2,"core3":3,"core4":4}"#);
    assert_eq!(found.core + found.advanced + found.experimental, 5.0);
}

#[test]
fn all_core_config_yields_zero_advanced_and_experimental() {
    let text = r#"{"unityProjectPath":"/p","providerChain":[],"language":"en",
        "streamingEnabled":true,"shellEnabled":false}"#;
    assert_eq!(summary(text), counts(5.0, 0.0, 0.0));
}
