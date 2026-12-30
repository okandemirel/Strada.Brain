//! `report`: the delivery report a person reads.

use sb_acceptance::campaign::campaign_status::read_scenarios;
use sb_acceptance::campaign::device_run::device_report_lines;
use sb_acceptance::campaign::evidence_ledger::describe_ledger_row;
use sb_acceptance::campaign::gdd_platform::gdd_platform;
use sb_acceptance::campaign::gdd_scope::entry_screen_in_document;
use sb_acceptance::campaign::model::{
    Campaign, CampaignMilestone, CampaignState, MilestoneStatus, VisualEvidence,
};
use sb_acceptance::campaign::negative_controls::{
    describe_negative_controls, run_negative_controls,
};
use sb_acceptance::campaign::playthrough_verdict::{
    ScenarioPlaythroughEvidence, describe_playthrough,
};
use sb_acceptance::campaign::scene_hygiene::{
    DefaultSceneHygieneIo, assess_scene_hygiene, render_scene_hygiene,
};
use sb_acceptance::campaign::scope_report::{campaign_scope_block, milestone_scope_report};
use sb_acceptance::campaign::types::PlaythroughEvidence;
use sb_acceptance::campaign::visual_conformance::{
    LookRecord, delivery_visual_block, visual_acceptance_caveat,
};
use sb_js::{JsString, number};
use sb_providers::agents::review::codex_second_opinion::{
    GateMode, ReviewGateSummary, SecondOpinion, render_second_opinion,
};

use super::super::coverage::coverage_gap_items;
use super::super::manager::warn;
use super::super::{CampaignCell, CampaignManager};
use super::{cat, join_with};
use crate::Error;
use crate::campaign::phone_build::phone_build_lines;
use crate::re::{Rx, js_regex};
use crate::units::{sl, units};

js_regex!(LEADING_SPACE, r"^\s*", "");
js_regex!(CLAIM_MET, ": MET — ", "");

fn scenarios_of(evidence: Option<&PlaythroughEvidence>) -> Option<ScenarioPlaythroughEvidence> {
    evidence.map(|evidence| ScenarioPlaythroughEvidence {
        evidence: evidence.clone(),
        scenarios: evidence.scenarios.as_ref().and_then(read_scenarios),
    })
}

fn played(evidence: Option<&PlaythroughEvidence>) -> JsString {
    describe_playthrough(scenarios_of(evidence).as_ref())
}

/// `text.slice(0, n)`.
fn head(text: &JsString, n: usize) -> &[u16] {
    sl(text.units(), 0, n)
}

fn some_text(text: Option<&JsString>) -> Option<&JsString> {
    text.filter(|t| !t.is_empty())
}

/// `list.join("; ")`.
fn semi(list: &[JsString]) -> JsString {
    join_with(list, "; ")
}

/// Lines under one heading, each as `- …`.
fn bulleted(list: &[JsString]) -> impl Iterator<Item = JsString> + '_ {
    list.iter().map(|l| cat(&[&units("- "), l.units()]))
}

/// What the report says of one milestone, and what it caveats.
struct Marks {
    marks: Vec<JsString>,
    caveats: Vec<JsString>,
}

impl Marks {
    fn mark(&mut self, text: impl Into<JsString>) {
        self.marks.push(text.into());
    }

    /// `${m.title}: ${rest}` among the caveats.
    fn caveat(&mut self, title: &JsString, rest: &[&[u16]]) {
        let mut text = title.units().to_vec();
        text.extend(units(": "));
        text.extend(rest.concat());
        self.caveats.push(JsString::from_units(text));
    }
}

