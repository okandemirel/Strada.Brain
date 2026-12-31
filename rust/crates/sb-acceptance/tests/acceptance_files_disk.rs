//! `campaign/acceptance-files.test.ts`, case by case: the cases on a project's tree.

#![allow(clippy::unwrap_used)]

mod acc3_project;

use std::fs;
use std::process::Command;

use acc3_project::*;
use sb_acceptance::campaign::acceptance_files::*;
use sb_acceptance::campaign::scope_types::*;
use sb_js::{JsString, json};

fn names(list: &[AssemblyRef]) -> Vec<String> {
    list.iter().map(|a| a.name.to_string_lossy()).collect()
}

fn references(asmdef: &str) -> Vec<String> {
    json::parse(asmdef)
        .unwrap()
        .get("references")
        .and_then(json::Value::as_array)
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string_lossy())
        .collect()
}

fn planned(project: &Project) -> AcceptanceAssemblyPlan {
    plan_acceptance_assembly(&project.path).unwrap()
}

const TESTS: &[(&str, &[&str])] = &[("defineConstraints", &["UNITY_INCLUDE_TESTS"])];

// ---- planAcceptanceAssembly ------------------------------------------------------------------------

#[test]
fn references_the_games_runtime_assemblies_and_never_an_editor_or_test_assembly() {
    let root = Project::new();
    let put =
        |rel: &str, name: &str, extra: &[(&str, &[&str])]| root.put(rel, &asmdef(name, extra));
    put(
        "Assets/Modules/Movement/Movement.asmdef",
        "Game.Movement",
        &[],
    );
    put("Assets/Modules/Score/Score.asmdef", "Game.Score", &[]);
    put(
        "Assets/Modules/Score/Editor/Score.Editor.asmdef",
        "Game.Score.Editor",
        &[],
    );
    put(
        "Assets/Tools/EditorOnly.asmdef",
        "Game.Tools",
        &[("includePlatforms", &["Editor"])],
    );
    put(
        "Assets/Tests/Runtime/Game.Tests.asmdef",
        "Game.Tests",
        TESTS,
    );
    put(
        "Assets/Modules/Score/Checks/Score.Checks.asmdef",
        "Game.Score.Checks",
        &[("references", &["UnityEngine.TestRunner"])],
    );
    put(
        "Assets/Modules/Movement/Specs/Specs.asmdef",
        "Game.Movement.Specs",
        &[("precompiledReferences", &["nunit.framework.dll"])],
    );
    // Only its define constraint says this one is a test assembly.
    put(
        "Assets/Modules/Score/Verification/Score.Verification.asmdef",
        "Game.Score.Verification",
        TESTS,
    );
    let plan = planned(&root);
    assert!(plan.refusal.is_none());
    assert_eq!(names(&plan.runtime), ["Game.Movement", "Game.Score"]);
    let parsed = json::parse(&plan.asmdef).unwrap();
    let field = |key: &str| json::stringify(parsed.get(key).unwrap()).unwrap();
    assert_eq!(field("name"), "\"Strada.Acceptance\"");
    assert_eq!(
        references(&plan.asmdef),
        [
            "Strada.Core",
            "UnityEngine.TestRunner",
            "Game.Movement",
            "Game.Score"
        ]
    );
    assert_eq!(field("precompiledReferences"), "[\"nunit.framework.dll\"]");
    assert_eq!(field("overrideReferences"), "true");
    assert_eq!(field("defineConstraints"), "[\"UNITY_INCLUDE_TESTS\"]");
    assert_eq!(field("includePlatforms"), "[]");
    assert_eq!(field("autoReferenced"), "false");
    for excluded in [
        "Game.Score.Editor",
        "Game.Tools",
        "Game.Tests",
        "Game.Score.Checks",
        "Game.Movement.Specs",
        "Game.Score.Verification",
    ] {
        assert!(!references(&plan.asmdef).iter().any(|r| r == excluded));
        assert!(
            plan.excluded.iter().any(|e| e.name == *excluded),
            "{excluded}"
        );
    }
}

