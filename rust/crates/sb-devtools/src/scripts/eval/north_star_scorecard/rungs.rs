//! The ten rungs.

use std::collections::HashSet;

use sb_js::JsString;
use sb_js::json::{Object, Value, truthy};

use super::cli::{Context, iso_of, pct, plural};
use super::daemon_log::{newest_boot_unknown, parse_log_time};
use super::db_readers::{
    Campaign, LedgerState, Store, gate_proof, green_milestones, in_scope, owner_messages, owner_of,
};
use super::js::{
    ScoreError, as_string, bump, column_number, column_template, is_record, is_str, join, js,
    nullish, number, prop, sort_strings, strict_eq, template,
};
use super::unity_readers::{Head, Scanned, head_commit_ms};
use super::vault_classifier::retrieval_line;
use super::verdict::{Check, Id, Item, blocked, fail, holds, pass, unmeasured};

pub const RUNG_TITLES: [&str; 10] = [
    "Brain boots on HEAD with Unity tools",
    "One sentence starts a campaign",
    "The GDD becomes checkable rows, each owned by a milestone",
    "The plan follows the GDD's MVP and maps rows to framework constructs",
    "A milestone is green only when its own rows pass checks the system owns",
    "Code follows Strada.Core patterns, with no parallel implementations",
    "Ready modules (Strada.Modules) are used",
    "The delivered game is playable through real input",
    "A lesson from sprint N changes sprint N+1",
    "It runs unmanned to delivery",
];

/// A rung from the facts.
pub type Rung = fn(&Context) -> Result<Item, ScoreError>;

/// The ten, in the order they are scored.
pub const RUNGS: [Rung; 10] = [
    rung1, rung2, rung3, rung4, rung5, rung6, rung7, rung8, rung9, rung10,
];

fn title(id: usize) -> &'static str {
    RUNG_TITLES.get(id - 1).copied().unwrap_or_default()
}

fn closed(id: usize, cause: impl Into<JsString>) -> Item {
    blocked(Id::Rung(id), title(id), cause)
}

fn made(id: usize, checks: Vec<Check>) -> Item {
    Item::new(Id::Rung(id), title(id), checks)
}

pub(super) fn measured(entries: Vec<(&str, Value)>) -> Object {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    out
}

pub(super) fn num(n: usize) -> Value {
    Value::Number(n as f64)
}

pub(super) fn campaigns_cause(ctx: &Context) -> Option<String> {
    if ctx.campaigns_src.db.is_some() {
        return None;
    }
    Some(format!(
        "campaigns.db not read: {}",
        ctx.campaigns_src.cause_text()
    ))
}

/// The store, or the item that says why there is none.
fn store_of(ctx: &Context, id: usize) -> Result<&Store, Box<Item>> {
    match (&ctx.store, campaigns_cause(ctx)) {
        (Some(store), None) => Ok(store),
        (_, cause) => Err(Box::new(closed(id, cause.unwrap_or_default().as_str()))),
    }
}

