//! `src/campaign/acceptance-in-prompt.test.ts`: every submit in shadow and on mode carries the
//! rows the milestone owns, verbatim, with their checks and last results.

use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::codec::decode_ledger;
use sb_acceptance::campaign::gdd_scope::measure_gdd_scope;
use sb_acceptance::campaign::model::{Campaign, CampaignState};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};

use super::super::commands::CampaignContext;
use crate::campaign::campaign_planner::{CampaignPlanner, planner_system};

use super::{
    CampaignCell, CampaignManager, Rig, cell, js, matches, milestone, plan, run_test, wait_for,
};

const OPEN: &str = "<<ACCEPTANCE — GDD rules this sprint is judged on>>";
const CLOSE: &str = "<</ACCEPTANCE>>";

fn quoted(text: &str) -> String {
    sb_js::json::stringify(&Value::from(text)).unwrap()
}

fn sha() -> String {
    "a".repeat(64)
}

/// `row({ rid, text, ... })`: the default row with `extra` members (JSON, leading commas) over it.
fn row(rid: &str, text: &str, extra: &[(&str, &str)]) -> String {
    let mut members = vec![
        ("rid".to_owned(), quoted(rid)),
        ("encoded".to_owned(), quoted(text)),
        ("text".to_owned(), quoted(text)),
        ("section".to_owned(), quoted("21.3 Firing rules")),
        ("line".to_owned(), "10".to_owned()),
        (
            "span".to_owned(),
            format!("{{\"start\":0,\"end\":{}}}", sb_js::len16(text)),
        ),
        ("kind".to_owned(), quoted("rule")),
        ("source".to_owned(), quoted("extracted")),
        ("ownership".to_owned(), "[]".to_owned()),
        ("status".to_owned(), quoted("open")),
        ("checks".to_owned(), "[]".to_owned()),
        ("gddSha256".to_owned(), quoted(&sha())),
        ("gddRevision".to_owned(), "1".to_owned()),
    ];
    for (key, value) in extra {
        match members.iter_mut().find(|(k, _)| k == key) {
            Some(member) => member.1 = (*value).to_owned(),
            None => members.push(((*key).to_owned(), (*value).to_owned())),
        }
    }
    let members: Vec<String> = members
        .iter()
        .map(|(k, v)| format!("{}:{v}", quoted(k)))
        .collect();
    format!("{{{}}}", members.join(","))
}

fn ledger(rows: &[String]) -> sb_acceptance::campaign::scope_types::RequirementLedger {
    let text = format!(
        r#"{{"version":1,"gddSha256":"{}","gddRevision":1,"extractedAtMs":1,"rows":[{}],"overflow":{{"count":0,"sections":[]}},"numberingGaps":[],"llmAdded":0}}"#,
        sha(),
        rows.join(",")
    );
    decode_ledger(&sb_js::json::parse(&text).unwrap())
}

fn sprint_prompt(id: &str) -> String {
    format!("Build sprint {id}. Compile green, PlayMode green.")
}

fn sprint(id: &str, extra: &str) -> sb_acceptance::campaign::model::CampaignMilestone {
    milestone(&format!(
        r#"{{"id":"{id}","title":"Sprint {id}","prompt":{},"status":"pending","attempts":0{extra}}}"#,
        quoted(&sprint_prompt(id))
    ))
}

fn with_requirements(ids: &[&str]) -> String {
    let ids: Vec<String> = ids.iter().map(|i| quoted(i)).collect();
    format!(",\"requirementIds\":[{}]", ids.join(","))
}

struct Harness {
    rig: Rig,
    manager: Rc<CampaignManager>,
    made: std::cell::Cell<usize>,
}

fn harness(mode: ScopeGateMode) -> Harness {
    let rig = Rig::new("");
    let mut options = rig.options();
    options.scope_gate_mode = Some(mode);
    let manager = CampaignManager::new(options);
    Harness {
        rig,
        manager,
        made: std::cell::Cell::new(0),
    }
}

