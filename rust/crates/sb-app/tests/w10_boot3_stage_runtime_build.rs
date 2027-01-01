//! `src/core/bootstrap-stages/stage-runtime-build.test.ts`: the build tool's answer as build
//! evidence, and the adapters between the campaign and the Unity tools.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot3_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_acceptance::campaign::scope_types::{AcceptanceSuiteRunner, SuiteFilter};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_app::core::bootstrap_stages::producer_receipt_text::extract_receipt;
use sb_app::core::bootstrap_stages::stage_runtime::campaign_wiring::{
    PlayerRunSpec, make_campaign_messenger, make_run_player, make_run_playmode_suite,
    make_verify_compile,
};
use sb_app::core::bootstrap_stages::stage_runtime::evidence::player_artifact::{
    host_platform, looks_like_player,
};
use sb_app::core::bootstrap_stages::stage_runtime::evidence::verdicts::{
    build_evidence_from_tool_result, parse_player_build_output,
};
use sb_app::core::bootstrap_stages::stage_runtime::guardian_wiring::make_guardian_play;
use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_campaign::campaign::campaign_manager::manager::{PlayerDispatch, PlayerFailure, RunAnswer};
use sb_campaign::campaign::campaign_manager::scope_service::CompileVerdict;
use sb_channels::channels::hub::hub_channel::{HubChannel, HubMember, OwnerStoreOption};
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_daemon::daemon::real_tree_guardian::VerifierAnswer;
use sb_js::JsString;
use sb_js::json::Value;
use w10_boot3_support::{Channel_, Fake, TempDir, number, resolved, run, shared, string};

// ─── The files of an artifact ────────────────────────────────────────────────

/// A folder of invented artifacts.
struct Artifacts {
    root: String,
    _dir: TempDir,
}

impl Artifacts {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        Self {
            // With `/`, which Windows takes too: these paths are written into JSON text.
            root: resolved(&dir).replace('\\', "/"),
            _dir: dir,
        }
    }

    fn at(&self, name: &str) -> String {
        format!("{}/{name}", self.root)
    }

    fn folder(&self, name: &str) -> String {
        std::fs::create_dir_all(self.at(name)).unwrap();
        self.at(name)
    }

    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
        std::fs::write(self.at(name), bytes).unwrap();
        self.at(name)
    }

    fn mode(&self, name: &str, mode: u32) {
        sb_log::node_fs::set_mode(self.at(name), mode).unwrap();
    }

    fn program(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
        let path = self.file(name, bytes);
        self.mode(name, 0o755);
        path
    }

    /// The real StandaloneOSX bundle of the original's fixture.
    fn game_app(&self) -> String {
        self.folder("Game.app/Contents/MacOS");
        self.program("Game.app/Contents/MacOS/Game", mach_o());
        self.at("Game.app")
    }
}