#[test]
fn adds_the_input_system_and_ugui_assemblies_only_when_the_project_has_those_packages() {
    let root = Project::new();
    root.put("Assets/Game/Game.asmdef", &asmdef("Game.Runtime", &[]));
    assert!(
        !references(&planned(&root).asmdef)
            .iter()
            .any(|r| r == "Unity.InputSystem")
    );
    root.put(
        "Packages/manifest.json",
        r#"{"dependencies":{"com.unity.inputsystem":"1.11.2","com.unity.ugui":"2.0.0"}}"#,
    );
    let refs = references(&planned(&root).asmdef);
    assert!(refs.iter().any(|r| r == "Unity.InputSystem"));
    assert!(refs.iter().any(|r| r == "UnityEngine.UI"));
}

#[test]
fn a_project_without_strada_core_cannot_build_the_harness_and_a_vendored_copy_counts() {
    let root = Project::new();
    root.put("Assets/Game/Game.asmdef", &asmdef("Game.Runtime", &[]));
    root.put(
        "Packages/manifest.json",
        r#"{"dependencies":{"com.unity.test-framework":"1.6.0"}}"#,
    );
    let refusal = planned(&root).refusal.unwrap();
    assert_eq!(refusal.kind, AcceptanceRefusalKind::NoAssembly);
    assert!(refusal.detail.to_string_lossy().contains("Strada.Core"));
    root.put(
        "Assets/Plugins/StradaCore/Runtime/Strada.Core.asmdef",
        &asmdef("Strada.Core", &[("references", &[])]),
    );
    let vendored = planned(&root);
    assert!(vendored.refusal.is_none());
    // The framework is referenced by name, never as one of the game's own assemblies.
    assert_eq!(names(&vendored.runtime), ["Game.Runtime"]);
}

#[test]
fn a_project_whose_code_has_no_runtime_assembly_cannot_be_measured() {
    let root = Project::new();
    root.put("Assets/Scripts/Player.cs", "public class Player {}");
    root.put("Assets/Tests/T.asmdef", &asmdef("Game.Tests", TESTS));
    let plan = planned(&root);
    assert_eq!(
        plan.refusal.map(|r| r.kind),
        Some(AcceptanceRefusalKind::NoAssembly)
    );
    assert!(plan.runtime.is_empty());
}

// ---- the files on disk -----------------------------------------------------------------------------

use AcceptanceMaterializeMode::{Committed, Ephemeral};

fn m1() -> AcceptanceSource {
    stored_source("m1", &[(row(), good_rule_check())])
}

fn planned_harness(root: &Project) -> AcceptanceHarness {
    AcceptanceHarness {
        asmdef: Some(planned(root).asmdef),
        fixture: None,
    }
}

#[test]
fn meta_guids_are_the_same_on_every_machine_and_every_write() {
    let path = format!("{ACCEPTANCE_DIR}/AcceptanceFixture.cs");
    let hashed: String = sha256(&format!("strada-acceptance:{path}"))
        .chars()
        .take(32)
        .collect();
    assert_eq!(acceptance_guid(&path), hashed);
    let (once, again) = (acceptance_guid(&path), acceptance_guid(&path));
    assert_eq!(once, again);
    assert_ne!(
        acceptance_guid(&path),
        acceptance_guid(&format!("{ACCEPTANCE_DIR}/Acceptance_M1.cs"))
    );

    let root = Project::new();
    let harness = planned_harness(&root);
    let source = m1();
    materialize(
        &root.path,
        std::slice::from_ref(&source),
        Committed,
        &harness,
    )
    .unwrap();
    let meta = |rel: &str| root.read(&format!("{rel}.meta"));
    let guid = |rel: &str| format!("guid: {}", acceptance_guid(rel));
    assert!(meta(ACCEPTANCE_DIR).contains(&guid(ACCEPTANCE_DIR)));
    assert!(meta(ACCEPTANCE_DIR).contains("folderAsset: yes"));
    assert!(meta(ACCEPTANCE_FIXTURE_PATH).contains(&guid(ACCEPTANCE_FIXTURE_PATH)));
    assert!(meta(ACCEPTANCE_FIXTURE_PATH).contains("MonoImporter:"));
    assert!(meta(ACCEPTANCE_ASMDEF_PATH).contains("AssemblyDefinitionImporter:"));
    assert!(meta(&source.path).contains(&guid(&source.path)));
}