fn rung1(ctx: &Context) -> Result<Item, ScoreError> {
    if let Some(cause) = &ctx.log.cause {
        return Ok(closed(1, cause.as_str()));
    }
    if let Some(unknown) = newest_boot_unknown(&ctx.log, &ctx.log_path) {
        return Ok(closed(1, unknown.as_str()));
    }
    // The newest BOOT, not the newest load: a later boot that loaded nothing writes no load line.
    let boots = &ctx.log.boots;
    let Some(newest) = boots.last() else {
        return Ok(closed(1, ""));
    };
    let with_tools: Vec<_> = boots.iter().filter(|b| !b.loads.is_empty()).collect();
    let connected = with_tools
        .iter()
        .filter(|b| {
            b.loads
                .last()
                .is_some_and(|l| is_str(prop(l, "bridgeState"), "connected"))
        })
        .count();
    let load = newest.loads.last();
    let registered = match load.map(|l| prop(l, "registered")) {
        Some(value) if !nullish(value) => number(value)?,
        _ => 0.0,
    };
    let at = template(&newest.at)?;
    let facts = measured(vec![
        ("boots", num(boots.len())),
        ("bootsWithTools", num(with_tools.len())),
        ("bridgeConnected", num(connected)),
        ("registered", Value::Number(registered)),
        ("bootAt", newest.at.clone()),
    ]);
    let mut checks = Vec::new();
    match load {
        None => {
            let why = match newest.refusals.last() {
                Some(refusal) => {
                    let error = prop(refusal, "error");
                    let tail = if truthy(error) {
                        js![" (", template(error)?, ")"]
                    } else {
                        js![""]
                    };
                    js![template(prop(refusal, "message"))?, tail]
                }
                None if newest.reported => js![
                    "it reached its boot report without a Strada.MCP load line (no install was found)"
                ],
                None => js![
                    "no Strada.MCP load line and no boot report follow it (it is still starting, or it stopped)"
                ],
            };
            checks.push(fail(js![
                "the newest boot (",
                at,
                ") loaded no Strada.MCP tools: ",
                why
            ]));
        }
        Some(load) => {
            checks.push(if registered > 0.0 {
                let source = prop(load, "sourcePath");
                let source = if nullish(source) {
                    js!["an unnamed source"]
                } else {
                    template(source)?
                };
                pass(js![
                    "the newest boot (",
                    at,
                    ") registered ",
                    registered,
                    " Unity tools from ",
                    source
                ])
            } else {
                fail(js!["the newest boot (", at, ") registered 0 Unity tools"])
            });
            let state = prop(load, "bridgeState");
            checks.push(if is_str(state, "connected") {
                pass("the editor bridge was connected at that boot")
            } else {
                let state = if nullish(state) {
                    js!["unreported"]
                } else {
                    template(state)?
                };
                fail(js![
                    "the editor bridge was ",
                    state,
                    " at that boot (connected at ",
                    connected,
                    " of ",
                    boots.len(),
                    " boots in the log and its archives)"
                ])
            });
        }
    }
    let boot_ms = parse_log_time(&newest.at);
    match head_commit_ms(&ctx.brain_root) {
        Head::Cause(cause) => checks.push(unmeasured(cause.as_str())),
        Head::Ms(_) if !boot_ms.is_finite() => checks.push(unmeasured(js![
            "the boot's timestamp \"",
            at,
            "\" could not be read"
        ])),
        Head::Ms(head) => {
            let committed = iso_of(&Value::Number(head))?;
            checks.push(if boot_ms >= head {
                pass(js![
                    "the boot is not older than HEAD (committed ",
                    committed,
                    ")"
                ])
            } else {
                fail(js![
                    "the boot predates HEAD (committed ",
                    committed,
                    "): nothing on HEAD has booted"
                ])
            });
        }
    }
    Ok(made(1, checks).with(Vec::new(), facts))
}

fn planned(campaign: &Campaign) -> bool {
    !campaign.milestones.is_empty()
}

fn rung2(ctx: &Context) -> Result<Item, ScoreError> {
    let store = match store_of(ctx, 2) {
        Ok(store) => store,
        Err(item) => return Ok(*item),
    };
    let all = store.campaigns();
    // THE DOOR IS RECORDED, NOT INFERRED: `started_from` says which, and is absent on every
    // campaign from before it was recorded.
    let by_door = |door: &str| {
        let door: Vec<u16> = door.encode_utf16().collect();
        all.iter()
            .copied()
            .filter(|c| c.started_from.as_ref().is_some_and(|s| s.units() == door))
            .collect::<Vec<_>>()
    };
    let from_idea = by_door("idea");
    let mut from_named = by_door("named-design");
    from_named.extend(by_door("confirmed-design"));
    let started = from_idea.len() + from_named.len();
    let unrecorded = all.iter().filter(|c| c.started_from.is_none()).count();
    let reached = from_idea
        .iter()
        .chain(&from_named)
        .filter(|c| planned(c))
        .count();
    let text = js![
        reached,
        " of ",
        started,
        " campaigns that started from one message reached a plan ",
        "(",
        from_idea.len(),
        " from an idea, ",
        from_named.len(),
        " from a design the message named)"
    ];
    let mut checks = vec![holds(reached > 0, text)];
    if unrecorded > 0 {
        checks.push(unmeasured(js![
            unrecorded,
            " of ",
            all.len(),
            " campaigns predate started_from, so which door they came through cannot be told"
        ]));
    }
    Ok(made(2, checks).with(
        Vec::new(),
        measured(vec![
            ("campaigns", num(all.len())),
            ("fromIdea", num(from_idea.len())),
            ("fromNamedDesign", num(from_named.len())),
            ("unrecorded", num(unrecorded)),
            ("planned", num(reached)),
        ]),
    ))
}

