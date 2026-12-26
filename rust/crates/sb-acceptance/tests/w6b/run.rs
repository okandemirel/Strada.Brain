//! One recorded case of writer B's files against the port.

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_acceptance::campaign::campaign_storage::StoredJudgement;
use sb_acceptance::campaign::model::{CampaignMilestone, GateMode};
use sb_acceptance::campaign::playthrough_scenarios::*;
use sb_acceptance::campaign::playthrough_verdict::*;
use sb_acceptance::campaign::requirement_ledger::*;
use sb_acceptance::campaign::requirement_rows::{ApprovedDocument, CompleteText, OwnerCandidate};
use sb_acceptance::campaign::review_findings::*;
use sb_acceptance::campaign::scope_report::*;
use sb_acceptance::campaign::scope_types::parse_scope_gate_mode;
use sb_contracts::AppError;
use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_replay::{Case, Outcome, TempDir};
use sb_values::agents::autonomy::terminal_key::TerminalKey;
use sb_values::agents::autonomy::terminal_outcome::system_stamps_in;
use sha2::{Digest, Sha256};

use crate::w6b::*;

const NOW: f64 = 1_790_000_000_000.0;

fn mode(v: &Value) -> sb_acceptance::campaign::scope_types::ScopeGateMode {
    parse_scope_gate_mode(Some(&text(v))).mode
}

fn options(v: &Value) -> LedgerReadOptions {
    LedgerReadOptions {
        at_ms: num(at(v, "atMs")),
        max_rows: opt(v, "maxRows", num),
        excluded: words(at(v, "excluded")),
    }
}

fn owners(v: &Value) -> Vec<OwnerCandidate> {
    list(v)
        .iter()
        .map(|m| OwnerCandidate {
            id: text(at(m, "id")),
            covered_sections: opt(m, "coveredSections", words),
            prompt: opt(m, "prompt", js),
        })
        .collect()
}

fn gdd(v: &Value) -> GddRef {
    GddRef {
        gdd_sha256: text(at(v, "gddSha256")),
        gdd_revision: num(at(v, "gddRevision")),
    }
}

fn counted(x: usize) -> Value {
    Value::Number(x as f64)
}

fn world(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let base = std::path::PathBuf::from(dir.path());
    let root = base.join("p");
    let rel = text(at(input, "rel"));
    let verdict = root.join(&rel);
    let beside = verdict.parent().unwrap().to_path_buf();
    fs::create_dir_all(&beside).unwrap();
    fs::create_dir_all(root.join("saves")).unwrap();
    fs::create_dir_all(root.join("dir")).unwrap();
    let save = text(at(input, "save"));
    fs::write(root.join("saves/slot.bin"), &save).unwrap();
    fs::write(root.join("dir/save..bak"), &save).unwrap();
    fs::write(base.join("out.bin"), &save).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("slot.bin", root.join("saves/link")).unwrap();
        std::os::unix::fs::symlink(Path::new("../../out.bin"), root.join("saves/out")).unwrap();
    }
    if let Some(content) = at(input, "content").as_str() {
        fs::write(&verdict, content.to_string_lossy()).unwrap();
        let file = fs::File::options().write(true).open(&verdict).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_millis(num(at(input, "mtimeMs")) as u64);
        file.set_modified(mtime).unwrap();
    }
    for frame in strings(at(input, "frames")) {
        fs::write(beside.join(frame), "f").unwrap();
    }
    for frame in strings(at(input, "frameDirs")) {
        fs::create_dir_all(beside.join(frame)).unwrap();
    }
    let expect = opt(input, "expect", text);
    let read = read_playthrough_verdict(
        &root.to_string_lossy(),
        num(at(input, "sinceMs")),
        &rel,
        expect.as_deref(),
        NOW,
    );
    obj(vec![
        ("read", Some(evidence_out(&read))),
        ("text", w(&describe_playthrough(Some(&read)))),
        ("directive", w(&playthrough_directive(Some(&read)))),
    ])
}

