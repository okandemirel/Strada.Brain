//! The cases of `src/campaign/producer-evidence.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;

use sb_acceptance::campaign::producer_evidence::*;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};

fn revision() -> String {
    "a".repeat(40)
}
fn artifact() -> String {
    "b".repeat(64)
}
const OK: ExecutionObservation = ExecutionObservation {
    completed: true,
    exit_code: Some(0.0),
    timed_out: false,
};
fn seen(completed: bool, exit_code: Option<f64>, timed_out: bool) -> ExecutionObservation {
    ExecutionObservation {
        completed,
        exit_code,
        timed_out,
    }
}
/// A transport that read no exit code.
const SILENT: ExecutionObservation = ExecutionObservation {
    completed: true,
    exit_code: None,
    timed_out: false,
};
fn at(revision: &str) -> ReceiveOptions {
    ReceiveOptions {
        revision_now: Some(revision.to_owned()),
        dirty_now: Some(false),
        ..ReceiveOptions::default()
    }
}
fn observed() -> ReceiveOptions {
    at(&revision())
}
fn measured(artifact: &str) -> ReceiveOptions {
    ReceiveOptions {
        artifact_sha256: Some(artifact.to_owned()),
        ..observed()
    }
}

fn binding() -> EvidenceBinding {
    EvidenceBinding {
        campaign_id: "camp_1".to_owned(),
        generation: 0.0,
        milestone_id: "mfinal1".to_owned(),
        attempt_id: "attempt_1".to_owned(),
        run_id: "run-1".to_owned(),
        kind: EvidenceKind::Playthrough,
        medium: AskedMedium::One(EvidenceMedium::Editor),
        revision: revision(),
        dirty: false,
        target: None,
        process_owned: None,
        owns_process: None,
        artifact_sha256: None,
    }
}
fn ticket_of(binding: EvidenceBinding, requested: Option<RequestedSessions>) -> EvidenceTicket {
    EvidenceTicket {
        binding,
        issued_at: 1.0,
        requested_sessions: requested,
    }
}
fn ticket(change: impl FnOnce(&mut EvidenceBinding)) -> EvidenceTicket {
    let mut b = binding();
    change(&mut b);
    ticket_of(b, None)
}
fn plain() -> EvidenceTicket {
    ticket(|_| {})
}
fn asking(sessions: &[f64]) -> EvidenceTicket {
    ticket_of(binding(), Some(RequestedSessions::List(sessions.to_vec())))
}
/// The ticket of the cases over a tree with no revision.
fn bare(change: impl FnOnce(&mut EvidenceBinding), requested: RequestedSessions) -> EvidenceTicket {
    let mut b = EvidenceBinding {
        campaign_id: "c".to_owned(),
        milestone_id: "m".to_owned(),
        attempt_id: "a".to_owned(),
        run_id: "r".to_owned(),
        revision: String::new(),
        ..binding()
    };
    change(&mut b);
    ticket_of(b, Some(requested))
}
fn list(sessions: &[f64]) -> RequestedSessions {
    RequestedSessions::List(sessions.to_vec())
}

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}
fn text(v: &Value) -> String {
    json::stringify(v).unwrap()
}
/// `base` with the properties of `over`; `null` text `"-"` removes one.
fn with(base: &str, over: &[(&str, &str)]) -> String {
    let mut object: Object = value(base).as_object().unwrap().clone();
    for &(key, v) in over {
        if v == "-" {
            object.remove(key);
        } else {
            object.insert(key, value(v));
        }
    }
    text(&Value::Object(object))
}
fn quoted(v: &str) -> String {
    text(&Value::from(v))
}
/// The record of the first ticket, with `over`.
fn record(over: &[(&str, &str)]) -> String {
    let base = format!(
        r#"{{"schemaVersion":1,"runId":"run-1","kind":"playthrough","medium":"editor","revision":"{}","execution":{{"completed":true,"exitCode":0,"timedOut":false}}}}"#,
        revision()
    );
    with(&base, over)
}
fn player(over: &[(&str, &str)]) -> String {
    let mut all = vec![("medium", "\"player\"")];
    all.extend_from_slice(over);
    record(&all)
}
/// A record over a tree with no revision.
fn small(kind: &str, medium: &str, exit: &str, over: &[(&str, &str)]) -> String {
    let base = format!(
        r#"{{"schemaVersion":1,"runId":"r","kind":"{kind}","medium":"{medium}","revision":"","execution":{{"completed":true,"exitCode":{exit},"timedOut":false}}}}"#
    );
    with(&base, over)
}

