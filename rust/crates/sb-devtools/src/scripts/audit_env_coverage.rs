//! `scripts/audit-env-coverage.mjs`: what the sources read against what `.env.example`
//! documents and what the deploy files set.
//!
//! The scan of the TypeScript sources and of the deploy files is the original's, pattern for
//! pattern. The Rust sources under `<root>/rust/crates` are scanned as well.

use std::collections::{HashMap, HashSet};
use std::fs;

use sb_js::jsre::{self, RegExp};

use crate::scripts::support;

/// Directories that hold tests or test helpers, never runtime reads.
const TEST_DIRECTORIES: [&str; 4] = ["tests", "__tests__", "test-support", "node_modules"];

/// Crates that are test tools and not the product: their reads are no reads of the application.
const TOOL_CRATES: [&str; 2] = ["sb-devtools", "sb-replay"];

const READ_PATTERN: &str = r#"\b\w*[eE]nv\[\s*["'`]([A-Z][A-Z0-9_]*)["'`]\s*\]|\b\w*[eE]nv\.([A-Z][A-Z0-9_]*)\b|\bconst\s+\w+_(?:ENV|VAR)\s*=\s*["']([A-Z][A-Z0-9_]*)["']"#;

/// The same reads as Rust writes them.
const RUST_READ_PATTERN: &str = r#"\b\w*(?:env|Env|ENV)\w*(?:\(\))?\s*\.get\(\s*"([A-Z][A-Z0-9_]*)"|\benv::var(?:_os)?\(\s*"([A-Z][A-Z0-9_]*)"|\b(?:startup_)?env_var(?:_os)?\(\s*"([A-Z][A-Z0-9_]*)"|\b\w*(?:env|ENV)\w*\[\s*"([A-Z][A-Z0-9_]*)"\s*\]|\b\w+\(\s*&?(?:self\.)?\w*env\w*(?:\(\))?,\s*"([A-Z][A-Z0-9_]*)"|\bconst\s+\w+_(?:ENV|VAR)\s*:\s*&(?:'static\s+)?str\s*=\s*"([A-Z][A-Z0-9_]*)""#;

/// Families read through a computed name: the name a documented variable has to match, and the
/// text some source has to hold for it to count as read.
const DYNAMIC_FAMILIES: [(&str, &str, &str); 1] = [(
    r"^[A-Z][A-Z0-9]*_MODEL$",
    r"\[`\$\{\w+\.toUpperCase\(\)\}_MODEL`\]",
    r#"format!\(\s*"\{\}_MODEL",[^;]*?to_upper(?:_)?case"#,
)];

/// Documented, intended to work, but not read today.
pub const KNOWN_UNREAD: [(&str, &str); 0] = [];

/// Read by the code but deliberately not in `.env.example`.
pub const NOT_FOR_ENV_FILE: [(&str, &str); 34] = [
    ("APPDATA", "OS"),
    ("CI", "CI runners"),
    ("COMSPEC", "OS"),
    ("ComSpec", "OS"),
    ("FORCE_COLOR", "terminal"),
    (
        "GIT_CONFIG_COUNT",
        "git: configuration passed through the environment; a lease appends one entry to it (src/agents/multi/lease-head-log.ts)",
    ),
    (
        "GIT_DIR",
        "git: read only to know whether git could find a repository the filesystem does not show (src/campaign/project-repository.ts)",
    ),
    (
        "GIT_WORK_TREE",
        "git: read only to know whether git could find a repository the filesystem does not show (src/campaign/project-repository.ts)",
    ),
    ("HOME", "OS"),
    ("LANG", "OS"),
    ("LOCALAPPDATA", "OS"),
    ("NODE_ENV", "Node/deployment convention"),
    (
        "NODE_USE_ENV_PROXY",
        "Node runtime flag; the app defers to it (src/common/env-proxy.ts)",
    ),
    ("NVM_DIR", "nvm"),
    ("PATH", "OS"),
    ("PATHEXT", "OS"),
    ("SHELL", "OS"),
    ("SYSTEMROOT", "OS (Windows)"),
    ("TEMP", "OS"),
    ("TERM", "terminal"),
    ("TMP", "OS"),
    ("TMPDIR", "OS"),
    ("USER", "OS"),
    ("USERNAME", "OS"),
    ("USERPROFILE", "OS"),
    ("VITEST", "test runner"),
    ("XDG_CONFIG_HOME", "OS"),
    (
        "STRADA_DAEMON",
        "set by the gateway for its daemon child process",
    ),
    (
        "STRADA_HOME",
        "deployment: where the config root (and this .env) lives",
    ),
    ("STRADA_INSTALL_ROOT", "set by the launcher"),
    ("STRADA_LAUNCH_CWD", "set by the launcher"),
    ("STRADA_LAUNCHER_PATH", "set by the launcher"),
    ("STRADA_NODE_PATH", "set by the launcher"),
    (
        "STRADA_SOURCE_CHECKOUT",
        "deployment: set by the launcher / service unit",
    ),
];

