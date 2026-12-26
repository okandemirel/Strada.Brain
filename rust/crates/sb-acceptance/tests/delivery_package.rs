//! `campaign/delivery-package.test.ts`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "w6e/inputs.rs"]
mod inputs;

use std::cell::RefCell;

use sb_acceptance::campaign::delivery_package::*;
use sb_acceptance::campaign::requirement_identity::{RequirementIdentity, encode_requirement};
use sb_js::json::{self, Value, stringify};
use sb_replay::TempDir;
use sb_sqlite::Db;

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// The object `text` with the members of `over` written over it, as a spread does.
fn with(text: &str, over: &str) -> Value {
    let base = value(text);
    let mut out = base.as_object().unwrap().clone();
    for (key, member) in value(over).as_object().unwrap().iter() {
        out.insert(key.clone(), member.clone());
    }
    Value::Object(out)
}

fn milestone(over: &str) -> Value {
    with(
        r#"{"id":"m1","title":"Sprint A — Foundations","prompt":"do the thing","status":"green","attempts":1}"#,
        over,
    )
}

fn campaign_of(milestones: Vec<Value>, over: &str) -> DeliveryCampaignFacts {
    let whole = with(
        r#"{"id":"campaign_1","projectRoot":"/tmp/Game","state":"done","createdAt":1000,"updatedAt":3601000}"#,
        over,
    );
    let mut object = whole.as_object().unwrap().clone();
    object.insert("milestones", Value::Array(milestones));
    DeliveryCampaignFacts::from(&inputs::campaign(&Value::Object(object)).campaign)
}

fn campaign(over: &str) -> DeliveryCampaignFacts {
    campaign_of(vec![milestone("{}")], over)
}

/// A campaign of one milestone with `over` written on it.
fn one(over: &str) -> DeliveryCampaignFacts {
    campaign_of(vec![milestone(over)], "{}")
}

fn facts(campaign: DeliveryCampaignFacts) -> DeliveryPackageFacts {
    DeliveryPackageFacts::new(campaign)
}

fn assemble(facts: &DeliveryPackageFacts) -> DeliveryPackage {
    assemble_delivery_package(facts).unwrap()
}

fn of_campaign(campaign: DeliveryCampaignFacts) -> DeliveryPackage {
    assemble(&facts(campaign))
}

fn at(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(String::new, |s| s.to_string_lossy())
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().unwrap_or(&[]).to_vec()
}

fn texts(value: &Value) -> Vec<String> {
    list(value).iter().map(text).collect()
}

fn number(value: &Value) -> f64 {
    value.as_number().unwrap()
}

fn document(pkg: &DeliveryPackage) -> Value {
    pkg.to_value()
}

fn piece(pkg: &DeliveryPackage, id: &str) -> Value {
    list(&at(&document(pkg), "pieces"))
        .into_iter()
        .find(|p| text(&at(p, "id")) == id)
        .unwrap_or_else(|| panic!("no piece {id}"))
}

fn state(piece: &Value) -> String {
    text(&at(piece, "state"))
}

fn summary(piece: &Value) -> String {
    text(&at(piece, "summary"))
}

fn missing(piece: &Value) -> Vec<String> {
    texts(&at(piece, "missing"))
}

fn items(piece: &Value) -> Vec<Value> {
    list(&at(piece, "items"))
}

fn item(piece: &Value, wanted: &str) -> Value {
    items(piece)
        .into_iter()
        .find(|i| text(&at(i, "text")) == wanted)
        .unwrap_or_else(|| panic!("no item {wanted}"))
}

fn rendered(pkg: &DeliveryPackage) -> String {
    render_delivery_package(pkg).unwrap().to_string_lossy()
}

fn json_text(value: &Value) -> String {
    stringify(value).unwrap()
}

fn false_greens(pkg: &DeliveryPackage) -> Vec<Value> {
    list(&at(&document(pkg), "falseGreens"))
}

fn completeness(pkg: &DeliveryPackage) -> Value {
    at(&document(pkg), "completeness")
}

fn commit(sha: &str, subject: &str) -> DeliveryCommit {
    DeliveryCommit {
        sha: sha.into(),
        subject: subject.into(),
    }
}

fn order() -> Vec<String> {
    DELIVERY_PIECE_ORDER
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect()
}

fn ids(pkg: &DeliveryPackage) -> Vec<String> {
    list(&at(&document(pkg), "pieces"))
        .iter()
        .map(|p| text(&at(p, "id")))
        .collect()
}

// ── a missing piece reads as missing ──

#[test]
fn emits_every_piece_as_a_row_even_when_nothing_was_measured() {
    let pkg = assemble(&DeliveryPackageFacts {
        now: Some(5.0),
        ..facts(campaign_of(vec![], "{}"))
    });
    assert_eq!(ids(&pkg), order());
    let all = completeness(&pkg);
    let count = f64::from(u8::try_from(DELIVERY_PIECE_ORDER.len()).unwrap());
    assert_eq!(number(&at(&all, "of")), count);
    let sum: f64 = ["present", "failed", "missing", "notMeasured"]
        .iter()
        .map(|k| number(&at(&all, k)))
        .sum();
    assert_eq!(sum, count);
    for p in list(&at(&document(&pkg), "pieces")) {
        assert!(!summary(&p).is_empty());
        assert!(!text(&at(&p, "source")).is_empty());
    }
    for id in ["diff", "artifact", "playthrough", "checklist", "gaps"] {
        assert_eq!(state(&piece(&pkg, id)), "not-measured", "{id}");
    }
}