pub(super) struct LedgerCounts {
    pub rows: usize,
    pub scoped: usize,
    pub owned: usize,
    pub construct: usize,
    pub excluded: usize,
}

/// Whether one of the row's checks names a framework construct.
fn names_construct(row: &Value) -> Result<bool, ScoreError> {
    let checks = prop(row, "checks");
    let list = match checks {
        value if nullish(value) => &[][..],
        Value::Array(items) => items.as_slice(),
        _ => {
            return Err(ScoreError::thrown(
                "TypeError",
                "(r.checks ?? []).some is not a function",
            ));
        }
    };
    Ok(list.iter().any(|c| {
        prop(c, "constructs").as_array().is_some_and(|names| {
            names
                .iter()
                .any(|n| as_string(n).is_some_and(|s| !sb_js::trim_units(s.units()).is_empty()))
        })
    }))
}

pub(super) fn ledger_counts(campaign: &Campaign) -> Result<LedgerCounts, ScoreError> {
    let rows = &campaign.rows;
    let scoped: Vec<&Value> = rows.iter().filter(|r| in_scope(r)).collect();
    let ids: Vec<&Value> = campaign.milestones.iter().map(|m| prop(m, "id")).collect();
    let owned = scoped
        .iter()
        .filter(|r| {
            let owner = match owner_of(r) {
                Value::Null => Value::from(""),
                owner => owner,
            };
            ids.iter().any(|id| strict_eq(id, &owner))
        })
        .count();
    // THE CONSTRUCT IS READ FROM THE ROW'S OWN CHECK, not claimed anywhere.
    let mut construct = 0;
    for row in &scoped {
        if names_construct(row)? {
            construct += 1;
        }
    }
    Ok(LedgerCounts {
        rows: rows.len(),
        scoped: scoped.len(),
        owned,
        construct,
        excluded: rows
            .iter()
            .filter(|r| is_str(prop(r, "status"), "excluded"))
            .count(),
    })
}

fn with_ledger<'a>(all: &[&'a Campaign]) -> Vec<&'a Campaign> {
    all.iter()
        .copied()
        .filter(|c| c.ledger_state == LedgerState::Readable && !c.rows.is_empty())
        .collect()
}

fn rung3(ctx: &Context) -> Result<Item, ScoreError> {
    let store = match store_of(ctx, 3) {
        Ok(store) => store,
        Err(item) => return Ok(*item),
    };
    let all = store.campaigns();
    let ledgers = with_ledger(&all);
    let unreadable = all
        .iter()
        .filter(|c| c.ledger_state == LedgerState::Unreadable)
        .count();
    let mut fully = 0;
    for c in &ledgers {
        let n = ledger_counts(c)?;
        if n.scoped > 0 && n.owned == n.scoped {
            fully += 1;
        }
    }
    let column = if store.has_ledger_column {
        ""
    } else {
        " (campaigns.db has no requirements_json column: no code with the ledger ever opened it)"
    };
    let mut checks = vec![if ledgers.is_empty() {
        fail(js![
            "0 of ",
            all.len(),
            " campaigns carry a requirement ledger",
            column
        ])
    } else {
        pass(js![
            ledgers.len(),
            " of ",
            all.len(),
            " campaigns carry a requirement ledger"
        ])
    }];
    if !ledgers.is_empty() {
        let mut detail = Vec::new();
        for c in &ledgers {
            let n = ledger_counts(c)?;
            detail.push(js![
                c.name()?,
                ": ",
                n.owned,
                " of ",
                n.scoped,
                " in-scope rows owned by a milestone of its plan"
            ]);
        }
        checks.push(holds(fully > 0, join(&detail, "; ")));
    }
    let notes = if unreadable > 0 {
        vec![js![
            unreadable,
            " campaigns hold a ledger this scorecard could not parse"
        ]]
    } else {
        Vec::new()
    };
    Ok(made(3, checks).with(
        notes,
        measured(vec![
            ("campaigns", num(all.len())),
            ("withLedger", num(ledgers.len())),
            ("fullyOwned", num(fully)),
        ]),
    ))
}