/// Names only the Rust sources read, which the TypeScript scan never sees: what the runtime,
/// the libraries and the launcher script read for the original.
pub const RUST_ONLY_NOT_FOR_ENV_FILE: [(&str, &str); 21] = [
    (
        "NODE_CHANNEL_FD",
        "set by a Node parent that forks with an IPC channel; Node reads it in the original",
    ),
    (
        "ANTHROPIC_BASE_URL",
        "read by the Anthropic SDK in the original",
    ),
    (
        "ANTHROPIC_CUSTOM_HEADERS",
        "read by the Anthropic SDK in the original",
    ),
    ("CHOKIDAR_INTERVAL", "read by chokidar in the original"),
    ("CHOKIDAR_USEPOLLING", "read by chokidar in the original"),
    ("COMPUTERNAME", "OS (Windows): the host name"),
    ("DOTENV_KEY", "read by dotenv in the original"),
    (
        "NODE_EXTRA_CA_CERTS",
        "read by the Node runtime in the original",
    ),
    (
        "NODE_NO_WARNINGS",
        "read by the Node runtime in the original",
    ),
    (
        "NODE_TLS_REJECT_UNAUTHORIZED",
        "read by the Node runtime in the original",
    ),
    ("PWD", "shell"),
    (
        "SB_FAKE_CHAT",
        "read by a test build only (feature test-hooks of sb-app)",
    ),
    (
        "STRADA_ENGINE",
        "chooses the Rust or the Node program while both exist",
    ),
    (
        "STRADA_NATIVE_ENTRY",
        "set by bin/dist/index.js for the Rust program it starts",
    ),
    (
        "STRADA_NATIVE_ROOT",
        "set by scripts/native-binary.mjs for the Rust program it starts",
    ),
    (
        "STRADA_SKIP_STALE_REBUILD",
        "launcher script (scripts/source-launcher.mjs)",
    ),
    ("TZ", "OS"),
    ("XDG_BIN_HOME", "OS"),
    ("ZDOTDIR", "shell"),
    (
        "PROVIDER_HEALTH_MAX_QUOTA_COOLDOWN_MS",
        "read through parseEnvIntMs in the original's provider-health.ts",
    ),
    (
        "PROVIDER_HEALTH_RECOVERY_WAIT_MS",
        "read through parseEnvIntMs in the original's provider-health.ts",
    ),
];

/// What `audit` returns.
#[derive(Debug, Default)]
pub struct AuditResult {
    pub reads: HashSet<String>,
    pub documented: Vec<String>,
    pub undocumented: Vec<String>,
    pub unread: Vec<String>,
    pub known_unread: Vec<String>,
    pub deploy_unread: Vec<String>,
}

/// An exception of the script, which ends it with code 1.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct AuditError(pub String);

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn regex(source: &str, flags: &str) -> Result<RegExp, AuditError> {
    RegExp::from_str(source, flags).map_err(|e| AuditError(e.to_string()))
}

/// The groups of every match, one string per match: the first group that took part.
fn captures(text: &[u16], re: &RegExp) -> Result<Vec<String>, AuditError> {
    let matches = jsre::match_all(text, re).map_err(|e| AuditError(e.to_string()))?;
    Ok(matches
        .iter()
        .filter_map(|m| (1..=8).find_map(|i| m.group(text, i)))
        .map(String::from_utf16_lossy)
        .collect())
}

fn read_text(path: &str) -> Result<String, AuditError> {
    support::read_text(path).map_err(AuditError)
}