const SESSION: &str = r#"{"requestedIndex":1,"index":1,"identityVerified":true,"actions":5,"outcome":"Won","reachedOutcome":true,"seconds":30}"#;
fn played(over: &[(&str, &str)]) -> String {
    let mut all = vec![("requestedIndex", "7"), ("index", "7")];
    all.extend_from_slice(over);
    with(SESSION, &all)
}
fn sessions(items: &[String]) -> String {
    format!("[{}]", items.join(","))
}
fn recording(items: &[String]) -> String {
    record(&[("sessions", &sessions(items))])
}
/// Session `requested`, played as `index` and seen as `index`.
fn game_session(requested: u32, index: u32, verified: bool) -> String {
    format!(
        r#"{{"requestedIndex":{requested},"index":{index},"observedIndex":{index},"identityVerified":{verified},"actions":5,"outcome":"Won","reachedOutcome":true,"seconds":30}}"#
    )
}

fn parse(bytes: &str) -> Result<ProducerEvidence, EvidenceRefusal> {
    parse_producer_evidence(Some(&bytes.into()))
}

#[track_caller]
fn refused(decision: &EvidenceDecision, refusal: EvidenceRefusal) -> String {
    match decision {
        EvidenceDecision::Refused {
            refusal: got,
            detail,
        } if *got == refusal => detail.to_string_lossy(),
        other => panic!("expected {}, got {other:?}", refusal.as_str()),
    }
}
#[track_caller]
fn admitted(decision: &EvidenceDecision) -> ProducerEvidence {
    match decision {
        EvidenceDecision::Admitted { record, .. } => (**record).clone(),
        other => panic!("refused: {other:?}"),
    }
}
fn receive(ticket: &EvidenceTicket, bytes: &str) -> EvidenceDecision {
    receive_evidence(Some(ticket), Some(&bytes.into()), &OK, &observed())
}

use EvidenceRefusal as R;

#[test]
fn refuses_nothing_too_much_malformed_and_the_wrong_version() {
    assert_eq!(parse_producer_evidence(None), Err(R::EvidenceMissing));
    assert_eq!(parse("   "), Err(R::EvidenceMissing));
    assert_eq!(
        parse(&"x".repeat(MAX_EVIDENCE_BYTES + 1)),
        Err(R::EvidenceTooLarge)
    );
    assert_eq!(parse("{not json"), Err(R::EvidenceSchemaInvalid));
    assert_eq!(parse("[]"), Err(R::EvidenceSchemaInvalid));
    assert_eq!(
        parse(&record(&[("schemaVersion", "2")])),
        Err(R::EvidenceVersionUnsupported)
    );
}

#[test]
fn refuses_a_record_with_no_run_an_unknown_kind_or_no_execution_account() {
    for over in [
        ("runId", "\"\""),
        ("kind", "\"vibes\""),
        ("medium", "\"oracle\""),
        ("execution", "-"),
        ("execution", "null"),
        ("execution", "[]"),
    ] {
        assert_eq!(
            parse(&record(&[over])),
            Err(R::EvidenceSchemaInvalid),
            "{over:?}"
        );
    }
}

#[test]
fn refuses_a_session_whose_identity_is_a_string_a_null_or_a_fraction() {
    let session = SESSION.to_owned();
    assert_eq!(
        parse(&recording(std::slice::from_ref(&session)))
            .unwrap()
            .run_id,
        sb_js::JsString::from("run-1")
    );
    for over in [
        ("identityVerified", "\"true\""),
        ("identityVerified", "null"),
        ("actions", "1.5"),
        // `JSON.stringify` writes an infinity as null.
        ("seconds", "null"),
        ("outcome", "7"),
    ] {
        let bad = with(SESSION, &[over]);
        assert_eq!(
            parse(&recording(&[bad])),
            Err(R::EvidenceSchemaInvalid),
            "{over:?}"
        );
    }
    let many = vec![session; 25];
    assert_eq!(parse(&recording(&many)), Err(R::EvidenceSchemaInvalid));
}