/// 64 KiB of 7 behind a 64-bit Mach-O header.
fn mach_o() -> Vec<u8> {
    let mut binary = vec![7_u8; 64 * 1024];
    binary[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    binary
}

fn filled(size: usize, byte: u8) -> Vec<u8> {
    vec![byte; size]
}

fn joined(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// A ZIP container: a local header, `bytes` of payload, one central record and the end record.
fn zip(bytes: usize) -> Vec<u8> {
    let local = joined(&[b"PK\x03\x04", &filled(bytes, 9)]);
    let central = joined(&[b"PK\x01\x02", &[0; 42]]);
    let mut eocd = vec![0_u8; 22];
    eocd[..4].copy_from_slice(b"PK\x05\x06");
    eocd[8..10].copy_from_slice(&1_u16.to_le_bytes());
    eocd[10..12].copy_from_slice(&1_u16.to_le_bytes());
    eocd[12..16].copy_from_slice(&u32::try_from(central.len()).unwrap().to_le_bytes());
    eocd[16..20].copy_from_slice(&u32::try_from(local.len()).unwrap().to_le_bytes());
    joined(&[&local, &central, &eocd])
}

/// An ELF header shape: class, endianness, e_type EXEC and a machine.
fn elf_header() -> Vec<u8> {
    let mut head = vec![0_u8; 64];
    head[0] = 0x7f;
    head[1..4].copy_from_slice(b"ELF");
    head[4] = 2;
    head[5] = 1;
    head[6] = 1;
    head[16..18].copy_from_slice(&2_u16.to_le_bytes());
    head[18..20].copy_from_slice(&0x3e_u16.to_le_bytes());
    head
}

fn elf(payload: Vec<u8>) -> Vec<u8> {
    joined(&[&elf_header(), &payload])
}

fn player(path: &str) -> bool {
    looks_like_player(path, host_platform())
}

const LOADER_PAGE: &str = r#"<html><script src="Build/game.loader.js"></script></html>"#;

fn padded_page() -> String {
    format!(
        r#"<html><script src="Build/game.loader.js"></script>{}</html>"#,
        "<!-- pad -->".repeat(1000)
    )
}

// ─── The verdict ─────────────────────────────────────────────────────────────

fn fenced(intro: &str, json: &str) -> String {
    format!("{intro}\n```json\n{json}\n```")
}

fn parse(content: &str) -> PlayerBuildEvidence {
    parse_player_build_output(&content.into()).unwrap()
}

fn reasons(evidence: &PlayerBuildEvidence) -> String {
    evidence
        .reasons
        .clone()
        .unwrap_or_default()
        .iter()
        .map(JsString::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

fn js(text: &str) -> Option<JsString> {
    Some(text.into())
}

#[test]
fn an_is_error_result_with_an_ok_shaped_verdict_and_a_real_artifact_is_not_ok() {
    let files = Artifacts::new();
    // A bare executable: no extension, > 1 MB, executable bit set, and the ELF magic.
    let mut binary = filled(2 * 1024 * 1024, 1);
    binary[..4].copy_from_slice(b"\x7fELF");
    let artifact = files.program("Game", binary);
    let content = fenced(
        "Build crashed after writing the artifact\n",
        &format!(
            r#"{{"ok":true,"artifact":{{"path":"{artifact}","exists":true,"sizeBytes":2097152}},"result":{{"target":"StandaloneLinux64"}}}}"#
        ),
    );
    let measured = |is_error: bool| {
        build_evidence_from_tool_result(&ToolExecutionResult {
            content: content.as_str().into(),
            is_error: Some(is_error),
            metadata: None,
        })
        .unwrap()
    };
    let green = measured(false);
    assert!(green.ran);
    assert_eq!(green.ok, Some(true));
    let failed = measured(true);
    assert!(failed.ran);
    assert_eq!(failed.ok, Some(false));
    assert!(reasons(&failed).contains("the build tool reported an error"));
    assert!(reasons(&failed).contains("crashed after writing"));
}

// ─── The PlayMode suite ──────────────────────────────────────────────────────

fn suite(
    tools: Rc<dyn StageTools>,
    run_id: &str,
    test_filter: Option<&str>,
    categories: Option<&str>,
) -> Result<sb_acceptance::campaign::scope_types::SuiteAnswer, sb_contracts::AppError> {
    let filter = SuiteFilter {
        test_filter: test_filter.map(str::to_owned),
        categories: categories.map(str::to_owned),
    };
    // It is the campaign's acceptance runner, exactly as the gate types it.
    let runner: AcceptanceSuiteRunner = make_run_playmode_suite(tools);
    let run_id = run_id.to_owned();
    run(async move { runner("/p".to_owned(), run_id, filter).await })
}

#[test]
fn runs_the_suite_unfiltered_under_the_ticket_s_run_id_returns_the_receipt_and_a_red_suite_is_an_answer()
 {
    let receipt = r#"{"schemaVersion":1,"runId":"r1","kind":"playmode-suite","medium":"editor"}"#;
    let (fake, tools) = shared(Fake::says(
        &["unity_playmode_verify"],
        &format!(
            "PlayMode verification FAILED: 1 of 42 tests failed\n\n```strada-evidence\n{receipt}\n```"
        ),
        true,
    ));
    let out = suite(tools, "r1", None, None).unwrap();
    assert_eq!(fake.inputs(), [r#"{"evidenceRunId":"r1"}"#]);
    assert_eq!(out.receipt, js(receipt));
    assert!(out.detail.unwrap().to_string_lossy().contains("FAILED"));
    let (_, none) = shared(Fake::says(&[], "", false));
    let error = suite(none, "r1", None, None).unwrap_err();
    assert!(
        error.message.contains("not registered"),
        "{}",
        error.message
    );
}

#[test]
fn forwards_the_exact_test_names_and_the_category_to_unity_playmode_verify_beside_the_run_id() {
    let (fake, tools) = shared(Fake::says(
        &["unity_playmode_verify"],
        "PlayMode verification passed: 2 of 2 tests passed (filter: …)",
        false,
    ));
    let filter =
        "Strada.Acceptance.M1.Acceptance_M1.R1_abc123;Strada.Acceptance.M1.Acceptance_M1.R2_def456";
    suite(tools, "r2", Some(filter), Some("StradaAcceptance")).unwrap();
    assert_eq!(
        fake.inputs(),
        [format!(
            r#"{{"evidenceRunId":"r2","testFilter":"{filter}","categories":"StradaAcceptance"}}"#
        )]
    );
}

#[test]
fn a_blank_filter_is_no_filter_the_call_stays_the_whole_suite_call_the_existing_callers_make() {
    let (fake, tools) = shared(Fake::says(&["unity_playmode_verify"], "ok", false));
    suite(tools.clone(), "r3", Some("  "), Some("")).unwrap();
    suite(tools, "r4", None, None).unwrap();
    assert_eq!(
        fake.inputs(),
        [r#"{"evidenceRunId":"r3"}"#, r#"{"evidenceRunId":"r4"}"#]
    );
}

#[test]
fn returns_the_tool_s_whole_output_capped_at_20k_characters_so_error_cs_lines_and_failure_messages_can_be_read()
 {
    let long = format!(
        "Assets/StradaAcceptance/M1/Acceptance_M1.cs(12,5): error CS0246: The type 'Foo' could not be found\n{}",
        "x".repeat(30_000)
    );
    let (_, tools) = shared(Fake::says(&["unity_playmode_verify"], &long, true));
    let out = suite(
        tools,
        "r5",
        Some("Strada.Acceptance.M1.Acceptance_M1.R1_abc123"),
        None,
    )
    .unwrap();
    let content = out.content.unwrap();
    assert_eq!(content.len(), 20_000);
    assert_eq!(
        content.to_string_lossy(),
        long.chars().take(20_000).collect::<String>()
    );
    assert!(
        content
            .to_string_lossy()
            .split('\n')
            .next()
            .unwrap()
            .contains("error CS0246")
    );
    // The short detail an error carries is unchanged.
    assert_eq!(out.detail, js(&long.chars().take(300).collect::<String>()));
    let passed = "PlayMode verification passed: 1 of 1 tests passed";
    let (_, tools) = shared(Fake::says(&["unity_playmode_verify"], passed, false));
    let green = suite(tools, "r6", None, None).unwrap();
    assert_eq!(green.content, js(passed));
    assert_eq!(green.detail, None);
}

// ─── The player run ──────────────────────────────────────────────────────────

#[allow(clippy::result_large_err)]
fn play(
    tools: Rc<dyn StageTools>,
    artifact: &str,
    spec: Option<PlayerRunSpec>,
    dispatch: Option<(&str, Option<&str>)>,
) -> Result<Option<RunAnswer>, PlayerFailure> {
    let player = make_run_player(tools);
    let artifact = artifact.to_owned();
    let dispatch = dispatch.map(|(run_id, target)| PlayerDispatch {
        run_id: run_id.to_owned(),
        target: target.map(str::to_owned),
    });
    run(async move { player("/p".to_owned(), artifact.as_str().into(), spec, dispatch).await })
}

fn answered(out: Result<Option<RunAnswer>, PlayerFailure>) -> RunAnswer {
    out.unwrap().unwrap_or_default()
}

/// The `{}` the original resolves to: an answer with nothing in it.
fn nothing(answer: &RunAnswer) -> bool {
    answer.receipt.is_none() && answer.detail.is_none()
}

#[test]
fn forwards_the_document_s_allowances_including_whether_an_outcome_is_required_codex_2026_09_13_ag_3()
 {
    let (fake, tools) = shared(Fake::says(
        &["unity_run_player"],
        "PLAYER PLAY-THROUGH OK",
        false,
    ));
    let spec = PlayerRunSpec {
        sessions: Some("all".to_owned()),
        max_actions: Some(80.0),
        deadline_seconds: Some(150.0),
        outcome_required: Some(true),
        ..PlayerRunSpec::default()
    };
    play(tools.clone(), "/p/Game.app", Some(spec), None).unwrap();
    let asked = fake.input(0);
    assert_eq!(
        string(&asked, "artifactPath").as_deref(),
        Some("/p/Game.app")
    );
    assert_eq!(string(&asked, "sessions").as_deref(), Some("all"));
    assert_eq!(number(&asked, "maxActions"), Some(80.0));
    assert_eq!(number(&asked, "deadlineSeconds"), Some(150.0));
    assert_eq!(asked.get("outcomeRequired"), Some(&Value::Bool(true)));
    // A document that requires no outcome says nothing.
    let spec = PlayerRunSpec {
        sessions: Some("all".to_owned()),
        ..PlayerRunSpec::default()
    };
    play(tools, "/p/Game.app", Some(spec), None).unwrap();
    assert!(!fake.input(1).contains_key("outcomeRequired"));
}

#[test]
fn throws_what_an_unsupported_host_said_and_stays_silent_on_success() {
    let (_, unsupported) = shared(Fake::says(
        &["unity_run_player"],
        "unsupported artifact on this host",
        true,
    ));
    let failure = play(unsupported, "/p/Game.apk", None, None).unwrap_err();
    assert!(
        failure
            .error
            .message
            .contains("unsupported artifact on this host")
    );
    // A run that said nothing about evidence returns no receipt — and says nothing else either.
    let (_, silent) = shared(Fake::says(
        &["unity_run_player"],
        "PLAYER PLAY-THROUGH OK",
        false,
    ));
    assert!(nothing(&answered(play(silent, "/p/Game.app", None, None))));
    let (_, none) = shared(Fake::says(&[], "", false));
    let failure = play(none, "/p/Game.app", None, None).unwrap_err();
    assert!(failure.error.message.contains("not registered"));
}

#[test]
fn passes_the_run_id_and_the_platform_label_and_returns_the_receipt_verbatim() {
    let record = r#"{"schemaVersion":1,"runId":"run-7","kind":"playthrough","medium":"player"}"#;
    let (fake, tools) = shared(Fake::says(
        &["unity_run_player"],
        &format!("PLAY-THROUGH OK\n\n```strada-evidence\n{record}\n```"),
        false,
    ));
    let played = answered(play(
        tools.clone(),
        "/p/Game.app",
        None,
        Some(("run-7", Some("StandaloneOSX"))),
    ));
    let asked = fake.input(0);
    assert_eq!(string(&asked, "evidenceRunId").as_deref(), Some("run-7"));
    assert_eq!(
        string(&asked, "evidenceTarget").as_deref(),
        Some("StandaloneOSX")
    );
    // VERBATIM: the receiver hashes the bytes it validates.
    assert_eq!(played.receipt, js(record));
    // A dispatch with no platform label asks for none.
    play(tools, "/p/Game.app", None, Some(("run-8", None))).unwrap();
    assert!(!fake.input(1).contains_key("evidenceTarget"));
    assert_eq!(
        string(&fake.input(1), "evidenceRunId").as_deref(),
        Some("run-8")
    );
}

#[test]
fn a_failed_run_keeps_the_receipt_that_explains_it_codex_2026_09_13_ai_11() {
    let record = concat!(
        r#"{"schemaVersion":1,"runId":"run-slow","kind":"playthrough","medium":"player","#,
        r#""execution":{"completed":false,"exitCode":-1,"timedOut":true}}"#
    );
    let (_, tools) = shared(Fake::says(
        &["unity_run_player"],
        &format!("Player: Game.app; exit -1\n\n```strada-evidence\n{record}\n```"),
        true,
    ));
    // The failure still propagates — nothing here makes a killed run look good.
    let failure = play(tools, "/p/Game.app", None, Some(("run-slow", None))).unwrap_err();
    assert!(failure.error.message.contains("exit -1"));
    assert_eq!(failure.receipt, js(record));
    // A failure with no receipt carries none rather than an empty string.
    let (_, tools) = shared(Fake::says(
        &["unity_run_player"],
        "Error: not a player this machine can run",
        true,
    ));
    let bare = play(tools, "/p/Game.apk", None, Some(("run-x", None))).unwrap_err();
    assert_eq!(bare.receipt, None);
}

#[test]
fn a_report_with_no_receipt_in_it_answers_with_none_rather_than_an_empty_one() {
    let (_, tools) = shared(Fake::says(&["unity_run_player"], "PLAY-THROUGH OK", false));
    let answer = answered(play(tools, "/p/Game.app", None, Some(("run-9", None))));
    assert!(nothing(&answer));
}

#[test]
fn passes_the_spec_through_and_nothing_when_there_is_none() {
    let (fake, tools) = shared(Fake::says(&["unity_run_player"], "ok", false));
    let spec = PlayerRunSpec {
        sessions: Some("all".to_owned()),
        deadline_seconds: Some(150.0),
        boot_deadline_seconds: Some(60.0),
        max_actions: Some(200.0),
        ..PlayerRunSpec::default()
    };
    play(tools.clone(), "/p/Game.app", Some(spec), None).unwrap();
    let asked = fake.input(0);
    assert_eq!(
        string(&asked, "artifactPath").as_deref(),
        Some("/p/Game.app")
    );
    assert_eq!(string(&asked, "sessions").as_deref(), Some("all"));
    assert_eq!(number(&asked, "deadlineSeconds"), Some(150.0));
    assert_eq!(number(&asked, "bootDeadlineSeconds"), Some(60.0));
    assert_eq!(number(&asked, "maxActions"), Some(200.0));
    play(tools, "/p/Game.app", None, None).unwrap();
    assert_eq!(fake.input(1).keys().collect::<Vec<_>>(), ["artifactPath"]);
}

#[test]
fn carries_the_producer_s_whole_reason_to_the_caller() {
    let deep = format!(
        "/p/{}/{}/{}/Game.apk",
        "a".repeat(100),
        "b".repeat(100),
        "c".repeat(100)
    );
    let refusal = format!(
        "Error: {deep} is not a player this machine can run (an .apk, WebGL folder or missing executable) — nothing was played."
    );
    let (_, tools) = shared(Fake::says(&["unity_run_player"], &refusal, true));
    let failure = play(tools, &deep, None, None).unwrap_err();
    assert!(
        failure
            .error
            .message
            .contains("is not a player this machine can run")
    );
}

// ─── The compile gate ────────────────────────────────────────────────────────

fn verify(tools: Rc<dyn StageTools>, run_id: Option<&str>) -> CompileVerdict {
    let verifier = make_verify_compile(tools);
    let run_id = run_id.map(str::to_owned);
    run(async move { verifier("/p".to_owned(), run_id).await }).unwrap()
}

fn compiled(content: &str, is_error: bool) -> CompileVerdict {
    let (_, tools) = shared(Fake::says(&["unity_verify_change"], content, is_error));
    verify(tools, None)
}

fn report(status: &str, errors: u32, receipt: Option<&str>) -> String {
    let mut out = format!(r#"{{"status":"{status}","summary":{{"compileErrors":{errors}}}"#);
    if let Some(receipt) = receipt {
        let quoted = sb_js::json::stringify(&Value::from(receipt)).unwrap();
        out.push_str(&format!(r#","receipt":{quoted}"#));
    }
    out.push('}');
    out
}

#[test]
fn passes_the_run_id_and_returns_the_receipt_the_producer_put_in_its_report() {
    let record = r#"{"schemaVersion":1,"runId":"run-c1","kind":"compile","medium":"editor","execution":{"completed":true,"exitCode":null,"timedOut":false}}"#;
    let (fake, tools) = shared(Fake::says(
        &["unity_verify_change"],
        &report("passed", 0, Some(record)),
        false,
    ));
    let verdict = verify(tools, Some("run-c1"));
    assert_eq!(
        string(&fake.input(0), "evidenceRunId").as_deref(),
        Some("run-c1")
    );
    assert!(verdict.ok && verdict.ran);
    assert_eq!(verdict.errors, Some(0.0));
    // VERBATIM: the receiver hashes these bytes.
    assert_eq!(verdict.receipt, js(record));
}

#[test]
fn carries_the_receipt_of_a_compile_that_failed_and_of_one_whose_tool_errored() {
    let record = |exit: Option<i32>| {
        let code = exit.map_or_else(|| "null".to_owned(), |code| code.to_string());
        format!(
            r#"{{"schemaVersion":1,"runId":"r","kind":"compile","medium":"compiler","execution":{{"completed":{},"exitCode":{code},"timedOut":false}}}}"#,
            exit.is_some()
        )
    };
    let (_, failing) = shared(Fake::says(
        &["unity_verify_change"],
        &report("failed", 3, Some(&record(Some(1)))),
        true,
    ));
    let failed = verify(failing, Some("r"));
    assert!(!failed.ok && failed.ran);
    assert_eq!(failed.errors, Some(3.0));
    assert_eq!(failed.receipt, js(&record(Some(1))));
    // A killed compile: no exit code to state, and the verdict is "not run".
    let (_, killed) = shared(Fake::says(
        &["unity_verify_change"],
        &report("failed", 0, Some(&record(None))),
        false,
    ));
    let unmeasured = verify(killed, Some("r"));
    assert!(!unmeasured.ok && !unmeasured.ran);
    assert_eq!(unmeasured.receipt, js(&record(None)));
}

#[test]
fn says_nothing_about_evidence_when_no_run_was_issued() {
    let (fake, tools) = shared(Fake::says(
        &["unity_verify_change"],
        &report("passed", 0, None),
        false,
    ));
    let verdict = verify(tools, None);
    assert_eq!(fake.inputs(), ["{}"]);
    assert_eq!(verdict.receipt, None);
}

#[test]
fn an_errored_tool_is_not_measured_never_a_zero_error_compile() {
    for content in [
        "Unity Editor executable not found",
        "Operation timed out",
        // …including one whose text still carries a green-looking number.
        r#"{"compileErrors": 0, "exitCode": 0}"#,
    ] {
        let verdict = compiled(content, true);
        assert!(!verdict.ok && !verdict.ran, "{content}");
    }
    // BUT a COMPLETED compile that found errors is an answer, not a silence.
    let counted = compiled(r#"{"status":"failed","compileErrors": 5}"#, true);
    assert!(!counted.ok && counted.ran);
    assert_eq!(counted.errors, Some(5.0));
}

#[test]
fn a_zero_from_a_compile_that_has_not_finished_is_not_measured() {
    for content in [
        r#"{"status":"unknown","compileErrors":0}"#,
        r#"{"verified":false,"compileErrors":0,"exitCode":0}"#,
        r#"{"status":"compiling","compileErrors":0}"#,
    ] {
        let verdict = compiled(content, false);
        assert!(!verdict.ok && !verdict.ran, "{content}");
    }
}

#[test]
fn an_answer_with_no_verdict_in_it_is_not_measured() {
    let verdict = compiled("the editor is busy; try again later", false);
    assert!(!verdict.ok && !verdict.ran);
}

#[test]
fn a_counted_or_stated_success_is_green_and_counted_errors_are_red() {
    let green = compiled(r#"{"compileErrors": 0, "exitCode": 0}"#, false);
    assert!(green.ok && green.ran);
    assert_eq!(green.errors, Some(0.0));
    let stated = compiled(r#"{"lastSucceeded": true}"#, false);
    assert!(stated.ok && stated.ran);
    let red = compiled(r#"{"compileErrors": 11}"#, false);
    assert!(!red.ok && red.ran);
    assert_eq!(red.errors, Some(11.0));
    // A "failed" with no counted error says nothing about the code.
    let failed = compiled(r#"{"status": "failed"}"#, false);
    assert!(!failed.ok && !failed.ran);
}

// ─── The receipt ─────────────────────────────────────────────────────────────

fn receipt(content: &str) -> Option<JsString> {
    extract_receipt(&content.into())
}

#[test]
fn prefers_the_fence_falls_back_to_the_field_and_invents_nothing() {
    let record = r#"{"schemaVersion":1,"runId":"r"}"#;
    let quoted = sb_js::json::stringify(&Value::from(record)).unwrap();
    assert_eq!(
        receipt(&format!("report\n\n```strada-evidence\n{record}\n```")),
        js(record)
    );
    assert_eq!(
        receipt(&format!(r#"{{"status":"passed","receipt":{quoted}}}"#)),
        js(record)
    );
    for none in [
        r#"{"status":"passed"}"#,
        r#"{"status":"passed","receipt":"   "}"#,
        r#"{"status":"passed","receipt":{"schemaVersion":1}}"#,
        "not a report at all",
        "[1,2,3]",
    ] {
        assert_eq!(receipt(none), None, "{none}");
    }
}

#[test]
fn returns_the_fenced_block_exactly_as_the_producer_wrote_it() {
    let body = r#"{"schemaVersion":1,"runId":"r1","kind":"player-build"}"#;
    assert_eq!(
        receipt(&format!("PLAYER BUILT.\n\n```strada-evidence\n{body}\n```")),
        js(body)
    );
    // A report with no receipt, and one whose block is empty, carry none.
    assert_eq!(receipt("PLAYER BUILT."), None);
    assert_eq!(receipt("\n```strada-evidence\n\n```"), None);
    // The ordinary json verdict block is not a receipt.
    assert_eq!(receipt("```json\n{\"ok\":true}\n```"), None);
}

// ─── What parsePlayerBuildOutput and looksLikePlayer make of it ──────────────

fn claimed(artifact: &str) -> String {
    fenced("PLAYER BUILT.\n", artifact)
}

#[test]
fn an_existing_file_that_is_not_a_player_build_does_not_authenticate_it_codex_2026_09_11_d_12() {
    let files = Artifacts::new();
    let not_a_player = files.file("package.json", "{}");
    let parsed = parse(&claimed(&format!(
        r#"{{"ok":true,"reasons":[],"artifact":{{"path":"{not_a_player}","exists":true}}}}"#
    )));
    assert!(parsed.ran);
    assert_eq!(parsed.ok, Some(false));
    assert!(reasons(&parsed).contains("not a player artifact"));
    // A WebGL folder is a player build — one with a build in it.
    files.folder("WebGL/Build");
    files.file("WebGL/index.html", "<html>");
    files.file("WebGL/Build/game.data", filled(256 * 1024, 3));
    // …and the page has to load the build beside it (L#17).
    assert!(!player(&files.at("WebGL")));
    files.file("WebGL/index.html", LOADER_PAGE);
    assert!(player(&files.at("WebGL")));
    assert!(!player(&not_a_player));
}

#[test]
fn a_claimed_artifact_that_is_not_on_disk_is_not_a_successful_build_codex_2026_09_11_c_12() {
    let parsed = parse(&claimed(
        r#"{"ok":true,"reasons":[],"artifact":{"path":"/does/not/exist/Game.app","exists":true}}"#,
    ));
    assert!(parsed.ran);
    assert_eq!(parsed.ok, Some(false));
    assert!(reasons(&parsed).contains("is not on disk"));
}

#[test]
fn ok_without_an_artifact_on_disk_is_not_a_successful_build_codex_2026_09_11_b_3() {
    let parsed = parse(&claimed(
        r#"{"ok":true,"reasons":[],"artifact":{"exists":false}}"#,
    ));
    assert!(parsed.ran);
    assert_eq!(parsed.ok, Some(false));
    assert!(reasons(&parsed).contains("named no artifact"));
    assert_eq!(parsed.artifact_path, None);
}

#[test]
fn a_built_player_ran_ok_artifact_path_and_size_target_duration_scene_count() {
    let files = Artifacts::new();
    let app = files.game_app();
    let verdict = format!(
        r#"{{"ok":true,"reasons":[],"result":{{"built":true,"exitCode":0,"target":"StandaloneOSX","outputPath":"{app}","sizeBytes":88000000,"durationMs":118000,"warnings":3,"scenes":["a","b"],"errors":[]}},"artifact":{{"path":"{app}","exists":true,"sizeBytes":88000000}},"measuredAt":"2026-09-10T13:00:00.000Z"}}"#
    );
    let built = format!(
        "PLAYER BUILT (StandaloneOSX).\nTarget StandaloneOSX; 2 scene(s): Assets/Scenes/Orchard.unity, Assets/Scenes/Cellar.unity; 118 s; 3 warning(s); 0 error(s).\nArtifact: /p/Builds/StandaloneOSX/Game.app — 83.9 MB on disk.\n\n```json\n{verdict}\n```"
    );
    assert_eq!(
        parse(&built),
        PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            reasons: Some(Vec::new()),
            target: js("StandaloneOSX"),
            duration_ms: Some(118_000.0),
            scenes: Some(2.0),
            builder_exit_code: Some(0.0),
            artifact_path: js(&app),
            size_bytes: Some(88_000_000.0),
            detail: js("PLAYER BUILT (StandaloneOSX)."),
            measured_at: js("2026-09-10T13:00:00.000Z"),
            ..PlayerBuildEvidence::default()
        }
    );
}

#[test]
fn a_failed_build_keeps_its_reasons_and_names_no_artifact_an_artifact_that_does_not_exist_is_not_one()
 {
    let failed = fenced(
        "PLAYER BUILD FAILED.",
        r#"{"ok":false,"reasons":["build failed with exit code 21"],"result":{"target":"Android","scenes":[],"durationMs":5},"artifact":{"path":"/p/x.apk","exists":false,"sizeBytes":0}}"#,
    );
    let parsed = parse(&failed);
    assert!(parsed.ran);
    assert_eq!(parsed.ok, Some(false));
    assert_eq!(
        parsed.reasons,
        Some(vec!["build failed with exit code 21".into()])
    );
    assert_eq!(parsed.target, js("Android"));
    assert_eq!(parsed.artifact_path, None);
}

#[test]
fn no_verdict_or_a_broken_one_is_not_measured_with_the_first_line_as_the_reason() {
    let not_run = |detail: &str| PlayerBuildEvidence {
        ran: false,
        detail: js(detail),
        ..PlayerBuildEvidence::default()
    };
    assert_eq!(
        parse("Unity crashed before the builder ran\nmore"),
        not_run("Unity crashed before the builder ran")
    );
    assert_eq!(parse(""), not_run("the build tool returned no verdict"));
    assert_eq!(
        parse("x\n```json\n{not json\n```"),
        not_run("the build tool's verdict was not valid JSON")
    );
}

#[test]
fn rejects_a_name_a_size_and_a_padded_file_accepts_a_real_package() {
    let files = Artifacts::new();
    assert!(!player(&files.file("empty.app", "")));
    // Big enough, and nothing but padding: no package header.
    assert!(!player(&files.file("Padded.apk", "x".repeat(131_072))));
    // A real ZIP container, but too small to be a game.
    assert!(!player(&files.file("tiny.apk", zip(1024))));
    // A real, plausible package.
    assert!(player(&files.file("real.apk", zip(256 * 1024))));
    // A LINUX player is an ELF binary.
    let linux = files.program("Game.x86_64", elf(filled(256 * 1024, 1)));
    assert!(player(&linux));
    // …a well-formed header with no execute permission is not a player.
    files.mode("Game.x86_64", 0o644);
    assert!(!looks_like_player(&linux, "linux"));
    files.mode("Game.x86_64", 0o755);
    // …and neither is one whose class byte is nonsense.
    let mut wrong_class = elf(filled(256 * 1024, 1));
    wrong_class[4] = 9;
    assert!(!player(&files.program("BadClass.x86_64", wrong_class)));
    assert!(!player(
        &files.file("Fake.x86_64", filled(256 * 1024, 0x41))
    ));
}

#[test]
fn on_windows_where_no_file_has_an_execute_bit_judges_a_linux_or_mac_os_player_by_its_header() {
    let files = Artifacts::new();
    let windows = |path: &str| looks_like_player(path, "win32");
    let linux = files.file("WinBuilt.x86_64", elf(filled(256 * 1024, 1)));
    files.mode("WinBuilt.x86_64", 0o644);
    assert!(windows(&linux));

    files.folder("WinBuilt.app/Contents/MacOS");
    files.file("WinBuilt.app/Contents/MacOS/Game", mach_o());
    files.mode("WinBuilt.app/Contents/MacOS/Game", 0o644);
    assert!(windows(&files.at("WinBuilt.app")));

    let bare = files.file("WinBuiltGame", elf(filled(2 * 1024 * 1024, 1)));
    files.mode("WinBuiltGame", 0o644);
    assert!(windows(&bare));

    // …and the header is what stands in for the bit: padding is still not a binary.
    files.folder("PaddedBundle.app/Contents/MacOS");
    files.file(
        "PaddedBundle.app/Contents/MacOS/padding.bin",
        filled(64 * 1024, 7),
    );
    assert!(!windows(&files.at("PaddedBundle.app")));
    assert!(!windows(
        &files.file("PaddedGame", filled(2 * 1024 * 1024, 1))
    ));
}

#[test]
fn rejects_an_empty_bundle_and_accepts_one_with_a_binary_in_it() {
    let files = Artifacts::new();
    // The directory names are right and there is nothing inside anywhere.
    files.folder("Hollow.app/Contents/MacOS");
    assert!(!player(&files.at("Hollow.app")));
    // A plist alone is metadata, not a player.
    files.file("Hollow.app/Contents/Info.plist", "<plist/>");
    assert!(!player(&files.at("Hollow.app")));
    // The bundle with a real binary in it is a player.
    assert!(player(&files.game_app()));
    // A WEB BUILD IS ITS DATA.
    files.folder("WebGL2");
    files.file("WebGL2/index.html", padded_page());
    assert!(!player(&files.at("WebGL2")));
    files.folder("WebGL2/Build");
    files.file("WebGL2/Build/game.data", filled(256 * 1024, 5));
    assert!(player(&files.at("WebGL2")));
}

#[test]
fn rejects_an_empty_build_beside_a_padded_page_and_a_near_miss_elf_header() {
    let files = Artifacts::new();
    files.folder("WebGL3/Build");
    files.file("WebGL3/index.html", padded_page());
    // The payload has to be INSIDE the build directory.
    assert!(!player(&files.at("WebGL3")));
    files.file("WebGL3/Build/game.data", filled(256 * 1024, 2));
    assert!(player(&files.at("WebGL3")));
    // "AELF" is not an ELF header.
    let near_miss = files.file(
        "NearMiss.x86_64",
        joined(&[b"AELF", &filled(256 * 1024, 1)]),
    );
    assert!(!player(&near_miss));
}

#[test]
fn wants_the_page_and_the_data_not_one_of_them() {
    let files = Artifacts::new();
    files.folder("WebGL4/Build");
    files.file("WebGL4/index.html", padded_page());
    files.file("WebGL4/Build/build.log", "A".repeat(4096));
    assert!(!player(&files.at("WebGL4")));
    // Data with no page at all is not something anyone can open.
    files.folder("WebGL5/Build");
    files.file("WebGL5/Build/game.data", filled(256 * 1024, 4));
    assert!(!player(&files.at("WebGL5")));
    // A PAGE THAT LOADS NOTHING is not a web build.
    files.file("WebGL5/index.html", "<html>a WebGL build</html>");
    assert!(!player(&files.at("WebGL5")));
    files.file("WebGL5/index.html", LOADER_PAGE);
    assert!(player(&files.at("WebGL5")));
}

#[test]
fn refuses_five_magic_bytes_followed_by_65_531_zeros() {
    let files = Artifacts::new();
    let fake = joined(&[b"\x7fELF\x02", &filled(65_536 - 5, 0)]);
    assert!(!player(&files.program("FakeElf.x86_64", fake)));
    // …an ELF header shape with no content behind it is still not a player.
    assert!(!player(
        &files.program("Hollow.x86_64", elf(filled(2 * 1024 * 1024, 0)))
    ));
    // …and a header that declares no executable type is not one either.
    let mut relocatable = elf(filled(256 * 1024, 7));
    relocatable[16..18].copy_from_slice(&1_u16.to_le_bytes());
    assert!(!player(&files.program("NotExec.x86_64", relocatable)));
    // A ZIP is its central directory, not its first two bytes.
    let costume = joined(&[b"PK\x03\x04", &filled(256 * 1024, 3)]);
    assert!(!player(&files.file("Costume.apk", costume)));
    // An MZ with no PE signature behind it is not a Windows player.
    let mut pe = joined(&[b"MZ", &filled(256 * 1024, 3)]);
    assert!(!player(&files.file("Costume.exe", &pe)));
    pe[0x3c..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    assert!(player(&files.file("Costume.exe", &pe)));
}

#[test]
fn accepts_a_web_build_whose_entry_page_is_not_called_index_html_l_18() {
    let files = Artifacts::new();
    files.folder("WebGL6/Build");
    files.file("WebGL6/play.html", LOADER_PAGE);
    files.file("WebGL6/Build/game.data", filled(256 * 1024, 5));
    assert!(player(&files.at("WebGL6")));
}

#[test]
fn refuses_a_zip_signature_with_no_directory_a_page_that_loads_nothing_and_a_bundle_with_no_binary()
{
    let files = Artifacts::new();
    // Random bytes that merely CONTAIN the two signatures.
    let mut bytes = filled(256 * 1024, 3);
    bytes[..4].copy_from_slice(b"PK\x03\x04");
    let at = bytes.len() - 40;
    bytes[at..at + 4].copy_from_slice(b"PK\x05\x06");
    assert!(!player(&files.file("Costume2.apk", bytes)));

    // …a zip whose directory offset is right but holds ZERO entries…
    let local = joined(&[b"PK\x03\x04", &filled(256 * 1024, 9)]);
    let central = joined(&[b"PK\x01\x02", &[0; 42]]);
    let end = |entries: u16, offset: u32| {
        let mut eocd = vec![0_u8; 22];
        eocd[..4].copy_from_slice(b"PK\x05\x06");
        eocd[8..10].copy_from_slice(&entries.to_le_bytes());
        eocd[10..12].copy_from_slice(&entries.to_le_bytes());
        eocd[12..16].copy_from_slice(&46_u32.to_le_bytes());
        eocd[16..20].copy_from_slice(&offset.to_le_bytes());
        eocd
    };
    let offset = u32::try_from(local.len()).unwrap();
    let empty = joined(&[&local, &central, &end(0, offset)]);
    assert!(!player(&files.file("Empty.apk", empty)));
    // …and one whose offset points at something that is not a directory.
    let bogus = joined(&[&local, &end(1, 64)]);
    assert!(!player(&files.file("Bogus.apk", bogus)));

    // A page whose script does not exist beside it.
    files.folder("WebGL8/Build");
    files.file(
        "WebGL8/index.html",
        r#"<html><script src="Loader/game.js"></script></html>"#,
    );
    files.file("WebGL8/Build/game.data", filled(256 * 1024, 5));
    assert!(!player(&files.at("WebGL8")));

    files.folder("WebGL7/Build");
    files.file(
        "WebGL7/index.html",
        "<html><script>console.log('hello')</script></html>",
    );
    files.file("WebGL7/Build/game.data", filled(4096, 0));
    assert!(!player(&files.at("WebGL7")));
    // …and the same page once the file it names is really there.
    files.file("WebGL7/index.html", LOADER_PAGE);
    files.file("WebGL7/Build/game.loader.js", filled(8 * 1024, 1));
    files.file("WebGL7/Build/game.data", filled(256 * 1024, 5));
    assert!(player(&files.at("WebGL7")));

    // A bundle whose Contents holds data but no executable.
    files.folder("Padding.app/Contents/MacOS");
    files.file("Padding.app/Contents/padding.bin", filled(512 * 1024, 4));
    assert!(!player(&files.at("Padding.app")));
}

// ─── The guardian's play rung ────────────────────────────────────────────────

fn played(names: &[&str], content: &str, is_error: bool) -> VerifierAnswer {
    let (_, tools) = shared(Fake::says(names, content, is_error));
    let play = make_guardian_play(tools);
    run(async move { play("/p".to_owned()).await }).unwrap()
}

fn report_of(verdict: &str) -> String {
    format!("Play-through report\n\n```json\n{verdict}\n```")
}

fn said(answer: &VerifierAnswer) -> String {
    answer.detail.to_string_lossy()
}

const PLAYTHROUGH: &[&str] = &["unity_playthrough"];

#[test]
fn does_not_accept_an_empty_verdict_as_a_played_game() {
    let bare = played(PLAYTHROUGH, &report_of(r#"{"ok":true}"#), true);
    assert_eq!(bare.ran, Some(false));
    assert!(said(&bare).contains("no record of play"));
    // …and `{}` is not a game FAILURE either: nothing was measured.
    let empty = played(PLAYTHROUGH, &report_of("{}"), false);
    assert_eq!(empty.ran, Some(false));
}

#[test]
fn accepts_a_record_with_play_in_it_and_honours_the_tool_s_own_error_flag() {
    let record = r#"{"session":1,"actions":12,"outcome":"Won","sessions":[{"index":1,"outcome":"Won","actions":12}]}"#;
    let ok = report_of(&format!(r#"{{"ok":true,"reasons":[],"record":{record}}}"#));
    let good = played(PLAYTHROUGH, &ok, false);
    assert!(good.ok);
    assert_eq!(good.ran, Some(true));
    let flagged = played(PLAYTHROUGH, &ok, true);
    assert!(!flagged.ok);
    assert_eq!(flagged.ran, Some(true));
    let refused = played(
        PLAYTHROUGH,
        &report_of(&format!(
            r#"{{"ok":false,"reasons":["session 1 never ended"],"record":{record}}}"#
        )),
        false,
    );
    assert!(!refused.ok);
    assert_eq!(refused.ran, Some(true));
    assert!(said(&refused).contains("session 1 never ended"));
}

#[test]
fn says_the_rung_was_skipped_when_the_tool_is_not_registered() {
    let skipped = played(&[], "", false);
    assert_eq!(skipped.ran, Some(false));
    assert!(said(&skipped).contains("not registered"));
}

// ─── The messenger ───────────────────────────────────────────────────────────

fn messenger(
    channel: Rc<dyn HubMember>,
    broadcasts: &Rc<Cell<u32>>,
) -> impl Fn(&str) -> Result<(), sb_contracts::AppError> + use<> {
    let broadcasts = broadcasts.clone();
    let send = make_campaign_messenger(
        channel,
        Rc::new(move || broadcasts.set(broadcasts.get() + 1)),
    );
    move |chat_id: &str| {
        let (send, chat_id) = (send.clone(), chat_id.to_owned());
        run(async move { send(chat_id, "Your game is ready.".into()).await })
    }
}

#[test]
fn throws_when_the_channel_only_queued_the_message_and_returns_when_it_left() {
    let channel = Rc::new(Channel_::named("web"));
    channel.delivered.set(Some(true));
    let broadcasts = Rc::new(Cell::new(0));
    let send = messenger(channel.clone(), &broadcasts);
    send("chat-1").unwrap();
    channel.delivered.set(Some(false));
    let refused = send("chat-1").unwrap_err();
    assert!(
        refused
            .message
            .contains("queued for a client that is not connected")
    );
    // Both attempts reached the channel, and the status broadcast ran either way.
    assert_eq!(channel.sent.borrow().len(), 2);
    assert_eq!(broadcasts.get(), 2);
}

#[test]
fn still_says_queued_when_the_channel_is_a_hub_in_front_of_an_offline_web_member() {
    const WEB_CHAT: &str = "6f9619ff-8b86-d011-b42d-00c04fc964ff";
    let web = Channel_ {
        claims: Some(|id| id == WEB_CHAT),
        ..Channel_::named("web")
    };
    web.delivered.set(Some(false));
    let telegram = Channel_ {
        claims: Some(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
        ..Channel_::named("telegram")
    };
    let hub = HubChannel::new(
        vec![Rc::new(web), Rc::new(telegram)],
        OwnerStoreOption::None,
    )
    .unwrap();
    let send = messenger(Rc::new(hub), &Rc::default());
    let refused = send(WEB_CHAT).unwrap_err();
    assert!(
        refused
            .message
            .contains("queued for a client that is not connected")
    );
}

#[test]
fn uses_a_channel_that_cannot_tell_exactly_as_before() {
    let channel = Rc::new(Channel_::named("cli"));
    let send = messenger(channel.clone(), &Rc::default());
    send("chat-1").unwrap();
    let sent: Vec<String> = channel.sent.borrow().iter().map(|s| s.1.clone()).collect();
    assert_eq!(sent, ["Your game is ready."]);
}
