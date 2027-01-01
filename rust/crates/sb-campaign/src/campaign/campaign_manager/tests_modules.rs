//! The recorded helpers of `campaign-manager.ts` (`fixtures/sb-campaign/W9-CAM2/record-modules.ts`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_acceptance::campaign::campaign_storage::codec;
use sb_acceptance::campaign::model::{CampaignMilestone, MilestoneSpec, MilestoneStatus};
use sb_acceptance::campaign::requirement_identity::{
    content_fingerprint, decode_requirement, encode_requirement,
};
use sb_acceptance::campaign::scope_types::{
    AcceptanceSource, AcceptanceWriter, RequirementRow, WriterIndependence,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};

use super::commands::{AMEND_GDD_RE, APPROVE_RE, CANCEL_RE, REVISE_RE, REVIVE_RE};
use super::coverage::{
    coverage_gap_items, coverage_gap_of, coverage_requirement_of, is_art_gap, unscheduled_gaps,
};
use super::gdd_repository::{
    Located, drafted_gdd_paths, gdd_name_distance, held_document_name, is_gdd_name, keep_gdd_text,
    locate_named_gdd, path_is_inside_project, quote_gdd_for, read_gdd_file,
};
use super::ledger_sync::{
    closure_holds, gap_key, open_ledger_rows, reconcile_capability_gaps, requirement_key,
    restore_legacy_wordings, rows_carried_by,
};
use super::player_verification::{not_a_player_here, unmeasurable_proof, unrunnable_here};
use super::project_repo::{attempt_run_id, normalize_rel, same_project_root};
use super::prompts::gdd_draft_prompt;
use super::report::capitalised;
use super::retry_policy::{capability_gap_work, repairs_for_requirement, with_repair_budget};
use super::revive_scheduler::is_outage_caused_settle;
use super::scope_service::{check_bytes_sha, current_test_ref};
use super::settle::classify::{
    capability_gap_in, has_unmeasurable_proof, playthrough_failure_tag, proof_signature,
    proofs_span_two_revisions,
};
use super::settle::time_box::strip_time_box_directives;
use super::transition::remember_owned_task;
use crate::re::Rx;

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null))
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).and_then(Value::as_str).cloned()
}

fn must(value: &Value, key: &str) -> JsString {
    text(value, key).unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    get(value, key).and_then(Value::as_bool).unwrap_or(false)
}

fn num(value: &Value, key: &str) -> Option<f64> {
    get(value, key).and_then(Value::as_number)
}