impl CampaignManager {
    /// The report of a campaign, from the evidence and not from stored booleans.
    /// `negative_controls`: run the gates against a deliberately broken copy of the tree; only
    /// on a report that ANNOUNCES a delivery.
    pub(crate) fn build_delivery_report(
        &self,
        campaign: &CampaignCell,
        negative_controls: bool,
    ) -> Result<JsString, Error> {
        let snapshot = campaign.with(|c| c.campaign.clone());
        let mut caveats: Vec<JsString> = Vec::new();
        let unfinished = snapshot
            .milestones
            .iter()
            .filter(|m| m.status != MilestoneStatus::Green)
            .count();
        let mut lines = self.report_headline(&snapshot, unfinished);
        // WHETHER IT WAS TRIED ON A DEVICE, up where the headline is read.
        let built = snapshot
            .milestones
            .iter()
            .rev()
            .find(|m| m.evidence.build_verdict.is_some());
        if let Some(built) = built
            && self.device_installer.is_some()
        {
            let mut on_device = phone_build_lines(built.evidence.build_verdict.as_ref());
            on_device.extend(device_report_lines(
                self.gdd_text_of(Some(&snapshot)).as_ref(),
                built.evidence.device_runs.as_deref(),
            )?);
            if !on_device.is_empty() {
                lines.extend(on_device);
                lines.push("".into());
            }
        }
        self.report_milestones(&snapshot, &mut lines, &mut caveats)?;
        let scope_block = campaign_scope_block(&snapshot, self.scope_gate_mode)?;
        if !scope_block.is_empty() {
            lines.push("".into());
            lines.extend(scope_block);
        }
        let frames = self.count_capture_files()?;
        lines.push("".into());
        lines.push(
            format!(
                "Captured frames on disk: {}",
                number::number_to_string(frames)
            )
            .into(),
        );
        // ALWAYS, even when nothing judged the look: an omitted block reads as a pass.
        lines.push("".into());
        let looks: Vec<LookRecord<'_>> = snapshot
            .milestones
            .iter()
            .map(|m| LookRecord {
                visual_verdict: m.evidence.visual_verdict.as_ref(),
                visual_conformance: m.evidence.visual_conformance.as_ref(),
            })
            .collect();
        lines.push(delivery_visual_block(&looks));
        let judged = snapshot
            .milestones
            .iter()
            .rev()
            .find_map(|m| m.evidence.visual_verdict.as_ref());
        if let Some(caveat) = visual_acceptance_caveat(judged).filter(|c| !c.is_empty()) {
            caveats.push(caveat);
        }
        let entry = self.describe_entry_point()?;
        // The HOW_TO_RUN result travels to the delivery package too.
        let mut how_to_run = super::history::HowToRun {
            line: JsString::default(),
            path: None,
            note: Some(
                "no entry-point block was rendered, so HOW_TO_RUN.md was not written".into(),
            ),
        };
        if !entry.is_empty() {
            how_to_run = self.write_how_to_run(&snapshot)?;
            lines.push("".into());
            lines.push(entry);
            lines.push(how_to_run.line.clone());
        }
        lines.push("".into());
        let review = snapshot.delivery.independent_review.as_ref();
        let opinion = review.map(|r| SecondOpinion {
            ok: r.ok,
            model: r.model.clone(),
            text: r.text.clone(),
            ms: r.ms,
            error: r.error.clone(),
        });
        let gate = review.and_then(|r| r.gate.as_ref()).map(|g| {
            let ids = |list: &[String]| list.iter().map(|i| JsString::from(i.as_str())).collect();
            ReviewGateSummary {
                reopened: ids(&g.reopened),
                added: ids(&g.added),
                disclosed: g.disclosed.clone(),
                mode: g.mode.map(|m| match m {
                    sb_acceptance::campaign::model::GateMode::Shadow => GateMode::Shadow,
                    sb_acceptance::campaign::model::GateMode::On => GateMode::On,
                }),
            }
        });
        lines.extend(render_second_opinion(opinion.as_ref(), gate.as_ref()));
        let structural = snapshot.milestones.iter().rev().find(|m| {
            m.evidence
                .structure_findings
                .as_ref()
                .is_some_and(|f| !f.is_empty())
        });
        match structural.and_then(|m| Some((m, m.evidence.structure_findings.as_ref()?))) {
            Some((structural, findings)) => {
                lines.push("".into());
                lines.push("**What the shipped scenes actually contain:**".into());
                lines.extend(bulleted(findings));
                if structural.evidence.structure_refused == Some(true) {
                    caveats.push(
                        "the structural check REFUSED this delivery — the shipped scenes are not built the way the GDD specifies \
                         (see 'What the shipped scenes actually contain')"
                            .into(),
                    );
                }
                // CAN THESE MEASUREMENTS FAIL ON THIS GAME?
                if negative_controls
                    && let Err(error) =
                        self.report_negative_controls(&snapshot, &mut lines, &mut caveats)
                {
                    lines.push("".into());
                    lines.push(
                        format!("Negative controls: could not run ({})", error.message()).into(),
                    );
                }
                // WHAT THIS BUILD DECIDED FOR ITSELF.
                let assumptions = self
                    .storage
                    .list_assumptions(&snapshot.id)
                    .unwrap_or_default();
                if !assumptions.is_empty() {
                    lines.push("".into());
                    lines.push(
                        "**What this build assumed, because the document does not say:**".into(),
                    );
                    lines.extend(assumptions.iter().map(|a| {
                        cat(&[
                            &units("- "),
                            a.what.units(),
                            &units(": "),
                            a.value.units(),
                            &units(" — "),
                            a.why.units(),
                        ])
                    }));
                }
            }
            None => {
                lines.push("".into());
                lines.push(
                    "⚠️ The shipped scenes were NOT structurally checked — nothing here says what the game renders."
                        .into(),
                );
            }
        }
        if let Some(note) = some_text(snapshot.delivery.coverage_audit_note.as_ref()) {
            lines.push("".into());
            lines.push(cat(&[
                &units("⚠️ "),
                note.units(),
                &units(" — delivered WITHOUT a clean GDD-coverage check."),
            ]));
        }
        if !caveats.is_empty() {
            lines.push("".into());
            lines.push(
                if unfinished == 0 {
                    "**How these greens were reached:**"
                } else {
                    "**What is unclosed, and how these greens were reached:**"
                }
                .into(),
            );
            lines.extend(bulleted(&caveats));
        }
        // WHAT EACH PRODUCER WAS ASKED FOR, AND WHAT CAME BACK.
        let receipts = self.describe_receipts(&snapshot);
        if !receipts.is_empty() {
            lines.push("".into());
            lines.push(
                "**Producer receipts** (what each dispatch was asked for, and what came back):"
                    .into(),
            );
            lines.extend(bulleted(&receipts));
            lines.push("Receipt checks are informational in this version; delivery status uses the existing checks.".into());
        }
        // THE DURABLE COPY. A chat message scrolls away.
        lines.push("".into());
        lines.push(self.store_delivery_package(campaign, &how_to_run));
        Ok(join_with(&lines, "\n"))
    }

