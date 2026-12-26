//! `vault-write-note-tool.test.ts`, `vault-write-note-framework.test.ts` and
//! `vault-write-note-lease.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use std::fs;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_rt::run;
use w6t2_vault_support::*;

/// A vault rooted at the made-up `/project`, whose writes are turned away before the disk: a
/// method is there when `methods` names it.
fn vault(id: &str, methods: &str) -> Value {
    spec(id, "unity-project", "/project", methods)
}

fn call(specs: Vec<Value>, input: &'static str, read_only: bool) -> (ToolExecutionResult, Log) {
    let log = Log::default();
    let seen = log.clone();
    let result = run(async move {
        let registry = registry_of(&specs, &log);
        let mut context = context_of(&registry, "/project", None);
        context.read_only = read_only;
        execute("vault_write_note", &registry, input, context).await
    })
    .unwrap();
    (result, seen)
}

const NOTE: &str = r##"{"path":"notes/test.md","content":"# Hello"}"##;
const A: &str = r#"{"path":"a.md","content":"x"}"#;

/// A vault in a real folder, so that a write lands.
fn in_folder(methods: &str) -> (ToolExecutionResult, Log) {
    let (_dir, places) = places();
    let log = Log::default();
    let seen = log.clone();
    let spec = spec("v1", "unity-project", &places.root, methods);
    let result = run(async move {
        let registry = registry_of(&[spec], &log);
        let context = context_of(&registry, &places.root, None);
        execute("vault_write_note", &registry, NOTE, context).await
    })
    .unwrap();
    (result, seen)
}

