//! `supervisor/required-evidence.test.ts`. `requiredToolArguments` has no counterpart: it is
//! `required_argument_groups`, flattened as the original flattened it.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_orchestrate::supervisor::required_evidence::{
    EvidenceShortfall, NamedArgument, REQUIRED_EVIDENCE_PREFIX, TraceCall,
    describe_evidence_shortfall, missing_required_evidence, required_argument_groups,
    required_tools_in_prompt, sessions_satisfy, threshold_loop_tools,
};
use sb_turn::agents::tool_args_record::{record_tool_args, summarize_tool_args};
use sb_values::campaign::producer_evidence::MAX_SESSIONS_PER_RUN;

/// One row of a trace: tool, success, recorded arguments.
type Row = (&'static str, bool, Option<String>);

fn ok(tool: &'static str) -> Row {
    (tool, true, None)
}

fn failed(tool: &'static str) -> Row {
    (tool, false, None)
}

fn ran(tool: &'static str, args: &str) -> Row {
    (tool, true, Some(args.to_owned()))
}

fn missing(prompt: &str, rows: &[Row]) -> Vec<EvidenceShortfall> {
    let args: Vec<Option<JsString>> = rows
        .iter()
        .map(|(_, _, a)| a.as_deref().map(JsString::from))
        .collect();
    let trace: Vec<TraceCall<'_>> = rows
        .iter()
        .zip(&args)
        .map(|((tool_name, success, _), args)| TraceCall {
            tool_name,
            success: *success,
            args: args.as_ref(),
        })
        .collect();
    missing_required_evidence(&prompt.into(), &trace)
}

fn tools(shortfalls: &[EvidenceShortfall]) -> Vec<&str> {
    shortfalls.iter().map(|s| s.tool.as_str()).collect()
}

fn sorted_tools(shortfalls: &[EvidenceShortfall]) -> Vec<&str> {
    let mut names = tools(shortfalls);
    names.sort_unstable();
    names
}

fn required(prompt: &str) -> Vec<String> {
    required_tools_in_prompt(&prompt.into())
}

fn sorted_required(prompt: &str) -> Vec<String> {
    let mut names = required(prompt);
    names.sort();
    names
}

fn loop_tools(prompt: &str) -> Vec<String> {
    threshold_loop_tools(&prompt.into())
}

fn described(shortfalls: &[EvidenceShortfall]) -> String {
    describe_evidence_shortfall(shortfalls).to_string_lossy()
}

fn satisfy(declared: &str, actual: &str) -> bool {
    sessions_satisfy(&declared.into(), &actual.into())
}

/// `requiredToolArguments(prompt)`: every group's arguments, once each.
fn arguments(prompt: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for group in required_argument_groups(&prompt.into()) {
        for a in group.args {
            let value = a.value.to_string_lossy();
            let seen = out.iter().any(|(tool, key, have)| {
                *tool == group.tool && *key == a.key && have.to_lowercase() == value.to_lowercase()
            });
            if !seen {
                out.push((group.tool.clone(), a.key, value));
            }
        }
    }
    out
}

fn triple(tool: &str, key: &str, value: &str) -> (String, String, String) {
    (tool.to_owned(), key.to_owned(), value.to_owned())
}

fn named(key: &str, value: &str) -> NamedArgument {
    NamedArgument {
        key: key.to_owned(),
        value: value.into(),
    }
}

fn never(tool: &str, attempts: f64) -> EvidenceShortfall {
    EvidenceShortfall {
        tool: tool.to_owned(),
        attempts,
        argument: None,
        combination: None,
    }
}

fn wrong(tool: &str, attempts: f64, key: &str, value: &str) -> EvidenceShortfall {
    EvidenceShortfall {
        argument: Some(named(key, value)),
        ..never(tool, attempts)
    }
}

fn parsed(text: &str) -> Value {
    json::parse(text).unwrap()
}

fn summary_of(text: &str) -> Option<String> {
    summarize_tool_args(Some(&parsed(text)))
}

#[test]
fn the_traces_argument_copy_is_capped_deep_redacted_and_never_throws_codex_2026_09_11_d1_d15_d16() {
    let never_shown = concat!("sk-", "should-never-appear");
    let x = "x".repeat(200);
    let summary = summary_of(&format!(
        r#"{{"sessions":"all","apiKey":"{never_shown}","prompt":"{x}","nested":{{"a":1}},"nothing":null}}"#
    ))
    .unwrap();
    assert!(summary.contains(r#""sessions":"all""#));
    assert!(!summary.contains(never_shown));
    assert!(summary.contains("<redacted>"));
    assert!(!summary.contains("nothing"));
    // Nested credentials, and credentials inside ordinary values (D#1).
    let value = concat!("sk-", "FAKE-SECRET-VALUE-5678");
    let nested = summary_of(&format!(
        r#"{{"headers":{{"Authorization":"OPAQUE-NESTED-CREDENTIAL-0001"}},"env":[{{"name":"API_KEY","value":"{value}"}}],"command":"curl --token FAKE-SECRET-VALUE-9012 https://x"}}"#
    ))
    .unwrap();
    assert!(!nested.contains("OPAQUE-NESTED-CREDENTIAL-0001"));
    assert!(!nested.contains("FAKE-SECRET-VALUE-5678"));
    assert!(!nested.contains("FAKE-SECRET-VALUE-9012"));
    // Every field stays parseable, however many there are (D#15).
    let y = "y".repeat(60);
    let many: String = (0..8).map(|i| format!(r#","field{i}":"{y}""#)).collect();
    let kept = parsed(&summary_of(&format!(r#"{{"sessions":"all"{many}}}"#)).unwrap());
    assert_eq!(
        kept.get("sessions")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
            .as_deref(),
        Some("all")
    );
    // Exotic input is recorded, not thrown on (D#16). A JSON value holds no cycle and no
    // BigInt: depth stands for the cycle, `Undefined` for a `toJSON` returning nothing.
    let mut deep = Value::Null;
    for _ in 0..1000 {
        let mut object = Object::new();
        object.insert("self", deep);
        deep = object.into();
    }
    let _ = summarize_tool_args(Some(&deep));
    let mut inner = Object::new();
    inner.insert("n", Value::Undefined);
    let mut outer = Object::new();
    outer.insert("nested", Value::from(inner));
    let _ = summarize_tool_args(Some(&outer.into()));
    assert_eq!(summarize_tool_args(None), None);
    assert_eq!(summary_of("{}"), None);
}

#[test]
fn a_tool_that_ran_the_wrong_way_is_not_evidence_codex_2026_09_11_review_b_13_residue() {
    let prompt =
        r#"Prove the levels: run unity_playthrough with sessions "all" and report the catalog."#;
    assert_eq!(
        arguments(prompt),
        [triple("unity_playthrough", "sessions", "all")]
    );
    let narrow = missing(prompt, &[ran("unity_playthrough", r#"{"sessions":"2"}"#)]);
    assert_eq!(narrow, [wrong("unity_playthrough", 1.0, "sessions", "all")]);
    assert!(described(&narrow).contains(r#"with sessions "all""#));
    assert!(missing(prompt, &[ran("unity_playthrough", r#"{"sessions":"all"}"#)]).is_empty());
    // A call with no recorded arguments cannot show the task's own argument.
    assert_eq!(
        missing(prompt, &[ok("unity_playthrough")]),
        [wrong("unity_playthrough", 1.0, "sessions", "all")]
    );
    assert!(arguments(r#"unity_playthrough is a tool; the scene is named "Atrium"."#).is_empty());
}

#[test]
fn the_argument_gate_is_narrow_same_call_and_knows_the_unfiltered_flag_codex_2026_09_11_d9_11_d14()
{
    assert!(arguments(r#"Run unity_playthrough and report "all good"."#).is_empty());
    assert!(arguments(r#"Run unity_playthrough with {"sessions":"all"}"#).is_empty());
    assert_eq!(
        arguments(
            r#"Run unity_playthrough with sessions "all", then use unity_build_player with target "android"."#
        ),
        [
            triple("unity_playthrough", "sessions", "all"),
            triple("unity_build_player", "target", "android"),
        ]
    );

    // One call must satisfy every named argument (D#10).
    let two = r#"run unity_playthrough with sessions "all" and mode "fast""#;
    assert_eq!(
        missing(
            two,
            &[
                ran("unity_playthrough", r#"{"sessions":"all","mode":"slow"}"#),
                ran("unity_playthrough", r#"{"sessions":"2","mode":"fast"}"#),
            ]
        )
        .len(),
        1
    );
    assert!(
        missing(
            two,
            &[ran(
                "unity_playthrough",
                r#"{"sessions":"all","mode":"fast"}"#
            )]
        )
        .is_empty()
    );

    // "FULL suite UNFILTERED" is a requirement (D#11).
    let unfiltered = "Run the FULL PlayMode suite UNFILTERED using unity_test_run.";
    assert_eq!(
        arguments(unfiltered),
        [triple("unity_test_run", "unfiltered", "true")]
    );
    assert_eq!(
        missing(
            unfiltered,
            &[ran("unity_test_run", r#"{"filter":"Smoke"}"#)]
        )
        .len(),
        1
    );
    assert!(
        missing(
            unfiltered,
            &[ran("unity_test_run", r#"{"scene":"Atrium"}"#)]
        )
        .is_empty()
    );
}

#[test]
fn names_the_tool_whatever_verb_the_sentence_uses_codex_2026_09_11_b13() {
    assert_eq!(
        required("execute unity_playthrough when the scene loads"),
        ["unity_playthrough"]
    );
    assert_eq!(
        required("run the full PlayMode suite using unity_test_run"),
        ["unity_test_run"]
    );
    assert_eq!(
        required("prove it via unity_build_player"),
        ["unity_build_player"]
    );
    assert_eq!(
        required("call unity_verify_change first"),
        ["unity_verify_change"]
    );
    assert!(required("unity_playthrough is a tool that exists").is_empty());
}

const PROMPT: &str = "Register the driver. Then run unity_verify_change, then run unity_playthrough (no arguments) and report its verdict VERBATIM. Run the unity_build_player afterwards.";

#[test]
fn reads_the_tools_the_prompt_tells_the_worker_to_run() {
    assert_eq!(
        required(PROMPT),
        [
            "unity_verify_change",
            "unity_playthrough",
            "unity_build_player"
        ]
    );
    assert!(required("Bind sprites with unity_bind_sprite and commit.").is_empty());
}

#[test]
fn a_required_tool_with_no_successful_call_is_a_shortfall_never_ran_or_ran_and_failed() {
    let mut trace = vec![
        ok("file_edit"),
        ok("unity_verify_change"),
        failed("unity_playthrough"),
        failed("unity_playthrough"),
    ];
    let shortfalls = missing(PROMPT, &trace);
    assert_eq!(
        shortfalls,
        [
            never("unity_playthrough", 2.0),
            never("unity_build_player", 0.0)
        ]
    );
    assert_eq!(
        described(&shortfalls),
        "REQUIRED EVIDENCE MISSING: the task says run unity_playthrough; 2 run(s), none ok; the task says run unity_build_player; it never ran in this node — the result is not done whatever the report says."
    );
    trace.extend([ok("unity_playthrough"), ok("unity_build_player")]);
    assert!(missing(PROMPT, &trace).is_empty());
}

const LOOP: &str = concat!(
    "Mission: re-encode stale audio stems in batches. Each batch is ONE unit of work: call unity_delivery_measure once ",
    "and take the first 5 stale paths it lists; then call unity_generate_sprite once, with `batch` ",
    "holding 5 items; then call unity_delivery_measure again and report the new number. ",
    "Repeat batches until the measured count is below 3, then finish with the count you MEASURED.",
);

#[test]
fn accepts_a_node_that_measured_and_found_nothing_to_do() {
    assert!(missing(LOOP, &[ok("unity_delivery_measure")]).is_empty());
}

#[test]
fn still_rejects_a_node_that_ran_none_of_the_tools_it_was_told_to() {
    assert_eq!(
        sorted_tools(&missing(LOOP, &[])),
        ["unity_delivery_measure", "unity_generate_sprite"]
    );
    assert_eq!(missing(LOOP, &[ok("git_status")]).len(), 2);
}

#[test]
fn leaves_an_ordinary_instruction_demanding_every_tool_it_names() {
    let plain = "Run unity_verify_change, then run unity_playthrough and report its verdict.";
    assert_eq!(
        tools(&missing(plain, &[ok("unity_verify_change")])),
        ["unity_playthrough"]
    );
    assert_eq!(
        required("execute unity_playthrough when the scene loads"),
        ["unity_playthrough"]
    );
    assert!(required("If the scene is empty, run unity_bind_sprite to fix it.").is_empty());
    assert!(required("Run unity_playthrough as needed.").is_empty());
}

#[test]
fn reads_a_tool_name_written_as_code() {
    assert_eq!(
        required(r#"Run `unity_playthrough` with sessions "all"."#),
        ["unity_playthrough"]
    );
    assert_eq!(
        required("Run **unity_verify_change** before reporting."),
        ["unity_verify_change"]
    );
}

#[test]
fn an_unconditional_instruction_outranks_a_later_conditional_one() {
    assert_eq!(
        required("Run unity_playthrough. If it fails, run unity_playthrough again."),
        ["unity_playthrough"]
    );
    assert!(required("If the scene is empty, run unity_bind_sprite to fix it.").is_empty());
}

#[test]
fn a_threshold_loop_waives_its_own_tools_not_the_work_beside_it() {
    let prompt = concat!(
        "Re-encode stale audio stems in batches: call unity_delivery_measure, then call unity_generate_sprite twice. ",
        "Repeat until the measured stale count is below 3.\n\n",
        "Then run unity_build_player for Android and report its artifact.",
    );
    assert_eq!(
        tools(&missing(prompt, &[ok("unity_delivery_measure")])),
        ["unity_build_player"]
    );
}

const TWO_BUILDS: &str =
    r#"Run unity_build_player with target "Android". Run unity_build_player with target "iOS"."#;
const ANDROID: &str = r#"{"target":"Android"}"#;
const IOS: &str = r#"{"target":"iOS"}"#;

#[test]
fn accepts_one_call_per_named_value_of_the_same_argument() {
    assert!(
        missing(
            TWO_BUILDS,
            &[
                ran("unity_build_player", ANDROID),
                ran("unity_build_player", IOS)
            ]
        )
        .is_empty()
    );
}

#[test]
fn still_names_the_value_nobody_built() {
    assert_eq!(
        missing(TWO_BUILDS, &[ran("unity_build_player", ANDROID)]),
        [wrong("unity_build_player", 1.0, "target", "iOS")]
    );
}

#[test]
fn different_keys_must_still_meet_in_one_call_d10_stands() {
    let prompt = r#"Run the full suite UNFILTERED using unity_test_run with filter "all"."#;
    assert_eq!(
        missing(
            prompt,
            &[
                ran("unity_test_run", r#"{"filter":"all"}"#),
                ran("unity_test_run", r#"{"unfiltered":true}"#),
            ]
        )
        .len(),
        1
    );
    assert!(
        missing(
            prompt,
            &[ran(
                "unity_test_run",
                r#"{"filter":"all","unfiltered":true}"#
            )]
        )
        .is_empty()
    );
}

#[test]
fn reads_an_argument_beside_a_code_formatted_tool_name() {
    let prompt = r#"Run `unity_playthrough` with sessions "all"."#;
    assert_eq!(required(prompt), ["unity_playthrough"]);
    assert_eq!(
        arguments(prompt),
        [triple("unity_playthrough", "sessions", "all")]
    );
    assert_eq!(
        missing(
            prompt,
            &[ran("unity_playthrough", r#"{"sessions":"smoke"}"#)]
        ),
        [wrong("unity_playthrough", 1.0, "sessions", "all")]
    );
}

#[test]
fn a_conditional_clause_does_not_govern_the_unconditional_one_beside_it() {
    assert_eq!(
        required("Run unity_playthrough; if it fails, run unity_playthrough again."),
        ["unity_playthrough"]
    );
    assert!(required("If the scene fails to load; run unity_playthrough again").is_empty());
}

#[test]
fn a_threshold_loop_waives_its_own_body_not_the_work_written_after_it() {
    let prompt = concat!(
        "Call unity_generate_sprite for each stale stem and repeat batches until the measured stale count is below 3. ",
        "Then run unity_build_player for the GDD's platform.",
    );
    assert_eq!(loop_tools(prompt), ["unity_generate_sprite"]);
    assert_eq!(
        missing(prompt, &[ran("unity_generate_sprite", "{}")]),
        [never("unity_build_player", 0.0)]
    );
}

#[test]
fn a_prompt_may_state_its_evidence_outright_in_any_language() {
    let prompt = format!(
        "Exécutez unity_playthrough avec toutes les sessions.\n\n{REQUIRED_EVIDENCE_PREFIX} unity_playthrough sessions=\"all\"; unity_build_player"
    );
    assert_eq!(
        sorted_required(&prompt),
        ["unity_build_player", "unity_playthrough"]
    );
    assert_eq!(
        arguments(&prompt),
        [triple("unity_playthrough", "sessions", "all")]
    );
    assert!(
        missing(
            &prompt,
            &[
                ran("unity_playthrough", r#"{"sessions":"all"}"#),
                ran("unity_build_player", "{}"),
            ]
        )
        .is_empty()
    );
}

#[test]
fn a_declared_requirement_is_not_waived_by_a_threshold_loop() {
    let prompt = format!(
        "Call unity_generate_sprite, then call unity_build_player, and repeat until the stale count is below 3.\n\n{REQUIRED_EVIDENCE_PREFIX} unity_build_player"
    );
    assert_eq!(
        missing(&prompt, &[ran("unity_generate_sprite", "{}")]),
        [never("unity_build_player", 0.0)]
    );
}

#[test]
fn a_condition_governs_its_clause_and_the_next_not_the_rest_of_the_sentence() {
    assert_eq!(
        required("If needed, run unity_verify_change; then always run unity_build_player."),
        ["unity_build_player"]
    );
}

#[test]
fn a_loop_written_after_the_work_does_not_waive_the_work() {
    let prompt =
        "Run unity_build_player. Call unity_generate_sprite and repeat until the count is below 3.";
    assert_eq!(loop_tools(prompt), ["unity_generate_sprite"]);
    assert_eq!(
        tools(&missing(prompt, &[ok("unity_generate_sprite")])),
        ["unity_build_player"]
    );
}

#[test]
fn a_conditional_instruction_demands_no_arguments_either() {
    let prompt = r#"Run `unity_build_player` with target "Android". If porting to iOS, run `unity_build_player` with target "iOS"."#;
    assert_eq!(
        arguments(prompt),
        [triple("unity_build_player", "target", "Android")]
    );
    assert!(missing(prompt, &[ran("unity_build_player", ANDROID)]).is_empty());
}

#[test]
fn an_instructions_arguments_are_satisfied_together_or_not_at_all() {
    let prompt = concat!(
        r#"Run unity_build_player with target "Android" and scene "Atrium". "#,
        r#"Run unity_build_player with target "iOS" and scene "Cellar"."#,
    );
    assert!(
        missing(
            prompt,
            &[
                ran(
                    "unity_build_player",
                    r#"{"target":"Android","scene":"Atrium"}"#
                ),
                ran("unity_build_player", r#"{"target":"iOS","scene":"Cellar"}"#),
            ]
        )
        .is_empty()
    );
    let crossed = missing(
        prompt,
        &[
            ran(
                "unity_build_player",
                r#"{"target":"Android","scene":"Cellar"}"#,
            ),
            ran("unity_build_player", r#"{"target":"iOS","scene":"Atrium"}"#),
        ],
    );
    assert_eq!(crossed.len(), 1);
    assert_eq!(
        crossed[0].combination,
        Some(vec![named("target", "Android"), named("scene", "Atrium")])
    );
    assert!(described(&crossed).contains(r#"target "Android" and scene "Atrium" in ONE call"#));
}

#[test]
fn keeps_a_value_that_contains_a_semicolon_and_a_long_one() {
    let semi = format!(
        "{REQUIRED_EVIDENCE_PREFIX} unity_playthrough scene=\"Assets/Scenes/Atrium;Cellar.unity\""
    );
    assert_eq!(
        arguments(&semi),
        [triple(
            "unity_playthrough",
            "scene",
            "Assets/Scenes/Atrium;Cellar.unity"
        )]
    );
    let long = "Assets/Scenes/WinterArchive/NorthWing/AtriumAndCellarSequence.unity";
    assert!(long.encode_utf16().count() > 60);
    assert_eq!(
        arguments(&format!(
            "{REQUIRED_EVIDENCE_PREFIX} unity_playthrough scene=\"{long}\""
        )),
        [triple("unity_playthrough", "scene", long)]
    );
    let two = format!(
        "{REQUIRED_EVIDENCE_PREFIX} unity_build_player target=\"Android\"; unity_playthrough sessions=\"all\""
    );
    assert_eq!(
        sorted_required(&two),
        ["unity_build_player", "unity_playthrough"]
    );
    assert_eq!(arguments(&two).len(), 2);
}

#[test]
fn does_not_let_separate_calls_satisfy_separate_arguments_of_one_declaration() {
    let prompt = format!(
        "{REQUIRED_EVIDENCE_PREFIX} unity_build_player target=\"Android\" scene=\"Atrium\""
    );
    let crossed = missing(
        &prompt,
        &[
            ran(
                "unity_build_player",
                r#"{"target":"Android","scene":"Other"}"#,
            ),
            ran("unity_build_player", r#"{"target":"iOS","scene":"Atrium"}"#),
        ],
    );
    assert_eq!(crossed.len(), 1);
    assert_eq!(
        crossed[0].combination,
        Some(vec![named("target", "Android"), named("scene", "Atrium")])
    );
    assert!(
        missing(
            &prompt,
            &[ran(
                "unity_build_player",
                r#"{"target":"Android","scene":"Atrium"}"#
            )]
        )
        .is_empty()
    );
    let two = format!(
        "{REQUIRED_EVIDENCE_PREFIX} unity_build_player target=\"Android\"; unity_build_player target=\"iOS\""
    );
    assert!(
        missing(
            &two,
            &[
                ran("unity_build_player", ANDROID),
                ran("unity_build_player", IOS)
            ]
        )
        .is_empty()
    );
}

/// The campaign's own final-sprint prompt, in the form it writes.
fn final_sprint() -> String {
    format!(
        "FINAL DELIVERY PROOFS: run the FULL PlayMode suite UNFILTERED.\n\n{REQUIRED_EVIDENCE_PREFIX} unity_test_run unfiltered=\"true\""
    )
}

#[test]
fn a_filter_beside_the_flag_is_a_filtered_run_whichever_key_carries_it() {
    for args in [
        r#"{"mode":"play","filter":{"testNames":["Smoke"]},"unfiltered":true}"#,
        r#"{"mode":"play","testFilter":"Ledger.Tests","unfiltered":true}"#,
        r#"{"mode":"play","categoryNames":["Fast"],"unfiltered":true}"#,
        r#"{"mode":"play","assemblyNames":["Orchard.Inventory.Tests"],"unfiltered":true}"#,
        r#"{"mode":"play","filter":{"categoryNames":["Fast"]},"unfiltered":"true"}"#,
    ] {
        assert_eq!(
            missing(&final_sprint(), &[ran("unity_test_run", args)]).len(),
            1,
            "{args}"
        );
    }
}

#[test]
fn an_empty_filter_narrows_nothing_and_neither_does_one_that_names_the_whole_suite() {
    for args in [
        r#"{"mode":"play","unfiltered":true}"#,
        r#"{"mode":"play","filter":{},"unfiltered":true}"#,
        r#"{"mode":"play","filter":{"testNames":[]},"unfiltered":true}"#,
        r#"{"mode":"play","testFilter":"","unfiltered":true}"#,
        r#"{"mode":"play","filter":"all","unfiltered":true}"#,
    ] {
        assert!(
            missing(&final_sprint(), &[ran("unity_test_run", args)]).is_empty(),
            "{args}"
        );
    }
}

#[test]
fn no_flag_at_all_a_filter_key_the_check_did_not_know_still_narrows_the_run() {
    let narrowed = r#"{"mode":"play","testFilter":"Ledger.Tests"}"#;
    assert_eq!(
        missing(&final_sprint(), &[ran("unity_test_run", narrowed)]).len(),
        1
    );
    assert!(
        missing(
            &final_sprint(),
            &[ran("unity_test_run", r#"{"mode":"play"}"#)]
        )
        .is_empty()
    );
}

#[test]
fn declared_all_is_covered_by_all_or_a_leading_contiguous_batch_at_least_the_producers_cap_long() {
    assert_eq!(f64::from(MAX_SESSIONS_PER_RUN as u32), 12.0);
    for (actual, covered) in [
        ("all", true),
        ("1-12", true),
        ("1-13", true),
        ("1,2,3,4,5,6,7,8,9,10,11,12", true),
        ("1", false),
        ("1-3", false),
        ("1,2,3", false),
        ("1-11", false),
        ("2,4", false),
        ("2-5", false),
        ("2-13", false),
    ] {
        assert_eq!(satisfy("all", actual), covered, "{actual}");
    }
    assert!(satisfy("ALL", " All "));
}

#[test]
fn a_declared_explicit_set_is_covered_by_all_only_within_the_cap_or_by_a_superset() {
    for (declared, actual, covered) in [
        ("1-3", "all", true),
        ("1", "all", true),
        ("2,4,5", "all", true),
        ("1-12", "all", true),
        ("13", "all", false),
        ("1-13", "all", false),
        ("13", "13", true),
        ("13", "1-13", false),
        ("13", "1-12", false),
        ("1-3", "1-12", true),
        ("1-3", "1-2", false),
        ("2,4,5", "1-5", true),
        ("2,4,5", "5, 4, 2", true),
    ] {
        assert_eq!(satisfy(declared, actual), covered, "{declared} by {actual}");
    }
}

#[test]
fn anything_unparsable_matches_nothing() {
    for garbage in ["smoke", "", "1-", "3-1", "1,,2", "a-b", "0", "0-3"] {
        assert!(!satisfy(garbage, "all"), "{garbage}");
        assert!(!satisfy(garbage, "1-3"), "{garbage}");
        assert!(!satisfy("all", garbage), "{garbage}");
        assert!(!satisfy("1-3", garbage), "{garbage}");
    }
}

#[test]
fn an_endpoint_past_the_safe_integer_range_is_unparsable_not_an_infinite_loop() {
    let unsafe_range = "9007199254740992-9007199254740992";
    assert!(!satisfy(unsafe_range, "all"));
    assert!(!satisfy("all", unsafe_range));
    assert!(!satisfy("1-3", unsafe_range));
    assert!(!satisfy(unsafe_range, unsafe_range));
    assert!(!satisfy("9007199254740992", "all"));
    assert!(!satisfy("all", "1-9007199254740993"));
    assert!(satisfy("9007199254740991", "9007199254740991"));
}

#[test]
fn an_old_prompt_declaring_all_accepts_the_leading_batch_the_coordinator_now_asks_for() {
    let old = format!(
        "Prove the levels.\n\n{REQUIRED_EVIDENCE_PREFIX} unity_playthrough sessions=\"all\""
    );
    let playthrough = |args: &str| missing(&old, &[ran("unity_playthrough", args)]);
    let refused = [wrong("unity_playthrough", 1.0, "sessions", "all")];
    assert!(playthrough(r#"{"sessions":"1-12"}"#).is_empty());
    assert_eq!(playthrough(r#"{"sessions":"1-3"}"#), refused);
    assert_eq!(playthrough(r#"{"sessions":"2,4"}"#), refused);
    assert_eq!(playthrough("{}"), refused);
    let build = format!("{REQUIRED_EVIDENCE_PREFIX} unity_build_player target=\"1-3\"");
    assert_eq!(
        missing(&build, &[ran("unity_build_player", r#"{"target":"all"}"#)]).len(),
        1
    );
}

#[test]
fn one_13_runs_1_12_so_it_does_not_cover_13_a_list_runs_in_the_order_named() {
    for (declared, actual, covered) in [
        ("13", "1-13", false),
        ("12", "1-13", true),
        ("13", "13,1,2,3,4,5,6,7,8,9,10,11,12,14", true),
        ("14", "13,1,2,3,4,5,6,7,8,9,10,11,12,14", false),
        ("12", "1,1,2,3,4,5,6,7,8,9,10,11,12", false),
        ("11", "1,1,2,3,4,5,6,7,8,9,10,11,12", true),
        ("all", "13,1-12", false),
        ("all", "1-12", true),
    ] {
        assert_eq!(satisfy(declared, actual), covered, "{declared} by {actual}");
    }
}

#[test]
fn keeps_the_order_that_stands_beside_a_prohibition_and_not_the_denied_argument() {
    let prompt = r#"Run unity_build_player with target "Android", never with target "iOS". Do not run unity_delete_scene."#;
    assert_eq!(required(prompt), ["unity_build_player"]);
    assert_eq!(
        arguments(prompt),
        [triple("unity_build_player", "target", "Android")]
    );
}

/// `run(input)` of the empty-filter cases: the trace holds what the recorder kept of `input`.
fn run_recorded(input: &str) -> Vec<EvidenceShortfall> {
    let demand = format!("{REQUIRED_EVIDENCE_PREFIX} unity_test_run unfiltered=\"true\"");
    let args = record_tool_args(Some(&parsed(input)));
    missing(&demand, &[("unity_test_run", true, args)])
}

#[test]
fn accepts_only_empty_filters() {
    assert!(run_recorded(r#"{"filter":{},"categories":[]}"#).is_empty());
}

#[test]
fn accepts_an_empty_filter_beside_a_real_argument() {
    assert!(run_recorded(r#"{"mode":"EditMode","filter":{"testNames":[]}}"#).is_empty());
}

#[test]
fn accepts_an_empty_string() {
    assert!(run_recorded(r#"{"filter":""}"#).is_empty());
}

#[test]
fn still_refuses_a_filter_that_names_a_test() {
    assert_eq!(
        run_recorded(r#"{"filter":{"testNames":["Smoke"]},"categories":[]}"#).len(),
        1
    );
}

macro_rules! demands_it {
    ($($name:ident: $prompt:literal,)*) => {$(
        #[test]
        fn $name() {
            assert_eq!(required($prompt), ["unity_playthrough"]);
        }
    )*};
}

macro_rules! demands_nothing {
    ($($name:ident: $prompt:literal,)*) => {$(
        #[test]
        fn $name() {
            assert!(required($prompt).is_empty());
        }
    )*};
}

macro_rules! still_demands_it {
    ($($name:ident: $prompt:literal,)*) => {$(
        #[test]
        fn $name() {
            assert_eq!(required($prompt), ["unity_build_player"]);
        }
    )*};
}

demands_nothing! {
    demands_nothing_do_not_run_unity_build_player_in_this_step: "Do not run unity_build_player in this step.",
    demands_nothing_never_call_unity_delete_scene: "Never call unity_delete_scene.",
    demands_nothing_you_must_not_use_unity_delete_scene: "You must not use unity_delete_scene.",
    demands_nothing_dont_under_any_circumstances_run_unity_delete_scene: "Don't, under any circumstances, run unity_delete_scene.",
    demands_nothing_finish_without_ever_running_anything_else_and_do_not_invoke_unity_delete_scene: "Finish without ever running anything else and do not invoke unity_delete_scene.",
    demands_nothing_use_no_unity_delete_scene_here: "Use no unity_delete_scene here.",
    demands_nothing_edit_the_file_by_hand_instead_of_using_unity_delete_scene: "Edit the file by hand instead of using unity_delete_scene.",
    demands_nothing_there_is_no_need_to_run_unity_build_player_again: "There is no need to run unity_build_player again.",
    demands_nothing_the_scene_built_using_unity_create_scene_is_already_in_place: "The scene built using unity_create_scene is already in place.",
}

still_demands_it! {
    still_demands_it_run_unity_build_player: "Run unity_build_player.",
    still_demands_it_do_not_forget_to_run_unity_build_player: "Do not forget to run unity_build_player.",
    still_demands_it_do_not_report_done_until_you_have_run_unity_build_player: "Do not report done until you have run unity_build_player.",
    still_demands_it_do_not_guess_run_unity_build_player: "Do not guess, run unity_build_player.",
    still_demands_it_do_not_edit_files_before_you_run_unity_build_player: "Do not edit files before you run unity_build_player.",
    still_demands_it_the_player_must_be_built_using_unity_build_player: "The player must be built using unity_build_player.",
    still_demands_it_never_skip_the_build_run_unity_build_player: "Never skip the build: run unity_build_player.",
    still_demands_it_never_deliver_without_using_unity_build_player: "Never deliver without using unity_build_player.",
    still_demands_it_do_not_finish_without_a_call_to_unity_build_player: "Do not finish without a call to unity_build_player.",
    still_demands_it_dont_stop_without_running_the_step_via_unity_build_player: "Don't stop without running the step via unity_build_player.",
}

demands_it! {
    demands_it_do_not_modify_code_just_run_unity_playthrough: "Do not modify code just run unity_playthrough.",
    demands_it_no_need_to_rebuild_just_run_unity_playthrough: "No need to rebuild just run unity_playthrough.",
    demands_it_avoid_editing_scripts_and_run_unity_playthrough: "Avoid editing scripts and run unity_playthrough.",
    demands_it_there_are_no_unit_tests_so_run_unity_playthrough: "There are no unit tests so run unity_playthrough.",
    demands_it_do_not_hesitate_to_use_unity_playthrough: "Do not hesitate to use unity_playthrough.",
    demands_it_without_touching_the_scene_run_unity_playthrough: "Without touching the scene run unity_playthrough.",
    demands_it_instead_of_guessing_run_unity_playthrough: "Instead of guessing run unity_playthrough.",
    demands_it_results_are_produced_using_unity_playthrough: "Results are produced using unity_playthrough.",
    demands_it_make_sure_the_menu_is_not_blank_using_unity_playthrough: "Make sure the menu is not blank using unity_playthrough.",
    demands_it_verify_the_lamp_does_not_flicker_using_unity_playthrough: "Verify the lamp does not flicker using unity_playthrough.",
    demands_it_do_not_modify_the_scene_to_run_unity_playthrough: "Do not modify the scene to run unity_playthrough.",
    demands_it_do_not_wait_to_run_unity_playthrough: "Do not wait to run unity_playthrough.",
    demands_it_believe_it_or_not_run_unity_playthrough: "Believe it or not, run unity_playthrough.",
}

demands_nothing! {
    demands_nothing_never_call_unity_delete_scene_or_use_unity_delete_asset: "Never call unity_delete_scene or use unity_delete_asset.",
    demands_nothing_neither_run_unity_build_player_nor_call_unity_playthrough: "Neither run unity_build_player nor call unity_playthrough.",
    demands_nothing_do_not_build_or_run_unity_build_player: "Do not build or run unity_build_player.",
    demands_nothing_under_no_circumstances_run_unity_delete_scene: "Under no circumstances run unity_delete_scene.",
    demands_nothing_do_not_under_any_circumstances_run_unity_delete_scene: "Do not under any circumstances run unity_delete_scene.",
    demands_nothing_do_not_at_this_stage_invoke_unity_delete_scene: "Do not, at this stage, invoke unity_delete_scene.",
    demands_nothing_never_in_any_scene_call_unity_delete_scene: "Never, in any scene, call unity_delete_scene.",
    demands_nothing_the_worker_must_not_however_tempting_run_unity_delete_scene: "The worker must not, however tempting, run unity_delete_scene.",
    demands_nothing_do_not_ask_the_user_to_run_unity_build_player: "Do not ask the user to run unity_build_player.",
    demands_nothing_do_not_tell_the_user_to_run_unity_build_player: "Do not tell the user to run unity_build_player.",
    demands_nothing_avoid_using_unity_delete_scene: "Avoid using unity_delete_scene.",
    demands_nothing_do_not_create_new_scenes_using_unity_create_scene: "Do not create new scenes using unity_create_scene.",
    demands_nothing_the_pond_must_not_be_built_using_unity_create_scene: "The pond must not be built using unity_create_scene.",
}