#[test]
fn issues_a_run_id_nothing_can_guess_and_hashes_the_bytes_it_received() {
    let next = Cell::new(0);
    let uuid = || {
        next.set(next.get() + 1);
        format!("00000000-0000-4000-8000-{:012}", next.get())
    };
    assert_ne!(issue_run_id(uuid), issue_run_id(uuid));
    assert_eq!(record_sha256("a"), record_sha256("a"));
    assert_ne!(record_sha256("a"), record_sha256("b"));
}

#[test]
fn admits_the_record_the_ticket_asked_for() {
    admitted(&receive(&plain(), &record(&[])));
}

#[test]
fn refuses_a_record_for_another_run_another_kind_another_medium_or_another_target() {
    refused(
        &receive(&plain(), &record(&[("runId", "\"run-2\"")])),
        R::RunUnknown,
    );
    refused(
        &receive(&plain(), &record(&[("kind", "\"compile\"")])),
        R::KindMismatch,
    );
    refused(
        &receive(&plain(), &record(&[("medium", "\"player\"")])),
        R::MediumMismatch,
    );
    let ios = ticket(|b| b.target = Some("ios".to_owned()));
    refused(
        &receive(&ios, &record(&[("target", "\"android\"")])),
        R::TargetMismatch,
    );
    refused(
        &receive_evidence(None, Some(&record(&[]).into()), &OK, &observed()),
        R::RunUnknown,
    );
}

#[test]
fn refuses_a_measurement_of_another_tree_of_a_tree_that_was_moving_or_of_a_tree_nobody_observed() {
    let other = record(&[("revision", &quoted(&"c".repeat(40)))]);
    refused(&receive(&plain(), &other), R::RevisionMismatch);
    let r = JsString::from(record(&[]));
    let opts = at(&"d".repeat(40));
    refused(
        &receive_evidence(Some(&plain()), Some(&r), &OK, &opts),
        R::RevisionMismatch,
    );
    refused(
        &receive(&ticket(|b| b.dirty = true), &r.to_string_lossy()),
        R::SourceDirty,
    );
    let moving = ReceiveOptions {
        dirty_now: Some(true),
        ..observed()
    };
    refused(
        &receive_evidence(Some(&plain()), Some(&r), &OK, &moving),
        R::SourceDirty,
    );
    refused(
        &receive(&plain(), &record(&[("revision", "-")])),
        R::RevisionMismatch,
    );
    refused(
        &receive_evidence(Some(&plain()), Some(&r), &OK, &ReceiveOptions::default()),
        R::RevisionMismatch,
    );
    let android = ticket(|b| b.target = Some("android".to_owned()));
    refused(&receive(&android, &r.to_string_lossy()), R::TargetMismatch);
}

fn player_ticket(artifact: &str) -> EvidenceTicket {
    ticket(|b| {
        b.medium = AskedMedium::One(EvidenceMedium::Player);
        b.artifact_sha256 = Some(artifact.to_owned());
    })
}
fn run(ticket: &EvidenceTicket, bytes: &str, opts: &ReceiveOptions) -> EvidenceDecision {
    receive_evidence(Some(ticket), Some(&bytes.into()), &OK, opts)
}

#[test]
fn holds_a_player_run_to_the_artifact_the_build_produced_as_someone_else_measured_it() {
    let asked = player_ticket(&artifact());
    let right = player(&[("artifactSha256", &quoted(&artifact()))]);
    let full = measured(&artifact());
    admitted(&run(&asked, &right, &full));
    let wrong = player(&[("artifactSha256", &quoted(&"e".repeat(64)))]);
    refused(&run(&asked, &wrong, &full), R::ArtifactMismatch);
    refused(&run(&asked, &player(&[]), &full), R::ArtifactMissing);
    refused(&run(&asked, &right, &observed()), R::ArtifactMissing);
    refused(
        &run(&asked, &right, &measured(&"f".repeat(64))),
        R::ArtifactMismatch,
    );
}

#[test]
fn refuses_a_run_that_did_not_finish_whichever_side_says_so_or_says_nothing() {
    let r = record(&[]);
    let decide = |bytes: &str, transport: &ExecutionObservation| {
        receive_evidence(Some(&plain()), Some(&bytes.into()), transport, &observed())
    };
    refused(&decide(&r, &seen(false, None, false)), R::ProcessIncomplete);
    refused(
        &decide(&r, &seen(true, Some(0.0), true)),
        R::ProcessIncomplete,
    );
    refused(
        &decide(&r, &seen(true, Some(42.0), false)),
        R::ProcessFailed,
    );
    refused(
        &decide(&r, &seen(true, Some(139.0), false)),
        R::ProcessFailed,
    );
    admitted(&decide(&r, &SILENT));
    let died = record(&[(
        "execution",
        r#"{"completed":true,"exitCode":42,"timedOut":false}"#,
    )]);
    refused(&decide(&died, &OK), R::ProcessFailed);
}