struct SetUp {
    root: Project,
    source: AcceptanceSource,
    harness: AcceptanceHarness,
}

impl SetUp {
    fn new() -> Self {
        let root = Project::new();
        root.put("Assets/Game/Game.asmdef", &asmdef("Game.Runtime", &[]));
        let harness = planned_harness(&root);
        let source = m1();
        let first = materialize(
            &root.path,
            std::slice::from_ref(&source),
            Committed,
            &harness,
        )
        .unwrap();
        assert!(first.tamper.is_empty());
        SetUp {
            root,
            source,
            harness,
        }
    }

    fn restore(&self, mode: AcceptanceMaterializeMode) -> AcceptanceSyncResult {
        restore_acceptance(
            &self.root.path,
            std::slice::from_ref(&self.source),
            mode,
            &self.harness,
        )
        .unwrap()
    }

    fn text(&self) -> String {
        self.source.source.to_utf8().unwrap()
    }

    fn stored(&self) -> String {
        self.root.read(&self.source.path)
    }

    fn weakened(&self) -> String {
        self.text()
            .replacen(&won(), &format!("{NUNIT}.Is.Not.Null"), 1)
    }
}

fn sorted<const N: usize>(mut paths: [&str; N]) -> [&str; N] {
    paths.sort_unstable();
    paths
}

#[test]
fn finds_nothing_to_restore_when_the_folder_holds_exactly_the_stored_bytes() {
    assert_eq!(
        SetUp::new().restore(Committed),
        AcceptanceSyncResult::default()
    );
}

#[test]
fn restores_a_tampered_file_and_reports_it() {
    let s = SetUp::new();
    s.root.put(&s.source.path, &s.weakened());
    s.root
        .put(ACCEPTANCE_FIXTURE_PATH, "// emptied by a worker\n");
    let result = s.restore(Committed);
    assert_eq!(
        result.tamper,
        sorted([ACCEPTANCE_FIXTURE_PATH, &s.source.path])
    );
    assert_eq!(s.stored(), s.text());
    assert_eq!(
        s.root.read(ACCEPTANCE_FIXTURE_PATH),
        acceptance_fixture_source()
    );
}

#[test]
fn deletes_a_foreign_file_and_a_whole_foreign_subfolder_and_reports_them() {
    let s = SetUp::new();
    let (extra, more) = (
        format!("{ACCEPTANCE_DIR}/Extra.cs"),
        format!("{ACCEPTANCE_DIR}/Sub/More.cs"),
    );
    s.root.put(&extra, "namespace Strada.Acceptance.M1 { }");
    s.root.put(&more, "class More {}");
    let result = s.restore(Committed);
    assert!(result.tamper.contains(&extra) && result.tamper.contains(&more));
    assert!(!s.root.exists(&extra));
    assert!(!s.root.exists(&format!("{ACCEPTANCE_DIR}/Sub")));
}

#[test]
fn a_deleted_check_is_tamper_when_committed_and_an_expected_absence_when_ephemeral() {
    let s = SetUp::new();
    fs::remove_file(s.root.join(&s.source.path)).unwrap();
    assert_eq!(
        s.restore(Committed).tamper,
        std::slice::from_ref(&s.source.path)
    );
    fs::remove_file(s.root.join(&s.source.path)).unwrap();
    assert!(s.restore(Ephemeral).tamper.is_empty());
    assert_eq!(s.stored(), s.text());
}

#[test]
fn replaces_a_folder_swapped_for_a_symlink_without_writing_through_it() {
    let s = SetUp::new();
    let elsewhere = sb_replay::TempDir::new().unwrap();
    fs::remove_dir_all(s.root.join(ACCEPTANCE_DIR)).unwrap();
    sb_log::node_fs::symlink(&elsewhere.path(), &s.root.join(ACCEPTANCE_DIR)).unwrap();
    let result = s.restore(Committed);
    assert!(result.tamper.iter().any(|t| t == ACCEPTANCE_DIR));
    assert_eq!(s.stored(), s.text());
    assert!(!std::path::Path::new(&elsewhere.join("Acceptance_M1.cs")).exists());
}

