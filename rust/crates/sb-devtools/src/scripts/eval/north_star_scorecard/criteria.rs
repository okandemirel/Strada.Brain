//! The proof run's criteria, A to L.

use sb_js::JsString;
use sb_js::json::{Object, Value, truthy};
use sb_js::number::{js_max, to_fixed};

use super::cli::{Context, plural};
use super::csharp_census::NON_GAME_DIRS;
use super::daemon_log::Log;
use super::db_readers::{
    Campaign, LedgerState, gate_proof, green_milestones, in_scope, owner_messages, owner_of,
};
use super::js::{
    ScoreError, bump, column_number, column_template, is_record, is_str, join, js, nullish, number,
    prop, strict_eq, template,
};
use super::platform::criterion_g;
use super::rungs::{campaigns_cause, ledger_counts, measured, num, play_evidence, rung6, scanned};
use super::sqlite_ro::{Source, columns_of, get_bound, has_table, resolve};
use super::unity_readers::Registration;
use super::vault_classifier::{path_argument, retrieval_line};
use super::verdict::{Check, Id, Item, blocked, fail, holds, pass, unmeasured};

/// `CRITERION_TITLES`.
#[must_use]
pub fn title(id: &str) -> &'static str {
    match id {
        "A" => "Unmanned",
        "B" => "Ledger",
        "C" => "Plan",
        "D" => "Green per milestone",
        "E" => "Playable",
        "F" => "Strada conformance",
        "G" => "Project settings",
        "H" => "Assumptions",
        "I" => "Art and audio",
        "J" => "Learning",
        "K" => "Retrieval",
        _ => "Negative controls",
    }
}

pub(super) fn closed(id: &'static str, cause: impl Into<JsString>) -> Item {
    blocked(Id::Criterion(id), title(id), cause)
}

pub(super) fn made(id: &'static str, checks: Vec<Check>) -> Item {
    Item::new(Id::Criterion(id), title(id), checks)
}

/// The campaign the proof criteria are about, and how it was chosen.
pub struct Proof<'a> {
    pub campaign: Option<&'a Campaign>,
    pub chosen_by: String,
}

/// `realpathSync(path)`, which takes any value as its text, else `path.resolve(path)`, which
/// takes a string only.
fn real_or_resolved(path: &Value) -> Result<String, ScoreError> {
    let text = column_template(path)?.to_string_lossy();
    match sb_log::node_fs::canonicalize(sb_js::path::named(&text)) {
        Ok(real) => Ok(real.to_string_lossy().into_owned()),
        Err(_) => Ok(resolve(&path_argument("paths[0]", path)?.to_string_lossy())),
    }
}

fn choose_proof_campaign(ctx: &Context) -> Result<Proof<'_>, ScoreError> {
    let chosen = |campaign, chosen_by: &str| {
        Ok(Proof {
            campaign,
            chosen_by: chosen_by.to_owned(),
        })
    };
    let Some(store) = &ctx.store else {
        let cause = campaigns_cause(ctx).unwrap_or_else(|| "no campaign store".to_owned());
        return chosen(None, &cause);
    };
    if ctx
        .campaign_filter
        .as_deref()
        .is_some_and(|f| !f.is_empty())
    {
        return chosen(store.campaigns().first().copied(), "--campaign");
    }
    if store.all.is_empty() {
        return chosen(None, "campaigns.db holds no campaign");
    }
    if let Some(project) = &ctx.project_path {
        let real = real_or_resolved(&Value::from(project.as_str()))?;
        let mut mine = None;
        for c in &store.all {
            if real_or_resolved(&c.project_root)? == real {
                mine = Some(c);
            }
        }
        if mine.is_some() {
            return chosen(mine, "the newest campaign on --project");
        }
    }
    chosen(store.all.last(), "the newest campaign in campaigns.db")
}