fn rung4(ctx: &Context) -> Result<Item, ScoreError> {
    let store = match store_of(ctx, 4) {
        Ok(store) => store,
        Err(item) => return Ok(*item),
    };
    let all = store.campaigns();
    let ledgers = with_ledger(&all);
    let plans: Vec<_> = all.iter().filter(|c| planned(c)).collect();
    let past_first = plans
        .iter()
        .filter(|c| {
            c.milestones
                .first()
                .is_some_and(|m| is_str(prop(m, "status"), "green"))
        })
        .count();
    let mut checks = Vec::new();
    if ledgers.is_empty() {
        checks.push(fail(
            "no campaign has a requirement ledger, so no row is mapped to a framework construct",
        ));
    } else {
        let mut mapped = 0;
        for c in &ledgers {
            let n = ledger_counts(c)?;
            if n.scoped > 0 && n.construct == n.scoped && n.owned == n.scoped {
                mapped += 1;
            }
        }
        let mut detail = Vec::new();
        for c in &ledgers {
            let n = ledger_counts(c)?;
            detail.push(js![
                c.name()?,
                ": ",
                n.construct,
                " of ",
                n.scoped,
                " in-scope rows name a construct, ",
                n.owned,
                " an owner"
            ]);
        }
        checks.push(holds(mapped > 0, join(&detail, "; ")));
    }
    Ok(made(4, checks).with(
        vec![js![
            past_first,
            " of ",
            plans.len(),
            " planned campaigns got past their first milestone"
        ]],
        measured(vec![
            ("planned", num(plans.len())),
            ("pastFirstMilestone", num(past_first)),
        ]),
    ))
}

type Greens<'a> = Vec<(&'a Campaign, &'a Value)>;

fn greens_of<'a>(campaigns: &[&'a Campaign]) -> Greens<'a> {
    campaigns
        .iter()
        .flat_map(|&c| green_milestones(c).into_iter().map(move |m| (c, m)))
        .collect()
}

fn proven_of(store: &Store, greens: &Greens<'_>) -> Result<usize, ScoreError> {
    let mut proven = 0;
    for (c, m) in greens {
        if gate_proof(store, c, m)?.is_ok() {
            proven += 1;
        }
    }
    Ok(proven)
}

fn verdict(greens: &Greens<'_>, proven: usize, text: JsString) -> Check {
    holds(!greens.is_empty() && proven == greens.len(), text)
}

