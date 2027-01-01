//! `src/config/root-readme-contract.test.ts`: the root README against the code it documents.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_config::config::config::{ConfigCache, Host};
use sb_config::config::config_types::env_names::ENV_NAMES;
use sb_config::config::strada_deps::{
    SUPPORTED_PROJECT_LAYOUT, SUPPORTED_PROJECT_PACKAGES, SUPPORTED_UNITY_VERSIONS,
};
use sb_contracts::config::subsystem_config_types::DaemonBudgetScope;
use sb_extensions::skills::skill_loader::workspace_skills_dir;
use sb_js::Regex;
use sb_log::runtime_paths::{Env, Platform};
use sb_replay::TempDir;

fn root_file(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

fn readme() -> String {
    root_file("README.md")
}

fn table_row(marker: &str) -> String {
    readme()
        .split('\n')
        .find(|l| l.starts_with('|') && l.contains(marker))
        .unwrap_or_else(|| panic!("README table row containing {marker}"))
        .to_owned()
}

/// The whitespace-collapsed document, so that re-flowing a paragraph cannot fail a test.
fn readme_flat() -> String {
    let text = readme();
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ")
}

fn matrix_row(label: &str) -> String {
    let bold = format!("**{label}**");
    readme()
        .split('\n')
        .find(|l| l.starts_with('|') && l.contains(&bold))
        .unwrap_or_else(|| panic!("README matrix row for {label}"))
        .to_owned()
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern, "u").unwrap().test(text).unwrap()
}

const TRANSLATIONS: [&str; 7] = ["de", "es", "fr", "ja", "ko", "tr", "zh"];

#[test]
fn workspace_skills_row_names_the_directory_the_loader_actually_scans() {
    let row = table_row("**workspace**");
    // `path.join` gives `\\` on Windows.
    let dir = workspace_skills_dir("/proj").replace('\\', "/");
    let scanned = dir.strip_prefix("/proj/").unwrap();
    assert!(
        row.contains(&format!("`{scanned}/` in your project root")),
        "{row}"
    );
    assert!(!row.contains(".strada/skills"));
}

#[test]
fn strada_daemon_daily_budget_row_says_the_default_is_unset_and_shared_matching_load_config() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for folder in ["project", "home", "work"] {
        std::fs::create_dir_all(format!("{root}/{folder}")).unwrap();
    }
    let env = Env::from([
        ("UNITY_PROJECT_PATH".to_owned(), format!("{root}/project")),
        ("ANTHROPIC_API_KEY".to_owned(), "test-key".to_owned()),
    ]);
    let config = ConfigCache::default()
        .load(Some(&env), || Host {
            env: Env::new(),
            cwd: format!("{root}/work"),
            home_dir: format!("{root}/home"),
            platform: Platform::Posix,
            time_zone: Some("UTC".to_owned()),
            warnings: std::rc::Rc::new(|_| {}),
        })
        .unwrap();
    // No dedicated daemon budget unless the variable is set; the daemon then shares the system
    // wallet.
    assert_eq!(
        config.daemon.budget.limit_scope,
        Some(DaemonBudgetScope::System)
    );
    assert_ne!(config.daemon.budget.daily_budget_usd, Some(1.0));

    let row = table_row("`STRADA_DAEMON_DAILY_BUDGET`");
    let cells: Vec<&str> = row.split('|').map(str::trim).collect();
    assert_eq!(cells.get(2).copied().unwrap_or_default(), "(unset)");
    assert!(row.contains("STRADA_BUDGET_DAILY_USD"));
}

#[test]
fn has_an_honest_title_the_h1_tagline_names_unity_6_not_unity_in_general() {
    let text = readme();
    let tagline = text
        .split('\n')
        .find(|line| line.contains("AI-Powered Development Agent"))
        .unwrap();
    assert!(tagline.contains("Unity 6"));
    assert!(readme_flat().contains(
        "the live Unity surface (console reads, Unity builds, playthrough verdicts) needs Strada.MCP"
    ));
}

#[test]
fn documents_the_unity_version_range_and_the_tested_version_the_code_declares() {
    let row = matrix_row("Unity Editor version (project)");
    assert!(row.contains(SUPPORTED_UNITY_VERSIONS.min_inclusive));
    for tested in SUPPORTED_UNITY_VERSIONS.tested {
        assert!(row.contains(tested), "{tested}");
    }
    assert!(row.contains("required"));
}