fn amendment(a: &LedgerAmendment) -> Value {
    obj(vec![
        ("ledger", Some(ledger_out(&a.ledger))),
        ("unchanged", count(a.unchanged)),
        ("cosmetic", count(a.cosmetic)),
        (
            "renamed",
            Some(arr(&a.renamed, |(x, y)| {
                Value::Array(vec![x.as_str().into(), y.as_str().into()])
            })),
        ),
        ("reopened", rows_out(&a.reopened)),
        ("changedExcluded", count(a.changed_excluded)),
        ("waiversDropped", rows_out(&a.waivers_dropped)),
        ("added", count(a.added)),
        ("kept", count(a.kept)),
        ("retired", rows_out(&a.retired)),
        ("words", w(&describe_amendment(a))),
        ("owed", b(model_pass_owed(&a.ledger))),
    ])
}

fn findings_out(f: &ReviewFindings) -> Value {
    obj(vec![
        ("found", b(f.found)),
        (
            "weakChecks",
            Some(arr(&f.weak_checks, |c| {
                obj(vec![("rid", w(&c.rid)), ("why", w(&c.why))])
            })),
        ),
        (
            "missing",
            Some(arr(&f.missing, |c| {
                obj(vec![("gddQuote", w(&c.gdd_quote)), ("why", w(&c.why))])
            })),
        ),
        ("unreadable", jsa(&f.unreadable)),
    ])
}

fn model_pass(input: &Value) -> Result<Value, JsError> {
    let replies: Rc<Vec<Option<JsString>>> = Rc::new(
        list(at(input, "replies"))
            .iter()
            .map(|r| r.as_str().cloned())
            .collect(),
    );
    let asked = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = asked.clone();
    let ask: CompleteText = Rc::new(move |system: &str, user: JsString| {
        let at = seen.borrow().len();
        let mut hash = Sha256::new();
        hash.update(system.as_bytes());
        hash.update([0]);
        hash.update(user.to_string_lossy().as_bytes());
        seen.borrow_mut()
            .push(hash.finalize().iter().map(|x| format!("{x:02x}")).collect());
        let reply = replies[at % replies.len()].clone();
        Box::pin(async move { reply.ok_or_else(|| AppError::new("model down")) })
    });
    let stored = ledger(at(input, "ledger"));
    let gdd_text = js(at(input, "gddText"));
    let milestones = owners(at(input, "milestones"));
    let read = options(at(input, "options"));
    let pass = sb_rt::run(async move {
        Rc::new(
            sb_rt::start(complete_ledger_by_model(
                stored, gdd_text, ask, milestones, read,
            ))
            .await,
        )
    });
    let pass = Rc::try_unwrap(pass.unwrap()).ok().unwrap()?;
    let asked = asked.borrow().clone();
    Ok(obj(vec![
        ("ledger", Some(ledger_out(&pass.ledger))),
        ("added", count(pass.added)),
        ("rejected", count(pass.rejected)),
        ("calls", count(pass.calls)),
        ("failedCalls", count(pass.failed_calls)),
        ("ran", b(pass.ran)),
        ("asked", sa(&asked)),
    ]))
}

fn stored_judgement(v: &Value) -> StoredJudgement {
    StoredJudgement {
        campaign_id: text(at(v, "campaignId")),
        milestone_id: text(at(v, "milestoneId")),
        attempt_key: text(at(v, "attemptKey")),
        at_ms: num(at(v, "atMs")),
        mode: text(at(v, "mode")),
        revision: text(at(v, "revision")),
        judgement: at(v, "judgement").clone(),
        input: v.get("input").cloned(),
        input_sha256: text(at(v, "inputSha256")),
        unreadable: opt(v, "unreadable", js),
    }
}