fn rung5(ctx: &Context) -> Result<Item, ScoreError> {
    let store = match store_of(ctx, 5) {
        Ok(store) => store,
        Err(item) => return Ok(*item),
    };
    let all = store.campaigns();
    let mut by_mode = measured(vec![
        ("off", Value::Number(0.0)),
        ("shadow", Value::Number(0.0)),
        ("on", Value::Number(0.0)),
    ]);
    for j in store.judgements.iter().flatten() {
        if all.iter().any(|c| strict_eq(&c.id, &j.campaign_id)) {
            bump(&mut by_mode, &column_template(&j.mode)?)?;
        }
    }
    let table = if store.judgements.is_some() {
        let of = |mode: &str| template(by_mode.get(mode).unwrap_or(&Value::Undefined));
        js![
            "judgements: off ",
            of("off")?,
            ", shadow ",
            of("shadow")?,
            ", on ",
            of("on")?
        ]
    } else {
        js!["campaigns.db has no campaign_judgements table"]
    };
    let judgements = Value::Object(by_mode.clone());
    if ctx
        .campaign_filter
        .as_deref()
        .is_some_and(|f| !f.is_empty())
    {
        // One campaign, scored on its own (the proof run), is held to every green it has.
        let greens = greens_of(&all);
        let proven = proven_of(store, &greens)?;
        let text = js![
            proven,
            " of ",
            greens.len(),
            " green milestones were judged green on a proven basis by the scope gate in mode on (",
            table,
            ")"
        ];
        return Ok(made(5, vec![verdict(&greens, proven, text)]).with(
            Vec::new(),
            measured(vec![
                ("greenMilestones", num(greens.len())),
                ("provenByGate", num(proven)),
                ("judgements", judgements),
            ]),
        ));
    }
    // Across every campaign, the rung asks what the gate did once it decided.
    let gated: Vec<_> = all
        .iter()
        .filter(|c| !matches!(c.scope_gate_since, Value::Null))
        .collect();
    let mut since: Option<f64> = None;
    for c in &gated {
        let n = column_number(&c.scope_gate_since)?;
        since = Some(since.map_or(n, |s| sb_js::number::js_min(s, n)));
    }
    let predates = |c: &Campaign| {
        matches!(c.scope_gate_since, Value::Null) && since.is_none_or(|s| c.created_at < s)
    };
    let (before, within): (Vec<&Campaign>, Vec<&Campaign>) =
        all.iter().copied().partition(|c| predates(c));
    let all_within = greens_of(&within);
    let in_count = all_within.len();
    let counted: Greens<'_> = all_within
        .into_iter()
        .filter(|(_, m)| !is_str(prop(m, "judgementBasis"), "legacy"))
        .collect();
    let legacy = in_count - counted.len();
    let earlier = greens_of(&before);
    let proven = proven_of(store, &counted)?;
    let notes = vec![js![
        plural((legacy + earlier.len()) as f64, "green milestone", None),
        " not counted: ",
        legacy,
        " marked legacy (green before the ledger), ",
        earlier.len(),
        " in ",
        plural(before.len() as f64, "campaign", None),
        " from before the gate first decided"
    ]];
    let facts = measured(vec![
        ("greenMilestones", num(counted.len())),
        ("provenByGate", num(proven)),
        ("legacyGreens", num(legacy)),
        ("greensBeforeGate", num(earlier.len())),
        ("gatedCampaigns", num(gated.len())),
        ("judgements", judgements),
    ]);
    if gated.is_empty() {
        let text = js![
            "no campaign ran under the scope gate in mode on (scope_gate_since is unset on all ",
            plural(all.len() as f64, "campaign", None),
            "); ",
            proven_of(store, &earlier)?,
            " of ",
            earlier.len(),
            " green milestones were judged green on a proven basis by the scope gate in mode on (",
            table,
            ")"
        ];
        return Ok(made(5, vec![fail(text)]).with(notes, facts));
    }
    let text = js![
        proven,
        " of ",
        counted.len(),
        " green milestones in ",
        plural(within.len() as f64, "campaign", None),
        " since the scope gate first decided were judged green on a proven basis by the scope gate in mode on (",
        table,
        ")"
    ];
    Ok(made(5, vec![verdict(&counted, proven, text)]).with(notes, facts))
}

pub(super) fn project_cause(ctx: &Context) -> Option<String> {
    if ctx.project_path.is_none() {
        return Some("no --project was given".to_owned());
    }
    ctx.project.as_ref()?.scanned.as_ref().err().cloned()
}