#[test]
fn requires_every_session_it_asked_for_identified_and_self_consistent() {
    let asked = asking(&[7.0]);
    let check = |items: &[String]| receive(&asked, &recording(items));
    admitted(&check(&[played(&[])]));
    refused(
        &check(&[played(&[("requestedIndex", "3"), ("index", "3")])]),
        R::SessionMissing,
    );
    refused(
        &check(&[played(&[("identityVerified", "false")])]),
        R::SessionUnverified,
    );
    refused(
        &check(&[played(&[("observedIndex", "1")])]),
        R::SessionMismatch,
    );
    refused(
        &check(&[played(&[("index", "1"), ("observedIndex", "1")])]),
        R::SessionMismatch,
    );
    refused(&check(&[played(&[("index", "1")])]), R::SessionMismatch);
    refused(
        &check(&[played(&[("observedIndex", "0")])]),
        R::SessionMismatch,
    );
    refused(
        &check(&[
            played(&[]),
            played(&[("index", "1"), ("observedIndex", "1")]),
        ]),
        R::SessionMismatch,
    );
}

#[test]
fn parses_validates_and_hashes_the_same_bytes() {
    let bytes = record(&[]);
    match receive(&plain(), &bytes) {
        EvidenceDecision::Admitted {
            record_sha256: sha,
            record,
        } => {
            assert_eq!(sha, record_sha256(&bytes));
            assert_eq!(*record, parse(&bytes).unwrap());
            assert_eq!(record.revision, Some(revision().as_str().into()));
        }
        other => panic!("refused: {other:?}"),
    }
    refused(&receive(&plain(), "null"), R::EvidenceSchemaInvalid);
    refused(
        &receive_evidence(Some(&plain()), None, &OK, &observed()),
        R::EvidenceMissing,
    );
}

#[test]
fn refuses_an_empty_string_as_an_artifact_digest_on_each_side_separately() {
    let sound = artifact();
    for bad in ["".to_owned(), "?".repeat(64), "abc".to_owned()] {
        for (ticket_digest, record_digest, measured_digest, detail) in [
            (&bad, &sound, &sound, "the ticket names no artifact digest"),
            (&sound, &bad, &sound, "the record names no artifact digest"),
            (
                &sound,
                &sound,
                &bad,
                "nobody measured the artifact that ran",
            ),
        ] {
            let decision = run(
                &player_ticket(ticket_digest),
                &player(&[("artifactSha256", &quoted(record_digest))]),
                &measured(measured_digest),
            );
            assert_eq!(refused(&decision, R::ArtifactMissing), detail);
        }
    }
}

#[test]
fn validates_every_session_in_the_record_not_only_the_ones_it_asked_for() {
    let asked = asking(&[7.0]);
    let stowaway = recording(&[game_session(7, 7, true), game_session(8, 8, false)]);
    refused(&receive(&asked, &stowaway), R::SessionUnverified);
    let extra = with(&game_session(8, 8, true), &[("observedIndex", "3")]);
    let contradictory = recording(&[game_session(7, 7, true), extra]);
    refused(&receive(&asked, &contradictory), R::SessionMismatch);
}

#[test]
fn settles_a_request_for_every_session_against_the_catalogue_the_record_reports() {
    let all = ticket_of(binding(), Some(RequestedSessions::All));
    let game = |count: u32, up_to: u32| {
        let items: Vec<String> = (1..=up_to).map(|i| game_session(i, i, true)).collect();
        record(&[
            ("sessionCount", &count.to_string()),
            ("sessions", &sessions(&items)),
        ])
    };
    assert_eq!(
        refused(&receive(&all, &record(&[])), R::SessionMissing),
        "every session was asked for and the record does not say how many the game holds"
    );
    assert_eq!(
        refused(&receive(&all, &game(3, 2)), R::SessionMissing),
        "session 3 was asked for and is not in the record"
    );
    admitted(&receive(&all, &game(3, 3)));
}

