//! The campaign storage's JSON codec: the original producers' objects come back byte for byte,
//! odd stored values do not stop a read, and a save keeps what the campaign did not change.

use std::path::Path;

use sb_acceptance::campaign::campaign_storage::codec::{
    decode_green_input, decode_ledger, decode_milestone, decode_test_ref, decode_writer,
    encode_green_input, encode_judgement, encode_ledger, encode_milestone, encode_test_ref,
    encode_writer, merge,
};
use sb_acceptance::campaign::scope_verdict::judge_milestone;
use sb_js::json::{Value, parse, stringify};

fn json(text: &str) -> Value {
    parse(text).expect("test JSON parses")
}

fn text(value: &Value) -> String {
    stringify(value).expect("test JSON writes")
}

/// One field of a milestone through the codec.
fn milestone_field(key: &str, value: &Value) -> Value {
    let mut stored = sb_js::json::Object::new();
    stored.insert(key, value.clone());
    let written = encode_milestone(&decode_milestone(&Value::Object(stored)));
    written.get(key).cloned().unwrap_or(Value::Null)
}

fn through_codec(op: &str, value: &Value) -> Value {
    match op {
        "ledger" => encode_ledger(&decode_ledger(value)),
        "input" => encode_green_input(&decode_green_input(value)),
        "visual" => milestone_field("visualVerdict", value),
        "playthrough" => milestone_field("playthroughVerdict", value),
        "build" => milestone_field("buildVerdict", value),
        "device" => {
            let runs = Value::Array(vec![value.clone()]);
            let written = milestone_field("deviceRuns", &runs);
            written.as_array().expect("a list")[0].clone()
        }
        "run" => {
            let mut input = sb_js::json::Object::new();
            input.insert("run", value.clone());
            let written = encode_green_input(&decode_green_input(&Value::Object(input)));
            written.get("run").cloned().expect("the run")
        }
        other => panic!("unknown op {other}"),
    }
}

fn replay(path: &Path) {
    let cases = sb_replay::load(path).expect("the fixture loads");
    assert!(!cases.is_empty());
    for case in cases {
        let input = &case.input.as_array().expect("arguments")[0];
        let sb_replay::Outcome::Ok(expected) = &case.expect else {
            panic!("{}: no recorded case throws", case.name);
        };
        if case.op == "judge" {
            let verdict = judge_milestone(&decode_green_input(input));
            assert_eq!(
                text(&encode_judgement(&verdict)),
                text(expected),
                "{}",
                case.name
            );
        } else {
            assert_eq!(
                text(&through_codec(&case.op, input)),
                text(input),
                "{}",
                case.name
            );
        }
    }
}

#[test]
fn recorded_objects_come_back_byte_for_byte() {
    let dir = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-acceptance/W6-ACC4"
    ));
    replay(&dir.join("cases-c.json"));
    replay(&dir.join("heldout-c.json"));
    if let Ok(more) = std::env::var("SB_HELD_OUT_CODEC") {
        replay(Path::new(&more));
    }
}