/// The entries of a directory in the order `readdirSync` gives, with whether each is one.
fn entries(dir: &str) -> Result<Vec<(String, bool)>, AuditError> {
    let failed =
        |e: std::io::Error| AuditError(format!("{}, scandir '{dir}'", sb_log::node_fs::reason(&e)));
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let is_dir = entry.file_type().map_err(failed)?.is_dir();
        found.push((entry.file_name().to_string_lossy().into_owned(), is_dir));
    }
    found.sort();
    Ok(found)
}

struct Scan {
    reads: HashSet<String>,
    /// Indexes into `DYNAMIC_FAMILIES`.
    families: Vec<usize>,
}

fn walk(
    dir: &str,
    wanted: &dyn Fn(&str) -> bool,
    depth: usize,
    visit: &mut dyn FnMut(String) -> Result<(), AuditError>,
) -> Result<(), AuditError> {
    if depth > 256 {
        return Err(AuditError("Maximum call stack size exceeded".to_owned()));
    }
    for (name, is_dir) in entries(dir)? {
        let full = sb_js::path::join(&[dir, &name]);
        if is_dir {
            if !TEST_DIRECTORIES.contains(&name.as_str()) {
                walk(&full, wanted, depth + 1, visit)?;
            }
        } else if wanted(&name) {
            visit(read_text(&full)?)?;
        }
    }
    Ok(())
}

/// A Rust source without the items only a test build has. `rustfmt` closes an item at the
/// indentation it opens at, which is what ends the skipped text.
fn without_test_items(text: &str) -> String {
    let mut kept = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() != "#[cfg(test)]" {
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        let close = format!("{indent}}}");
        for inner in lines.by_ref() {
            let code = inner.trim_end();
            if code.trim_start().starts_with("#[") {
                continue;
            }
            // An item on one line, such as `mod tests;` or `use x::y;`.
            if code.ends_with(';') {
                break;
            }
            if code.ends_with('{') {
                for body in lines.by_ref() {
                    if body == close {
                        break;
                    }
                }
                break;
            }
        }
    }
    kept
}

fn scan_typescript(src_dir: &str, scan: &mut Scan) -> Result<(), AuditError> {
    let read = regex(READ_PATTERN, "g")?;
    let mut evidence = Vec::new();
    for (_, typescript, _) in DYNAMIC_FAMILIES {
        evidence.push(regex(typescript, "")?);
    }
    let wanted = |name: &str| {
        name.ends_with(".ts") && !name.ends_with(".test.ts") && !name.ends_with(".d.ts")
    };
    walk(src_dir, &wanted, 0, &mut |text| {
        let text = units(&text);
        scan.reads.extend(captures(&text, &read)?);
        for (index, family) in evidence.iter_mut().enumerate() {
            family.last_index = 0;
            if family.test(&text) && !scan.families.contains(&index) {
                scan.families.push(index);
            }
        }
        Ok(())
    })
}