/// HOW FAR THE CAMPAIGN'S OWN WINDOW REACHES: the latest thing the campaign itself recorded,
/// its row, a milestone's start or attempt, or a sprint task's last write.
fn campaign_window_end(campaign: &Campaign, tasks: &Source) -> Result<f64, ScoreError> {
    let mut stamps = vec![campaign.updated_at];
    for m in &campaign.milestones {
        for key in ["startedAtMs", "attemptStartedAtMs"] {
            if let Value::Number(at) = prop(m, key)
                && at.is_finite()
            {
                stamps.push(*at);
            }
        }
    }
    if let Some(db) = &tasks.db
        && has_table(db, "tasks")?
        && columns_of(db, "tasks")?.iter().any(|c| c == "campaign_id")
    {
        let sql = "SELECT max(updated_at) AS at FROM tasks WHERE campaign_id = ?";
        // An unreadable tasks.db leaves the window where the campaign's own records put it.
        if let Ok(row) = get_bound(db, sql, std::slice::from_ref(&campaign.id)) {
            let at = match row.as_ref().and_then(|r| r.get("at")) {
                Some(at) if !nullish(at) => column_number(at)?,
                _ => f64::NAN,
            };
            if at.is_finite() {
                stamps.push(at);
            }
        }
    }
    Ok(stamps.into_iter().fold(f64::NEG_INFINITY, js_max))
}

/// THE CAMPAIGN'S OWN LLM CALLS, counted from the log that records them.
fn campaign_provider_calls(
    log: &Log,
    campaign: &Campaign,
    end_ms: f64,
) -> Result<Check, ScoreError> {
    if let Some(cause) = &log.cause {
        return Ok(unmeasured(js!["LLM calls: ", cause]));
    }
    let in_window: Vec<_> = log
        .provider_calls
        .iter()
        .filter(|c| c.at.is_finite() && c.at >= campaign.created_at && c.at <= end_ms)
        .collect();
    let undated = log
        .provider_calls
        .iter()
        .filter(|c| !c.at.is_finite())
        .count();
    if in_window.is_empty() && undated > 0 {
        return Ok(unmeasured(js![
            "LLM calls: ",
            undated,
            " provider-call lines carry no readable timestamp, so none can be placed in this campaign's window"
        ]));
    }
    let mine: Vec<_> = in_window
        .iter()
        .filter(|c| match (&c.chat_id, &campaign.chat_id) {
            (None, Value::Null) => true,
            (Some(a), Value::String(b)) => a == b,
            _ => false,
        })
        .collect();
    let unnamed = in_window.iter().filter(|c| c.chat_id.is_none()).count();
    let failed = mine.iter().filter(|c| !c.ok).count();
    let failures = if failed > 0 {
        js![" (", failed, " of them failed)"]
    } else {
        js![""]
    };
    let text = js![
        mine.len(),
        " provider calls in ",
        column_template(&campaign.chat_id)?,
        " between the campaign's start and its last update",
        failures,
        "; ",
        unnamed,
        " more calls in that window named no chat (a planner ask, the daemon's own work)"
    ];
    Ok(holds(!mine.is_empty(), text))
}

fn criterion_a(ctx: &Context, run: &Campaign) -> Result<Item, ScoreError> {
    let end_ms = campaign_window_end(run, &ctx.tasks_src)?;
    let delivered = if run.delivery_reported && is_str(&run.state, "done") {
        pass(js![run.name()?, " was delivered (state done)"])
    } else {
        fail(js![
            run.name()?,
            " is ",
            column_template(&run.state)?,
            ", not delivered"
        ])
    };
    let checks = vec![
        delivered,
        owner_messages(&ctx.tasks_src, run, end_ms)?,
        campaign_provider_calls(&ctx.log, run, end_ms)?,
        unmeasured("restarts during gate work and their re-measurement are not recorded"),
    ];
    let hours = (end_ms - run.created_at) / 3_600_000.0;
    let notes = vec![js![
        "wall time ",
        to_fixed(hours, 1)?,
        " h (start → last update)"
    ]];
    let wall = sb_js::number::to_number(&to_fixed(hours, 2)?);
    Ok(made("A", checks).with(notes, measured(vec![("wallHours", Value::Number(wall))])))
}