/// The scanned project, or why there is none.
pub(super) fn scanned(ctx: &Context) -> Result<&Scanned, String> {
    if let Some(cause) = project_cause(ctx) {
        return Err(cause);
    }
    match ctx.project.as_ref().map(|p| &p.scanned) {
        Some(Ok(scanned)) => Ok(scanned),
        _ => Err("no --project was given".to_owned()),
    }
}

/// The first `limit` names, joined.
fn first_names<'a>(names: impl Iterator<Item = &'a str>, limit: usize) -> String {
    names.take(limit).collect::<Vec<_>>().join(", ")
}

pub(super) fn rung6(ctx: &Context) -> Result<Item, ScoreError> {
    let c = match scanned(ctx) {
        Ok(p) => &p.code,
        Err(cause) => return Ok(closed(6, cause.as_str())),
    };
    let checks = vec![
        if c.module_configs.is_empty() {
            fail("the game declares no ModuleConfig subclass")
        } else {
            pass(js![
                "the game declares ",
                plural(
                    c.module_configs.len() as f64,
                    "ModuleConfig subclass",
                    Some("ModuleConfig subclasses")
                )
            ])
        },
        if c.duplicates.is_empty() {
            pass("no type name is declared in two modules")
        } else {
            let names = first_names(c.duplicates.iter().map(|d| d.name.as_str()), 8);
            let more = if c.duplicates.len() > 8 { ", …" } else { "" };
            fail(js![
                plural(c.duplicates.len() as f64, "type name", None),
                " declared in two or more modules (",
                names,
                more,
                ")"
            ])
        },
        if c.empty_on_update.is_empty() {
            pass(js![
                c.systems.len(),
                " systems, none with an empty OnUpdate"
            ])
        } else {
            let names = first_names(c.empty_on_update.iter().map(|s| s.name.as_str()), 6);
            fail(js![
                c.empty_on_update.len(),
                " of ",
                c.systems.len(),
                " systems have an empty OnUpdate (",
                names,
                ")"
            ])
        },
        if c.unregistered_services.is_empty() {
            pass(js![c.services.len(), " services, all registered"])
        } else {
            let names = first_names(c.unregistered_services.iter().map(|s| s.name.as_str()), 6);
            fail(js![
                c.unregistered_services.len(),
                " of ",
                c.services.len(),
                " services are never registered (",
                names,
                ")"
            ])
        },
        if c.find_object.is_empty() {
            pass("no FindObject*/GameObject.Find lookups")
        } else {
            let calls: usize = c.find_object.iter().map(|(_, calls)| calls).sum();
            fail(js![
                calls,
                " FindObject*/GameObject.Find calls in ",
                plural(c.find_object.len() as f64, "file", None)
            ])
        },
        if c.new_service.is_empty() {
            pass("no `new *Service(` in game code")
        } else {
            fail(js![
                c.new_service.len(),
                " `new *Service(` constructions in game code"
            ])
        },
    ];
    let notes = vec![js![
        c.without_core,
        " of ",
        c.game_files,
        " game .cs files (",
        pct(c.without_core as f64, c.game_files as f64)?,
        ") reference no Strada.Core namespace (reported, not gated: a file without a Core reference is not by itself a violation)"
    ]];
    Ok(made(6, checks).with(
        notes,
        measured(vec![
            ("gameFiles", num(c.game_files)),
            ("filesWithoutCore", num(c.without_core)),
            ("duplicateTypeNames", num(c.duplicates.len())),
            ("systems", num(c.systems.len())),
            ("emptyOnUpdate", num(c.empty_on_update.len())),
            ("services", num(c.services.len())),
            ("unregisteredServices", num(c.unregistered_services.len())),
            ("moduleConfigs", num(c.module_configs.len())),
            ("findObjectFiles", num(c.find_object.len())),
            ("newService", num(c.new_service.len())),
        ]),
    ))
}