/// A second milestone's check, which the store no longer holds (its milestone was waived).
fn waived() -> AcceptanceSource {
    let rid = "req-090-999999999999";
    let r = RequirementRow {
        rid: rid.to_owned(),
        ..row()
    };
    let c = AcceptanceCheckBody {
        rid: rid.to_owned(),
        ..good_rule_check()
    };
    stored_source("m9", &[(r, c)])
}

fn older_harness() -> String {
    stamped_like(
        "// an older harness\nnamespace Strada.Acceptance { public abstract class AcceptanceFixture { } }\n",
    )
}

fn older_plan() -> String {
    render_acceptance_asmdef(&[
        JsString::from("Strada.Core"),
        JsString::from("UnityEngine.TestRunner"),
    ])
}

#[test]
fn refreshes_what_the_system_itself_wrote_before_without_calling_it_tamper() {
    let s = SetUp::new();
    // A harness from another Brain version: stamped, so the system's own.
    s.root.put(ACCEPTANCE_FIXTURE_PATH, &older_harness());
    // The check as it was rendered before a regeneration.
    let c = AcceptanceCheckBody {
        body: Some(
            format!("{NUNIT}.Assert.That(Driver.Outcome, {NUNIT}.Is.Not.EqualTo({OUTCOME}.Lost));")
                .into(),
        ),
        ..good_rule_check()
    };
    let before = stored_source("m1", &[(row(), c)]);
    s.root.put(&s.source.path, &before.source.to_string_lossy());
    // The assembly as planned before the game gained a module.
    s.root.put(ACCEPTANCE_ASMDEF_PATH, &older_plan());
    let waived = waived();
    s.root.put(&waived.path, &waived.source.to_string_lossy());

    let result = s.restore(Committed);
    assert!(result.tamper.is_empty());
    for path in [
        ACCEPTANCE_FIXTURE_PATH,
        ACCEPTANCE_ASMDEF_PATH,
        &s.source.path,
    ] {
        assert!(result.written.iter().any(|w| w == path), "{path}");
    }
    assert_eq!(result.deleted, std::slice::from_ref(&waived.path));
    assert_eq!(s.stored(), s.text());
    assert_eq!(Some(s.root.read(ACCEPTANCE_ASMDEF_PATH)), s.harness.asmdef);
}

#[test]
fn does_not_call_a_checkouts_line_endings_tamper() {
    let s = SetUp::new();
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let held = [
        s.source.path.as_str(),
        ACCEPTANCE_FIXTURE_PATH,
        ACCEPTANCE_ASMDEF_PATH,
    ];
    for rel in held {
        s.root.put(rel, &crlf(&s.root.read(rel)));
    }
    let current = s.restore(Committed);
    assert!(current.tamper.is_empty());
    assert_eq!(current.written, sorted(held));
    assert_eq!(s.stored(), s.text());

    // The system's own older bytes, checked out the same way.
    s.root.put(ACCEPTANCE_FIXTURE_PATH, &crlf(&older_harness()));
    s.root.put(ACCEPTANCE_ASMDEF_PATH, &crlf(&older_plan()));
    let waived = waived();
    s.root
        .put(&waived.path, &crlf(&waived.source.to_string_lossy()));
    let older = s.restore(Committed);
    assert!(older.tamper.is_empty());
    assert_eq!(older.deleted, std::slice::from_ref(&waived.path));

    // An edit is tamper whatever its line endings.
    s.root.put(&s.source.path, &crlf(&s.weakened()));
    assert_eq!(
        s.restore(Committed).tamper,
        std::slice::from_ref(&s.source.path)
    );
}

#[test]
fn still_calls_an_edit_tamper_when_the_stamp_line_was_kept_or_an_asmdef_hand_written() {
    let s = SetUp::new();
    // The stamp line kept, the assertion weakened under it.
    s.root.put(&s.source.path, &s.weakened());
    s.root.put(
        ACCEPTANCE_ASMDEF_PATH,
        r#"{"name":"Strada.Acceptance","references":[],"defineConstraints":["NEVER_DEFINED"]}"#,
    );
    assert_eq!(
        s.restore(Committed).tamper,
        sorted([ACCEPTANCE_ASMDEF_PATH, &s.source.path])
    );
}