/// Every key a milestone has, in the order the encoder writes them.
const FULL_MILESTONE: &str = r#"{"id":"m1","title":"T","prompt":"P","status":"green","attempts":2,"coveredSections":["A"],"deliverables":["d"],"visualGateArmed":true,"coverageGap":"g","fromAudit":true,"requirementIds":["r1"],"taskId":"t1","taskIds":["t0","t1"],"startedAtMs":1,"attemptStartedAtMs":2,"promptedRequirementIds":["r1"],"placeholderArtAtStart":{"sprites":3,"placeholders":1},"resultExcerpt":"x","commitNote":"c","commits":["abc"],"capabilityGap":"cg","testVerdict":"ok","testVerdictUnfiltered":false,"testRunSource":"nunit","suiteRunMissing":"s","testFailures":["f"],"testFailuresOmitted":1,"compileVerdict":{"ok":true,"ran":true,"errors":0,"refused":"r","detail":"d"},"buildVerdict":{"ran":true,"ok":true,"reasons":[],"target":"Android","iosSdk":"simulator","builderExitCode":0,"durationMs":5,"scenes":1,"artifactPath":"/a","sizeBytes":9,"detail":"d","measuredAt":"m","receipt":"rc","requestedTarget":"iOS","unbuiltTargets":["WebGL"],"artifacts":[{"target":"android","artifactPath":"/a","iosSdk":"device"}],"phoneBuild":{"platform":"ios","outcome":"failed","why":"w","simulatorSdk":true,"missing":["android: x"]}},"projectBuildTarget":"StandaloneOSX","assetSourcingBlind":"b","assetSourcingBlindTold":true,"visualEvidence":"observed","playthroughVerdict":{"found":true,"stale":false,"unreadable":false,"bytesSha256":"h","ok":true,"reasons":["r"],"outcome":"Won","autoStarted":false,"actions":3,"session":1,"scene":"Main","missing":"m","sessionCount":2,"runtime":{"renderers":1,"worldRenderers":1,"spriteRenderers":1,"meshRenderers":1,"canvases":1,"particleSystems":0,"audioSources":0,"audioPlaying":0,"sprites":["s"],"meshes":[],"primitiveMeshes":0},"sessions":[{"index":1,"outcome":"Won","actions":2,"reachedOutcome":true,"identityVerified":true,"requestedIndex":1,"identitySource":"a","observedIndex":1,"contentFingerprint":"fp","seconds":31}],"frames":{"count":2,"flat":0,"maxMotionShare":0.5},"perf":{"medium":"editor","bootSeconds":1,"playSeconds":2,"playFrames":120,"avgFps":60,"worstFrameMs":20},"measuredAt":"m","allowanceNote":"n"},"playerPlaythrough":{"found":false},"playerRunsByTarget":[{"target":"t","artifactPath":"/a","evidence":{"found":false},"ok":false,"detail":"d"}],"deviceRuns":[{"platform":"android","artifactPath":"/a","note":"n","target":"t","targetKind":"emulator","screenshot":"s","watchedSeconds":30,"status":"defect","detail":"d","lines":["l"],"simulatorSdk":true,"chosenPlatform":true,"onSimulatorExport":true}],"gddClaims":["c"],"visualConformance":"v","visualVerdict":{"status":"not-measured","reason":"no-frame","detail":"d","unresolved":true,"framePath":"/f","provider":"p","frameScanTruncated":true,"bounces":1},"structureFindings":["s"],"structureRefused":true,"sceneHygieneUnresolved":"h","deliveryProofsMissing":["p"],"deliveryFailureKinds":["k"],"coverageClosed":true,"coverageClosedRevision":"rev","coverageJudgedAtMs":4,"scopeVerdict":{"green":false,"state":"red","revision":"rev","runId":"run","reasons":[{"reasonClass":"red","code":"terminal","detail":"d","rid":"r1","testName":"T","terminal":"error"}],"atMs":5,"mode":"on"},"judgementBasis":"typed","parked":{"atMs":6,"reasons":[],"queued":["r1"]},"reconcileDeferredSince":7,"visualEvidenceBounced":true,"artBounced":true,"noWorkBounced":true,"prosOnlyBounced":true,"deliveryVerificationBounced":true,"deliveryVerificationBounces":1,"sceneHygieneBounces":1,"visualMismatchBounces":1,"budgetWait":{"clock":1,"taskId":"t","seenAt":2,"waitedMs":3},"timeBoxEscalations":1,"scopeBounces":1,"writerRepairs":{"compile":1,"rebinds":2,"disputes":3},"scopeResubmits":1}"#;

#[test]
fn every_milestone_field_survives_the_codec() {
    let read = decode_milestone(&json(FULL_MILESTONE));
    assert_eq!(text(&encode_milestone(&read)), FULL_MILESTONE);
    assert_eq!(decode_milestone(&encode_milestone(&read)), read);
}

#[test]
fn a_green_scope_verdict_a_writer_and_a_test_ref_round_trip() {
    let verdict = r#"{"green":true,"basis":"proven","caveats":["c"],"revision":"r","reasons":[],"atMs":1,"mode":"shadow"}"#;
    assert_eq!(
        text(&milestone_field("scopeVerdict", &json(verdict))),
        verdict
    );
    let writer = r#"{"provider":"p","model":"m","independence":"different-model"}"#;
    assert_eq!(text(&encode_writer(&decode_writer(&json(writer)))), writer);
    let test = format!(
        r#"{{"rid":"r","testName":"T","bodySha":"b","constructs":["c"],"check":{{"rid":"r","setup":"s","act":"a","observe":"o","body":"b"}},"writer":{writer}}}"#
    );
    assert_eq!(text(&encode_test_ref(&decode_test_ref(&json(&test)))), test);
}