/// The reads of the Rust product sources under `<root>/rust/crates`, when the tree has any.
fn scan_rust(root: &str, scan: &mut Scan) -> Result<(), AuditError> {
    let crates = sb_js::path::join(&[root, "rust", "crates"]);
    if !fs::metadata(&crates).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    let read = regex(RUST_READ_PATTERN, "g")?;
    let mut evidence = Vec::new();
    for (_, _, rust) in DYNAMIC_FAMILIES {
        evidence.push(regex(rust, "")?);
    }
    // Test modules are files of their own: `x_test.rs`, `x_tests.rs`, `tests.rs`.
    let wanted = |name: &str| {
        name.ends_with(".rs")
            && !["_test.rs", "_tests.rs"]
                .iter()
                .any(|end| name.ends_with(end))
            && name != "tests.rs"
    };
    for (name, is_dir) in entries(&crates)? {
        let src = sb_js::path::join(&[&crates, &name, "src"]);
        if !is_dir
            || TOOL_CRATES.contains(&name.as_str())
            || !fs::metadata(&src).is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        walk(&src, &wanted, 0, &mut |text| {
            let text = units(&without_test_items(&text));
            scan.reads.extend(captures(&text, &read)?);
            for (index, family) in evidence.iter_mut().enumerate() {
                family.last_index = 0;
                if family.test(&text) && !scan.families.contains(&index) {
                    scan.families.push(index);
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// `collectEnvReads`: every name the sources of `<root>` read.
pub fn collect_env_reads(root: &str) -> Result<HashSet<String>, AuditError> {
    let mut scan = Scan {
        reads: HashSet::new(),
        families: Vec::new(),
    };
    scan_typescript(&sb_js::path::join(&[root, "src"]), &mut scan)?;
    scan_rust(root, &mut scan)?;
    Ok(scan.reads)
}

/// `source.split(/\r?\n/)`: a `\r` that no `\n` follows stays.
fn lines(source: &str) -> impl Iterator<Item = &str> {
    source.split("\r\n").flat_map(|part| part.split('\n'))
}

/// `collectDocumentedVars`: `KEY=` or `# KEY=`, in the order they appear.
pub fn collect_documented_vars(source: &str) -> Result<Vec<String>, AuditError> {
    let mut hashes = regex(r"^#+\s*", "")?;
    let name = regex(r"^([A-Z][A-Z0-9_]*)=", "g")?;
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for line in lines(source) {
        hashes.last_index = 0;
        let stripped = jsre::replace(&units(sb_js::trim(line)), &mut hashes, &[]);
        if let Some(found) = captures(&stripped, &name)?.into_iter().next()
            && seen.insert(found.clone())
        {
            names.push(found);
        }
    }
    Ok(names)
}

/// The deploy files' names, each with the files that set it, both in the order they were met.
#[derive(Debug, Default)]
pub struct DeployVars {
    pub names: Vec<String>,
    pub files: HashMap<String, Vec<String>>,
}

impl DeployVars {
    fn add(&mut self, name: String, file: &str) {
        let files = self.files.entry(name.clone()).or_insert_with(|| {
            self.names.push(name);
            Vec::new()
        });
        if !files.iter().any(|f| f == file) {
            files.push(file.to_owned());
        }
    }
}

/// `collectDeployVars`: Dockerfile `ENV` and compose `environment:` lists.
pub fn collect_deploy_vars(root: &str) -> Result<DeployVars, AuditError> {
    let mut found = DeployVars::default();
    let mut continuation = regex(r"\\\r?\n", "g")?;
    let mut comment = regex(r"#.*$", "")?;
    let env_line = regex(r"^\s*ENV\s+(.*)$", "gi")?;
    let pair = regex(r"([A-Za-z_][A-Za-z0-9_]*)=", "g")?;
    let mut space = regex(r"\s+", "")?;
    for rel in ["Dockerfile", "docker/Dockerfile.hardened"] {
        let Ok(text) = read_text(&sb_js::path::join(&[root, rel])) else {
            continue;
        };
        continuation.last_index = 0;
        let text = String::from_utf16_lossy(&jsre::replace(
            &units(&text),
            &mut continuation,
            &units(" "),
        ));
        for line in lines(&text) {
            comment.last_index = 0;
            let line = jsre::replace(&units(line), &mut comment, &[]);
            let Some(body) = captures(&line, &env_line)?.into_iter().next() else {
                continue;
            };
            if body.is_empty() {
                continue;
            }
            let pairs = captures(&units(&body), &pair)?;
            if pairs.is_empty() {
                space.last_index = 0;
                let words = jsre::split(&units(sb_js::trim(&body)), &space, None);
                let first = words.into_iter().next().flatten().unwrap_or_default();
                found.add(String::from_utf16_lossy(&first), rel);
            } else {
                for name in pairs {
                    found.add(name, rel);
                }
            }
        }
    }
    let entry = regex(r"^\s+-\s+([A-Z][A-Z0-9_]*)=", "gm")?;
    for rel in [
        "docker-compose.yml",
        "docker-compose.dev.yml",
        "docker/docker-compose.security.yml",
    ] {
        let Ok(text) = read_text(&sb_js::path::join(&[root, rel])) else {
            continue;
        };
        for name in captures(&units(&text), &entry)? {
            found.add(name, rel);
        }
    }
    Ok(found)
}

fn listed(table: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    table.iter().find(|(n, _)| *n == name).map(|(_, why)| *why)
}

/// `audit(root)`.
pub fn audit(root: &str) -> Result<AuditResult, AuditError> {
    let mut scan = Scan {
        reads: HashSet::new(),
        families: Vec::new(),
    };
    scan_typescript(&sb_js::path::join(&[root, "src"]), &mut scan)?;
    let typescript = scan.reads.clone();
    scan_rust(root, &mut scan)?;
    let documented =
        collect_documented_vars(&read_text(&sb_js::path::join(&[root, ".env.example"]))?)?;
    let deploy = collect_deploy_vars(root)?;

    let mut families = Vec::new();
    for index in &scan.families {
        if let Some((name, _, _)) = DYNAMIC_FAMILIES.get(*index) {
            families.push(regex(name, "")?);
        }
    }
    let mut is_read = |v: &str| {
        scan.reads.contains(v)
            || families.iter_mut().any(|family| {
                family.last_index = 0;
                family.test(&units(v))
            })
    };
    let mut documented_unread: Vec<String> =
        documented.iter().filter(|v| !is_read(v)).cloned().collect();
    documented_unread.sort_by(|a, b| sb_js::cmp16(a, b));

    let exempt = |v: &str| {
        listed(&NOT_FOR_ENV_FILE, v).is_some()
            || (!typescript.contains(v) && listed(&RUST_ONLY_NOT_FOR_ENV_FILE, v).is_some())
    };
    let documented_set: HashSet<&str> = documented.iter().map(String::as_str).collect();
    let mut undocumented: Vec<String> = scan
        .reads
        .iter()
        .filter(|v| !documented_set.contains(v.as_str()) && !exempt(v))
        .cloned()
        .collect();
    undocumented.sort_by(|a, b| sb_js::cmp16(a, b));

    let mut external = regex(r"^(NPM_CONFIG_|GF_|NGINX_)", "")?;
    let mut deploy_names: Vec<&String> = deploy
        .names
        .iter()
        .filter(|v| {
            external.last_index = 0;
            !scan.reads.contains(v.as_str())
                && listed(&NOT_FOR_ENV_FILE, v).is_none()
                && !external.test(&units(v))
        })
        .collect();
    deploy_names.sort_by(|a, b| sb_js::cmp16(a, b));
    let deploy_unread = deploy_names
        .into_iter()
        .map(|v| {
            let files = deploy
                .files
                .get(v)
                .map(|f| f.join(", "))
                .unwrap_or_default();
            format!("{v} ({files})")
        })
        .collect();

    let unread = documented_unread
        .iter()
        .filter(|v| listed(&KNOWN_UNREAD, v).is_none())
        .cloned()
        .collect();
    let known_unread = documented_unread
        .iter()
        .filter_map(|v| listed(&KNOWN_UNREAD, v).map(|why| format!("{v} — {why}")))
        .collect();
    Ok(AuditResult {
        reads: scan.reads,
        documented,
        undocumented,
        unread,
        known_unread,
        deploy_unread,
    })
}

/// `main`: `args` are those after the program's own name; `default_root` is the checkout the
/// tool belongs to.
pub fn main(
    args: &[String],
    default_root: &str,
    cwd: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    let root = match args.iter().position(|a| a == "--root") {
        None => default_root.to_owned(),
        Some(at) => {
            let given = args.get(at + 1).map_or(".", String::as_str);
            sb_js::path::resolve(&[given], || cwd.to_owned())
        }
    };
    let result = match audit(&root) {
        Ok(result) => result,
        Err(e) => {
            err(&format!("Error: {e}"));
            return 1;
        }
    };
    out("=== Strada.Brain — Env-Var Coverage Audit ===\n");
    out(&format!(
        "Read by src/: {}   Documented in .env.example: {}\n",
        result.reads.len(),
        result.documented.len()
    ));
    let mut report = |title: &str, items: &[String]| {
        if items.is_empty() {
            out(&format!("✓  {title}: none"));
            return;
        }
        out(&format!("✗  {title} ({}):", items.len()));
        for item in items {
            out(&format!("   - {item}"));
        }
    };
    report(
        "Read by the code but not documented in .env.example",
        &result.undocumented,
    );
    report("Documented in .env.example but never read", &result.unread);
    report(
        "Set by a Dockerfile/compose file but never read",
        &result.deploy_unread,
    );
    if !result.known_unread.is_empty() {
        out(&format!(
            "\n⚠  Known: documented but not read yet ({}, not counted as drift):",
            result.known_unread.len()
        ));
        for item in &result.known_unread {
            out(&format!("   - {item}"));
        }
    }
    let drift = result.undocumented.len() + result.unread.len() + result.deploy_unread.len();
    if drift > 0 {
        out(
            "\nDocument the variable in .env.example, delete the stale entry, or — for a\nvariable an operator never sets — add it to NOT_FOR_ENV_FILE with a reason.",
        );
        return 1;
    }
    0
}