fn ledger_blocked(id: &'static str, run: &Campaign) -> Result<Option<Item>, ScoreError> {
    if run.ledger_state == LedgerState::Readable {
        return Ok(None);
    }
    let kind = if run.ledger_state == LedgerState::Unreadable {
        "an unreadable"
    } else {
        "no"
    };
    let text = js![run.name()?, " has ", kind, " requirement ledger"];
    Ok(Some(made(id, vec![fail(text)])))
}

/// `array.join(",")`: an empty place for null and undefined.
fn join_values(values: &[Value], separator: &str) -> Result<JsString, ScoreError> {
    let parts = values
        .iter()
        .map(|v| if nullish(v) { Ok(js![""]) } else { template(v) })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(join(&parts, separator))
}

/// `` `${g.series} missing ${(g.missing ?? []).join(",")}` ``.
fn gap_text(gap: &Value) -> Result<JsString, ScoreError> {
    if nullish(gap) {
        let what = template(gap)?.to_string_lossy();
        return Err(ScoreError::thrown(
            "TypeError",
            format!("Cannot read properties of {what} (reading 'series')"),
        ));
    }
    let series = template(prop(gap, "series"))?;
    let missing = prop(gap, "missing");
    let missing = match missing {
        value if nullish(value) => js![""],
        Value::Array(items) => join_values(items, ",")?,
        _ => {
            return Err(ScoreError::thrown(
                "TypeError",
                "(g.missing ?? []).join is not a function",
            ));
        }
    };
    Ok(js![series, " missing ", missing])
}

fn criterion_b(run: &Campaign) -> Result<Item, ScoreError> {
    if let Some(none) = ledger_blocked("B", run)? {
        return Ok(none);
    }
    let mut by_kind = Object::new();
    for r in &run.rows {
        bump(&mut by_kind, &template(prop(r, "kind"))?)?;
    }
    let gaps = prop(&run.ledger, "numberingGaps")
        .as_array()
        .unwrap_or_default();
    let count = prop(prop(&run.ledger, "overflow"), "count");
    let overflow = if nullish(count) { 0.0 } else { number(count)? };
    let numbering = if gaps.is_empty() {
        pass("no numbering gap")
    } else {
        let gaps = gaps.iter().map(gap_text).collect::<Result<Vec<_>, _>>()?;
        fail(js!["numbering gaps: ", join(&gaps, "; ")])
    };
    let checks = vec![
        if run.rows.is_empty() {
            fail("the ledger holds no row")
        } else {
            pass(js![run.rows.len(), " rows"])
        },
        numbering,
        if overflow == 0.0 {
            pass("no row overflow")
        } else {
            fail(js![overflow, " requirements overflowed the ledger"])
        },
        unmeasured(
            "whether every numbered rule, screen and value of the spec has a row needs the spec itself; compare the counts by kind with it",
        ),
    ];
    let n = ledger_counts(run)?;
    let mut kinds = Vec::new();
    for (kind, count) in by_kind.iter() {
        kinds.push(js![kind, " ", template(count)?]);
    }
    let mut kinds = join(&kinds, ", ");
    if kinds.is_empty() {
        kinds = js!["none"];
    }
    let notes = vec![js![
        "rows by kind: ",
        kinds,
        "; ",
        n.excluded,
        " excluded (deferred)"
    ]];
    Ok(made("B", checks).with(
        notes,
        measured(vec![
            ("rows", num(n.rows)),
            ("byKind", Value::Object(by_kind)),
            ("excluded", num(n.excluded)),
            ("numberingGaps", num(gaps.len())),
            ("overflow", Value::Number(overflow)),
        ]),
    ))
}