fn rejudge(input: &Value) -> Result<Value, JsError> {
    let c = campaign(at(input, "campaign"));
    let judgements: Vec<StoredJudgement> = list(at(input, "judgements"))
        .iter()
        .map(stored_judgement)
        .collect();
    let sources: Vec<_> = list(at(input, "sources")).iter().map(source).collect();
    let tips = at(input, "tips");
    let prose = flag(at(input, "prose"));
    let tip_of = |m: &CampaignMilestone| {
        tips.get(m.spec.id.as_str()).map(|t| RecordedTip {
            status: text(at(t, "status")),
            result: opt(t, "result", js),
            run_integrity: opt(t, "verification", |v| integrity(at(v, "runIntegrity"))),
        })
    };
    let stamps = |t: &JsString| -> Vec<Option<TerminalKey>> {
        system_stamps_in(Some(t)).into_iter().map(Some).collect()
    };
    let prose_failure = |t: &JsString| prose && !t.is_empty();
    let judged = rejudge_campaign(
        &c,
        &RejudgeDeps {
            judgements: &judgements,
            sources: &sources,
            tip_of: &tip_of,
            stamps_in: &stamps,
            prose_failure: &prose_failure,
            mode: mode(at(input, "mode")),
        },
    );
    let report = format_rejudge(&c.id, &judged)?;
    let out = arr(&judged, |j| {
        obj(vec![
            ("id", s(&j.id)),
            ("title", w(&j.title)),
            ("stored", s(j.stored.as_str())),
            ("parked", b(j.parked)),
            ("judgement", j.judgement.as_ref().map(judgement_out)),
            ("from", j.from.and_then(|f| s(f.as_str()))),
            ("storedAtMs", no(j.stored_at_ms)),
            ("agrees", bo(j.agrees)),
            ("note", so(j.note.as_ref())),
        ])
    });
    Ok(obj(vec![("judged", Some(out)), ("text", w(&report))]))
}