fn list(value: &Value, key: &str) -> Vec<JsString> {
    get(value, key)
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

fn strings(all: Vec<JsString>) -> Value {
    Value::Array(all.into_iter().map(Value::String).collect())
}

fn or_null(value: Option<JsString>) -> Value {
    value.map_or(Value::Null, Value::String)
}

fn milestone(v: &Value) -> CampaignMilestone {
    let mut m = CampaignMilestone {
        spec: MilestoneSpec {
            id: must(v, "id").to_string_lossy(),
            title: must(v, "title"),
            prompt: must(v, "prompt"),
            coverage_gap: text(v, "coverageGap"),
            from_audit: get(v, "fromAudit").and_then(Value::as_bool),
            requirement_ids: get(v, "requirementIds").map(|_| {
                list(v, "requirementIds")
                    .iter()
                    .map(JsString::to_string_lossy)
                    .collect()
            }),
            ..MilestoneSpec::default()
        },
        status: match must(v, "status").to_string_lossy().as_str() {
            "running" => MilestoneStatus::Running,
            "green" => MilestoneStatus::Green,
            "failed" => MilestoneStatus::Failed,
            _ => MilestoneStatus::Pending,
        },
        evidence: Default::default(),
        budgets: Default::default(),
    };
    m.budgets.attempts = num(v, "attempts").unwrap_or(0.0);
    m.evidence.attempt_started_at_ms = num(v, "attemptStartedAtMs");
    m.evidence.started_at_ms = num(v, "startedAtMs");
    m.evidence.capability_gap = text(v, "capabilityGap");
    m
}

fn text_case(t: &JsString) -> Value {
    let units = t.units();
    let trimmed = sb_js::trim_units(units);
    let lossy = t.to_string_lossy();
    object([
        ("capabilityGapIn", or_null(capability_gap_in(t).unwrap())),
        ("stripTimeBox", strip_time_box_directives(t).unwrap().into()),
        (
            "unmeasurable",
            has_unmeasurable_proof(std::slice::from_ref(t))
                .unwrap()
                .into(),
        ),
        ("playthroughTag", playthrough_failure_tag(units).into()),
        ("capabilityWork", capability_gap_work(t).into()),
        ("artGap", is_art_gap(t).unwrap().into()),
        ("requirementKey", requirement_key(t).unwrap().into()),
        ("gapKey", gap_key(t).unwrap().into()),
        ("normalizeRel", normalize_rel(&lossy).unwrap().into()),
        ("capitalised", capitalised(t).into()),
        ("nameDistance", gdd_name_distance(&lossy).unwrap().into()),
        ("gddName", is_gdd_name(&lossy).unwrap().into()),
        ("drafted", strings(drafted_gdd_paths(t).unwrap())),
        ("held", held_document_name(Some(&lossy)).into()),
        ("approve", APPROVE_RE.test(trimmed).unwrap().into()),
        (
            "revise",
            REVISE_RE
                .exec(trimmed)
                .unwrap()
                .and_then(|m| {
                    m.group(trimmed, 1)
                        .map(|g| JsString::from_units(sb_js::trim_units(g).to_vec()))
                })
                .map_or(Value::Null, Value::String),
        ),
        ("amend", AMEND_GDD_RE.test(trimmed).unwrap().into()),
        ("revive", REVIVE_RE.test(trimmed).unwrap().into()),
        ("cancel", CANCEL_RE.test(trimmed).unwrap().into()),
        ("notPlayer", not_a_player_here(units).unwrap().into()),
        ("unrunnable", unrunnable_here(units).unwrap().into()),
        (
            "unmeasurableProof",
            unmeasurable_proof(units).unwrap().into(),
        ),
    ])
}

fn ladder_case(input: &Value) -> Value {
    let milestones: Vec<CampaignMilestone> = get(input, "milestones")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(milestone)
        .collect();
    let candidates = list(input, "candidates");
    let pending = get(input, "pending").map(|_| list(input, "pending"));
    let budget = with_repair_budget(&candidates, &milestones).unwrap();
    let requirements = milestones
        .iter()
        .map(|m| {
            let r = coverage_requirement_of(m).unwrap();
            object([("text", r.text.into()), ("identified", r.identified.into())])
        })
        .collect();
    let gaps = milestones
        .iter()
        .map(|m| coverage_gap_of(m).unwrap())
        .collect();
    let items = milestones
        .iter()
        .map(|m| strings(coverage_gap_items(m)))
        .collect();
    let run_ids = milestones
        .iter()
        .map(|m| attempt_run_id(m).into())
        .collect();
    let unscheduled = unscheduled_gaps(&candidates, &milestones, flag(input, "reopen")).unwrap();
    let repairs = repairs_for_requirement(&milestones, &must(input, "requirement")).unwrap();
    let restored =
        restore_legacy_wordings(&milestones, pending.as_deref(), &list(input, "named")).unwrap();
    let mut reconciled = milestones;
    let changed = reconcile_capability_gaps(&mut reconciled).unwrap();
    let after = reconciled
        .iter()
        .map(|m| {
            Value::Array(vec![
                m.status.as_str().into(),
                or_null(m.evidence.capability_gap.clone()),
            ])
        })
        .collect();
    object([
        ("unscheduled", strings(unscheduled)),
        (
            "budget",
            object([
                ("schedulable", strings(budget.schedulable)),
                ("spent", strings(budget.spent)),
            ]),
        ),
        ("repairs", (repairs as f64).into()),
        ("requirements", Value::Array(requirements)),
        ("gaps", strings(gaps)),
        ("items", Value::Array(items)),
        ("runIds", Value::Array(run_ids)),
        ("restored", strings(restored)),
        (
            "reconciled",
            object([
                ("changed", strings(changed)),
                ("milestones", Value::Array(after)),
            ]),
        ),
    ])
}

fn rows_case(input: &Value) -> Value {
    let ledger = codec::decode_ledger(get(input, "ledger").unwrap());
    let places = |found: Vec<&RequirementRow>| {
        Value::Array(
            found
                .into_iter()
                .map(|row| {
                    let at = ledger.rows.iter().position(|r| std::ptr::eq(r, row));
                    (at.unwrap() as f64).into()
                })
                .collect(),
        )
    };
    let ids: Option<Vec<String>> = get(input, "ids").map(|_| {
        let ids = list(input, "ids");
        ids.iter().map(JsString::to_string_lossy).collect()
    });
    let carried = rows_carried_by(&ledger, ids.as_deref(), text(input, "gap").as_ref()).unwrap();
    let open = open_ledger_rows(&ledger, &must(input, "revision").to_string_lossy());
    let current = ledger.rows.iter().map(|row| {
        let found = current_test_ref(row);
        let at = row
            .checks
            .iter()
            .position(|c| found.is_some_and(|f| std::ptr::eq(c, f)));
        Value::from(at.map_or(-1.0, |at| at as f64))
    });
    object([
        ("carried", places(carried)),
        ("open", places(open)),
        ("current", Value::Array(current.collect())),
    ])
}

/// The folder the recorder lays out, and what each document helper says of one name in it.
fn disk_case(input: &Value) -> Value {
    let root = TempDir::new().unwrap();
    let root = root.path().to_string();
    let fill = |s: &str| s.replace("<root>", &root);
    for entry in get(input, "disk").and_then(Value::as_array).unwrap() {
        let part = |i: usize| {
            let part = entry.as_array().unwrap().get(i).and_then(Value::as_str);
            part.map(JsString::to_string_lossy).unwrap_or_default()
        };
        let (kind, path, what) = (part(0), format!("{root}/{}", part(1)), part(2));
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        match kind.as_str() {
            "dir" => std::fs::create_dir_all(&path).unwrap(),
            "file" => std::fs::write(&path, what).unwrap(),
            "bytes" => {
                let digits: Vec<u32> = what.chars().filter_map(|c| c.to_digit(16)).collect();
                let bytes: Vec<u8> = digits
                    .chunks(2)
                    .map(|pair| (pair[0] * 16 + pair[1]) as u8)
                    .collect();
                std::fs::write(&path, bytes).unwrap();
            }
            _ => sb_log::node_fs::symlink(&fill(&what), &path.to_string()).unwrap(),
        }
    }
    let name = must(input, "name").to_string_lossy();
    let named = fill(&name);
    let at = format!("{root}/{}", must(input, "project").to_string_lossy());
    // `os.homedir()` reads the second on Windows.
    let env = ["HOME", "USERPROFILE"]
        .map(|key| (key.to_owned(), format!("{root}/home")))
        .into_iter()
        .collect();
    let located = match locate_named_gdd(&env, &at, &named).unwrap() {
        Located::Path(path) => object([("path", path.into())]),
        Located::Outside => object([("outside", true.into())]),
        Located::Link => object([("link", true.into())]),
        Located::Missing => object([("missing", true.into())]),
        Located::Several(all) => object([(
            "several",
            Value::Array(all.into_iter().map(Value::from).collect()),
        )]),
    };
    let after = |path: String| {
        let bytes = std::fs::read(path).ok();
        or_null(bytes.map(|b| String::from_utf8_lossy(&b).into_owned().into()))
    };
    let keep = |text: &str| or_null(keep_gdd_text(&at, &text.into(), &named).map(JsString::from));
    let out = object([
        ("inside", path_is_inside_project(&at, &named).into()),
        ("read", or_null(read_gdd_file(&at, &named))),
        ("located", located),
        (
            "same",
            Value::Array(vec![
                same_project_root(&at, &format!("{root}/project")).into(),
                same_project_root(&at, &named).into(),
            ]),
        ),
        ("distance", gdd_name_distance(&name).unwrap().into()),
        (
            "kept",
            Value::Array(vec![keep("\u{feff}# Lamp"), keep("new 😀 text")]),
        ),
        ("after", after(sb_js::path::join(&[&at, &named]))),
        (
            "victims",
            Value::Array(
                [
                    "outside/victim.md",
                    "outside/new.md",
                    "project/design/Later.md",
                ]
                .iter()
                .map(|p| after(format!("{root}/{p}")))
                .collect(),
            ),
        ),
    ]);
    let text = sb_js::json::stringify(&out).unwrap().to_string();
    sb_js::json::parse(&text.replace(&root, "<root>")).unwrap()
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    Outcome::Ok(match case.op.as_str() {
        "text" => text_case(&must(input, "text")),
        "outage" => is_outage_caused_settle(
            &must(input, "text"),
            num(input, "cooling").unwrap_or(0.0),
            num(input, "since").unwrap_or(f64::INFINITY),
            num(input, "during").unwrap_or(0.0),
        )
        .unwrap()
        .into(),
        "draft-prompt" => gdd_draft_prompt(
            &must(input, "idea"),
            text(input, "note").as_ref(),
            text(input, "path").map(|p| p.to_string_lossy()).as_deref(),
        )
        .into(),
        "proofs" => object([
            (
                "span",
                proofs_span_two_revisions(
                    &must(input, "before").to_string_lossy(),
                    &must(input, "after").to_string_lossy(),
                )
                .into(),
            ),
            (
                "signature",
                proof_signature(
                    &list(input, "missing"),
                    flag(input, "structure"),
                    flag(input, "compile"),
                )
                .unwrap()
                .into(),
            ),
        ]),
        "ladder" => ladder_case(input),
        "quote" => quote_gdd_for(
            &must(input, "gdd"),
            &must(input, "topic"),
            num(input, "budget").map(|n| n as usize),
        )
        .unwrap()
        .into(),
        "disk" => disk_case(input),
        "rows" => rows_case(input),
        "checkSha" => check_bytes_sha(&AcceptanceSource {
            milestone_id: "m1".to_owned(),
            path: "Assets/T.cs".to_owned(),
            source: JsString::new(),
            writer: AcceptanceWriter {
                provider: String::new(),
                model: String::new(),
                independence: WriterIndependence::DifferentModel,
            },
            revisions: 0.0,
            tests: Vec::new(),
            sha256: must(input, "sha256").to_string_lossy(),
        })
        .into(),
        "closure" => closure_holds(
            get(input, "closed").and_then(Value::as_bool),
            text(input, "at").map(|t| t.to_string_lossy()).as_deref(),
            &must(input, "now").to_string_lossy(),
        )
        .into(),
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn the_helpers_answer_as_the_original() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM2/modules.json");
    assert_replay(&path, run);
}

/// The arguments of one call the original's own tests made, answered by the port.
fn call_case(op: &str, args: &[Value]) -> Value {
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let word = |i: usize| arg(i).as_str().cloned().unwrap_or_default();
    let number = |i: usize, or: f64| arg(i).as_number().unwrap_or(or);
    let words = |value: &Value| -> Vec<JsString> {
        value
            .as_array()
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().cloned())
            .collect()
    };
    let one = |i: usize| codec::decode_milestone(&arg(i));
    let all = |i: usize| -> Vec<CampaignMilestone> {
        arg(i)
            .as_array()
            .unwrap_or_default()
            .iter()
            .map(codec::decode_milestone)
            .collect()
    };
    let plain = |i: usize| word(i).to_string_lossy();
    match op {
        "isOutageCausedSettle" => is_outage_caused_settle(
            &word(0),
            number(1, 0.0),
            number(2, f64::INFINITY),
            number(3, 0.0),
        )
        .unwrap()
        .into(),
        "isArtGap" => is_art_gap(&word(0)).unwrap().into(),
        "gddNameDistance" => gdd_name_distance(&plain(0)).unwrap().into(),
        "requirementKey" => requirement_key(&word(0)).unwrap().into(),
        "stripTimeBoxDirectives" => strip_time_box_directives(&word(0)).unwrap().into(),
        "hasUnmeasurableProof" => has_unmeasurable_proof(&words(&arg(0))).unwrap().into(),
        "proofsSpanTwoRevisions" => proofs_span_two_revisions(&plain(0), &plain(1)).into(),
        "proofSignature" => proof_signature(
            &words(&arg(0)),
            flag(&arg(1), "structureRefused"),
            flag(&arg(1), "compileBroken"),
        )
        .unwrap()
        .into(),
        "capabilityGapWork" => capability_gap_work(&word(0)).into(),
        "repairsForRequirement" => {
            (repairs_for_requirement(&all(0), &word(1)).unwrap() as f64).into()
        }
        "withRepairBudget" => {
            let budget = with_repair_budget(&words(&arg(0)), &all(1)).unwrap();
            object([
                ("schedulable", strings(budget.schedulable)),
                ("spent", strings(budget.spent)),
            ])
        }
        "unscheduledGaps" => strings(
            unscheduled_gaps(&words(&arg(0)), &all(1), flag(&arg(2), "reopenCompleted")).unwrap(),
        ),
        "coverageRequirementOf" => {
            let r = coverage_requirement_of(&one(0)).unwrap();
            object([("text", r.text.into()), ("identified", r.identified.into())])
        }
        "attemptRunId" => attempt_run_id(&one(0)).into(),
        "closureHolds" => {
            let m = arg(0);
            closure_holds(
                get(&m, "coverageClosed").and_then(Value::as_bool),
                text(&m, "coverageClosedRevision")
                    .map(|t| t.to_string_lossy())
                    .as_deref(),
                &plain(1),
            )
            .into()
        }
        "restoreLegacyWordings" => {
            let campaign = arg(0);
            let milestones: Vec<CampaignMilestone> = get(&campaign, "milestones")
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .map(codec::decode_milestone)
                .collect();
            let pending = get(&campaign, "pendingCoverageGaps").map(&words);
            strings(
                restore_legacy_wordings(&milestones, pending.as_deref(), &words(&arg(1))).unwrap(),
            )
        }
        "reconcileCapabilityGaps" => {
            let mut milestones = all(0);
            let ret = reconcile_capability_gaps(&mut milestones).unwrap();
            object([
                ("ret", strings(ret)),
                (
                    "after",
                    Value::Array(
                        milestones
                            .iter()
                            .map(|m| {
                                Value::Array(vec![
                                    m.status.as_str().into(),
                                    or_null(m.spec.coverage_gap.clone()),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
        }
        "rememberOwnedTask" => {
            let mut milestone = one(0);
            remember_owned_task(&mut milestone, &plain(1));
            object([
                ("ret", Value::Null),
                ("after", codec::encode_milestone(&milestone)),
            ])
        }
        other => panic!("unknown op {other}"),
    }
}

/// A recorded `requirementKey` of a requirement that carries an identity: the string is what
/// `encodeRequirement` writes for that identity, and the key is its lineage and this wording.
fn keyed_on_lineage_and_wording(encoded: &JsString, key: &Value) -> bool {
    let Some(identity) = decode_requirement(encoded).unwrap().identity else {
        return false;
    };
    assert_eq!(&encode_requirement(&identity).unwrap(), encoded);
    let wording = content_fingerprint(&identity.text.to_string_lossy()).unwrap();
    let expected = format!("req:{}#{wording}", identity.lineage);
    assert_eq!(key, &Value::from(expected));
    true
}

#[test]
fn the_helpers_answer_the_original_tests_calls() {
    let identities = std::cell::Cell::new(0);
    for file in [
        "art-gap-vocabulary",
        "gdd-discovery",
        "ledger-closure",
        "manager",
        "outage-settle",
        "prose-only",
        "requirement-identity-closure",
        "requirement-identity-wiring",
    ] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../fixtures/sb-campaign/W9-CAM2/tests-{file}.json"
        ));
        assert_replay(&path, |case| {
            let args = case.input.as_array().unwrap_or_default();
            let answer = call_case(&case.op, args);
            if case.op == "requirementKey"
                && let Some(word) = args.first().and_then(Value::as_str)
                && keyed_on_lineage_and_wording(word, &answer)
            {
                identities.set(identities.get() + 1);
            }
            Outcome::Ok(answer)
        });
    }
    assert!(identities.get() >= 4, "{} identities", identities.get());
}

/// `homedir()` with no `HOME` is the account's own folder, which is outside any project here.
#[test]
fn a_home_path_without_home_in_the_environment_is_still_absolute() {
    let project = TempDir::new().unwrap();
    let found = locate_named_gdd(&Default::default(), &project.path(), "~/No_Such_GDD.md");
    assert_eq!(found.unwrap(), Located::Outside);
}