fn criterion_c(run: &Campaign) -> Result<Item, ScoreError> {
    if let Some(none) = ledger_blocked("C", run)? {
        return Ok(none);
    }
    let n = ledger_counts(run)?;
    let undefined = Value::Undefined;
    let first = run.milestones.first().map_or(&undefined, |m| prop(m, "id"));
    let first_inputs = run
        .rows
        .iter()
        .filter(|r| {
            in_scope(r) && is_str(prop(r, "kind"), "input") && strict_eq(&owner_of(r), first)
        })
        .count();
    let owned = js![
        n.owned,
        " of ",
        n.scoped,
        " in-scope rows have an owner in the plan"
    ];
    let constructed = js![
        n.construct,
        " of ",
        n.scoped,
        " in-scope rows name a framework construct"
    ];
    let checks = vec![
        holds(n.scoped > 0 && n.owned == n.scoped, owned),
        if n.scoped > 0 && n.construct == n.scoped {
            pass(constructed)
        } else {
            fail(js![constructed, " (no architecture map is stored)"])
        },
        if first_inputs > 0 {
            pass(js![
                "the first milestone owns ",
                plural(first_inputs as f64, "input row", None)
            ])
        } else {
            let name = if nullish(first) {
                js!["none"]
            } else {
                template(first)?
            };
            fail(js!["the first milestone (", name, ") owns no input row"])
        },
    ];
    Ok(made("C", checks).with(
        Vec::new(),
        measured(vec![
            ("scoped", num(n.scoped)),
            ("owned", num(n.owned)),
            ("construct", num(n.construct)),
            ("firstMilestoneInputRows", num(first_inputs)),
        ]),
    ))
}

/// What the latest acceptance run of a proven green milestone leaves to object to.
fn run_problems(
    id: &JsString,
    input: &Value,
    revision: &Value,
    problems: &mut Vec<JsString>,
) -> Result<(), ScoreError> {
    let run = prop(input, "run");
    if !is_record(run) || !matches!(prop(run, "admitted"), Value::Bool(true)) {
        problems.push(js![id, ": no admitted acceptance run"]);
        return Ok(());
    }
    let measured = prop(run, "revision");
    if !strict_eq(measured, revision) {
        problems.push(js![
            id,
            ": the run measured ",
            template(measured)?,
            ", the judgement ",
            column_template(revision)?
        ]);
    }
    let expected = prop(run, "expected").as_array().map(<[Value]>::len);
    let total = prop(run, "total");
    if expected.is_none_or(|n| !strict_eq(total, &num(n))) {
        let total = if nullish(total) {
            js!["unrecorded"]
        } else {
            template(total)?
        };
        let expected = expected.map_or_else(|| js!["unrecorded"], |n| js![n]);
        problems.push(js![
            id,
            ": total ",
            total,
            " against ",
            expected,
            " expected"
        ]);
    }
    Ok(())
}