#[test]
fn carries_where_a_sessions_identity_came_from_and_refuses_a_value_it_does_not_know() {
    let asked = asking(&[1.0]);
    let with_source = |source: &str| {
        let session = with(
            SESSION,
            &[("observedIndex", "1"), ("identitySource", &quoted(source))],
        );
        receive(&asked, &recording(&[session]))
    };
    for source in ["active-session", "start-acceptance"] {
        let record = admitted(&with_source(source));
        let got = record.sessions.unwrap().first().unwrap().identity_source;
        assert_eq!(got.map(IdentitySource::as_str), Some(source));
    }
    refused(&with_source("unverified"), R::SessionUnverified);
    refused(&with_source("whatever-i-like"), R::EvidenceSchemaInvalid);
}

#[test]
fn refuses_an_extra_session_that_played_something_else_codex_2026_09_13_af1() {
    let strayed = recording(&[game_session(7, 7, true), game_session(8, 9, true)]);
    assert_eq!(
        refused(&receive(&asking(&[7.0]), &strayed), R::SessionMismatch),
        "the record asked for session 8 and played 9"
    );
}

#[test]
fn says_when_a_catalogue_is_larger_than_one_record_can_carry_codex_2026_09_13_af1() {
    let all = ticket_of(binding(), Some(RequestedSessions::All));
    let decision = receive(&all, &record(&[("sessionCount", "25")]));
    assert!(refused(&decision, R::SessionMissing).contains("in batches"));
}