    /// The headline, the GDD line and the blank line under them.
    fn report_headline(&self, campaign: &Campaign, unfinished: usize) -> Vec<JsString> {
        let newest_structural = campaign.milestones.iter().rev().find(|m| {
            m.evidence
                .structure_findings
                .as_ref()
                .is_some_and(|f| !f.is_empty())
        });
        let structure_refused =
            newest_structural.is_some_and(|m| m.evidence.structure_refused == Some(true));
        let compiled = campaign
            .milestones
            .iter()
            .rev()
            .filter_map(|m| m.evidence.compile_verdict.as_ref())
            .find(|c| c.ran);
        let compile_broken = compiled.is_some_and(|c| !c.ok);
        let proofs_missing: &[JsString] = if campaign.state == CampaignState::Done {
            &[]
        } else {
            campaign
                .milestones
                .last()
                .and_then(|m| m.evidence.delivery_proofs_missing.as_deref())
                .unwrap_or_default()
        };
        // A CAMPAIGN THAT IS NOT `done` IS NOT DELIVERED, whatever its error says.
        let last_error = campaign.last_error.as_ref();
        let stopped_short = (campaign.state != CampaignState::Done).then(|| {
            match last_error.filter(|e| e.units().starts_with(&units("NOT DELIVERED"))) {
                Some(error) => error.clone(),
                None => {
                    let cause = some_text(last_error).map_or_else(
                        || units(" and recorded no cause"),
                        |e| [&units(": ")[..], head(e, 200)].concat(),
                    );
                    cat(&[
                        &units(&format!(
                            "NOT DELIVERED — the campaign ended {}",
                            campaign.state.as_str()
                        )),
                        &cause,
                    ])
                }
            }
        });
        let title: JsString = if structure_refused {
            "⛔ **NOT DELIVERED — the shipped scenes do not render the project's own art**".into()
        } else if !proofs_missing.is_empty() && !compile_broken {
            let first = semi(&proofs_missing[..proofs_missing.len().min(2)]);
            let more = if proofs_missing.len() > 2 {
                "; …"
            } else {
                ""
            };
            cat(&[
                &units("⛔ **NOT DELIVERED — the final sprint's proofs are missing: "),
                head(&first, 240),
                &units(more),
                &units("**"),
            ])
        } else if compile_broken {
            let errors = compiled
                .and_then(|c| c.errors)
                .map_or_else(String::new, |n| {
                    format!(" ({} error(s))", number::number_to_string(n))
                });
            format!("⛔ **NOT DELIVERED — the project does not compile{errors}**").into()
        } else if let Some(stopped) = &stopped_short {
            cat(&[&units("⛔ **"), head(stopped, 240), &units("**")])
        } else if campaign.milestones.is_empty() {
            "⚠️ **Campaign delivery — this record carries no sprint at all, so nothing here was measured**".into()
        } else if unfinished == 0 {
            "🏁 **Campaign delivery — game build complete**".into()
        } else {
            let plural = if unfinished > 1 { "s" } else { "" };
            format!(
                "🏁 **Campaign delivery — game built, {unfinished} sprint{plural} did NOT land green**"
            )
            .into()
        };
        vec![
            title,
            format!("GDD: `{}`", campaign.gdd_path.as_deref().unwrap_or("n/a")).into(),
            "".into(),
        ]
    }