#[test]
fn writes_content_to_a_vault() {
    let (result, log) = in_folder(r#""write":{}"#);
    assert!(!is_error(&result));
    assert!(content(&result).contains("written to v1"));
    assert_eq!(
        log.borrow().first().unwrap(),
        &json(r##"["writeFile","v1","notes/test.md","# Hello"]"##)
    );
}

#[test]
fn refreshes_index_and_canvas_after_writing_when_the_vault_supports_it() {
    let (result, log) = in_folder(r#""write":{},"reindex":{},"regen":{}"#);
    assert!(!is_error(&result));
    assert_eq!(
        log.borrow().get(1).unwrap(),
        &json(r#"["reindexFile","v1","notes/test.md"]"#)
    );
    assert_eq!(called(&log, "regenerateCanvas"), ["v1"]);
}

#[test]
fn reports_a_note_whose_reindex_failed_as_written_with_the_reindex_failure_named() {
    let (result, _) = in_folder(
        r#""write":{},"reindex":{"err":"reindex SQL txn failed for notes/test.md: SQLITE_FULL"},"regen":{}"#,
    );
    assert!(!is_error(&result));
    assert!(content(&result).contains("written to v1"));
    assert!(content(&result).contains("v1: written but not reindexed: reindex SQL txn failed"));
}

#[test]
fn returns_error_when_no_vaults_registered() {
    let (result, _) = call(Vec::new(), A, false);
    assert!(is_error(&result));
    assert!(content(&result).contains("no vaults registered"));
}

#[test]
fn returns_error_when_path_is_missing() {
    let (result, _) = call(
        vec![vault("v1", r#""write":{}"#)],
        r#"{"content":"x"}"#,
        false,
    );
    assert!(is_error(&result));
    assert!(content(&result).contains("'path' is required"));
}

#[test]
fn scopes_to_explicit_vault_id() {
    let writes = r#""write":{"err":"kept off the disk"}"#;
    let (result, log) = call(
        vec![vault("v1", writes), vault("v2", writes)],
        r#"{"path":"a.md","content":"x","vaultId":"v2"}"#,
        false,
    );
    assert!(content(&result).contains("v2"));
    assert_eq!(called(&log, "writeFile"), ["v2"]);
}

#[test]
fn refuses_to_write_in_read_only_mode() {
    let (result, log) = call(
        vec![vault("v1", r#""write":{}"#)],
        r#"{"path":"Assets/Notes/a.md","content":"x"}"#,
        true,
    );
    assert!(is_error(&result));
    assert!(content(&result).contains("read-only mode"));
    assert!(called(&log, "writeFile").is_empty());
}

#[test]
fn reports_vaults_that_do_not_support_write_file() {
    let (result, _) = call(vec![vault("v1", "")], A, false);
    assert!(is_error(&result));
    assert!(content(&result).contains("writeFile not supported"));
}

// -- the framework and lease suites: real folders, the real registry ------

/// The folders both suites work in, and the vaults that are registered there.
struct World {
    _dir: sb_replay::TempDir,
    project: String,
    link: String,
    lease: String,
    base: String,
}

impl World {
    fn new() -> Self {
        let (dir, places) = places();
        let base = places.base;
        let project = format!("{base}/WidgetShop");
        for folder in [
            "Packages/Submodules/Strada.Core/Runtime",
            "Packages/Submodules/Strada.MCP",
            ".strada/knowledge",
        ] {
            fs::create_dir_all(format!("{project}/{folder}")).unwrap();
        }
        fs::write(
            format!("{project}/Packages/manifest.json"),
            "{ \"dependencies\": { \"com.strada.core\": \"file:Submodules/Strada.Core\" } }\n",
        )
        .unwrap();
        for folder in [
            "Strada.Modules",
            "strada-brain",
            "strada-workspaces/task-abc",
        ] {
            fs::create_dir_all(format!("{base}/{folder}")).unwrap();
        }
        let link = format!("{base}/WidgetShop-link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&project, &link).unwrap();
        let lease = format!("{base}/strada-workspaces/task-abc");
        Self {
            _dir: dir,
            project,
            link,
            lease,
            base,
        }
    }

    fn vault(&self, id: &str, kind: &str, root: &str) -> Value {
        spec(
            id,
            kind,
            root,
            r#""write":{},"query":{},"canvas":{"value":{"nodes":[],"edges":[]}}"#,
        )
    }

    /// The framework suite's vaults.
    fn framework_vaults(&self) -> Vec<Value> {
        let (project, base) = (&self.project, &self.base);
        vec![
            self.vault("unity:project", "unity-project", project),
            self.vault(
                "knowledge:k",
                "knowledge",
                &format!("{project}/.strada/knowledge"),
            ),
            self.vault(
                "generic:vendoredcore",
                "unity-project",
                &format!("{project}/Packages/Submodules/Strada.Core"),
            ),
            self.vault(
                "generic:modulescheckout",
                "unity-project",
                &format!("{base}/Strada.Modules"),
            ),
            self.vault("self:strada-brain", "self", &format!("{base}/strada-brain")),
        ]
    }

    /// Every vault a campaign boot registers, the project vault optional.
    fn campaign_vaults(&self, with_project: bool) -> Vec<Value> {
        let project = &self.project;
        let mut vaults = vec![
            self.vault(
                "self:strada-brain",
                "self",
                &format!("{}/strada-brain", self.base),
            ),
            self.vault(
                "generic:core",
                "framework",
                &format!("{project}/Packages/Submodules/Strada.Core"),
            ),
            self.vault(
                "generic:mcp",
                "framework",
                &format!("{project}/Packages/Submodules/Strada.MCP"),
            ),
            self.vault(
                "knowledge:k",
                "knowledge",
                &format!("{project}/.strada/knowledge"),
            ),
        ];
        if with_project {
            vaults.insert(0, self.vault("unity:project", "unity-project", project));
        }
        vaults
    }

    /// One call and the vaults it wrote to (or queried, for the graph tool).
    fn run(
        &self,
        tool: &'static str,
        vaults: &[Value],
        input: &str,
        (project, source): (&str, Option<&str>),
    ) -> (ToolExecutionResult, Vec<String>) {
        let log = Log::default();
        let seen = log.clone();
        let (vaults, input) = (vaults.to_vec(), input.to_owned());
        let (project, source) = (project.to_owned(), source.map(str::to_owned));
        let result = run(async move {
            let registry = registry_of(&vaults, &log);
            let context = context_of(&registry, &project, source.as_deref());
            execute(tool, &registry, &input, context).await
        })
        .unwrap();
        let method = if tool == "vault_write_note" {
            "writeFile"
        } else {
            "query"
        };
        (result, called(&seen, method))
    }

    fn note(
        &self,
        vaults: &[Value],
        input: &str,
        at: (&str, Option<&str>),
    ) -> (ToolExecutionResult, Vec<String>) {
        self.run("vault_write_note", vaults, input, at)
    }

    fn direct(&self) -> (&str, Option<&str>) {
        (&self.project, None)
    }

    fn leased(&self) -> (&str, Option<&str>) {
        (&self.lease, Some(&self.project))
    }
}

const REVIEW: &str = r##"{"path":"quarry-notes/Quarry_Review.md","content":"# Quarry review"}"##;

#[test]
fn never_writes_into_a_framework_vault_vendored_or_checked_out_nor_a_vault_outside_the_project() {
    let world = World::new();
    let vaults = world.framework_vaults();
    for at in [world.direct(), world.leased()] {
        for id in [
            "generic:vendoredcore",
            "generic:modulescheckout",
            "self:strada-brain",
        ] {
            for path in ["Runtime/Patched.cs", "docs/sprint-report.md"] {
                let input = format!(r##"{{"path":"{path}","content":"# x","vaultId":"{id}"}}"##);
                let (result, written) = world.note(&vaults, &input, at);
                assert!(is_error(&result), "{id} {path}");
                assert!(written.is_empty());
            }
        }
    }
}

#[test]
fn names_why_the_framework_is_read_not_written_a_vault_outside_the_project_is_not_the_project_s() {
    let world = World::new();
    let vaults = world.framework_vaults();
    let (vendored, _) = world.note(
        &vaults,
        r#"{"path":"Runtime/Patched.cs","content":"// patch","vaultId":"generic:vendoredcore"}"#,
        world.direct(),
    );
    let (checkout, _) = world.note(
        &vaults,
        r##"{"path":"notes/run.md","content":"# run","vaultId":"generic:modulescheckout"}"##,
        world.direct(),
    );
    assert!(content(&vendored).contains("framework package"));
    assert!(content(&checkout).contains("outside this project"));
}

#[test]
fn does_not_reach_a_framework_package_or_the_manifest_s_strada_lines_through_the_project_s_own_vault()
 {
    let world = World::new();
    let vaults = world.framework_vaults();
    let (into_package, first) = world.note(
        &vaults,
        r#"{"path":"Packages/Submodules/Strada.Core/Runtime/Patched.cs","content":"// patch"}"#,
        world.leased(),
    );
    let (manifest, second) = world.note(
        &vaults,
        r#"{"path":"Packages/manifest.json","content":"{ \"dependencies\": { \"com.strada.core\": \"file:Submodules/Strada.Core\", \"com.strada.modules\": \"file:Submodules/Strada.Modules\" } }\n"}"#,
        world.direct(),
    );
    assert!(is_error(&into_package));
    assert!(is_error(&manifest));
    assert!(content(&manifest).contains("adds \"com.strada.modules\""));
    assert!(first.is_empty() && second.is_empty());
}

#[test]
fn does_not_offer_a_framework_vault_when_no_vault_owns_the_project() {
    let world = World::new();
    let only = [
        "generic:vendoredcore",
        "generic:modulescheckout",
        "self:strada-brain",
        "knowledge:k",
    ];
    let vaults: Vec<Value> = world
        .framework_vaults()
        .into_iter()
        .filter(|v| only.contains(&get_str(v, "id").unwrap().as_str()))
        .collect();
    let (result, _) = world.note(
        &vaults,
        r##"{"path":"analysis/GapAudit.md","content":"# Gap audit"}"##,
        world.leased(),
    );
    assert!(is_error(&result));
    assert!(content(&result).contains("knowledge:k"));
    for id in &only[..3] {
        assert!(!content(&result).contains(id));
    }
}

#[test]
fn still_writes_a_note_into_the_project_s_vault_and_its_knowledge_vault_guard() {
    let world = World::new();
    let vaults = world.framework_vaults();
    let (note, first) = world.note(
        &vaults,
        r##"{"path":"analysis/GapAudit.md","content":"# Gap audit"}"##,
        world.leased(),
    );
    let (knowledge, second) = world.note(
        &vaults,
        r#"{"path":"notes/a.md","content":"x","vaultId":"knowledge:k"}"#,
        world.direct(),
    );
    assert!(!is_error(&note), "{}", content(&note));
    assert!(!is_error(&knowledge), "{}", content(&knowledge));
    assert_eq!([first, second].concat(), ["unity:project", "knowledge:k"]);
}

#[cfg(unix)]
#[test]
fn writes_into_the_project_vault_only_resolved_from_the_real_root() {
    let world = World::new();
    let vaults = world.campaign_vaults(true);
    for source in [&world.project, &world.link] {
        let (result, written) = world.note(&vaults, REVIEW, (&world.lease, Some(source)));
        assert!(!is_error(&result), "{}", content(&result));
        assert_eq!(written, ["unity:project"], "{source}");
        assert_eq!(content(&result), "written to unity:project");
    }
}

#[test]
fn refuses_naming_the_vaults_when_no_vault_owns_the_project() {
    let world = World::new();
    let (result, written) = world.note(&world.campaign_vaults(false), REVIEW, world.leased());
    assert!(is_error(&result));
    assert!(written.is_empty());
    assert!(content(&result).contains("knowledge:k"));
    for id in ["self:strada-brain", "generic:core", "generic:mcp"] {
        assert!(!content(&result).contains(id));
    }
}

#[test]
fn does_not_broadcast_when_only_the_lease_path_is_known() {
    let world = World::new();
    let (result, written) = world.note(&world.campaign_vaults(true), REVIEW, (&world.lease, None));
    assert!(is_error(&result));
    assert!(written.is_empty());
}

#[test]
fn does_not_take_a_strada_brain_vault_above_the_project_for_the_project_s() {
    let world = World::new();
    let mut vaults = world.campaign_vaults(false);
    *vaults.first_mut().unwrap() = world.vault("self:strada-brain", "self", &world.base);
    let (result, written) = world.note(&vaults, REVIEW, world.leased());
    assert!(is_error(&result));
    assert!(written.is_empty());
}

#[test]
fn still_writes_to_a_vault_named_explicitly() {
    let world = World::new();
    let (result, written) = world.note(
        &world.campaign_vaults(false),
        r#"{"path":"notes/a.md","content":"x","vaultId":"knowledge:k"}"#,
        world.leased(),
    );
    assert!(!is_error(&result));
    assert_eq!(written, ["knowledge:k"]);
}

#[cfg(unix)]
#[test]
fn queries_the_project_vault_not_every_vault() {
    let world = World::new();
    let (_, queried) = world.run(
        "vault_graph_explore",
        &world.campaign_vaults(true),
        r#"{"query":"MatchResolver"}"#,
        (&world.lease, Some(&world.link)),
    );
    assert_eq!(queried, ["unity:project"]);
}