fn criterion_d(ctx: &Context, run: &Campaign) -> Result<Item, ScoreError> {
    let greens = green_milestones(run);
    let mut checks = vec![if greens.is_empty() {
        fail("no milestone is green")
    } else {
        pass(js![
            greens.len(),
            " of ",
            run.milestones.len(),
            " milestones are green"
        ])
    }];
    let mut problems = Vec::new();
    // A set: equal strings and numbers are one writer, every object is its own.
    let mut writers: Vec<Value> = Vec::new();
    for m in &greens {
        let proof = match &ctx.store {
            Some(store) => gate_proof(store, run, m)?,
            None => Err(js![""]),
        };
        let id = template(prop(m, "id"))?;
        let judgement = match proof {
            Ok(judgement) => judgement,
            Err(why) => {
                problems.push(js![id, ": ", why]);
                continue;
            }
        };
        let input = &judgement.input;
        run_problems(&id, input, &judgement.revision, &mut problems)?;
        for source in prop(input, "sources").as_array().unwrap_or_default() {
            let independence = prop(prop(source, "writer"), "independence");
            let writer = if nullish(independence) {
                Value::from("unrecorded")
            } else {
                independence.clone()
            };
            if !writers.iter().any(|w| strict_eq(w, &writer)) {
                writers.push(writer);
            }
        }
    }
    if !greens.is_empty() {
        checks.push(if problems.is_empty() {
            pass("every green milestone has an admitted, complete acceptance run on its judged revision")
        } else {
            fail(join(&problems, "; "))
        });
        let different = writers.len() == 1 && writers.iter().any(|w| is_str(w, "different-model"));
        checks.push(if different {
            pass("every acceptance file was written by a different model")
        } else {
            let mut listed = join_values(&writers, ", ")?;
            if listed.is_empty() {
                listed = js!["no writer recorded"];
            }
            fail(js!["acceptance writer independence: ", listed])
        });
    }
    checks.push(unmeasured(
        "Run A's false-red criteria need its shadow statistics and a person's sample of 10 parks",
    ));
    Ok(made("D", checks).with(
        Vec::new(),
        measured(vec![
            ("green", num(greens.len())),
            ("problems", num(problems.len())),
            ("writers", Value::Array(writers)),
        ]),
    ))
}

fn last_record<'a>(run: &'a Campaign, key: &str) -> Option<&'a Value> {
    run.milestones
        .iter()
        .map(|m| prop(m, key))
        .rfind(|v| is_record(v))
}

fn criterion_e(ctx: &Context, run: &Campaign) -> Result<Item, ScoreError> {
    let mut checks = Vec::new();
    if run.ledger_state == LedgerState::Readable {
        let scoped: Vec<_> = run.rows.iter().filter(|r| in_scope(r)).collect();
        let passing = scoped
            .iter()
            .filter(|r| is_str(prop(r, "status"), "passing"))
            .count();
        let text = js![passing, " of ", scoped.len(), " in-scope rows pass"];
        checks.push(holds(!scoped.is_empty() && passing == scoped.len(), text));
    } else {
        checks.push(fail(js![
            run.name()?,
            " has no readable requirement ledger"
        ]));
    }
    checks.push(match last_record(run, "compileVerdict") {
        Some(compiled) => {
            let ran = truthy(prop(compiled, "ran"));
            if ran && truthy(prop(compiled, "ok")) {
                pass("the last compile verdict is clean")
            } else {
                let how = if ran { "failing" } else { "not run" };
                fail(js!["the last compile verdict is ", how])
            }
        }
        None => fail("no compile verdict is recorded"),
    });
    checks.push(unmeasured(
        "PlayMode and EditMode suite counts are not stored per mode",
    ));
    match scanned(ctx) {
        Err(cause) => checks.push(unmeasured(js!["Builds/: ", cause])),
        Ok(project) => {
            let builds = &project.builds;
            checks.push(if builds.entries > 0 {
                let dir = builds.dir.as_deref().unwrap_or("null");
                pass(js![dir, " holds ", builds.entries, " entries"])
            } else {
                fail("the project has no Builds/ output")
            });
        }
    }
    let ev = play_evidence(&[run]);
    checks.push(holds(
        ev.runs_ok > 0,
        js![ev.runs_ok, " of ", ev.runs, " player runs passed"],
    ));
    checks.push(holds(
        ev.plays_ok > 0,
        js![
            ev.plays_ok,
            " of ",
            ev.plays,
            " play-through verdicts are ok"
        ],
    ));
    let seen = ev.seen();
    checks.push(if ev.saw("Won") && ev.saw("Lost") {
        pass(js!["Won and Lost observed (", seen, ")"])
    } else {
        fail(js!["Won and Lost not both observed (outcomes: ", seen, ")"])
    });
    checks.push(if ev.routes.is_empty() {
        unmeasured("no play-through record states its input route")
    } else if ev
        .routes
        .iter()
        .all(|r| r.to_utf8().as_deref() == Some("input"))
    {
        pass("every play-through used real input")
    } else {
        fail(js!["input routes: ", join(&ev.routes, ", ")])
    });
    checks.push(unmeasured(
        "which of the spec's play-through scenarios were played is not recorded by name",
    ));
    Ok(made("E", checks))
}