#[test]
fn without_a_harness_plans_the_assembly_from_the_project_as_it_is_now() {
    let root = Project::new();
    root.put("Assets/Game/Game.asmdef", &asmdef("Game.Runtime", &[]));
    let sources = [m1()];
    let harness = AcceptanceHarness::default();
    materialize(&root.path, &sources, Committed, &harness).unwrap();
    root.put("Assets/Combat/Combat.asmdef", &asmdef("Game.Combat", &[]));
    let result = restore_acceptance(&root.path, &sources, Committed, &harness).unwrap();
    assert!(result.tamper.is_empty());
    assert_eq!(result.written, [ACCEPTANCE_ASMDEF_PATH]);
    assert_eq!(
        references(&root.read(ACCEPTANCE_ASMDEF_PATH)),
        [
            "Strada.Core",
            "UnityEngine.TestRunner",
            "Game.Combat",
            "Game.Runtime"
        ]
    );
}

#[test]
fn reports_what_outside_the_folder_could_answer_for_a_check_on_every_restore() {
    let s = SetUp::new();
    s.root.put(
        "Assets/Game/Shadow.cs",
        "namespace Strada.Acceptance { public static class GameBootstrapper { } }",
    );
    s.root.put(
        "Assets/Game/Into.asmref",
        r#"{"reference":"Strada.Acceptance"}"#,
    );
    let first = s.restore(Committed);
    let hits = ["Assets/Game/Into.asmref", "Assets/Game/Shadow.cs"];
    assert_eq!(first.tamper, hits);
    assert!(first.written.is_empty() && first.deleted.is_empty());
    assert!(s.root.exists("Assets/Game/Shadow.cs"));
    // Restore cannot put a worker's file right, so it stays tamper, in either mode.
    assert_eq!(s.restore(Ephemeral).tamper, hits);
    for hit in hits {
        fs::remove_file(s.root.join(hit)).unwrap();
    }
    assert!(s.restore(Committed).tamper.is_empty());
}

#[test]
fn restores_a_meta_unity_or_a_worker_changed_without_calling_it_tamper() {
    let s = SetUp::new();
    let meta = format!("{}.meta", s.source.path);
    s.root.put(
        &meta,
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000000\n",
    );
    let result = s.restore(Committed);
    assert!(result.tamper.is_empty());
    assert_eq!(result.written, [meta]);
}

#[test]
fn refuses_a_stored_file_whose_bytes_do_not_match_or_whose_path_leaves_the_folder() {
    let s = SetUp::new();
    let refused = |source: AcceptanceSource| {
        restore_acceptance(&s.root.path, &[source], Committed, &s.harness)
            .unwrap_err()
            .to_string()
    };
    let mut damaged = s.source.clone();
    damaged.source.push_str("// x\n");
    assert!(refused(damaged).contains("sha256"));
    let mut outside = s.source.clone();
    outside.path = "Assets/Game/Evil.cs".to_owned();
    assert!(refused(outside).contains("StradaAcceptance"));
}

// ---- ephemeral checks ------------------------------------------------------------------------------