#[test]
fn names_the_unmeasured_parts_of_a_piece_that_is_otherwise_present() {
    let sha = "a".repeat(40);
    let pkg = assemble(&DeliveryPackageFacts {
        diff: Some(DeliveryDiffFacts {
            commits: vec![commit(&sha, "add the thing")],
            ..DeliveryDiffFacts::default()
        }),
        ..facts(campaign("{}"))
    });
    let diff = piece(&pkg, "diff");
    assert_eq!(state(&diff), "present");
    assert_eq!(
        texts(&at(&diff, "lines")),
        [format!("{} add the thing", "a".repeat(12))]
    );
    assert_eq!(diff.get("items"), None);
    assert!(missing(&diff).contains(&"files changed".to_owned()));
    assert!(missing(&diff).contains(&"the command that shows the diff".to_owned()));
}

#[test]
fn keeps_an_absent_play_through_apart_from_a_failed_one() {
    let none = piece(&of_campaign(campaign("{}")), "playthrough");
    assert_eq!(state(&none), "not-measured");
    assert!(summary(&none).contains("NOT MEASURED"));
    assert!(missing(&none).contains(&"a play-through inside the built player".to_owned()));

    let failed = piece(
        &of_campaign(one(
            r#"{"playerPlaythrough":{"found":true,"ok":false,"reasons":["the player never booted"]}}"#,
        )),
        "playthrough",
    );
    assert_eq!(state(&failed), "failed");
    assert!(summary(&failed).contains("PLAY FAILED"));
    assert!(summary(&failed).contains("the player never booted"));

    let stale = piece(
        &of_campaign(one(
            r#"{"playthroughVerdict":{"found":false,"stale":true}}"#,
        )),
        "playthrough",
    );
    assert_eq!(state(&stale), "missing");
    assert!(summary(&stale).contains("predates the sprint"));
    assert!(summary(&stale).contains("NOT the shipped player"));
}

const APP: &str = r#"{"ran":true,"ok":true,"artifactPath":"/tmp/Game/Build/Game.app","target":"StandaloneOSX","sizeBytes":5000000}"#;