fn criterion_f(ctx: &Context) -> Result<Item, ScoreError> {
    let project = match scanned(ctx) {
        Ok(p) => p,
        Err(cause) => return Ok(closed("F", cause.as_str())),
    };
    let code = &project.code;
    let mut checks: Vec<Check> = rung6(ctx)?.checks.into_iter().skip(1).collect();
    checks.push(if code.reflection_bootstrap.is_empty() {
        pass("no reflection bootstrap")
    } else {
        fail(js![
            "reflection bootstrap in ",
            code.reflection_bootstrap.join(", ")
        ])
    });
    match &project.registration {
        Registration::Cause(cause) => {
            checks.push(unmeasured(js!["module registration: ", cause]));
        }
        Registration::Listed { not_listed, .. } => {
            let all = code.module_configs.len();
            checks.push(if not_listed.is_empty() {
                pass(js![
                    "all ",
                    all,
                    " ModuleConfig subclasses are listed by an enabled build scene's bootstrapper"
                ])
            } else {
                let names = not_listed.iter().take(6).cloned().collect::<Vec<_>>();
                fail(js![
                    not_listed.len(),
                    " of ",
                    all,
                    " ModuleConfig subclasses are in no enabled build scene's bootstrapper (",
                    names.join(", "),
                    ")"
                ])
            });
        }
    }
    match &project.scenes {
        None => checks.push(unmeasured(
            "build scenes: ProjectSettings/EditorBuildSettings.asset not found",
        )),
        Some(scenes) => {
            let shipped: Vec<_> = scenes.iter().filter(|s| s.enabled).collect();
            let foreign: Vec<&str> = shipped
                .iter()
                .filter(|s| {
                    !s.path.starts_with("Assets/")
                        || s.path
                            .split('/')
                            .any(|d| NON_GAME_DIRS.contains(&d) || d == "Samples")
                })
                .map(|s| s.path.as_str())
                .collect();
            checks.push(if !shipped.is_empty() && foreign.is_empty() {
                pass(js![shipped.len(), " enabled build scenes, all game scenes"])
            } else if shipped.is_empty() {
                fail("no enabled build scene")
            } else {
                fail(js![
                    foreign.len(),
                    " enabled build scenes are not game scenes (",
                    foreign.join(", "),
                    ")"
                ])
            });
        }
    }
    checks.push(unmeasured(
        "DI closure ([Inject] members resolving to a registration) and bus closure are not analysed here",
    ));
    checks.push(unmeasured(
        "Core's ArchitectureValidator needs the Unity editor",
    ));
    checks.push(unmeasured(
        "which screens go through IScreenService needs the spec's screen list",
    ));
    Ok(made("F", checks))
}

fn criterion_h(ctx: &Context) -> Result<Item, ScoreError> {
    let Some(store) = &ctx.store else {
        return Ok(closed(
            "H",
            campaigns_cause(ctx).unwrap_or_default().as_str(),
        ));
    };
    let check = if store.has_assumption_store {
        unmeasured("an assumption store exists but this scorecard does not read it yet")
    } else {
        fail("campaigns.db has no store for assumption records")
    };
    Ok(made("H", vec![check]))
}