#[test]
fn odd_stored_values_read_as_absent_and_never_fail() {
    for odd in ["null", "1", "\"x\"", "[]", "{}", "[null]", "true"] {
        let value = json(odd);
        decode_milestone(&value);
        decode_ledger(&value);
        decode_green_input(&value);
        decode_writer(&value);
        decode_test_ref(&value);
    }
    let stored = json(
        r#"{"id":7,"status":"weird","attempts":"2","parked":null,"testFailures":"no","compileVerdict":[],"deviceRuns":[null,3],"scopeVerdict":{"reasons":[null]}}"#,
    );
    let read = decode_milestone(&stored);
    assert_eq!(read.spec.id, "");
    assert_eq!(read.budgets.attempts, 0.0);
    assert!(read.evidence.parked.is_none());
    assert!(read.evidence.compile_verdict.is_none());
    assert_eq!(read.evidence.device_runs.map(|r| r.len()), Some(2));
}

#[test]
fn an_unchanged_milestone_is_written_as_it_was_stored() {
    // Shuffled order, keys nothing reads, wrong types, a lone surrogate and an overflowed number.
    let stored = r#"{"status":"green","reconcileDeferred":true,"id":"m1","title":"a\ud800","acceptanceFile":"A.cs","timeBoxSplitFrom":"m0","attempts":"2","parked":null,"startedAtMs":1e999,"deviceRuns":[null]}"#;
    let raw = json(stored);
    let base = encode_milestone(&decode_milestone(&raw));
    assert_eq!(text(&merge(&raw, &base, &base)), text(&raw));
}

#[test]
fn a_change_is_written_over_the_stored_keys_in_their_order() {
    let raw = json(
        r#"[{"status":"running","extra":1,"id":"m1","taskId":"t","parked":{"atMs":1,"reasons":[],"queued":[],"note":"kept"},"odd":"2"},{"id":"m2","attempts":"3","later":true}]"#,
    );
    let list = raw.as_array().expect("a list");
    let base: Vec<Value> = list
        .iter()
        .map(|m| encode_milestone(&decode_milestone(m)))
        .collect();
    let mut mine: Vec<_> = list.iter().map(decode_milestone).collect();
    mine[0].evidence.task_id = None;
    mine[0].evidence.commit_note = Some("done".into());
    mine[0].budgets.attempts = 1.0;
    mine[0].evidence.parked.as_mut().expect("parked").at_ms = 2.0;
    // A milestone put between the two, as a time-box split does.
    // Its title is the printed one of a row that has none.
    let mut split = mine[1].clone();
    split.spec.id = "m1b".to_owned();
    mine.insert(1, split);
    let mine = Value::Array(mine.iter().map(encode_milestone).collect());
    assert_eq!(
        text(&merge(&raw, &Value::Array(base), &mine)),
        r#"[{"status":"running","extra":1,"id":"m1","parked":{"atMs":2,"reasons":[],"queued":[],"note":"kept"},"odd":"2","attempts":1,"commitNote":"done"},{"id":"m1b","title":"undefined","prompt":"","status":"pending","attempts":0},{"id":"m2","attempts":"3","later":true}]"#
    );
}

#[test]
fn a_changed_ledger_row_keeps_its_unknown_keys() {
    let raw = json(
        r#"{"version":1,"note":"n","rows":[{"rid":"a","seen":1,"status":"open","checks":[{"kind":"test","testName":"T","path":"p","bodySha":"b","by":"x"}]},{"rid":"b","status":"odd"}]}"#,
    );
    let base = encode_ledger(&decode_ledger(&raw));
    let mut mine = decode_ledger(&raw);
    mine.rows.swap(0, 1);
    mine.rows[1].status = sb_acceptance::campaign::scope_types::RequirementStatus::Passing;
    let written = text(&merge(&raw, &base, &encode_ledger(&mine)));
    assert_eq!(
        written,
        r#"{"version":1,"note":"n","rows":[{"rid":"b","status":"odd"},{"rid":"a","seen":1,"status":"passing","checks":[{"kind":"test","testName":"T","path":"p","bodySha":"b","by":"x"}]}]}"#
    );
}