    /// One line per milestone, saying what it was judged on.
    fn report_milestones(
        &self,
        campaign: &Campaign,
        lines: &mut Vec<JsString>,
        caveats: &mut Vec<JsString>,
    ) -> Result<(), Error> {
        let scope_seen = campaign.requirements.is_some()
            || campaign.requirements_unreadable == Some(true)
            || campaign.milestones.iter().any(|m| {
                m.evidence.scope_verdict.is_some()
                    || m.evidence.parked.is_some()
                    || m.evidence.judgement_basis.is_some()
            });
        let checks = if scope_seen {
            Some(self.acceptance_sources_of(&campaign.id))
        } else {
            None
        };
        if let Some(error) = checks
            .as_ref()
            .and_then(|c| c.error.as_ref())
            .filter(|e| !e.is_empty())
        {
            caveats.push(
                format!("the stored acceptance checks could not be read, so no writer is named here: {error}")
                    .into(),
            );
        }
        let count = campaign.milestones.len();
        for (i, m) in campaign.milestones.iter().enumerate() {
            let mut out = Marks {
                marks: Vec::new(),
                caveats: Vec::new(),
            };
            let scope = checks.as_ref().map(|checks| {
                let mine: Vec<_> = checks
                    .sources
                    .iter()
                    .filter(|s| s.milestone_id == m.spec.id)
                    .cloned()
                    .collect();
                milestone_scope_report(campaign, m, &mine)
            });
            if let Some(lead) = scope
                .as_ref()
                .and_then(|s| s.lead.as_ref())
                .filter(|l| !l.is_empty())
            {
                out.mark(lead.clone());
            }
            self.milestone_marks(campaign, m, i + 1 == count, &mut out)?;
            if let Some(scope) = scope {
                out.marks.extend(scope.marks);
                out.caveats.extend(scope.caveats);
            }
            let icon = if m.status == MilestoneStatus::Green {
                "✅"
            } else {
                "❌"
            };
            let tail = if out.marks.is_empty() {
                Vec::new()
            } else {
                [&units(" — ")[..], semi(&out.marks).units()].concat()
            };
            lines.push(cat(&[
                &units(&format!("• {icon} ")),
                m.spec.title.units(),
                &tail,
            ]));
            caveats.extend(out.caveats);
        }
        Ok(())
    }