fn criterion_i(ctx: &Context, run: &Campaign) -> Result<Item, ScoreError> {
    let mut checks = Vec::new();
    match last_record(run, "placeholderArtAtStart") {
        None => checks.push(unmeasured(
            "no placeholder-art count is recorded on any milestone",
        )),
        Some(art) => {
            let sprites = template(prop(art, "sprites"))?;
            checks.push(if number(prop(art, "placeholders"))? == 0.0 {
                pass(js![
                    "0 of ",
                    sprites,
                    " sprites are placeholders (project-wide)"
                ])
            } else {
                unmeasured(js![
                    template(prop(art, "placeholders"))?,
                    " of ",
                    sprites,
                    " sprites are placeholders project-wide; which of them are the spec's elements needs the spec"
                ])
            });
        }
    }
    match scanned(ctx) {
        Err(cause) => checks.push(unmeasured(js!["audio: ", cause])),
        Ok(project) => {
            let a = &project.audio;
            checks.push(if a.clips > 0 && a.unreferenced.is_empty() {
                pass(js![a.clips, " audio clips, all referenced"])
            } else if a.clips == 0 {
                fail("no audio clip in Assets")
            } else {
                let names: Vec<_> = a.unreferenced.iter().take(4).cloned().collect();
                fail(js![
                    a.unreferenced.len(),
                    " of ",
                    a.clips,
                    " audio clips are referenced by nothing (",
                    names.join(", "),
                    ")"
                ])
            });
        }
    }
    checks.push(unmeasured(
        "persistence of the volume settings is not recorded",
    ));
    Ok(made("I", checks))
}

fn criterion_j(ctx: &Context) -> Result<Item, ScoreError> {
    let Some(l) = &ctx.learning else {
        let cause = format!("learning.db not read: {}", ctx.learning_src.cause_text());
        return Ok(closed("J", cause.as_str()));
    };
    let of = |o: &Object, key: &str| o.get(key).cloned().unwrap_or(Value::Undefined);
    let returned = number(&of(&l.retrievals, "anything"))? + number(&of(&l.rollup, "insights"))?;
    let either = |ok: bool, cause: &Option<String>, text: JsString| match cause {
        _ if ok => pass(text),
        Some(cause) => unmeasured(cause.as_str()),
        None => fail(text),
    };
    let checks = vec![
        either(
            l.milestone_lessons > 0.0,
            &l.causes.lessons,
            js![
                l.milestone_lessons,
                " instincts carry a milestone or campaign tag"
            ],
        ),
        either(
            l.exposures > 0.0,
            &l.causes.exposures,
            js![l.exposures, " exposure_log rows"],
        ),
        either(returned > 0.0, &l.causes.retrievals, retrieval_line(l)?),
    ];
    Ok(made("J", checks))
}

