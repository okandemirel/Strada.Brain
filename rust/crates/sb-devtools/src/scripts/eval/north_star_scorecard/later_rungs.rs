//! Rungs 8 to 10; `rungs` holds the first seven and the list of all ten.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::cli::{Context, iso_of};
use super::db_readers::{Campaign, Store, gate_proof, green_milestones, owner_messages};
use super::js::{ScoreError, is_str, js, number, template};
use super::vault_classifier::retrieval_line;
use super::verdict::{Item, fail, holds, pass, unmeasured};

use super::rungs::{campaigns_cause, closed, made, measured, num, play_evidence, store_of};

/// `learning.tools[tool]?.[key]`.
fn tool_count(tools: Option<&Object>, tool: &str, key: &str) -> Value {
    tools
        .and_then(|t| t.get(tool))
        .and_then(|t| t.get(key))
        .cloned()
        .unwrap_or(Value::Null)
}

fn tool_line(tools: &Object, tool: &str) -> Result<JsString, ScoreError> {
    let of = |key: &str| match tool_count(Some(tools), tool, key) {
        Value::Null => Ok(js!["0"]),
        count => template(&count),
    };
    Ok(js![
        tool,
        ": ",
        of("calls")?,
        " calls (",
        of("ok")?,
        " succeeded)"
    ])
}

pub(super) fn rung8(ctx: &Context) -> Result<Item, ScoreError> {
    let have_campaigns = ctx.campaigns_src.db.is_some();
    let learning_cause = match &ctx.learning {
        Some(learning) => learning.causes.tools.clone(),
        None => ctx.learning_src.cause.clone(),
    };
    let learning = ctx.learning.as_ref().filter(|_| learning_cause.is_none());
    if !have_campaigns && learning.is_none() {
        let cause = format!(
            "{}; learning.db not read: {}",
            campaigns_cause(ctx).unwrap_or_default(),
            learning_cause.unwrap_or_default()
        );
        return Ok(closed(8, cause.as_str()));
    }
    let ev = ctx
        .store
        .as_ref()
        .filter(|_| have_campaigns)
        .map(|s| play_evidence(&s.campaigns()));
    let tools = learning.map(|l| &l.tools);
    let mut window = js![""];
    if let Some(l) = learning {
        let of = |key: &str| iso_of(l.tool_window.get(key).unwrap_or(&Value::Undefined));
        window = js![
            " [learning.db observations ",
            of("first")?,
            " → ",
            of("last")?,
            "]"
        ];
    }
    let succeeded = |tool: &str| -> Result<bool, ScoreError> {
        Ok(number(&tool_count(tools, tool, "ok"))? > 0.0)
    };
    let line = |tool: &str| match tools {
        Some(tools) => tool_line(tools, tool),
        None => Ok(js!["learning.db not read"]),
    };
    let build_text = match &ev {
        Some(ev) => js![ev.builds_ok, " of ", ev.builds, " build verdicts"],
        None => js!["campaigns.db not read"],
    };
    let run_text = match &ev {
        Some(ev) => js![ev.runs_ok, " of ", ev.runs],
        None => js!["campaigns.db not read"],
    };
    let mut checks = vec![
        holds(
            succeeded("unity_build_player")? || ev.as_ref().is_some_and(|e| e.builds_ok > 0),
            js![
                line("unity_build_player")?,
                window,
                "; milestones with a player build that ran and passed: ",
                build_text
            ],
        ),
        holds(
            succeeded("unity_run_player")? || ev.as_ref().is_some_and(|e| e.runs_ok > 0),
            js![
                line("unity_run_player")?,
                "; player runs that passed: ",
                run_text
            ],
        ),
    ];
    if let Some(ev) = &ev {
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
            pass(js![
                "both Won and Lost were observed (outcomes: ",
                seen,
                ")"
            ])
        } else {
            fail(js![
                "Won and Lost were not both observed (outcomes: ",
                seen,
                ")"
            ])
        });
        if ev.routes.is_empty() {
            checks.push(unmeasured(
                "no play-through record states its input route, so play driven through the game's own Act cannot be told from real input",
            ));
        } else {
            let real = ev
                .routes
                .iter()
                .filter(|r| r.to_utf8().as_deref() == Some("input"))
                .count();
            checks.push(if real > 0 {
                pass(js![
                    real,
                    " of ",
                    ev.routes.len(),
                    " play-throughs were driven through real input"
                ])
            } else {
                fail(js![
                    "0 of ",
                    ev.routes.len(),
                    " play-throughs were driven through real input"
                ])
            });
        }
    } else {
        checks.push(unmeasured(
            campaigns_cause(ctx).unwrap_or_default().as_str(),
        ));
    }
    let of = |tool: &str, key: &str| tool_count(tools, tool, key);
    Ok(made(8, checks).with(
        Vec::new(),
        measured(vec![
            ("buildPlayerCalls", of("unity_build_player", "calls")),
            ("buildPlayerOk", of("unity_build_player", "ok")),
            ("runPlayerCalls", of("unity_run_player", "calls")),
            ("runPlayerOk", of("unity_run_player", "ok")),
            (
                "playthroughsOk",
                ev.as_ref().map_or(Value::Null, |e| num(e.plays_ok)),
            ),
            (
                "outcomes",
                ev.as_ref().map_or(Value::Null, |e| {
                    Value::Array(e.outcomes.iter().cloned().map(Value::String).collect())
                }),
            ),
        ]),
    ))
}