    fn milestone_marks(
        &self,
        campaign: &Campaign,
        m: &CampaignMilestone,
        is_final: bool,
        out: &mut Marks,
    ) -> Result<(), Error> {
        let n = number::number_to_string;
        let title = &m.spec.title;
        let e = &m.evidence;
        let bounced = m.budgets.delivery_verification_bounced == Some(true);
        if let Some(note) = some_text(e.commit_note.as_ref()) {
            out.mark(JsString::from_units(LEADING_SPACE.sub(note.units(), "")?));
        }
        let verdict = some_text(e.test_verdict.as_ref());
        if let Some(verdict) = verdict {
            out.mark(cat(&[&units("tests: "), head(verdict, 80)]));
        }
        if bounced {
            out.mark("delivery-verification bounce spent");
        }
        // A repair that ran out of attempts whose requirement the evidence audit later found
        // delivered: the sprint failed, the work is there.
        if e.coverage_closed == Some(true) {
            out.mark("requirement found delivered by the evidence audit after this sprint ended");
        }
        let playthrough = e.playthrough_verdict.as_ref();
        if !is_final && playthrough.is_some_and(|p| p.found) {
            out.mark(JsString::from_units(
                head(&played(playthrough), 160).to_vec(),
            ));
        }
        if is_final {
            let line = played(playthrough);
            if playthrough.is_some_and(|p| p.found && p.ok == Some(true)) {
                out.mark(line);
            } else {
                out.caveat(title, &[line.units()]);
            }
            if playthrough.is_some_and(|p| p.found && p.auto_started == Some(false)) {
                // AN IDLE FIRST SCREEN IS A DEFECT ONLY IF THE DOCUMENT DID NOT ASK FOR ONE.
                match entry_screen_in_document(self.gdd_text_of(Some(campaign)))? {
                    Some(screen) => out.caveat(
                        title,
                        &[&units(&format!(
                            "the game opens on {screen}, as the document specifies — but nothing in this run drove \
                             {screen} → level → result through the controls a person uses, so that route is NOT proven"
                        ))],
                    ),
                    None => out.caveat(
                        title,
                        &[&units("the game does not start play by itself after boot — a person opening the entry scene sees an idle screen")],
                    ),
                }
            }
            if let Some(player) = e.player_playthrough.as_ref().filter(|p| p.found) {
                let line = cat(&[
                    &units("inside the built player: "),
                    played(Some(player)).units(),
                ]);
                if player.ok == Some(true) {
                    out.mark(line);
                } else {
                    out.caveat(title, &[line.units()]);
                }
            }
            // The GDD's numbers: a MET line is a mark, everything else a caveat.
            for line in e.gdd_claims.iter().flatten() {
                if CLAIM_MET.test(line.units())? {
                    out.mark(line.clone());
                } else {
                    out.caveat(title, &[line.units()]);
                }
            }
        }
        if verdict.is_none() && (is_final || bounced) {
            out.mark("NO observed test run");
            let spent = if bounced {
                " (its delivery-verification bounces were spent)"
            } else {
                ""
            };
            out.caveat(
                title,
                &[&units(&format!(
                    "went green with NO observed test run — the full suite was never seen to pass{spent}"
                ))],
            );
        } else if let Some(verdict) = verdict
            && e.test_verdict_unfiltered != Some(true)
            && (is_final || bounced)
        {
            // A filtered green is the sprint choosing which tests count.
            out.mark("green from a FILTERED run");
            out.caveat(
                title,
                &[
                    &units("its green test run was filtered, not the whole suite — what the rest of the suite does was never observed (`"),
                    head(verdict, 80),
                    &units("`)"),
                ],
            );
        }
        if let Some(failures) = e.test_failures.as_ref().filter(|f| !f.is_empty()) {
            let more = e
                .test_failures_omitted
                .filter(|o| *o != 0.0 && !o.is_nan())
                .map_or_else(String::new, |o| format!(" (+{} more)", n(o)));
            out.caveat(
                title,
                &[
                    &units("the suite reported these tests FAILING — "),
                    join_with(failures, ", ").units(),
                    &units(&more),
                ],
            );
        }
        if m.budgets.visual_evidence_bounced == Some(true) {
            out.mark("visual-evidence bounce spent");
            out.caveat(
                title,
                &[&units(
                    "needed a second attempt to produce a captured frame",
                )],
            );
        }
        // The compiler's own answer. "Not measured" is printed, never omitted.
        if let Some(c) = &e.compile_verdict {
            if !c.ran {
                out.mark("compile NOT measured");
                let detail = c.detail.clone().unwrap_or_else(|| "no verifier".into());
                out.caveat(
                    title,
                    &[
                        &units("the project was never compiled at the delivery gate — "),
                        detail.units(),
                    ],
                );
            } else if let Some(refused) = &c.refused {
                // A REFUSED PROOF IS NOT A BROKEN TREE.
                out.mark("COMPILE PROOF REFUSED");
                out.caveat(
                    title,
                    &[&units("the compile proof was refused — "), refused.units()],
                );
            } else if !c.ok {
                let errors = c
                    .errors
                    .map_or_else(String::new, |x| format!(" ({} errors)", n(x)));
                out.mark(format!("DOES NOT COMPILE{errors}"));
                let detail = c.detail.clone().unwrap_or_else(|| "no detail".into());
                out.caveat(
                    title,
                    &[&units("the project did not compile — "), detail.units()],
                );
            } else {
                out.mark("compiles");
            }
        }
        // The artifact: built (path, size), failed, or NOT MEASURED.
        if let Some(b) = &e.build_verdict {
            if !b.ran {
                out.mark("player build NOT measured");
                let detail = b.detail.clone().unwrap_or_else(|| "no builder".into());
                out.caveat(
                    title,
                    &[
                        &units("no player was built at the delivery gate — "),
                        detail.units(),
                    ],
                );
            } else if b.ok != Some(true) {
                out.mark("PLAYER BUILD FAILED");
                let reasons = b.reasons.as_deref().unwrap_or_default();
                let mut why = semi(&reasons[..reasons.len().min(3)]);
                if why.is_empty() {
                    why = some_text(b.detail.as_ref())
                        .cloned()
                        .unwrap_or_else(|| "no reason recorded".into());
                }
                out.caveat(title, &[&units("the player build failed — "), why.units()]);
            } else {
                let unknown = JsString::from("?");
                let mb = number::to_fixed(b.size_bytes.unwrap_or(0.0) / (1024.0 * 1024.0), 1)?;
                let took = b.duration_ms.map_or_else(String::new, |ms| {
                    format!(", built in {} s", n(number::round(ms / 1000.0)))
                });
                out.mark(cat(&[
                    &units("delivery artifact: "),
                    b.artifact_path.as_ref().unwrap_or(&unknown).units(),
                    &units(" ("),
                    b.target.as_ref().unwrap_or(&unknown).units(),
                    &units(&format!(", {mb} MB{took})")),
                ]));
            }
        }
        if let Some(blind) = some_text(e.asset_sourcing_blind.as_ref()) {
            out.mark("asset sourcing BLIND");
            out.caveat(
                title,
                &[
                    &units("the Unity account link was dead, so the purchased library was unreachable — "),
                    blind.units(),
                    &units(" (run `strada unity-link`)"),
                ],
            );
        }
        if e.visual_evidence == Some(VisualEvidence::Observed) {
            out.mark("captured frame observed");
        }
        if e.visual_evidence == Some(VisualEvidence::NoneGateNotDemanded) {
            out.mark("no captured frame; visual gate NOT run");
            out.caveat(
                title,
                &[&units("no fresh captured frame was observed and the visual gate never ran — the sprint prompt never demanded a capture")],
            );
        }
        if e.visual_evidence == Some(VisualEvidence::NoneGateSpent) {
            out.mark("no captured frame after the bounce");
            out.caveat(
                title,
                &[&units(
                    "went green after its visual bounce with STILL no fresh captured frame",
                )],
            );
        }
        if m.budgets.no_work_bounced == Some(true) {
            out.mark("no-work bounce spent");
            out.caveat(title, &[&units("an attempt left the repository untouched")]);
        }
        // The scene-hygiene gate ran out of bounces and delivery went ahead.
        if let Some(unresolved) = some_text(e.scene_hygiene_unresolved.as_ref()) {
            out.mark("no entry scene");
            let spent = n(m.budgets.scene_hygiene_bounces.unwrap_or(0.0));
            out.caveat(
                title,
                &[
                    &units("delivered with NO scene a person can open — "),
                    unresolved.units(),
                    &units(&format!(
                        " (the scene-hygiene gate bounced it {spent}× and ran out of attempts)"
                    )),
                ],
            );
        }
        let narrowed = m.budgets.time_box_escalations.unwrap_or(0.0);
        if narrowed > 0.0 {
            out.mark(format!("scope narrowed ×{}", n(narrowed)));
            out.caveat(
                title,
                &[&units("ran past its time box and was narrowed to a smaller increment — remaining scope is in its final report")],
            );
        }
        if m.budgets.attempts > 1.0 {
            out.mark(format!("{} attempts", n(m.budgets.attempts)));
        }
        if m.status != MilestoneStatus::Green {
            out.mark(format!(
                "did NOT land green ({} attempts)",
                n(m.budgets.attempts)
            ));
            let gaps = coverage_gap_items(m);
            // A SPRINT THAT FAILED IS NOT ITS REQUIREMENT'S VERDICT.
            if e.coverage_closed == Some(true) {
                let named = if gaps.is_empty() {
                    Vec::new()
                } else {
                    [&units(": ")[..], semi(&gaps).units()].concat()
                };
                out.caveat(
                    title,
                    &[
                        &units(&format!(
                            "the sprint ended {}, and the evidence audit then found its requirement delivered",
                            m.status.as_str()
                        )),
                        &named,
                    ],
                );
            } else if !gaps.is_empty() {
                out.caveat(
                    title,
                    &[
                        &units(
                            "unclosed — the GDD items it was appended to close are NOT delivered: ",
                        ),
                        semi(&gaps).units(),
                    ],
                );
            } else {
                let cause = campaign
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "not recorded".into());
                out.caveat(
                    title,
                    &[
                        &units("unclosed — its scope is NOT delivered. Cause: "),
                        cause.units(),
                    ],
                );
            }
        }
        Ok(())
    }

    fn report_negative_controls(
        &self,
        campaign: &Campaign,
        lines: &mut Vec<JsString>,
        caveats: &mut Vec<JsString>,
    ) -> Result<(), Error> {
        let gdd = self.gdd_text_of(Some(campaign));
        let text = gdd.as_ref().map(JsString::to_string_lossy);
        let controls = run_negative_controls(
            &self.project_root,
            text.as_deref(),
            gdd_platform(gdd.clone())?.handheld,
            None,
        )?;
        lines.push("".into());
        lines.extend(describe_negative_controls(&controls));
        let silent: Vec<&str> = controls
            .iter()
            .filter(|c| c.skipped.is_none() && !c.fired)
            .map(|c| c.gate.as_str())
            .collect();
        if !silent.is_empty() {
            caveats.push(
                format!(
                    "{} gate(s) did NOT refuse this project when it was broken on purpose \
                     ({}) — their verdicts here prove less than they look",
                    silent.len(),
                    silent.join(", ")
                )
                .into(),
            );
        }
        Ok(())
    }

    /// Which scene a person opens, and what else is in the build.
    pub(crate) fn describe_entry_point(&self) -> Result<JsString, Error> {
        let report = assess_scene_hygiene(&self.project_root, &DefaultSceneHygieneIo)?;
        Ok(render_scene_hygiene(&report).into())
    }

    /// One line per producer dispatch this campaign's LAST sprint made.
    pub(crate) fn describe_receipts(&self, campaign: &Campaign) -> Vec<JsString> {
        let Some(ledger) = self.evidence_ledger.borrow().clone().flatten() else {
            return Vec::new();
        };
        let Some(milestone) = campaign.milestones.last() else {
            return Vec::new();
        };
        match ledger.for_milestone(&campaign.id, &milestone.spec.id) {
            Ok(rows) => {
                let skip = rows.len().saturating_sub(12);
                let mut shown: Vec<JsString> =
                    rows.iter().skip(skip).map(describe_ledger_row).collect();
                if skip > 0 {
                    shown.push(format!("+{skip} earlier dispatch(es) in this sprint").into());
                }
                shown
            }
            Err(error) => {
                warn(
                    "The evidence ledger could not be read",
                    [("error", error.to_string().into())],
                );
                Vec::new()
            }
        }
    }
}