impl Harness {
    /// `campaignWith(storage, dir, over)`: saved.
    fn campaign(&self, over: impl FnOnce(&mut Campaign)) -> Campaign {
        self.made.set(self.made.get() + 1);
        let id = format!("campaign_w10_{}", self.made.get());
        let mut campaign = self.rig.campaign(&id, CampaignState::Executing);
        campaign.user_id = "u1".into();
        campaign.milestones = vec![sprint("m1", ""), sprint("m2", ""), sprint("m3", "")];
        campaign.gdd_text = Some(js(
            "# Glassworks GDD\n## 21.3 Firing rules\nA kiln cools for a full night before it is opened.\n",
        ));
        over(&mut campaign);
        self.rig.save(&campaign);
        campaign
    }

    fn submit(&self, campaign: &Campaign) -> String {
        self.submit_held(&cell(campaign.clone()))
    }

    /// Submits the copy the caller holds: what one submit leaves in it, the next one sees.
    fn submit_held(&self, held: &CampaignCell) -> String {
        self.manager
            .submit_current_milestone(held, Some(false))
            .unwrap();
        let tasks = &self.rig.tasks;
        match tasks.submitted() {
            0 => String::new(),
            n => tasks.prompt(n - 1),
        }
    }
}

fn block_of(prompt: &str) -> String {
    let Some((_, rest)) = prompt.split_once(OPEN) else {
        return String::new();
    };
    match rest.split_once(CLOSE) {
        Some((inside, _)) => format!("{OPEN}{inside}{CLOSE}"),
        None => format!("{OPEN}{rest}"),
    }
}

fn blocks(prompt: &str) -> usize {
    prompt.split(OPEN).count()
}

const COOLS: &str = "A kiln cools for a full night before it is opened.";

#[test]
fn shows_each_owned_row_in_the_gdds_own_words_with_its_test_and_its_last_result() {
    run_test(async {
        let long_failure = format!(
            "Expected: True But was: False. {}TAIL-OF-THE-MESSAGE",
            "The kiln was opened at dusk, before the night had passed; ".repeat(8)
        );
        let h = harness(ScopeGateMode::Shadow);
        let owned = row(
            "req-1-aaaaaaaa",
            "A kiln cools for a full night before it is opened; opening it sooner cracks the glass.",
            &[
                ("label", "\"K-4\""),
                ("line", "214"),
                ("owner", "\"m1\""),
                (
                    "checks",
                    r#"[{"kind":"test","testName":"Strada.Acceptance.M1.Acceptance_M1.R1_aaaaaa","path":"Assets/StradaAcceptance/M1/Acceptance_M1.cs","bodySha":"b"}]"#,
                ),
                (
                    "last",
                    &format!(
                        r#"{{"revision":"1a2b3c4d5e6f","atMs":1,"outcome":"fail","detail":{}}}"#,
                        quoted(&long_failure)
                    ),
                ),
            ],
        );
        // Listed by the milestone, owner not stamped yet: still this sprint's.
        let listed = row(
            "req-2-bbbbbbbb",
            "Each piece is signed by the glassblower who shaped it.",
            &[("line", "220")],
        );
        let elsewhere = row(
            "req-3-cccccccc",
            "OTHER MILESTONE ROW",
            &[("owner", "\"m2\"")],
        );
        let aspiration = row(
            "req-4-dddddddd",
            "Visitors should leave the showroom smiling.",
            &[("owner", "\"m1\""), ("kind", "\"aspiration\"")],
        );
        let excluded = row(
            "req-5-eeeeeeee",
            "EXCLUDED BY THE PLAN",
            &[("owner", "\"m1\""), ("status", "\"excluded\"")],
        );
        let campaign = h.campaign(|c| {
            c.gdd_path = Some("docs/GlassworksDesign.md".into());
            c.requirements = Some(ledger(&[owned, listed, elsewhere, aspiration, excluded]));
            c.milestones = vec![
                sprint(
                    "m1",
                    &with_requirements(&["req-1-aaaaaaaa", "req-2-bbbbbbbb"]),
                ),
                sprint("m2", ""),
                sprint("m3", ""),
            ];
        });

        let prompt = h.submit(&campaign);
        let block = block_of(&prompt);

        assert!(prompt.starts_with(&sprint_prompt("m1")));
        assert_eq!(blocks(&prompt), 2);
        assert!(block.ends_with(CLOSE));
        // The row, verbatim, where the GDD has it.
        assert!(block.contains(
            "\"A kiln cools for a full night before it is opened; opening it sooner cracks the glass.\""
        ));
        assert!(block.contains("K-4"));
        assert!(block.contains("21.3 Firing rules"));
        assert!(block.contains("GDD line 214"));
        assert!(block.contains("Each piece is signed by the glassblower who shaped it."));
        // Its system check and what that check last said, clipped to 200 characters.
        assert!(block.contains("Strada.Acceptance.M1.Acceptance_M1.R1_aaaaaa"));
        assert!(block.contains("fail on 1a2b3c4d"));
        assert!(block.contains("Expected: True But was: False."));
        assert!(!block.contains("TAIL-OF-THE-MESSAGE"));
        assert!(block.contains("not measured yet"));
        // Rows the sprint is not judged on stay out.
        assert!(!block.contains("OTHER MILESTONE ROW"));
        assert!(!block.contains("leave the showroom smiling"));
        assert!(!block.contains("EXCLUDED BY THE PLAN"));
        // The rules of the folder and of the verdict.
        assert!(block.contains("Assets/StradaAcceptance"));
        assert!(matches(&block, "read-only", "i"));
        assert!(matches(&block, "system-owned", "i"));
        assert!(matches(&block, "your own tests do not close rows", "i"));
        assert!(block.contains("ACCEPTANCE DISPUTE <test name or row id>: <why>"));
        // Nothing in it arms an evidence demand the supervisor reads from the task prompt.
        assert!(!matches(
            &block,
            "unity_|STRADA-REQUIRED-EVIDENCE|captur",
            "i"
        ));
    });
}