fn criterion_k(ctx: &Context) -> Result<Item, ScoreError> {
    let read: Vec<_> = ctx
        .vaults
        .iter()
        .filter_map(|v| v.read.as_ref().ok())
        .collect();
    if read.is_empty() {
        let why = if ctx.vaults.is_empty() {
            "no vault index was found (pass --project or --vault)".to_owned()
        } else {
            let causes: Vec<_> = ctx
                .vaults
                .iter()
                .filter_map(|v| v.read.as_ref().err().cloned())
                .collect();
            causes.join("; ")
        };
        return Ok(closed("K", why.as_str()));
    }
    // A project vault also indexes the framework copies under Packages/, which have vaults of
    // their own: one file is counted once, whichever index holds it.
    let mut unique: Vec<(&str, &str)> = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for v in &read {
        for (abs, class) in &v.classes {
            match seen.get(abs.as_str()) {
                Some(&i) => {
                    if let Some(entry) = unique.get_mut::<usize>(i) {
                        entry.1 = class;
                    }
                }
                None => {
                    seen.insert(abs.as_str(), unique.len());
                    unique.push((abs, class));
                }
            }
        }
    }
    let sum = |class: &str| unique.iter().filter(|(_, c)| *c == class).count();
    let kinds = ["core", "modules", "mcp"];
    let leaked: usize = kinds.iter().map(|k| sum(&format!("{k}:leaked-note"))).sum();
    let unverified: usize = kinds
        .iter()
        .map(|k| sum(&format!("{k}:note-unverified")))
        .sum();
    let some = |n: usize, yes: &str, no: &str| {
        if n > 0 { pass(js![n, yes]) } else { fail(no) }
    };
    let mut checks = vec![
        some(
            sum("core:docs"),
            " Core Documentation~ files indexed",
            "no Core Documentation~ file is indexed",
        ),
        some(
            sum("core:source"),
            " Core source files indexed",
            "no Core source file is indexed",
        ),
        some(
            sum("modules:source"),
            " Strada.Modules source files indexed",
            "no Strada.Modules source file is indexed",
        ),
    ];
    let upstream = ctx.upstream.is_some();
    checks.push(if upstream {
        if leaked == 0 {
            pass("0 notes inside framework folders that upstream does not have")
        } else {
            fail(js![
                leaked,
                " indexed notes sit inside framework folders and are not in upstream"
            ])
        }
    } else if unverified == 0 {
        pass("no note inside a framework folder is indexed")
    } else {
        unmeasured(js![
            unverified,
            " indexed notes inside framework folders cannot be told from upstream docs without --upstream"
        ])
    });
    let embeddings: f64 = read.iter().fold(0.0, |a, v| a + v.embeddings);
    let modes: Vec<Value> = read
        .iter()
        .map(|v| {
            if nullish(&v.mode) {
                Value::from("unrecorded")
            } else {
                v.mode.clone()
            }
        })
        .collect();
    let shown_modes = modes
        .iter()
        .map(column_template)
        .collect::<Result<Vec<_>, _>>()?;
    let notes = vec![
        js![
            "measured on ",
            unique.len(),
            " distinct files in ",
            read.len(),
            " vault indexes (what retrieval can return), not on a log of what reached a prompt"
        ],
        js![
            "embedding mode per index: ",
            join(&shown_modes, ", "),
            "; ",
            embeddings,
            " embedding rows"
        ],
    ];
    Ok(made("K", checks).with(
        notes,
        measured(vec![
            ("vaults", num(read.len())),
            ("files", num(unique.len())),
            ("coreDocs", num(sum("core:docs"))),
            ("coreSource", num(sum("core:source"))),
            ("modulesSource", num(sum("modules:source"))),
            ("gameCode", num(sum("game-code"))),
            (
                "leakedNotes",
                if upstream { num(leaked) } else { Value::Null },
            ),
            ("embeddingModes", Value::Array(modes)),
            ("embeddings", Value::Number(embeddings)),
        ]),
    ))
}

fn criterion_l() -> Item {
    closed(
        "L",
        "negative controls run on a copy of the delivered project; this scorecard only reads",
    )
}

/// The criteria of the proof run, and the campaign they are about.
pub struct Criteria {
    pub campaign: Value,
    pub chosen_by: String,
    pub list: Vec<Item>,
}

/// A rule that needs the proof campaign.
type OfRun = fn(&Context, &Campaign) -> Result<Item, ScoreError>;

pub fn criteria(ctx: &Context) -> Result<Criteria, ScoreError> {
    let proof = choose_proof_campaign(ctx)?;
    let run = proof.campaign;
    let with_run = |id: &'static str, rule: OfRun| match run {
        Some(run) => rule(ctx, run),
        None => Ok(closed(
            id,
            js!["no proof campaign: ", proof.chosen_by.as_str()],
        )),
    };
    let list = vec![
        with_run("A", criterion_a)?,
        with_run("B", |_, run| criterion_b(run))?,
        with_run("C", |_, run| criterion_c(run))?,
        with_run("D", criterion_d)?,
        with_run("E", criterion_e)?,
        criterion_f(ctx)?,
        criterion_g(ctx, &proof)?,
        criterion_h(ctx)?,
        with_run("I", criterion_i)?,
        criterion_j(ctx)?,
        criterion_k(ctx)?,
        criterion_l(),
    ];
    let campaign = match run {
        Some(run) if !nullish(&run.id) => run.id.clone(),
        _ => Value::Null,
    };
    Ok(Criteria {
        campaign,
        chosen_by: proof.chosen_by,
        list,
    })
}