fn call(case: &Case) -> Result<Value, JsError> {
    let input = list(&case.input).first().unwrap_or(&case.input);
    let lines = |x: Vec<JsString>| Value::Array(x.into_iter().map(Value::String).collect());
    Ok(match case.op.as_str() {
        "scenarios" => {
            let exists = opt(input, "exists", flag);
            let found = move |_: &JsString, _: Option<&JsString>| exists == Some(true);
            let disk = ScenarioEvidenceOnDisk {
                frames_on_disk: opt(input, "onDisk", num),
                artifact_exists: exists.map(|_| &found as _),
            };
            let results = parse_playthrough_scenarios(input.get("raw"), input.get("count"), &disk);
            arr(&results, scenario_out)
        }
        "flows" => {
            let requirement = js(at(input, "requirement"));
            let verdict = verdict_evidence(at(input, "verdict"));
            let ids = scenarios_for_requirement(&requirement)?;
            obj(vec![
                ("ids", Some(arr(&ids, |i| i.as_str().into()))),
                (
                    "shown",
                    b(is_requirement_shown_by_playthrough(
                        &requirement,
                        Some(&verdict),
                    )?),
                ),
                ("text", w(&describe_playthrough_scenarios(Some(&verdict)))),
                ("bare", w(&describe_playthrough_scenarios(None))),
            ])
        }
        "verdict" => world(input),
        "nothing" => obj(vec![
            ("text", w(&describe_playthrough(None))),
            ("directive", w(&playthrough_directive(None))),
        ]),
        "paths" => {
            let rules = if flag(at(input, "windows")) {
                &WIN32_RULES
            } else {
                &POSIX_RULES
            };
            obj(vec![
                (
                    "scoped",
                    b(is_project_scoped_relative_path(
                        &text(at(input, "p")),
                        rules,
                    )),
                ),
                (
                    "inside",
                    b(is_inside_root(
                        &text(at(input, "root")),
                        &text(at(input, "cand")),
                        rules,
                    )),
                ),
            ])
        }
        "perf" => Value::String(describe_perf(&perf(input))),
        "rows" => {
            let l = ledger(input);
            let refs: Vec<JsString> = l.rows.iter().map(row_ref).collect();
            let queued: Vec<String> = queued_rows(&l).iter().map(|r| r.rid.clone()).collect();
            obj(vec![
                ("counts", s(&describe_row_counts(&count_rows(&l.rows)))),
                ("lines", Some(lines(ledger_lines(&l)?))),
                ("queued", sa(&queued)),
                ("refs", jsa(&refs)),
            ])
        }
        "scopeVerdict" => Value::String(describe_scope_verdict(&verdict_record(input))),
        "report" => {
            let c = campaign(at(input, "campaign"));
            let sources: Vec<_> = list(at(input, "sources")).iter().map(source).collect();
            let report = milestone_scope_report(&c, &milestone(at(input, "m")), &sources);
            obj(vec![
                (
                    "milestone",
                    Some(obj(vec![
                        ("lead", so(report.lead.as_ref())),
                        ("marks", jsa(&report.marks)),
                        ("caveats", jsa(&report.caveats)),
                    ])),
                ),
                (
                    "block",
                    Some(lines(campaign_scope_block(&c, mode(at(input, "mode")))?)),
                ),
            ])
        }
        "format" => Value::String(format_rows(
            &campaign(at(input, "campaign")),
            opt(input, "milestoneId", js).as_ref(),
            mode(at(input, "mode")),
        )?),
        "named" => {
            let l = ledger(at(input, "ledger"));
            let (found, how) = rows_named_by(&l, &js(at(input, "target")))?;
            let rids: Vec<String> = found.iter().map(|r| r.rid.clone()).collect();
            obj(vec![("how", w(&how)), ("rows", sa(&rids))])
        }
        "waiver" => {
            let mut c = campaign(at(input, "campaign"));
            let r = at(input, "request");
            let outcome = apply_waiver(
                &mut c,
                &WaiverRequest {
                    target: js(at(r, "target")),
                    reason: js(at(r, "reason")),
                    user_id: text(at(r, "userId")),
                    at_ms: num(at(r, "atMs")),
                },
            )?;
            obj(vec![
                (
                    "outcome",
                    Some(obj(vec![
                        ("how", w(&outcome.how)),
                        ("waived", rows_out(&outcome.waived)),
                        ("untouched", rows_out(&outcome.untouched)),
                        ("dequeued", count(outcome.dequeued)),
                    ])),
                ),
                ("campaign", Some(waivable(&c))),
            ])
        }
        "carry" => {
            let stored = opt(input, "stored", ledger);
            let mut saving = campaign(at(input, "saving"));
            carry_waivers(stored.as_ref(), &mut saving)?;
            waivable(&saving)
        }
        "rejudge" => rejudge(input)?,
        "build" => {
            let c = at(input, "campaign");
            let text_ = opt(c, "gddText", js);
            let sha = opt(c, "gddSha256", text);
            let built = build_ledger(
                ApprovedDocument {
                    gdd_text: text_.as_ref(),
                    gdd_sha256: sha.as_deref(),
                    gdd_revision: opt(c, "gddRevision", num),
                },
                &owners(at(input, "milestones")),
                &options(at(input, "options")),
                &words(at(input, "inFlight")),
            )?;
            built.map_or(Value::Null, |x| {
                obj(vec![
                    ("ledger", Some(ledger_out(&x.ledger))),
                    ("adopted", count(x.adopted)),
                ])
            })
        }
        "adopt" => {
            let out = adopt_in_flight_identities(
                &rows(at(input, "rows")),
                &words(at(input, "inFlight")),
                &gdd(at(input, "gdd")),
            )?;
            obj(vec![
                ("rows", rows_out(&out.rows)),
                ("adopted", count(out.adopted)),
            ])
        }
        "reown" => ledger_out(&reown_ledger(
            &ledger(at(input, "ledger")),
            &owners(at(input, "milestones")),
            &options(at(input, "options")),
        )?),
        "reread" => amendment(&reread_ledger(
            &ledger(at(input, "previous")),
            &js(at(input, "gddText")),
            &gdd(at(input, "gdd")),
            &owners(at(input, "milestones")),
            &options(at(input, "options")),
        )?),
        "read" => {
            let ids = strings(at(input, "ids"));
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            Value::String(describe_ledger_read(&ledger(at(input, "ledger")), &ids)?)
        }
        "sync" => {
            let mut ms: Vec<CampaignMilestone> = list(at(input, "milestones"))
                .iter()
                .map(milestone)
                .collect();
            sync_requirement_ids(&mut ms, &rows(at(input, "rows")));
            let renamed: Vec<(String, String)> = list(at(input, "renamed"))
                .iter()
                .map(|p| (text(&list(p)[0]), text(&list(p)[1])))
                .collect();
            carry_prompted_ids(&mut ms, &renamed);
            let or_null = |x: Option<&Vec<String>>| x.and_then(|x| sa(x)).or(Some(Value::Null));
            arr(&ms, |m| {
                obj(vec![
                    ("requirementIds", or_null(m.spec.requirement_ids.as_ref())),
                    (
                        "prompted",
                        or_null(m.evidence.prompted_requirement_ids.as_ref()),
                    ),
                ])
            })
        }
        "model" => model_pass(input)?,
        "findings" => findings_out(&parse_review_findings(input.as_str())?),
        "review" => {
            let l = ledger(at(input, "ledger"));
            let answer = js(at(input, "answer"));
            let gdd_text = opt(input, "gddText", js);
            let applied = apply_review_findings(
                &l,
                &parse_review_findings(Some(&answer))?,
                ApplyOptions {
                    gdd_text: gdd_text.as_ref(),
                    at_ms: num(at(input, "atMs")),
                },
            )?;
            let gate = if text(at(input, "mode")) == "on" {
                GateMode::On
            } else {
                GateMode::Shadow
            };
            let record = review_gate_record(&applied, gate);
            let outcome = review_gate_outcome(&applied);
            obj(vec![
                (
                    "rows",
                    Some(arr(&review_rows_of(&l), |r| {
                        obj(vec![
                            ("rid", w(&r.rid)),
                            ("label", so(r.label.as_ref())),
                            ("where", w(&r.r#where)),
                            ("text", w(&r.text)),
                            ("test", so(r.test.as_ref())),
                        ])
                    })),
                ),
                (
                    "applied",
                    Some(obj(vec![
                        ("ledger", Some(ledger_out(&applied.ledger))),
                        ("reopened", rows_out(&applied.reopened)),
                        ("added", rows_out(&applied.added)),
                        ("disclosed", jsa(&applied.disclosed)),
                    ])),
                ),
                (
                    "record",
                    Some(obj(vec![
                        ("reopened", jsa(&record.reopened)),
                        ("added", jsa(&record.added)),
                        ("disclosed", jsa(&record.disclosed)),
                        ("mode", s(record.mode.as_str())),
                    ])),
                ),
                (
                    "outcome",
                    Some(obj(vec![
                        ("reopened", sa(&outcome.reopened)),
                        ("added", sa(&outcome.added)),
                        ("disclosed", jsa(&outcome.disclosed)),
                        ("changed", Some(counted(outcome.changed))),
                    ])),
                ),
            ])
        }
        other => panic!("no op {other}"),
    })
}

/// The parts of a campaign the waiver cases record.
fn waivable(c: &sb_acceptance::campaign::model::Campaign) -> Value {
    obj(vec![
        ("requirements", c.requirements.as_ref().map(ledger_out)),
        (
            "pendingCoverageGaps",
            c.delivery
                .pending_coverage_gaps
                .as_ref()
                .and_then(|g| jsa(g)),
        ),
    ])
}

pub fn run(case: &Case) -> Outcome {
    match call(case) {
        Ok(value) => Outcome::Ok(canon(&value)),
        Err(e) => Outcome::error(format!("{:?}", e.kind), e.message),
    }
}