#[test]
fn documents_every_required_layout_path() {
    let row = matrix_row("Unity project layout");
    for entry in SUPPORTED_PROJECT_LAYOUT {
        assert!(row.contains(entry), "{entry}");
    }
}

#[test]
fn gives_every_strada_package_a_row_with_the_requirement_level_the_code_declares() {
    for spec in &SUPPORTED_PROJECT_PACKAGES {
        let row = matrix_row(spec.label);
        assert!(
            row.contains(spec.requirement.as_str()),
            "{} row states its requirement level",
            spec.label
        );
        match spec.min_version {
            None => assert!(row.contains("no floor"), "{row}"),
            Some(floor) => assert!(row.contains(floor), "{row}"),
        }
    }
}

#[test]
fn claims_no_unity_version_below_the_supported_floor() {
    assert!(!matches(r"Unity\s+20\d\d", &readme()));
}

#[test]
fn says_the_second_machine_is_not_measured_rather_than_supported() {
    let flat = readme_flat();
    assert!(flat.contains("NOT MEASURED"));
    assert!(flat.contains("another machine satisfies this matrix"));
    assert!(flat.contains("run `strada doctor` on that machine"));
}

#[test]
fn names_unity_6_and_the_floor_the_code_declares_and_points_at_the_matrix() {
    for lang in TRANSLATIONS {
        let text = root_file(&format!("README.{lang}.md"));
        // The second centred block is the tagline; the first holds the logo.
        let header = text
            .split(r#"<p align="center">"#)
            .nth(2)
            .unwrap_or_default();
        let tagline = header
            .split('\n')
            .find(|line| line.contains("<strong>"))
            .unwrap_or_default();
        assert!(tagline.contains("Unity 6"), "{lang}");
        assert!(
            header.contains(SUPPORTED_UNITY_VERSIONS.min_inclusive),
            "{lang}"
        );
        assert!(header.contains("Strada.MCP"), "{lang}");
        assert!(header.contains("#supported-project-matrix"), "{lang}");
    }
}

#[test]
fn translations_claim_no_unity_version_below_the_supported_floor() {
    for lang in TRANSLATIONS {
        let text = root_file(&format!("README.{lang}.md"));
        for claim in ["Unity 2021", "Unity 2022", "Unity 2023", "Unity 5"] {
            assert!(!text.contains(claim), "{lang} must not claim {claim}");
        }
    }
}

/// Every auto-update variable the config reads has a row in this README's table. The original
/// takes the variables from `config.ts`'s text; the port reads them from its table of names.
fn lists_every_auto_update_variable(file: &str) {
    let variables: Vec<&str> = ENV_NAMES
        .iter()
        .map(|(_, variable)| *variable)
        .filter(|v| v.starts_with("AUTO_UPDATE_"))
        .collect();
    assert!(variables.contains(&"AUTO_UPDATE_BUILD_TIMEOUT_MIN"));
    let text = root_file(file);
    let rows: Vec<&str> = text
        .split('\n')
        .filter(|line| line.starts_with("| `AUTO_UPDATE_"))
        .collect();
    for variable in variables {
        let start = format!("| `{variable}`");
        assert!(
            rows.iter().any(|row| row.starts_with(&start)),
            "{file} has a row for {variable}"
        );
    }
}

#[test]
fn auto_update_rows_readme() {
    lists_every_auto_update_variable("README.md");
}

#[test]
fn auto_update_rows_readme_de() {
    lists_every_auto_update_variable("README.de.md");
}

#[test]
fn auto_update_rows_readme_es() {
    lists_every_auto_update_variable("README.es.md");
}

#[test]
fn auto_update_rows_readme_fr() {
    lists_every_auto_update_variable("README.fr.md");
}

#[test]
fn auto_update_rows_readme_ja() {
    lists_every_auto_update_variable("README.ja.md");
}

#[test]
fn auto_update_rows_readme_ko() {
    lists_every_auto_update_variable("README.ko.md");
}

#[test]
fn auto_update_rows_readme_tr() {
    lists_every_auto_update_variable("README.tr.md");
}

#[test]
fn auto_update_rows_readme_zh() {
    lists_every_auto_update_variable("README.zh.md");
}