#[test]
fn judges_a_run_with_no_process_of_its_own_on_completion_alone() {
    let compiling = |owned: Option<bool>| {
        ticket(|b| {
            b.kind = EvidenceKind::Compile;
            b.medium = AskedMedium::One(EvidenceMedium::Compiler);
            b.process_owned = owned;
        })
    };
    let compile = |exit: &str| {
        record(&[
            ("kind", "\"compile\""),
            ("medium", "\"compiler\""),
            (
                "execution",
                &format!(r#"{{"completed":true,"exitCode":{exit},"timedOut":false}}"#),
            ),
        ])
    };
    let decide = |ticket: &EvidenceTicket, bytes: String| {
        receive_evidence(Some(ticket), Some(&bytes.into()), &SILENT, &observed())
    };
    admitted(&decide(&compiling(Some(false)), compile("null")));
    refused(
        &decide(&compiling(Some(false)), compile("2")),
        R::ProcessFailed,
    );
    refused(
        &decide(&compiling(None), compile("null")),
        R::ProcessUnmeasured,
    );
}

#[test]
fn reads_all_ranges_lists_and_single_indices_the_way_the_runner_does() {
    let asked = |spec: &str| sessions_requested(Some(spec));
    assert_eq!(asked("all"), RequestedSessions::All);
    assert_eq!(asked(" ALL "), RequestedSessions::All);
    assert_eq!(asked("1-3"), list(&[1.0, 2.0, 3.0]));
    assert_eq!(asked("2,5"), list(&[2.0, 5.0]));
    assert_eq!(asked("7"), list(&[7.0]));
    assert_eq!(asked("2-3,6"), list(&[2.0, 3.0, 6.0]));
}

#[test]
fn asks_for_the_session_the_run_will_actually_play_when_the_spec_says_nothing_usable() {
    assert_eq!(sessions_requested(None), list(&[1.0]));
    for spec in ["", "   ", "every level", "0"] {
        assert_eq!(sessions_requested(Some(spec)), list(&[1.0]), "{spec:?}");
    }
}

#[test]
fn never_asks_for_more_sessions_than_one_run_can_play() {
    let RequestedSessions::List(asked) = sessions_requested(Some("1-100")) else {
        panic!("a list");
    };
    assert_eq!(asked.len() as f64, MAX_SESSIONS_PER_RUN);
    assert_eq!(asked.last(), Some(&MAX_SESSIONS_PER_RUN));
}

#[test]
fn the_requirement_it_produces_is_the_one_the_receiver_enforces() {
    let base = bare(|_| {}, sessions_requested(Some("2")));
    let play = |index: u32| {
        let session = format!(
            r#"[{{"requestedIndex":{index},"index":{index},"identityVerified":true,"actions":3,"outcome":"Won","reachedOutcome":true,"seconds":1}}]"#
        );
        small("playthrough", "editor", "0", &[("sessions", &session)])
    };
    admitted(&run(&base, &play(2), &at("")));
    refused(&run(&base, &play(1), &at("")), R::SessionMissing);
}

fn catalogue(count: u32, up_to: u32) -> String {
    let items: Vec<String> = (1..=up_to)
        .map(|i| {
            format!(
                r#"{{"requestedIndex":{i},"index":{i},"identityVerified":true,"actions":3,"outcome":"Won","reachedOutcome":true,"seconds":1}}"#
            )
        })
        .collect();
    small(
        "playthrough",
        "editor",
        "0",
        &[
            ("sessionCount", &count.to_string()),
            ("sessions", &sessions(&items)),
        ],
    )
}

#[test]
fn names_the_producers_cap_not_the_records_and_tells_the_caller_to_batch() {
    let all = bare(|_| {}, RequestedSessions::All);
    let detail = refused(&run(&all, &catalogue(13, 12), &at("")), R::SessionMissing);
    assert!(detail.contains("one run plays at most 12"));
    assert!(detail.contains("13 sessions"));
}

#[test]
fn and_a_catalogue_one_run_can_answer_is_admitted_when_it_answers_for_all_of_it() {
    let all = bare(|_| {}, RequestedSessions::All);
    admitted(&run(&all, &catalogue(12, 12), &at("")));
    refused(&run(&all, &catalogue(12, 11), &at("")), R::SessionMissing);
}

fn compile_ticket(change: impl FnOnce(&mut EvidenceBinding)) -> EvidenceTicket {
    bare(
        |b| {
            b.kind = EvidenceKind::Compile;
            b.medium = AskedMedium::One(EvidenceMedium::Compiler);
            change(b);
        },
        list(&[]),
    )
}
/// A record with no revision, decided by a transport that read no code.
fn silent(ticket: &EvidenceTicket, bytes: &str) -> EvidenceDecision {
    receive_evidence(Some(ticket), Some(&bytes.into()), &SILENT, &at(""))
}
fn compiled(medium: &str, exit: &str) -> String {
    small("compile", medium, exit, &[])
}

#[test]
fn a_producer_that_owns_a_process_and_reports_no_exit_code_is_unmeasured_not_admitted() {
    let owned = compile_ticket(|_| {});
    let decision = silent(&owned, &compiled("compiler", "null"));
    assert!(
        refused(&decision, R::ProcessUnmeasured)
            .contains("owns a process and reported no exit code")
    );
    admitted(&silent(&owned, &compiled("compiler", "0")));
    refused(
        &silent(&owned, &compiled("compiler", "42")),
        R::ProcessFailed,
    );
}

#[test]
fn a_live_bridge_operation_owns_no_process_and_is_admitted_on_completion_alone() {
    let live = compile_ticket(|b| b.process_owned = Some(false));
    admitted(&silent(&live, &compiled("compiler", "null")));
    refused(&silent(&live, &compiled("compiler", "7")), R::ProcessFailed);
}

#[test]
fn a_code_the_transport_read_is_judged_on_its_own_whoever_owns_the_process() {
    for owned in [None, Some(true), Some(false)] {
        let ticket = compile_ticket(|b| b.process_owned = owned);
        let decision = receive_evidence(
            Some(&ticket),
            Some(&compiled("compiler", "0").into()),
            &seen(true, Some(42.0), false),
            &at(""),
        );
        assert!(refused(&decision, R::ProcessFailed).contains("the transport reported 42"));
    }
}

#[test]
fn admits_a_run_both_sides_agree_has_no_repository() {
    admitted(&silent(&compile_ticket(|_| {}), &compiled("compiler", "0")));
}

#[test]
fn but_not_one_whose_producer_says_nothing_about_the_tree() {
    let bytes = small("compile", "compiler", "0", &[("revision", "-")]);
    refused(
        &silent(&compile_ticket(|_| {}), &bytes),
        R::RevisionMismatch,
    );
}

#[test]
fn and_a_repository_state_the_caller_could_not_read_binds_nothing_at_all() {
    let opts = ReceiveOptions {
        source_unknown: Some(true),
        ..at("")
    };
    let decision = receive_evidence(
        Some(&compile_ticket(|_| {})),
        Some(&compiled("compiler", "0").into()),
        &SILENT,
        &opts,
    );
    assert!(refused(&decision, R::RevisionMismatch).contains("repository state could not be read"));
}

fn several(media: &[EvidenceMedium]) -> EvidenceTicket {
    compile_ticket(|b| {
        b.medium = AskedMedium::AnyOf(media.to_vec());
        b.process_owned = Some(false);
    })
}

#[test]
fn admits_either_producer_and_refuses_a_third_by_name() {
    let either = several(&[EvidenceMedium::Compiler, EvidenceMedium::Editor]);
    admitted(&silent(&either, &compiled("editor", "null")));
    admitted(&silent(&either, &compiled("compiler", "null")));
    let wrong = silent(&either, &compiled("builder", "null"));
    assert!(
        refused(&wrong, R::MediumMismatch).contains("asked for compiler or editor, got builder")
    );
}

#[test]
fn and_the_players_artifact_rule_survives_a_list_because_the_record_names_the_medium() {
    let listed = bare(
        |b| b.medium = AskedMedium::AnyOf(vec![EvidenceMedium::Player]),
        list(&[]),
    );
    let played = small("playthrough", "player", "0", &[]);
    refused(&run(&listed, &played, &at("")), R::ArtifactMissing);
}

fn per_medium(owns: Option<Vec<EvidenceMedium>>, owned: Option<bool>) -> EvidenceTicket {
    compile_ticket(|b| {
        if owns.is_some() {
            b.medium = AskedMedium::AnyOf(vec![EvidenceMedium::Compiler, EvidenceMedium::Editor]);
        }
        b.owns_process = owns;
        b.process_owned = owned;
    })
}

#[test]
fn demands_the_exit_code_of_the_producer_that_owns_a_process_and_not_of_the_one_that_does_not() {
    let ticket = per_medium(Some(vec![EvidenceMedium::Compiler]), None);
    refused(
        &silent(&ticket, &compiled("compiler", "null")),
        R::ProcessUnmeasured,
    );
    admitted(&silent(&ticket, &compiled("compiler", "0")));
    admitted(&silent(&ticket, &compiled("editor", "null")));
    refused(&silent(&ticket, &compiled("editor", "3")), R::ProcessFailed);
}

#[test]
fn falls_back_to_the_single_medium_flag_when_the_ticket_names_no_media() {
    refused(
        &silent(&per_medium(None, None), &compiled("compiler", "null")),
        R::ProcessUnmeasured,
    );
    admitted(&silent(
        &per_medium(None, Some(false)),
        &compiled("compiler", "null"),
    ));
}

fn observed_session(index: u32, over: &[(&str, &str)]) -> String {
    let base = format!(
        r#"{{"requestedIndex":{index},"index":{index},"observedIndex":{index},"identityVerified":true,"identitySource":"active-session","actions":3,"outcome":"Won","reachedOutcome":true,"seconds":1}}"#
    );
    with(&base, over)
}
fn whole(items: &[String], count: Option<u32>) -> EvidenceDecision {
    let listed = sessions(items);
    let count = count.map_or_else(|| "-".to_owned(), |c| c.to_string());
    let bytes = small(
        "playthrough",
        "editor",
        "0",
        &[("sessionCount", &count), ("sessions", &listed)],
    );
    run(&bare(|_| {}, list(&[1.0])), &bytes, &at(""))
}

#[test]
fn refuses_the_same_session_twice_even_when_it_was_not_the_one_asked_for() {
    let twice = whole(
        &[
            observed_session(1, &[]),
            observed_session(2, &[]),
            observed_session(2, &[]),
        ],
        None,
    );
    assert!(refused(&twice, R::SessionMismatch).contains("session 2 more than once"));
}

#[test]
fn refuses_a_session_the_games_own_catalogue_does_not_hold() {
    let items = [observed_session(1, &[]), observed_session(99, &[])];
    let outside = whole(&items, Some(2));
    assert!(refused(&outside, R::SessionMismatch).contains("session 99 of a game it says holds 2"));
    admitted(&whole(&items, None));
}

#[test]
fn refuses_an_observation_source_with_no_observation_behind_it() {
    let claimed = whole(&[observed_session(1, &[("observedIndex", "-")])], None);
    assert!(
        refused(&claimed, R::SessionUnverified)
            .contains("says the game named it and carries no observation")
    );
    for source in ["\"start-acceptance\"", "-"] {
        let session = observed_session(1, &[("observedIndex", "-"), ("identitySource", source)]);
        admitted(&whole(&[session], None));
    }
}

fn next(catalogue: f64, played: &[f64], size: f64) -> Option<String> {
    next_session_batch(catalogue, played, size)
}
fn batch(spec: &str) -> Option<String> {
    Some(spec.to_owned())
}

#[test]
fn walks_the_catalogue_instead_of_replaying_its_first_batch() {
    assert_eq!(next(13.0, &[], 12.0), batch("1-12"));
    let done: Vec<f64> = (1..=12).map(f64::from).collect();
    assert_eq!(next(13.0, &done, 12.0), batch("13"));
    assert_eq!(next(30.0, &[1.0, 2.0, 3.0, 4.0, 5.0], 5.0), batch("6-10"));
}

#[test]
fn asks_for_what_is_left_as_a_list_when_the_remainder_is_scattered() {
    assert_eq!(next(10.0, &[1.0, 3.0, 5.0], 4.0), batch("2,4,6,7"));
    assert_eq!(next(4.0, &[2.0], 3.0), batch("1,3,4"));
    assert_eq!(next(3.0, &[1.0, 2.0], 5.0), batch("3"));
}

#[test]
fn says_nothing_when_the_catalogue_is_already_covered_or_is_not_a_catalogue() {
    assert_eq!(next(3.0, &[1.0, 2.0, 3.0], 12.0), None);
    for catalogue in [0.0, -1.0, 2.5] {
        assert_eq!(next(catalogue, &[], 12.0), None);
    }
}

#[test]
fn never_asks_for_more_than_one_run_can_play() {
    assert_eq!(next(100.0, &[], 50.0), batch("1-12"));
    assert_eq!(next(100.0, &[], 0.0), batch("1"));
}

/// The receipt of `unity_install_player`, with `over`.
fn install(over: &[(&str, &str)]) -> String {
    let base = format!(
        r#"{{"schemaVersion":1,"runId":"run-1","kind":"player-install","medium":"simulator","revision":"{}","target":"ios","artifactSha256":"{}","execution":{{"completed":true,"exitCode":null,"timedOut":false}},"payload":{{"ok":true,"installed":true,"launched":true,"stillRunning":true}}}}"#,
        revision(),
        artifact()
    );
    with(&base, over)
}
fn install_ticket(with_device: bool) -> EvidenceTicket {
    let mut media = vec![EvidenceMedium::Emulator, EvidenceMedium::Simulator];
    if with_device {
        media.push(EvidenceMedium::Device);
    }
    ticket(|b| {
        b.kind = EvidenceKind::PlayerInstall;
        b.medium = AskedMedium::AnyOf(media);
        b.target = Some("ios".to_owned());
        b.artifact_sha256 = Some(artifact());
        b.process_owned = Some(false);
    })
}
fn installed(ticket: &EvidenceTicket, bytes: &str, digest: &str) -> EvidenceDecision {
    receive_evidence(
        Some(ticket),
        Some(&bytes.into()),
        &SILENT,
        &measured(digest),
    )
}

#[test]
fn is_admitted_from_an_emulator_or_a_simulator() {
    let asked = install_ticket(false);
    admitted(&installed(&asked, &install(&[]), &artifact()));
    let emulator = install(&[("medium", "\"emulator\"")]);
    admitted(&installed(&asked, &emulator, &artifact()));
}

#[test]
fn from_a_physical_device_is_admitted_only_when_the_ticket_asked_for_one() {
    let device = install(&[("medium", "\"device\"")]);
    refused(
        &installed(&install_ticket(false), &device, &artifact()),
        R::MediumMismatch,
    );
    admitted(&installed(&install_ticket(true), &device, &artifact()));
}

#[test]
fn an_app_that_was_never_installed_did_not_complete() {
    let bytes = install(&[(
        "execution",
        r#"{"completed":false,"exitCode":null,"timedOut":false}"#,
    )]);
    refused(
        &installed(&install_ticket(false), &bytes, &artifact()),
        R::ProcessIncomplete,
    );
}

#[test]
fn is_about_the_artifact_the_ticket_measured() {
    let asked = install_ticket(true);
    let other = "c".repeat(64);
    for medium in ["\"emulator\"", "\"simulator\"", "\"device\""] {
        let elsewhere = install(&[("medium", medium), ("artifactSha256", &quoted(&other))]);
        refused(
            &installed(&asked, &elsewhere, &artifact()),
            R::ArtifactMismatch,
        );
        let same = install(&[("medium", medium)]);
        refused(&installed(&asked, &same, &other), R::ArtifactMismatch);
        let silent = install(&[("medium", medium), ("artifactSha256", "-")]);
        refused(&installed(&asked, &silent, &artifact()), R::ArtifactMissing);
    }
}