fn owned_k4() -> String {
    row(
        "req-1-aaaaaaaa",
        COOLS,
        &[("label", "\"K-4\""), ("line", "214"), ("owner", "\"m1\"")],
    )
}

#[test]
fn a_text_only_campaigns_rows_are_quoted_never_located_in_a_file() {
    run_test(async {
        let h = harness(ScopeGateMode::On);
        let rows = |c: &mut Campaign| {
            c.requirements = Some(ledger(&[owned_k4()]));
            c.milestones = vec![
                sprint("m1", &with_requirements(&["req-1-aaaaaaaa"])),
                sprint("m2", ""),
                sprint("m3", ""),
            ];
        };
        let text_only = h.campaign(rows);
        let block = block_of(&h.submit(&text_only));
        assert!(block.contains("\"A kiln cools for a full night before it is opened.\""));
        assert!(block.contains("21.3 Firing rules"));
        assert!(!block.contains("line 214"));
        assert!(block.contains("campaign's GDD is not saved in the project, so no file holds it"));
        assert!(block.contains("do not look for one"));

        let saved = h.campaign(|c| {
            rows(c);
            c.gdd_path = Some("docs/GlassworksDesign.md".into());
        });
        let saved_block = block_of(&h.submit(&saved));
        assert!(saved_block.contains("GDD line 214"));
        assert!(!saved_block.contains("not saved in the project"));
    });
}