#[test]
fn keeps_a_failed_build_apart_from_one_nobody_ran_and_from_a_gone_artifact() {
    let not_run = piece(
        &of_campaign(one(
            r#"{"buildVerdict":{"ran":false,"detail":"no builder"}}"#,
        )),
        "artifact",
    );
    assert_eq!(state(&not_run), "not-measured");
    assert!(summary(&not_run).contains("never ran"));

    let failed = piece(
        &of_campaign(one(
            r#"{"buildVerdict":{"ran":true,"ok":false,"reasons":["9 compile errors"]}}"#,
        )),
        "artifact",
    );
    assert_eq!(state(&failed), "failed");
    assert!(summary(&failed).contains("9 compile errors"));

    let pkg = assemble(&DeliveryPackageFacts {
        artifact: Some(DeliveryArtifactFacts {
            verdict: Some(inputs::verdict(&value(APP))),
            on_disk: Some(false),
            ..DeliveryArtifactFacts::default()
        }),
        ..facts(one(&format!(r#"{{"buildVerdict":{APP}}}"#)))
    });
    let gone = piece(&pkg, "artifact");
    assert_eq!(state(&gone), "missing");
    assert!(summary(&gone).contains("GONE"));
}

#[test]
fn says_so_when_no_how_to_run_was_written_and_still_hands_over_the_command() {
    let pkg = assemble(&DeliveryPackageFacts {
        artifact: Some(DeliveryArtifactFacts {
            run_command: Some("open \"/tmp/Game/Build/Game.app\"".into()),
            ..DeliveryArtifactFacts::default()
        }),
        how_to_run: Some(DeliveryHowToRunFacts {
            note: Some("the project root was not writable".into()),
            ..DeliveryHowToRunFacts::default()
        }),
        ..facts(campaign("{}"))
    });
    let run = piece(&pkg, "run-command");
    assert_eq!(state(&run), "missing");
    assert!(summary(&run).contains("NO HOW_TO_RUN.md"));
    assert!(summary(&run).contains("the project root was not writable"));
    assert!(
        list(&at(&run, "locators"))
            .iter()
            .any(|l| text(&at(l, "value")).contains("Game.app"))
    );
    assert!(missing(&run).contains(&"the command that re-runs the suite".to_owned()));
}

#[test]
fn refuses_to_attribute_a_dollar_no_ledger_keys_and_still_reports_the_duration() {
    let pkg = assemble(&DeliveryPackageFacts {
        spend: Some(DeliverySpendFacts {
            duration_ms: Some(7_200_000.0),
            usd_note: Some("the budget ledger has no campaign column".into()),
            source: Some("the campaign clock".into()),
            ..DeliverySpendFacts::default()
        }),
        ..facts(campaign("{}"))
    });
    let cost = piece(&pkg, "cost");
    assert_eq!(state(&cost), "present");
    assert!(summary(&cost).contains("cost NOT MEASURED"));
    assert!(summary(&cost).contains("2.0 h"));
    assert!(missing(&cost).join(" ").contains("no campaign column"));
    let neither = piece(&of_campaign(campaign("{}")), "cost");
    assert_eq!(state(&neither), "not-measured");
}

#[test]
fn an_unreadable_commit_history_is_not_an_empty_one() {
    let diff_of = |unreadable, note: &str| {
        piece(
            &assemble(&DeliveryPackageFacts {
                diff: Some(DeliveryDiffFacts {
                    unreadable,
                    note: Some(note.into()),
                    ..DeliveryDiffFacts::default()
                }),
                ..facts(campaign("{}"))
            }),
            "diff",
        )
    };
    let empty = diff_of(None, "no commit since the sprint began");
    assert_eq!(state(&empty), "missing");
    assert!(summary(&empty).contains("NO COMMIT"));
    let broken = diff_of(Some(true), "not a git repository");
    assert_eq!(state(&broken), "not-measured");
    assert!(summary(&broken).contains("NOT MEASURED"));
    assert!(summary(&broken).contains("not a git repository"));
}

// ── the checklist and the gaps ──

#[test]
fn carries_the_unproven_part_of_a_green_sprint_on_the_item() {
    let pkg = of_campaign(campaign_of(
        vec![
            milestone(
                r#"{"id":"m1","title":"Sprint A","compileVerdict":{"ok":true,"ran":true},"testVerdict":"94 passed","testVerdictUnfiltered":true}"#,
            ),
            milestone(r#"{"id":"m2","title":"Sprint B"}"#),
        ],
        "{}",
    ));
    let checklist = piece(&pkg, "checklist");
    let a = item(&checklist, "Sprint A");
    let b = item(&checklist, "Sprint B");
    assert_eq!(state(&a), "met");
    assert_eq!(a.get("cause"), None);
    assert_eq!(state(&b), "not-measured");
    assert!(text(&at(&b, "cause")).contains("never compiled"));
    assert!(text(&at(&b, "cause")).contains("no observed test run"));
    assert!(json_text(&piece(&pkg, "gaps")).contains("Sprint B"));
}

#[test]
fn a_green_sprint_whose_compile_failed_is_not_a_met_requirement() {
    let pkg = of_campaign(one(
        r#"{"id":"mf","title":"Sprint F","status":"green","compileVerdict":{"ran":true,"ok":false,"errors":3},"testVerdict":"94 passed (PlayMode)","testVerdictUnfiltered":true}"#,
    ));
    let found = item(&piece(&pkg, "checklist"), "Sprint F");
    assert_eq!(state(&found), "not-measured");
    assert!(text(&at(&found, "cause")).contains("compile FAILED"));
}

#[test]
fn states_a_repair_sprints_requirement_as_the_audit_closed_it() {
    let pkg = of_campaign(one(&format!(
        r#"{{"id":"m9","title":"Repair — lighthouse","status":"failed","coverageGap":"The lighthouse lamp turns at dusk","coverageClosed":true,"coverageClosedRevision":"{}"}}"#,
        "b".repeat(40)
    )));
    let first = items(&piece(&pkg, "checklist")).remove(0);
    assert_eq!(
        text(&at(&first, "text")),
        "The lighthouse lamp turns at dusk"
    );
    assert_eq!(state(&first), "met");
    assert_eq!(text(&at(&first, "source")), "the evidence audit");
    assert!(text(&at(&first, "cause")).contains("the sprint ended failed"));
}

fn encoded(id: &str, requirement: &str, revision: f64) -> String {
    encode_requirement(&RequirementIdentity {
        id: id.into(),
        lineage: id.into(),
        text: requirement.into(),
        gdd_sha256: Some("c".repeat(64)),
        gdd_revision: Some(revision),
        ..RequirementIdentity::default()
    })
    .unwrap()
    .to_string_lossy()
}

fn quoted(s: &str) -> String {
    json_text(&Value::String(s.into()))
}

#[test]
fn prints_the_requirement_never_the_identity_tail() {
    let gap = encoded("req-4-abc123", "The lighthouse lamp turns at dusk", 2.0);
    let pkg = of_campaign(one(&format!(
        r#"{{"id":"m9","title":"Repair — lighthouse","status":"completed","coverageGap":{},"coverageClosed":true}}"#,
        quoted(&gap)
    )));
    let first = items(&piece(&pkg, "checklist")).remove(0);
    assert_eq!(
        text(&at(&first, "text")),
        "The lighthouse lamp turns at dusk"
    );
    assert!(!rendered(&pkg).contains("rid:"));
}

#[test]
fn a_pending_gap_is_a_persons_row_too() {
    let gap = encoded("req-001-abc123abc123", "Shop: absent", 3.0);
    let pkg = of_campaign(campaign(&format!(
        r#"{{"state":"failed","pendingCoverageGaps":[{}]}}"#,
        quoted(&gap)
    )));
    let gaps = items(&piece(&pkg, "gaps"));
    assert!(gaps.iter().any(|i| text(&at(i, "text")) == "Shop: absent"));
    let stored = json_text(&document(&pkg));
    assert!(stored.contains("Shop: absent"));
    assert!(!stored.contains("rid:"));
    assert!(!stored.contains('⟦'));
    assert!(!rendered(&pkg).contains("rid:"));
}

#[test]
fn lists_the_gdds_own_numbers_with_the_state_the_claim_check_gave() {
    let pkg = of_campaign(one(
        r#"{"gddClaims":["at least 42 fps: MET — 43.8 fps measured in the player","31 rooms: NOT MET — the catalogue reports 7","load under 2 s: NOT MEASURED — no boot timing was recorded"]}"#,
    ));
    let states: Vec<String> = items(&piece(&pkg, "checklist"))
        .iter()
        .filter(|i| text(&at(i, "source")).contains("GDD"))
        .map(state)
        .collect();
    assert_eq!(states, ["met", "not-met", "not-measured"]);
    let gaps: Vec<String> = items(&piece(&pkg, "gaps")).iter().map(state).collect();
    assert!(gaps.contains(&"not-met".to_owned()));
    assert!(gaps.contains(&"not-measured".to_owned()));
}

#[test]
fn names_both_missing_halves_of_the_checklist() {
    let checklist = piece(&of_campaign(campaign("{}")), "checklist");
    assert_eq!(
        missing(&checklist),
        [
            "the GDD this was judged against",
            "how the ladder covered the document"
        ]
    );
    let with_gdd = piece(
        &of_campaign(campaign(r#"{"gddPath":"docs/GDD.md"}"#)),
        "checklist",
    );
    assert_eq!(missing(&with_gdd), ["how the ladder covered the document"]);
}

#[test]
fn an_empty_gap_list_says_it_is_the_absence_of_a_record() {
    let gaps = piece(
        &of_campaign(one(
            r#"{"compileVerdict":{"ok":true,"ran":true},"testVerdict":"94 passed","testVerdictUnfiltered":true}"#,
        )),
        "gaps",
    );
    assert_eq!(gaps.get("items"), None);
    assert!(summary(&gaps).contains("absence of a record"));
}

#[test]
fn lists_a_build_not_run_clean_on_a_device_as_open_and_one_that_ran_as_nothing() {
    const DETAIL: &str = "no Android emulator is running";
    let gaps_for = |status: &str| -> Vec<Value> {
        let pkg = of_campaign(one(&format!(
            r#"{{"deviceRuns":[{{"platform":"android","artifactPath":"/b/Game.apk","detail":"{DETAIL}","status":"{status}"}}]}}"#
        )));
        items(&piece(&pkg, "gaps"))
            .into_iter()
            .filter(|i| text(&at(i, "source")) == "the device stage")
            .collect()
    };
    assert!(gaps_for("ran").is_empty());
    let not_tried = gaps_for("not-tried");
    assert_eq!(not_tried.len(), 1);
    assert_eq!(
        text(&at(&not_tried[0], "text")),
        "the android build run on a device"
    );
    assert_eq!(state(&not_tried[0]), "not-measured");
    assert_eq!(text(&at(&not_tried[0], "cause")), DETAIL);
    let defect = gaps_for("defect");
    assert_eq!(defect.len(), 1);
    assert_eq!(state(&defect[0]), "not-met");
}

#[test]
fn drains_the_audit_queue_missing_proofs_and_refused_structure_into_the_gaps() {
    let pkg = of_campaign(campaign_of(
        vec![
            milestone(
                r#"{"id":"m1","structureRefused":true,"structureFindings":["0 world renderers in the shipped scenes"]}"#,
            ),
            milestone(
                r#"{"id":"m2","deliveryProofsMissing":["no play-through in the built player"],"sceneHygieneUnresolved":"no enabled scene names an entry"}"#,
            ),
        ],
        r#"{"pendingCoverageGaps":["Ferry timetable must post at dawn"],"coverageAuditNote":"the audit's round budget was spent"}"#,
    ));
    let found: Vec<String> = items(&piece(&pkg, "gaps"))
        .iter()
        .map(|g| text(&at(g, "text")))
        .collect();
    for wanted in [
        "Ferry timetable must post at dawn",
        "no play-through in the built player",
        "the GDD-coverage audit did not run clean",
        "the shipped scenes are not built the way the GDD specifies",
        "no scene a person can open",
    ] {
        assert!(found.iter().any(|t| t == wanted), "{wanted}: {found:?}");
    }
}

#[test]
fn counts_the_items_it_did_not_list() {
    let many = (0..MAX_DELIVERY_ITEMS + 5)
        .map(|i| {
            milestone(&format!(
                r#"{{"id":"m{i}","title":"Sprint {i}","status":"failed"}}"#
            ))
        })
        .collect();
    let checklist = piece(&of_campaign(campaign_of(many, "{}")), "checklist");
    assert_eq!(items(&checklist).len(), MAX_DELIVERY_ITEMS);
    assert_eq!(number(&at(&checklist, "itemsOmitted")), 5.0);
}

// ── every false green has a root cause recorded ──

#[test]
fn records_the_absent_proof_under_each_green_naming_the_record_it_read() {
    let greens = collect_false_greens(&facts(one(
        r#"{"id":"m1","title":"Sprint A","compileVerdict":{"ok":true,"ran":false,"detail":"no Unity on this machine"},"testVerdict":"12 passed","testVerdictUnfiltered":false}"#,
    )));
    let causes: Vec<String> = greens
        .iter()
        .map(|g| g.root_cause.to_string_lossy())
        .collect();
    assert_eq!(
        causes,
        [
            "compile NOT measured — no Unity on this machine",
            "its green test run was FILTERED — what the rest of the suite does was never observed",
        ]
    );
    for g in greens {
        assert_eq!(g.claim.to_string_lossy(), "Sprint A landed green");
        assert!(g.source.to_string_lossy().contains("sprint m1"));
    }
}

#[test]
fn records_a_refused_receipt_and_a_dispatch_nobody_settled() {
    let row = |text: &str| inputs::ledger_row(&value(text));
    let rows = vec![
        row(
            r#"{"runId":"r10000000000","campaignId":"campaign_1","generation":0,"milestoneId":"m1","attemptId":"a1","kind":"player-build","medium":"builder","issuedAt":1,"state":"refused","refusal":"ARTIFACT_MISMATCH","detail":"the digest is another build's"}"#,
        ),
        row(
            r#"{"runId":"r20000000000","campaignId":"campaign_1","generation":0,"milestoneId":"m1","attemptId":"a1","kind":"playthrough","medium":"player","issuedAt":2,"state":"pending"}"#,
        ),
    ];
    let pkg = assemble(&DeliveryPackageFacts {
        receipts: Some(rows),
        ..facts(one(
            r#"{"compileVerdict":{"ok":true,"ran":true},"testVerdict":"1 passed","testVerdictUnfiltered":true}"#,
        ))
    });
    let causes: Vec<String> = false_greens(&pkg)
        .iter()
        .map(|g| text(&at(g, "rootCause")))
        .collect();
    assert_eq!(
        causes,
        [
            "REFUSED (ARTIFACT_MISMATCH): the digest is another build's",
            "the run was dispatched and no receipt came back — its provenance is unverified",
        ]
    );
    assert_eq!(list(&at(&document(&pkg), "receipts")).len(), 2);
    assert_eq!(document(&pkg).get("receiptsNote"), None);
}

#[test]
fn says_a_delivery_rests_on_no_dispatch_at_all() {
    let pkg = of_campaign(campaign("{}"));
    assert!(list(&at(&document(&pkg), "receipts")).is_empty());
    assert!(
        text(&at(&document(&pkg), "receiptsNote")).contains("No producer dispatch was recorded")
    );
}

#[test]
fn records_a_done_campaign_whose_sprints_never_landed_green() {
    let pkg = of_campaign(one(r#"{"status":"failed"}"#));
    assert!(
        false_greens(&pkg)
            .iter()
            .any(|g| text(&at(g, "claim")) == "the campaign is done")
    );
}

// ── gathering the facts ──

fn sources<'a>(root: &str) -> DeliveryFactSources<'a> {
    DeliveryFactSources {
        project_root: root.to_owned(),
        ..DeliveryFactSources::default()
    }
}

fn has(args: &[String], wanted: &str) -> bool {
    args.iter().any(|a| a == wanted)
}

#[test]
fn reads_the_commits_from_the_history_and_offers_a_command_that_can_run() {
    let calls: RefCell<Vec<Vec<String>>> = RefCell::default();
    let git = |args: &[String]| -> Result<String, String> {
        calls.borrow_mut().push(args.to_vec());
        match args[0].as_str() {
            "log" if has(args, "--name-only") => Ok("a.cs\nb.cs\na.cs\n".to_owned()),
            "log" => Ok(format!(
                "{}\tsecond\n{}\tfirst\n",
                "b".repeat(40),
                "a".repeat(40)
            )),
            "rev-parse" => Ok(format!("{}\n", "9".repeat(40))),
            _ => Err(format!("unexpected git {}", args.join(" "))),
        }
    };
    let found = gather_diff_facts(
        &DeliveryFactSources {
            git: Some(&git),
            ..sources("/tmp/Game")
        },
        1_000.0,
    )
    .unwrap();
    let subjects: Vec<String> = found
        .commits
        .iter()
        .map(|c| c.subject.to_string_lossy())
        .collect();
    assert_eq!(subjects, ["first", "second"]);
    assert_eq!(found.files_changed, Some(2.0));
    assert_eq!(
        found.range.unwrap().to_string_lossy(),
        format!("{}~1..{}", "a".repeat(40), "b".repeat(40))
    );
    assert!(
        found
            .command
            .unwrap()
            .to_string_lossy()
            .contains("git -C /tmp/Game diff --stat --patch")
    );
    assert_eq!(calls.borrow()[0][1], "--since=1970-01-01T00:00:01.000Z");
}

#[test]
fn offers_show_instead_of_a_range_when_the_oldest_commit_has_no_parent() {
    let git = |args: &[String]| -> Result<String, String> {
        match args[0].as_str() {
            "log" if has(args, "--name-only") => Ok("a.cs\n".to_owned()),
            "log" => Ok(format!("{}\tfirst\n", "a".repeat(40))),
            _ => Err("unknown revision".to_owned()),
        }
    };
    let found = gather_diff_facts(
        &DeliveryFactSources {
            git: Some(&git),
            ..sources("/tmp/Game")
        },
        0.0,
    )
    .unwrap();
    assert_eq!(found.range, None);
    assert!(found.command.unwrap().to_string_lossy().contains("show"));
    assert!(found.note.unwrap().to_string_lossy().contains("no parent"));
}

#[test]
fn marks_the_history_unreadable_never_empty_when_git_cannot_answer() {
    let git = |_: &[String]| Err("not a git repository".to_owned());
    let found = gather_diff_facts(
        &DeliveryFactSources {
            git: Some(&git),
            ..sources("/tmp/Game")
        },
        0.0,
    )
    .unwrap();
    assert_eq!(found.unreadable, Some(true));
    assert!(found.commits.is_empty());
    assert!(
        found
            .note
            .unwrap()
            .to_string_lossy()
            .contains("not a git repository")
    );
    let unprobed = gather_diff_facts(&sources("/tmp/Game"), 0.0).unwrap();
    assert_eq!(unprobed.unreadable, Some(true));
}

#[test]
fn names_a_command_only_for_an_artifact_a_command_can_run() {
    let run = |path| artifact_run_command(path);
    assert_eq!(
        run(Some("/b/Game.app")).command.as_deref(),
        Some("open \"/b/Game.app\"")
    );
    assert_eq!(
        run(Some("/b/Game.exe")).command.as_deref(),
        Some("\"/b/Game.exe\"")
    );
    assert!(
        run(Some("/b/Game.apk"))
            .command
            .unwrap()
            .contains("adb install")
    );
    let web = run(Some("/b/webgl/index.html"));
    assert_eq!(web.command, None);
    assert!(web.note.unwrap().contains("served over HTTP"));
    assert!(run(None).note.unwrap().contains("no artifact path"));
}

#[test]
fn copies_the_campaigns_records_and_probes_nothing_it_was_not_given() {
    let git = |_: &[String]| Ok(String::new());
    let stat = |path: &str| Ok((path == "/tmp/Game/Build/Game.app").then_some(5_000_000.0));
    let frame = |_: &str, _: f64| {
        Ok(SelectedFrame {
            reason: Some("no frame under Recordings/ was captured during this sprint".to_owned()),
            ..SelectedFrame::default()
        })
    };
    let found = gather_delivery_package_facts(
        one(
            r#"{"taskId":"task_7","startedAtMs":500,"buildVerdict":{"ran":true,"ok":true,"artifactPath":"/tmp/Game/Build/Game.app","target":"StandaloneOSX"},"testVerdict":"94 passed (PlayMode)"}"#,
        ),
        &DeliveryFactSources {
            git: Some(&git),
            stat_size: Some(&stat),
            select_frame: Some(&frame),
            how_to_run_path: Some("HOW_TO_RUN.md".to_owned()),
            now: Some(42.0),
            ..sources("/tmp/Game")
        },
    )
    .unwrap();
    let artifact = found.artifact.as_ref().unwrap();
    assert_eq!(artifact.on_disk, Some(true));
    assert_eq!(
        artifact.run_command.as_ref().unwrap().to_string_lossy(),
        "open \"/tmp/Game/Build/Game.app\""
    );
    let suite = found.how_to_run.as_ref().unwrap().suite_command.as_ref();
    assert!(
        suite
            .unwrap()
            .to_string_lossy()
            .contains("-testPlatform PlayMode")
    );
    let recording = found.recording.as_ref().unwrap();
    assert_eq!(recording.path, None);
    assert!(
        recording
            .note
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("no frame under Recordings/")
    );
    let spend = found.spend.as_ref().unwrap();
    assert_eq!(spend.duration_ms, Some(3_600_000.0));
    assert_eq!(spend.usd, None);
    assert!(
        spend
            .usd_note
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("nobody read the budget ledger")
    );
    let pkg = assemble(&found);
    assert_eq!(pkg.task_id().unwrap().to_string_lossy(), "task_7");
    assert_eq!(number(&at(&document(&pkg), "assembledAt")), 42.0);
}

// ── rendering ──

#[test]
fn prints_every_piece_its_source_and_what_it_could_not_measure() {
    let pkg = assemble(&DeliveryPackageFacts {
        diff: Some(DeliveryDiffFacts {
            commits: vec![commit(&"c".repeat(40), "the change")],
            files_changed: Some(3.0),
            insertions: Some(10.0),
            deletions: Some(2.0),
            command: Some("git diff".into()),
            ..DeliveryDiffFacts::default()
        }),
        ..facts(one(r#"{"title":"Sprint Z"}"#))
    });
    let t = rendered(&pkg);
    for part in [
        "The change",
        "The build artifact",
        "The play-through",
        "NOT MEASURED:",
        "Greens with no proof under them",
        "no test run was ever observed",
    ] {
        assert!(t.contains(part), "{part}: {t}");
    }
}

// ── the store survives the process that wrote it ──

struct Fixture {
    dir: TempDir,
    db: Db,
    store: DeliveryPackageStore,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let store = DeliveryPackageStore::new(&db, &dir.join("packages.db")).unwrap();
        Fixture { dir, db, store }
    }

    fn put(&self, facts: DeliveryPackageFacts, now: f64) -> StoredDeliveryPackage {
        let pkg = assemble(&DeliveryPackageFacts {
            now: Some(now),
            ..facts
        });
        self.store.put(&pkg, Some(now)).unwrap()
    }

    fn damage(&self) {
        let handle = self.db.open(&self.dir.join("packages.db")).unwrap();
        self.db
            .with(&handle, |c| {
                sb_sqlite::run(
                    c,
                    "UPDATE delivery_packages SET document_json = ? WHERE campaign_id = ?",
                    &[
                        Value::String("{truncated".into()),
                        Value::String("campaign_1".into()),
                    ],
                )
            })
            .unwrap();
        self.db.close(&handle).unwrap();
    }
}

#[test]
fn answers_for_the_same_campaign_from_a_new_store_instance() {
    let f = Fixture::new();
    let pkg = assemble(&DeliveryPackageFacts {
        now: Some(10.0),
        ..facts(campaign("{}"))
    });
    assert_eq!(f.store.put(&pkg, Some(10.0)).unwrap().revision, 1.0);
    f.store.close().unwrap();
    let reopened = DeliveryPackageStore::new(&f.db, &f.dir.join("packages.db")).unwrap();
    let latest = reopened.latest("campaign_1").unwrap().unwrap();
    assert_eq!(latest.revision, 1.0);
    assert_eq!(ids(&latest.package), order());
    assert_eq!(completeness(&latest.package), completeness(&pkg));
    let index = reopened.index(None).unwrap();
    let first = index[0].to_value();
    assert_eq!(text(&at(&first, "campaignId")), "campaign_1");
    assert_eq!(number(&at(&first, "revision")), 1.0);
    assert_eq!(text(&at(&first, "title")), "Sprint A — Foundations");
    reopened.close().unwrap();
}

const PROVEN: &str = r#"{"testVerdict":"94 passed","testVerdictUnfiltered":true}"#;

fn revisions(history: Vec<DeliveryPackageSummary>) -> Vec<f64> {
    history
        .iter()
        .map(|h| number(&at(&h.to_value(), "revision")))
        .collect()
}

#[test]
fn does_not_multiply_revisions_for_an_unchanged_assembly() {
    let f = Fixture::new();
    assert_eq!(f.put(facts(campaign("{}")), 10.0).revision, 1.0);
    let again = assemble(&DeliveryPackageFacts {
        now: Some(10.0),
        ..facts(campaign("{}"))
    });
    assert_eq!(f.store.put(&again, Some(20.0)).unwrap().revision, 1.0);
    assert_eq!(f.put(facts(one(PROVEN)), 30.0).revision, 2.0);
    let first = f.store.get("campaign_1", 1.0).unwrap().unwrap();
    assert!(
        false_greens(&first.package)
            .iter()
            .any(|g| text(&at(g, "rootCause")).contains("no test run"))
    );
    assert_eq!(f.store.latest("campaign_1").unwrap().unwrap().revision, 2.0);
    assert_eq!(
        revisions(f.store.history("campaign_1", None).unwrap()),
        [2.0, 1.0]
    );
}

#[test]
fn a_report_assembled_again_at_another_moment_is_the_same_revision() {
    let f = Fixture::new();
    assert_eq!(f.put(facts(campaign("{}")), 1_000.0).revision, 1.0);
    assert_eq!(f.put(facts(campaign("{}")), 2_000.0).revision, 1.0);
    assert_eq!(f.store.history("campaign_1", None).unwrap().len(), 1);
}

#[test]
fn an_unreadable_newest_row_does_not_stop_the_next_package() {
    let f = Fixture::new();
    f.put(facts(campaign("{}")), 10.0);
    f.damage();
    let next = f.put(facts(campaign(r#"{"state":"failed"}"#)), 20.0);
    assert_eq!(next.revision, 2.0);
    assert_eq!(f.store.latest("campaign_1").unwrap().unwrap().revision, 2.0);
}

#[test]
fn has_nothing_to_say_about_a_campaign_it_never_stored() {
    let f = Fixture::new();
    assert!(f.store.latest("campaign_missing").unwrap().is_none());
    assert!(f.store.get("campaign_missing", 1.0).unwrap().is_none());
    assert!(
        f.store
            .history("campaign_missing", None)
            .unwrap()
            .is_empty()
    );
    assert!(f.store.index(None).unwrap().is_empty());
}

#[test]
fn refuses_a_row_it_cannot_parse_instead_of_hydrating_half_a_package() {
    let f = Fixture::new();
    f.put(facts(campaign("{}")), 10.0);
    f.damage();
    assert!(f.store.latest("campaign_1").unwrap().is_none());
    assert_eq!(f.store.index(None).unwrap().len(), 1);
}

#[test]
fn keeps_each_campaigns_newest_package_in_the_index() {
    let f = Fixture::new();
    f.put(facts(campaign(r#"{"id":"c_a"}"#)), 10.0);
    f.put(facts(campaign(r#"{"id":"c_b"}"#)), 20.0);
    f.put(facts(campaign(r#"{"id":"c_a","state":"failed"}"#)), 30.0);
    let index: Vec<String> = f
        .store
        .index(None)
        .unwrap()
        .iter()
        .map(|r| {
            let r = r.to_value();
            format!(
                "{}@{}",
                text(&at(&r, "campaignId")),
                number(&at(&r, "revision"))
            )
        })
        .collect();
    assert_eq!(index, ["c_a@2", "c_b@1"]);
}

// ── what the work cost ──

fn spent(total_usd: f64, entries: f64) -> DeliveryPackageFacts {
    gather_delivery_package_facts(
        campaign("{}"),
        &DeliveryFactSources {
            spend: Some(DeliverySpendReading { total_usd, entries }),
            ..sources("/p")
        },
    )
    .unwrap()
}

#[test]
fn reports_the_ledgers_own_total_with_the_entries_behind_it() {
    let found = spent(1.2345, 7.0);
    let spend = found.spend.as_ref().unwrap();
    assert!((spend.usd.unwrap() - 1.2345).abs() < 5e-7);
    assert_eq!(spend.usd_note, None);
    assert!(
        spend
            .source
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("7 entries")
    );
    let cost = piece(&assemble(&found), "cost");
    assert_eq!(state(&cost), "present");
    assert!(summary(&cost).contains("1.23"));
    assert!(missing(&cost).is_empty());
}

#[test]
fn a_total_with_no_entries_behind_it_is_unattributed_never_zero_dollars() {
    let found = spent(0.0, 0.0);
    let spend = found.spend.as_ref().unwrap();
    assert_eq!(spend.usd, None);
    assert!(
        spend
            .usd_note
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("no row for this campaign")
    );
    let cost = piece(&assemble(&found), "cost");
    assert!(summary(&cost).contains("NOT MEASURED"));
    assert!(missing(&cost).join(" ").contains("what it cost"));
}

#[test]
fn one_entry_reads_as_one_entry() {
    let found = spent(0.5, 1.0);
    let source = found.spend.unwrap().source.unwrap();
    assert!(source.to_string_lossy().contains("1 entry"));
}

// ── whose commits these are ──

fn own(letter: &str) -> String {
    letter.repeat(40)
}

fn recorded_git(log: &RefCell<Vec<String>>, args: &[String]) -> Result<String, String> {
    log.borrow_mut().push(args.join(" "));
    Ok(match args[0].as_str() {
        "show" if has(args, "--pretty=format:%H%x09%s") => {
            let sha = args.last().unwrap();
            format!(
                "{sha}\tcampaign work {}",
                sha.chars().take(4).collect::<String>()
            )
        }
        "show" if has(args, "--name-only") => "Assets/A.cs\nAssets/B.cs\n".to_owned(),
        "rev-parse" => "parent-ok".to_owned(),
        "log" => format!("{}\tsomebody else's commit", own("c")),
        _ => String::new(),
    })
}

fn gathered(log: &RefCell<Vec<String>>, owned: Option<Vec<String>>) -> DeliveryPackageFacts {
    let git = |args: &[String]| recorded_git(log, args);
    gather_delivery_package_facts(
        campaign("{}"),
        &DeliveryFactSources {
            git: Some(&git),
            owned_commits: owned,
            ..sources("/p")
        },
    )
    .unwrap()
}

#[test]
fn reads_the_campaigns_own_commits_and_never_asks_the_clock() {
    let log = RefCell::default();
    let found = gathered(&log, Some(vec![own("a"), own("b")]));
    let diff = found.diff.as_ref().unwrap();
    assert_eq!(diff.attribution, Some(DeliveryDiffAttribution::Campaign));
    let shas: Vec<String> = diff
        .commits
        .iter()
        .map(|c| c.sha.to_string_lossy())
        .collect();
    assert_eq!(shas, [own("a"), own("b")]);
    assert!(
        diff.commits
            .iter()
            .all(|c| !c.subject.to_string_lossy().contains("somebody else"))
    );
    assert!(!log.borrow().iter().any(|cmd| cmd.contains("--since=")));
    let pkg = assemble(&found);
    assert!(!json_text(&piece(&pkg, "diff")).contains("somebody else"));
    let diff = piece(&pkg, "diff");
    assert_eq!(state(&diff), "present");
    assert!(!summary(&diff).contains("UNATTRIBUTED"));
    assert!(text(&at(&diff, "source")).contains("the campaign itself recorded"));
}

#[test]
fn says_unattributed_when_it_had_to_fall_back_to_the_sprints_clock() {
    let log = RefCell::default();
    let found = gathered(&log, None);
    assert_eq!(
        found.diff.as_ref().unwrap().attribution,
        Some(DeliveryDiffAttribution::TimeWindow)
    );
    let diff = piece(&assemble(&found), "diff");
    assert!(summary(&diff).contains("UNATTRIBUTED"));
    assert!(text(&at(&diff, "source")).contains("NOT attributed"));
    assert!(log.borrow().iter().any(|cmd| cmd.contains("--since=")));
}

#[test]
fn a_recorded_commit_the_repository_does_not_have_is_named() {
    let git = |args: &[String]| -> Result<String, String> {
        match args[0].as_str() {
            "show" if has(args, "--pretty=format:%H%x09%s") => {
                let sha = args.last().unwrap();
                if *sha == own("b") {
                    Err("bad object".to_owned())
                } else {
                    Ok(format!("{sha}\tkept"))
                }
            }
            "rev-parse" => Ok("ok".to_owned()),
            _ => Ok(String::new()),
        }
    };
    let found = gather_delivery_package_facts(
        campaign("{}"),
        &DeliveryFactSources {
            git: Some(&git),
            owned_commits: Some(vec![own("a"), own("b")]),
            ..sources("/p")
        },
    )
    .unwrap();
    let diff = found.diff.unwrap();
    assert_eq!(diff.commits.len(), 1);
    assert!(
        diff.note
            .unwrap()
            .to_string_lossy()
            .contains("not in this repository")
    );
}