fn git(project: &Project, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(&project.path)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn git_project() -> Project {
    let root = Project::new();
    assert!(git(&root, &["init", "-q"]).status.success());
    root
}

const EXCLUDE: &str = ".git/info/exclude";

#[test]
fn ephemeral_checks_are_kept_out_of_git_and_removed_with_their_exclude_lines() {
    let root = git_project();
    root.put("Assets/Game/Game.asmdef", &asmdef("Game.Runtime", &[]));
    let harness = planned_harness(&root);
    let sources = [m1()];
    materialize(&root.path, &sources, Ephemeral, &harness).unwrap();
    let ignored = |rel: &str| git(&root, &["check-ignore", "-q", rel]).status.success();
    assert!(ignored(&sources[0].path));
    assert!(ignored(&format!("{ACCEPTANCE_DIR}.meta")));
    assert!(!ignored("Assets/Game/Game.asmdef"));
    // A second materialize does not stack a second block.
    materialize(&root.path, &sources, Ephemeral, &harness).unwrap();
    assert_eq!(root.read(EXCLUDE).matches("strada-acceptance").count(), 2);

    remove_ephemeral(&root.path).unwrap();
    assert!(!root.exists(ACCEPTANCE_DIR));
    assert!(!root.exists(&format!("{ACCEPTANCE_DIR}.meta")));
    assert!(!root.read(EXCLUDE).contains("StradaAcceptance"));

    // Restored for the next run: an expected absence, not tamper, and out of git again.
    assert!(
        restore_acceptance(&root.path, &sources, Ephemeral, &harness)
            .unwrap()
            .tamper
            .is_empty()
    );
    assert!(ignored(&sources[0].path));
    let status = git(&root, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(status.status.success());
    assert!(!String::from_utf8_lossy(&status.stdout).contains("StradaAcceptance"));
}

#[test]
fn committed_checks_are_never_excluded() {
    let root = git_project();
    let harness = AcceptanceHarness {
        asmdef: Some(asmdef("Strada.Acceptance", &[])),
        fixture: None,
    };
    let sources = [m1()];
    materialize(&root.path, &sources, Ephemeral, &harness).unwrap();
    materialize(&root.path, &sources, Committed, &harness).unwrap();
    assert!(!root.read(EXCLUDE).contains("StradaAcceptance"));
}

// ---- scanForeignAcceptanceNamespace ----------------------------------------------------------------

fn scanned(files: &[(&str, &str)]) -> Vec<String> {
    let root = Project::new();
    for (rel, text) in files {
        root.put(rel, text);
    }
    scan_foreign_acceptance_namespace(&root.path).unwrap()
}

#[test]
fn finds_the_acceptance_namespace_declared_outside_the_folder_and_ignores_comments() {
    let in_folder = format!("{ACCEPTANCE_DIR}/Acceptance_M1.cs");
    let hits = scanned(&[
        (
            "Assets/Tests/Fake.cs",
            "namespace Strada.Acceptance.M1 { public class Acceptance_M1 { } }",
        ),
        (
            "Assets/Scripts/Scoped.cs",
            "namespace Strada.Acceptance;\nclass X {}",
        ),
        (
            "Assets/Scripts/Note.cs",
            "// namespace Strada.Acceptance is the system's\nnamespace Game { }",
        ),
        (&in_folder, "namespace Strada.Acceptance.M1 { }"),
    ]);
    assert_eq!(hits, ["Assets/Scripts/Scoped.cs", "Assets/Tests/Fake.cs"]);
}

#[test]
fn finds_a_test_named_into_the_namespace_from_outside_it() {
    let hits = scanned(&[
        (
            "Assets/Tests/Named.cs",
            "[NUnit.Framework.TestFixture(TestName = \"Strada.Acceptance.M1.Acceptance_M1\")]\npublic class Named { }",
        ),
        (
            "Assets/Tests/Mention.cs",
            "// TestName = \"Strada.Acceptance.M1\" would be wrong\nnamespace Game.Tests { public class Mention { } }",
        ),
    ]);
    assert_eq!(hits, ["Assets/Tests/Named.cs"]);
}

#[test]
fn finds_an_assembly_reference_into_the_acceptance_assembly_by_name_or_by_guid() {
    let reference = |to: &str| format!("{{\"reference\":\"{to}\"}}");
    let by_guid = reference(&format!("GUID:{}", acceptance_guid(ACCEPTANCE_ASMDEF_PATH)));
    let game = asmdef("Game.Runtime", &[]);
    let hits = scanned(&[
        ("Assets/Game/Game.asmdef", &game),
        (
            "Assets/Game/Extras/Extras.asmref",
            &reference("Game.Runtime"),
        ),
        (
            "Assets/Shadow/Assert.cs",
            "namespace Strada { public static class Assert { } }",
        ),
        (
            "Assets/Shadow/ByName.asmref",
            &reference("Strada.Acceptance"),
        ),
        ("Assets/Shadow/Deep/ByGuid.asmref", &by_guid),
        (
            "Packages/com.game.extra/Runtime/Into.asmref",
            "{\r\n  \"reference\": \"Strada.Acceptance\"\r\n}",
        ),
        // Unity's reader is not JSON.parse.
        (
            "Assets/Shadow/Loose.asmref",
            "{ \"reference\": \"Strada.Acceptance\", }",
        ),
    ]);
    assert_eq!(
        hits,
        sorted([
            "Assets/Shadow/ByName.asmref",
            "Assets/Shadow/Deep/ByGuid.asmref",
            "Assets/Shadow/Loose.asmref",
            "Packages/com.game.extra/Runtime/Into.asmref"
        ])
    );
}

#[test]
fn reads_a_verbatim_or_escaped_spelling_as_the_same_namespace() {
    let hits = scanned(&[
        (
            "Assets/Scripts/Verbatim.cs",
            "namespace @Strada.@Acceptance.M1 { public static class Assert { } }",
        ),
        (
            "Assets/Scripts/Escaped.cs",
            "namespace Str\\u0061da.Acceptance.M1 { public static class Is { } }",
        ),
        ("Assets/Scripts/Other.cs", "namespace @Strada.Gameplay { }"),
    ]);
    assert_eq!(
        hits,
        ["Assets/Scripts/Escaped.cs", "Assets/Scripts/Verbatim.cs"]
    );
}

#[test]
fn drops_a_soft_hyphen_or_a_zero_width_character_inside_a_name() {
    let hits = scanned(&[
        (
            "Assets/Scripts/SoftHyphen.cs",
            "namespace Stra\u{ad}da.Acceptance.M1 { public static class Assert { } }",
        ),
        (
            "Assets/Scripts/EscapedSoftHyphen.cs",
            "namespace Stra\\u00ADda.Acceptance { public static class GameBootstrapper { } }",
        ),
        (
            "Assets/Scripts/ZeroWidth.cs",
            "namespace Strada\u{200b}.Acc\u{200d}eptance { public static class Is { } }",
        ),
        // One name, not the acceptance namespace.
        ("Assets/Scripts/Other.cs", "namespace Strada\u{ad}Game { }"),
    ]);
    assert_eq!(
        hits,
        [
            "Assets/Scripts/EscapedSoftHyphen.cs",
            "Assets/Scripts/SoftHyphen.cs",
            "Assets/Scripts/ZeroWidth.cs"
        ]
    );
}

#[test]
fn finds_a_type_named_var_dynamic_nint_or_nuint() {
    let hits = scanned(&[
        (
            "Assets/Scripts/Var.cs",
            "public class var { public static implicit operator var(int n) { return new var(); } }",
        ),
        (
            "Assets/Scripts/Dyn.cs",
            "namespace Strada { public struct d\u{ad}ynamic { } }",
        ),
        (
            "Assets/Scripts/Native.cs",
            "namespace Game { public record \\u006Eint(int Value); }",
        ),
        (
            "Assets/Scripts/Fine.cs",
            "namespace Game { public class Variant { int var = 0; } public class Dynamics { } }",
        ),
    ]);
    assert_eq!(
        hits,
        [
            "Assets/Scripts/Dyn.cs",
            "Assets/Scripts/Native.cs",
            "Assets/Scripts/Var.cs"
        ]
    );
}

#[test]
fn leaves_a_delegates_return_type_and_a_nested_type_alone() {
    let hits = scanned(&[
        (
            "Assets/Scripts/Interop.cs",
            "namespace Game.Native { public delegate nint Allocate(int size); public delegate dynamic Peek<T>(T key); }",
        ),
        (
            "Assets/Scripts/Nested.cs",
            "namespace Game { public class Kiln { class var { } public struct nint { } public delegate void dynamic(); public void Fire() { var heat = 3; } } }",
        ),
        (
            "Assets/Scripts/FileScoped.cs",
            "namespace Game.Kilns;\npublic class Shelf { public record nuint(int Width); }",
        ),
        (
            "Assets/Scripts/NamedVar.cs",
            "public delegate nint var<T>(T value);",
        ),
        (
            "Assets/Scripts/FileScopedTop.cs",
            "namespace Strada;\npublic class Kiln { }\npublic struct nint { }",
        ),
        (
            "Assets/Scripts/AfterNested.cs",
            "namespace Strada { public class Kiln { class Ember { } } public class var { } }",
        ),
    ]);
    assert_eq!(
        hits,
        [
            "Assets/Scripts/AfterNested.cs",
            "Assets/Scripts/FileScopedTop.cs",
            "Assets/Scripts/NamedVar.cs"
        ]
    );
}

#[test]
fn does_not_let_an_if_branchs_braces_hide_a_later_type_so_named() {
    let split = "#if UNITY_EDITOR\npublic class Kiln : UnityEditor.Editor {\n#else\npublic class Kiln : UnityEngine.MonoBehaviour {\n#endif\n  void Fire() { }\n}\npublic struct nint { }";
    let balanced = "namespace Strada {\n#if NEVER\n  class Hide {\n#endif\n  public class var { }\n#if NEVER\n  }\n#endif\n}";
    let quiet = "namespace Game {\n  public class Kiln {\n#if UNITY_EDITOR\n    int heat;\n#endif\n    class var { }\n  }\n}";
    let hits = scanned(&[
        ("Assets/Scripts/EditorSplit.cs", split),
        ("Assets/Scripts/Balanced.cs", balanced),
        (
            "Assets/Scripts/Stray.cs",
            "namespace Game { class A { } } } class B { class dynamic { } }",
        ),
        (
            "Assets/Scripts/Spaced.cs",
            "namespace Strada . Kilns { class Shelf { } public class var { } }",
        ),
        (
            "Assets/Scripts/Letters.cs",
            "namespace Fırın { public struct nint { } }",
        ),
        ("Assets/Scripts/QuietBranch.cs", quiet),
    ]);
    assert_eq!(
        hits,
        [
            "Assets/Scripts/Balanced.cs",
            "Assets/Scripts/EditorSplit.cs",
            "Assets/Scripts/Letters.cs",
            "Assets/Scripts/Spaced.cs",
            "Assets/Scripts/Stray.cs"
        ]
    );
}

// ---- detectInputInjection --------------------------------------------------------------------------

const BOTH_PACKAGES: &str =
    r#"{"dependencies":{"com.unity.inputsystem":"1.11.2","com.unity.ugui":"2.0.0"}}"#;

fn detected(manifest: &str, settings: Option<&str>) -> InputInjection {
    let root = Project::new();
    root.put("Packages/manifest.json", manifest);
    if let Some(settings) = settings {
        root.put("ProjectSettings/ProjectSettings.asset", settings);
    }
    detect_input_injection(&root.path).unwrap()
}

#[test]
fn routes_through_the_input_system_when_the_package_and_the_new_handling_are_on() {
    let found = detected(
        BOTH_PACKAGES,
        Some("PlayerSettings:\n  activeInputHandler: 2\n"),
    );
    assert_eq!(found.route, InputRoute::InputSystem);
    assert!(found.input_system_package && found.ugui);
    assert_eq!(found.active_input_handler, Some(ActiveInputHandler::Both));
}

#[test]
fn falls_back_to_event_system_pointer_events_when_only_the_old_input_manager_is_on() {
    let found = detected(
        BOTH_PACKAGES,
        Some("PlayerSettings:\n  activeInputHandler: 0\n"),
    );
    assert_eq!(found.route, InputRoute::EventSystem);
    assert_eq!(found.active_input_handler, Some(ActiveInputHandler::Old));
}

#[test]
fn says_when_no_input_can_be_injected_at_all() {
    let found = detected(r#"{"dependencies":{}}"#, None);
    assert_eq!(found.route, InputRoute::None);
    assert!(matches_any_case(
        &harness_api_doc(Some(&found)),
        "no input can be injected"
    ));
}

/// `rmSync` words a refusal in its own way. Root is refused nothing, so there is nothing to see.
// Unix only: a folder made undeletable by its mode bits.
#[cfg(unix)]
#[test]
fn a_folder_the_system_will_not_let_go_is_worded_as_rm_words_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = Project::new();
    root.put("Assets/StradaAcceptance/Kept/More.cs", "class More {}\n");
    let kept = format!("{}/Assets/StradaAcceptance/Kept", root.path);
    let mode = |bits| fs::set_permissions(&kept, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o500);
    if fs::write(format!("{kept}/probe"), "").is_ok() {
        return;
    }
    let refused = restore_acceptance(
        &root.path,
        &[],
        AcceptanceMaterializeMode::Committed,
        &AcceptanceHarness::default(),
    );
    mode(0o700);
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("EACCES, Permission denied: '{kept}'")
    );
}