#[test]
fn an_unbound_row_names_what_the_sprint_has_to_expose() {
    run_test(async {
        let h = harness(ScopeGateMode::On);
        let campaign = h.campaign(|c| {
            c.requirements = Some(ledger(&[row(
                "req-1-aaaaaaaa",
                COOLS,
                &[("owner", "\"m1\"")],
            )]));
            let verdict = r#","scopeVerdict":{"green":false,"state":"check-fault","revision":"r1","reasons":[{"reasonClass":"check-fault","code":"row-unbound","detail":"the cooling hours left on a kiln","rid":"req-1-aaaaaaaa"}],"atMs":1,"mode":"on"}"#;
            c.milestones = vec![
                sprint(
                    "m1",
                    &format!("{}{verdict}", with_requirements(&["req-1-aaaaaaaa"])),
                ),
                sprint("m2", ""),
                sprint("m3", ""),
            ];
        });
        assert!(
            block_of(&h.submit(&campaign)).contains("expose: the cooling hours left on a kiln")
        );
    });
}

fn one_owned_row(c: &mut Campaign) {
    c.requirements = Some(ledger(&[row(
        "req-1-aaaaaaaa",
        COOLS,
        &[("owner", "\"m1\"")],
    )]));
    c.milestones = vec![
        sprint("m1", &with_requirements(&["req-1-aaaaaaaa"])),
        sprint("m2", ""),
        sprint("m3", ""),
    ];
}

#[test]
fn two_submits_leave_one_block_and_the_stored_milestone_prompt_carries_none() {
    run_test(async {
        let h = harness(ScopeGateMode::Shadow);
        let campaign = h.campaign(one_owned_row);
        let held = cell(campaign.clone());
        h.submit_held(&held);
        let second = h.submit_held(&held);
        assert_eq!(h.rig.tasks.submitted(), 2);
        assert_eq!(blocks(&second), 2);
        assert!(
            !h.rig.get(&campaign.id).milestones[0]
                .spec
                .prompt
                .to_string_lossy()
                .contains(OPEN)
        );
    });
}

#[test]
fn holds_its_size_cap_and_names_the_rows_past_it_by_id() {
    run_test(async {
        let h = harness(ScopeGateMode::On);
        let texts: Vec<String> = (0..120)
            .map(|i| {
                format!(
                    "Row {i} of the rules: {}end {i}.",
                    "the furnace keeps its heat while the glass is drawn and shaped, ".repeat(5)
                )
            })
            .collect();
        let rids: Vec<String> = (0..120).map(|i| format!("req-{i}-{i:08}")).collect();
        let rows: Vec<String> = (0..120)
            .map(|i| {
                row(
                    &rids[i],
                    &texts[i],
                    &[
                        ("label", &format!("\"FR-{i}\"")),
                        ("line", &format!("{}", 100 + i)),
                        ("owner", "\"m1\""),
                    ],
                )
            })
            .collect();
        let campaign = h.campaign(|c| {
            c.requirements = Some(ledger(&rows));
            let ids: Vec<&str> = rids.iter().map(String::as_str).collect();
            c.milestones = vec![
                sprint("m1", &with_requirements(&ids)),
                sprint("m2", ""),
                sprint("m3", ""),
            ];
        });
        let block = block_of(&h.submit(&campaign));
        assert!(!block.is_empty());
        assert!(sb_js::len16(&block) <= 6_000);
        assert!(block.ends_with(CLOSE));
        let shown = texts.iter().filter(|t| block.contains(t.as_str())).count();
        assert!(shown > 0);
        assert!(shown < rows.len());
        // The first row past the cap is named, and the count of the rest is said.
        assert!(block.contains(&format!("FR-{shown},")));
        assert!(block.contains(&format!("{} more row(s)", rows.len() - shown)));
    });
}

#[test]
fn no_ledger_no_block() {
    run_test(async {
        let h = harness(ScopeGateMode::On);
        let campaign = h.campaign(|_| {});
        let prompt = h.submit(&campaign);
        assert!(!prompt.contains(OPEN));
        assert_eq!(prompt, sprint_prompt("m1"));
    });
}

#[test]
fn with_the_gate_off_the_sprint_is_submitted_with_exactly_the_prompt_it_had() {
    run_test(async {
        let h = harness(ScopeGateMode::Off);
        let campaign = h.campaign(one_owned_row);
        assert_eq!(h.submit(&campaign), sprint_prompt("m1"));
    });
}