pub(super) fn rung9(ctx: &Context) -> Result<Item, ScoreError> {
    let Some(l) = &ctx.learning else {
        let cause = format!("learning.db not read: {}", ctx.learning_src.cause_text());
        return Ok(closed(9, cause.as_str()));
    };
    let of = |o: &Object, key: &str| o.get(key).cloned().unwrap_or(Value::Undefined);
    let returned = number(&of(&l.retrievals, "anything"))? + number(&of(&l.rollup, "insights"))?;
    let absent = |t: &str| {
        if l.tables.contains(t) {
            String::new()
        } else {
            format!(" (no {t} table)")
        }
    };
    let later = js![
        l.later_exposures,
        " of ",
        l.exposures,
        " exposures showed a lesson to a later run than the one that learned it"
    ];
    let checks = vec![
        if returned > 0.0 {
            pass(retrieval_line(l)?)
        } else if let Some(cause) = &l.causes.retrievals {
            unmeasured(js!["retrievals: ", cause])
        } else {
            fail(js![retrieval_line(l)?, absent("retrieval_metrics")])
        },
        if l.later_exposures > 0.0 {
            pass(later)
        } else if let Some(cause) = &l.causes.exposures {
            unmeasured(js!["exposures: ", cause])
        } else if l.exposures == 0.0 {
            fail(js![later, absent("instinct_exposure_log")])
        } else if let Some(cause) = &l.causes.provenance {
            unmeasured(cause.as_str())
        } else if l.unprovenanced_exposures > 0.0 {
            unmeasured(js![
                "lesson provenance not recorded: ",
                l.unprovenanced_exposures,
                " of ",
                l.exposures,
                " exposures show an instinct with no origin session, so a later run cannot be told from the run that learned it"
            ])
        } else {
            fail(later)
        },
    ];
    Ok(made(9, checks).with(
        vec![js![
            l.credits,
            " credits recorded; ",
            l.instincts,
            " instincts stored"
        ]],
        measured(vec![
            ("retrievals", of(&l.retrievals, "n")),
            ("retrievalsReturningAnything", of(&l.retrievals, "anything")),
            ("rolledUpRetrievals", of(&l.rollup, "n")),
            ("rolledUpInsights", of(&l.rollup, "insights")),
            ("exposures", Value::Number(l.exposures)),
            ("laterExposures", Value::Number(l.later_exposures)),
            (
                "exposuresWithoutProvenance",
                Value::Number(l.unprovenanced_exposures),
            ),
            ("credits", Value::Number(l.credits)),
        ]),
    ))
}

fn delivered_under_gate(store: &Store, campaign: &Campaign) -> Result<bool, ScoreError> {
    if !is_str(&campaign.state, "done") || !campaign.delivery_reported {
        return Ok(false);
    }
    let greens = green_milestones(campaign);
    if greens.is_empty() || greens.len() != campaign.milestones.len() {
        return Ok(false);
    }
    for m in greens {
        if gate_proof(store, campaign, m)?.is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn rung10(ctx: &Context) -> Result<Item, ScoreError> {
    let store = match store_of(ctx, 10) {
        Ok(store) => store,
        Err(item) => return Ok(*item),
    };
    let all = store.campaigns();
    let done: Vec<_> = all
        .iter()
        .copied()
        .filter(|c| is_str(&c.state, "done"))
        .collect();
    let mut gated = Vec::new();
    for c in &done {
        if delivered_under_gate(store, c)? {
            gated.push(*c);
        }
    }
    let text = js![
        all.len(),
        " campaigns, ",
        done.len(),
        " done; ",
        gated.len(),
        " delivered with every milestone judged green on a proven basis by the scope gate in mode on"
    ];
    let mut checks = vec![holds(!gated.is_empty(), text)];
    if !gated.is_empty() {
        let mut counted = Vec::new();
        for c in &gated {
            counted.push(owner_messages(&ctx.tasks_src, c, c.updated_at)?);
        }
        let chosen = counted
            .iter()
            .find(|c| c.ok == Some(true))
            .or_else(|| counted.iter().find(|c| c.ok.is_none()))
            .or_else(|| counted.first());
        checks.extend(chosen.cloned());
    }
    Ok(made(10, checks).with(
        Vec::new(),
        measured(vec![
            ("campaigns", num(all.len())),
            ("done", num(done.len())),
            ("deliveredUnderGate", num(gated.len())),
        ]),
    ))
}