fn rung7(ctx: &Context) -> Result<Item, ScoreError> {
    let project = match scanned(ctx) {
        Ok(p) => p,
        Err(cause) => return Ok(closed(7, cause.as_str())),
    };
    let (code, packages) = (&project.code, &project.packages);
    let checks = vec![
        if packages.modules_installed {
            pass("Strada.Modules is installed in the project")
        } else {
            fail(
                "Strada.Modules is not installed in the project (no Packages folder or manifest entry)",
            )
        },
        if code.modules_refs.is_empty() {
            fail(js![
                "0 of ",
                code.game_files,
                " game files reference Strada.Modules"
            ])
        } else {
            pass(js![
                plural(code.modules_refs.len() as f64, "game file", None),
                " reference Strada.Modules"
            ])
        },
    ];
    let notes = if code.screen_types.is_empty() {
        Vec::new()
    } else {
        vec![js![
            "screen-switching types the game declares itself: ",
            join(&code.screen_types, ", ")
        ]]
    };
    Ok(made(7, checks).with(
        notes,
        measured(vec![
            ("modulesInstalled", Value::Bool(packages.modules_installed)),
            ("filesReferencingModules", num(code.modules_refs.len())),
            ("handRolledScreenTypes", num(code.screen_types.len())),
        ]),
    ))
}

pub(super) struct PlayEvidence {
    pub builds_ok: usize,
    pub builds: usize,
    pub runs_ok: usize,
    pub runs: usize,
    pub plays_ok: usize,
    pub plays: usize,
    /// Sorted.
    pub outcomes: Vec<JsString>,
    pub routes: Vec<JsString>,
}

impl PlayEvidence {
    pub(super) fn saw(&self, outcome: &str) -> bool {
        let outcome: Vec<u16> = outcome.encode_utf16().collect();
        self.outcomes.iter().any(|o| o.units() == outcome)
    }

    /// `[...outcomes].sort().join(", ") || "none"`.
    pub(super) fn seen(&self) -> JsString {
        let seen = join(&self.outcomes, ", ");
        if seen.is_empty() { js!["none"] } else { seen }
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_default()
}

pub(super) fn play_evidence(campaigns: &[&Campaign]) -> PlayEvidence {
    let mut builds = Vec::new();
    let mut runs = Vec::new();
    let mut plays = Vec::new();
    for c in campaigns {
        for m in &c.milestones {
            let build = prop(m, "buildVerdict");
            if is_record(build) {
                builds.push(build);
            }
            runs.extend(
                items(prop(m, "playerRunsByTarget"))
                    .iter()
                    .filter(|r| is_record(r)),
            );
            for key in ["playthroughVerdict", "playerPlaythrough"] {
                let play = prop(m, key);
                if is_record(play) {
                    plays.push(play);
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut outcomes = Vec::new();
    let mut add = |value: Option<&JsString>| {
        if let Some(outcome) = value
            && seen.insert(outcome.units().to_vec())
        {
            outcomes.push(outcome.clone());
        }
    };
    for p in &plays {
        add(as_string(prop(p, "outcome")));
        for s in items(prop(p, "sessions")) {
            add(as_string(prop(s, "outcome")));
        }
    }
    sort_strings(&mut outcomes);
    let yes = |v: &Value, key: &str| matches!(prop(v, key), Value::Bool(true));
    PlayEvidence {
        builds_ok: builds
            .iter()
            .filter(|b| yes(b, "ran") && yes(b, "ok"))
            .count(),
        builds: builds.len(),
        runs_ok: runs.iter().filter(|r| yes(r, "ok")).count(),
        runs: runs.len(),
        plays_ok: plays
            .iter()
            .filter(|p| yes(p, "found") && yes(p, "ok"))
            .count(),
        plays: plays.len(),
        outcomes,
        routes: plays
            .iter()
            .filter_map(|p| as_string(prop(p, "inputRoute")).cloned())
            .collect(),
    }
}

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

fn rung8(ctx: &Context) -> Result<Item, ScoreError> {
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

fn rung9(ctx: &Context) -> Result<Item, ScoreError> {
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

fn rung10(ctx: &Context) -> Result<Item, ScoreError> {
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