const GDD: &str =
    "# Glassworks\n## 1. Kilns\nFire the glass.\n## 2. Workshops\nThere are 12 workshops.\n";
const BAR_OFF: &str = "the relevant PlayMode tests green and UNFILTERED, a captured frame";
const BAR_ON: &str = "the relevant PlayMode tests green and UNFILTERED, the campaign's acceptance checks for this milestone's GDD rows pass \
     (Assets/StradaAcceptance, system-owned), a captured frame";

fn system(mode: ScopeGateMode) -> String {
    let scope = measure_gdd_scope(GDD).unwrap();
    planner_system(&scope, true, mode)
}

#[test]
fn no_longer_claims_the_sprint_is_measured_against_its_deliverables() {
    for mode in [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On] {
        let text = system(mode);
        assert!(text.contains(
            "- Every milestone returns \"deliverables\": the concrete things it leaves behind (scenes, prefabs, systems, screens, clips, data).\n"
        ));
        assert!(!text.contains("measured against them"));
    }
}

#[test]
fn adds_the_acceptance_checks_to_the_verification_bar_only_while_the_gate_runs() {
    let off = system(ScopeGateMode::Off);
    assert!(off.contains(BAR_OFF));
    assert!(!off.contains("StradaAcceptance"));
    for mode in [ScopeGateMode::Shadow, ScopeGateMode::On] {
        // Exactly one phrase apart: nothing else in the planner changes with the mode.
        assert_eq!(system(mode), off.replacen(BAR_OFF, BAR_ON, 1));
    }
}

struct Ladder(std::cell::RefCell<Vec<String>>, String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Ladder {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        system: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.0.borrow_mut().push(system.to_string_lossy());
        Ok(ProviderResponse {
            text: js(&self.1),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[test]
fn plan_milestones_plans_with_the_mode_it_is_given() {
    run_test(async {
        let ladder = r#"{"milestones":[{"title":"Milestone 1 — Kilns","prompt":"Build the kilns end to end, compile green, capture a frame.","coveredSections":["1. Kilns"],"deliverables":[]},{"title":"Milestone 2 — Workshops","prompt":"Build the twelve workshops end to end, compile green, capture a frame.","coveredSections":["2. Workshops"],"deliverables":[]}],"excluded":[]}"#;
        let provider = Rc::new(Ladder(Default::default(), ladder.to_owned()));
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let planner = CampaignPlanner::new(Some(provider.clone()), None, health);
        planner
            .plan_milestones(
                &js(GDD),
                Some(&js("docs/GDD.md")),
                None,
                Some(ScopeGateMode::Shadow),
            )
            .await
            .unwrap();
        assert!(provider.0.borrow()[0].contains(BAR_ON));
    });
}

#[test]
fn the_campaign_plans_with_its_own_gate_mode() {
    run_test(async {
        let h = harness(ScopeGateMode::Shadow);
        h.rig.planner.ladder.borrow_mut().ladder.milestones.extend([
            plan("Milestone 1 — Kilns", "Build the kilns, compile green."),
            plan(
                "Milestone 2 — Delivery",
                "Deliver the game, full suite green.",
            ),
        ]);
        let ctx = CampaignContext {
            chat_id: "chat-1".into(),
            channel_type: "cli".into(),
            user_id: "u1".into(),
            conversation_id: None,
        };
        h.manager.start_from_gdd(&ctx, &js(GDD), None).unwrap();
        let planner = h.rig.planner.clone();
        wait_for("the plan", || !planner.plan_gates.borrow().is_empty()).await;
        assert_eq!(planner.plan_gates.borrow()[0], Some(ScopeGateMode::Shadow));
        // The launch goes on: it has ended once the first sprint is submitted.
        let tasks = h.rig.tasks.clone();
        wait_for("the first sprint", || tasks.submitted() == 1).await;
        h.manager.dispose().unwrap().await;
    });
}
