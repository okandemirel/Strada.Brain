//! `src/security/readme-cites-real-modules.test.ts`: the security documents describe only what
//! is on disk. The counts are compared with this crate's and `sb-log`'s tables.
#![cfg(unix)]

mod policy_common;

use std::fs;

use policy_common::{match_all, matches, repository};
use sb_security::security::read_only_guard::{READ_TOOLS, WRITE_TOOLS};

fn read(path: &str) -> String {
    fs::read_to_string(repository().join(path)).expect("a document of the repository")
}

fn security_readme() -> String {
    read("src/security/README.md")
}

fn security_md() -> String {
    read("SECURITY.md")
}

/// `foo.ts`, `network/firewall.ts`, `src/security/rbac.ts`, each once.
fn cited_module_paths(markdown: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for found in match_all(markdown, r"`([\w./-]+?\.ts)`", "g") {
        if !out.contains(&found[1]) {
            out.push(found[1].clone());
        }
    }
    out
}

/// The part of `markdown` after `heading`, up to the next `end`.
fn section<'a>(markdown: &'a str, heading: &str, end: &str) -> &'a str {
    markdown
        .split(heading)
        .nth(1)
        .and_then(|rest| rest.split(end).next())
        .unwrap_or_default()
}

/// Every "<N> write tools" and "Write tool blocking (<N> tools)" number.
fn documented_counts(markdown: &str) -> Vec<usize> {
    [
        r"(\d+)\s+write tools",
        r"Write tool blocking \((\d+) tools?\)",
    ]
    .iter()
    .flat_map(|source| match_all(markdown, source, "gi"))
    .map(|found| found[1].parse().expect("a number"))
    .collect()
}

fn states_the_write_tool_count(document: &str) {
    let counts = documented_counts(&read(document));
    assert!(!counts.is_empty(), "{document} states no write-tool count");
    assert_eq!(counts, vec![WRITE_TOOLS.len(); counts.len()], "{document}");
}

#[test]
fn every_backticked_module_path_resolves_under_src_security() {
    let missing: Vec<String> = cited_module_paths(&security_readme())
        .into_iter()
        .filter(|p| {
            let base = if p.starts_with("src/") {
                repository()
            } else {
                repository().join("src/security")
            };
            !base.join(p).exists()
        })
        .collect();
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn does_not_describe_the_deleted_modules() {
    let readme = security_readme();
    for ghost in [
        "index.ts",
        "rbac.ts",
        "dm-state.ts",
        "filesystem-security.ts",
        "dependency-security.ts",
        "secret-rotation.ts",
        "firewall.ts",
        "initializeSecurity",
        "createSecurityMiddleware",
        "RbacManager",
        "ChrootJail",
        "FileIntegrityMonitor",
        "SecretRotationWatcher",
        "SecurityAuditLogger",
        "DMStateManager",
    ] {
        assert!(!readme.contains(ghost), "README still mentions {ghost}");
    }
}

#[test]
fn states_the_slack_allowlist_default() {
    assert!(!matches(&security_readme(), "Slack:.*Open by default", ""));
}

#[test]
fn does_not_claim_the_sanitizer_runs_on_tool_outputs() {
    assert!(!matches(
        &security_readme(),
        "patterns applied to all tool outputs",
        ""
    ));
}

#[test]
fn security_md_cites_only_paths_that_resolve() {
    let missing: Vec<String> = cited_module_paths(&security_md())
        .into_iter()
        .filter(|p| p.starts_with("src/") && !repository().join(p).exists())
        .collect();
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn security_md_relies_on_nothing_absent_from_the_tree() {
    let md = security_md();
    assert!(!md.contains("dependency-security.ts"));
    assert!(!matches(&md, "the security audit logger records", ""));
    assert!(!md.contains("### 8. Role-Based Access Control (RBAC)"));
    assert!(!matches(&md, "A full RBAC system", ""));
}

#[test]
fn security_readme_states_the_write_tool_count() {
    states_the_write_tool_count("src/security/README.md");
}

#[test]
fn root_readme_states_the_write_tool_count() {
    states_the_write_tool_count("README.md");
}

#[test]
fn read_only_guard_section_enumerates_every_blocked_tool() {
    let readme = security_readme();
    let section = section(&readme, "## Read-Only Guard", "\n## ");
    assert!(!section.is_empty(), "Read-Only Guard section not found");
    let missing: Vec<&str> = WRITE_TOOLS
        .iter()
        .map(|tool| tool.split_once('_').map_or(*tool, |(_, short)| short))
        .filter(|short| !section.contains(&format!("`{short}`")))
        .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn security_md_lists_no_read_tool_as_blocked() {
    let md = security_md();
    let line = md
        .split('\n')
        .find(|l| l.starts_with("Blocked tools include:"))
        .unwrap_or_default();
    assert!(!line.is_empty(), "SECURITY.md lists no blocked tools");
    let named: Vec<String> = match_all(line, "`([a-z0-9_]+)`", "g")
        .into_iter()
        .map(|found| found[1].clone())
        .collect();
    assert!(!named.is_empty());
    let read: Vec<&String> = named
        .iter()
        .filter(|t| READ_TOOLS.contains(&t.as_str()))
        .collect();
    assert!(read.is_empty(), "{read:?}");
    let unblocked: Vec<&String> = named
        .iter()
        .filter(|t| !WRITE_TOOLS.contains(&t.as_str()))
        .collect();
    assert!(unblocked.is_empty(), "{unblocked:?}");
}

#[test]
fn security_md_does_not_promise_the_sanitizer_on_tool_output() {
    let md = security_md();
    let section = section(&md, "### 4. Secret Sanitizer", "\n### ");
    assert!(!section.is_empty(), "SECURITY.md section 4 not found");
    assert!(!matches(section, "All tool output is scrubbed", "i"));
    assert!(matches(section, "sanitizeToolResult", ""));
}

#[test]
fn root_readme_states_the_pattern_count() {
    let readme = read("README.md");
    let layer = section(&readme, "### Layer 5: Secret Sanitizer", "\n### ");
    assert!(!layer.is_empty(), "README.md Layer 5 not found");
    let stated = match_all(layer, r"(\d+)\s+regex patterns", "gi");
    assert!(
        !stated.is_empty(),
        "README.md Layer 5 states no pattern count"
    );
    let patterns = sb_log::secret_patterns::default_secret_patterns().len();
    assert_eq!(stated[0][1].parse::<usize>().expect("a number"), patterns);
    assert!(!matches(layer, "in all tool outputs", "i"));
}
