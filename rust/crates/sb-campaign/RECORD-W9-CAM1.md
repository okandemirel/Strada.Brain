# W9-CAM1 port record: intake, planner, attached design and the small campaign modules

- Start: Wed Dec 30 10:45:21 UTC 2026

## Files and line counts

| Original (src/campaign) | lines | Port (rust/crates/sb-campaign/src/campaign) | lines |
| --- | ---: | --- | ---: |
| campaign-intake.ts | 1199 | campaign_intake/{lexicon, scanner, clause_index, document_names, request, aim, design_select, mod}.rs | 1748 |
| campaign-planner.ts | 1410 | campaign_planner/{prompts, gdd_window, ladder, mod}.rs, gdd_coverage/{audit, evidence, mod}.rs | 1781 |
| campaign-attached-design.ts | 213 | campaign_attached_design.rs, _patterns.rs | 393 |
| campaign-budget-wait.ts | 70 | campaign_budget_wait.rs | 144 |
| campaign-caption.ts | 53 | campaign_caption.rs, _patterns.rs | 162 |
| campaign-delivery-order.ts | 96 | campaign_delivery_order.rs, _patterns.rs | 145 |
| delivery-failure-kinds.ts | 55 | delivery_failure_kinds.rs | 74 |
| index.ts | 8 | index.rs | 6 |
| phone-build.ts | 204 | phone_build.rs | 599 |
| supplied-gdd-path.ts | 22 | supplied_gdd_path.rs | 30 |

Beside them: mod.rs, lib.rs, error.rs, re.rs, units.rs; 5301 lines in src in all. The lexicon and the `_patterns.rs` files were generated from
the original's constants (`.source` and `.flags` as Node has them).

## Use of earlier units

`extractJsonObject`, `balancedJsonObjects`, `splitGddSections`, `windowGdd`, `requirementTokens`
are sb-values'; the campaign types, requirement identities, GDD scope, platform and device run are
sb-acceptance's; billing is sb-budget's; `BUDGET_WAIT_MARKER` is sb-tasks' (W8-TSK1's branch was
merged here at 60aa33571; it has not reached feat/rust-next, so this branch carries it. That branch's
later commits are not merged here).

Changed in a lower crate (additive): sb-values/campaign/campaign_planner.rs exports `stems_of` and
`REQUIREMENT_STOPWORDS`, and gains `structural_outline`, which shares its line filter with
`window_gdd`.

## Left out or folded

- [W9-11] `extractJsonObject` and the second outline line filter. `grep -n
  "extractJsonObject\|balancedJsonObjects\|structuralOutline\|DEFINITION_LINE_RE.test"
  src/campaign/campaign-planner.ts` shows one filter written twice (lines 196 and 225) and
  `extractJsonObject` (1382) a first-object reading of `balancedJsonObjects` (1319).
- [W9-15] `playthroughStale`: `grep -rn playthroughStale src` (without tests) gives its
  declaration and campaign-manager.ts:4776, which passes `false`.
- [W9-15] `CoverageIdentityOptions.identity`: `grep -rn "auditCoverage(" src` (without tests) gives
  one production caller (campaign-manager.ts:9121), which passes `identity: true`. The port always
  stamps. The replay of test cases that did not ask compares the requirements' text.
- [W9-15] `ScopeMeasurement.input` belongs to campaign-manager.ts, a later unit.
- [W9-15] index.ts lines 1 and 5-8: `grep -rn "campaign/index.js" src` shows only
  `CampaignManager`, `CampaignPlanner` and `CampaignStorage` taken. `CampaignManager` is not
  ported yet, so index.rs has the other two.

## Open items of earlier units

- Play-through scenarios on the typed milestone: closed before this unit (commit ef80528e6,
  "F3-DIFF 5"; `PlaythroughEvidence.scenarios`, sb-acceptance/tests/f3_diff_scenarios.rs, 28
  recorded cases).
- Key order under the verdict's `input_sha256`: the campaign does not compare that hash across
  rows or sides. `grep -rn "input_sha256\|inputSha256" src scripts` finds campaign-storage.ts only:
  it writes the hash and checks a row's own `input_json` against it. No order is carried.
- Cases left for these files: W6-ACC1's 17 planner cases and W3-CH2's shared-PDF case are run
  (ported-tests.txt), and so is W3-CH3's Slack case. The ported-tests.txt files and the W6-ACC4 and
  ACC5 records were searched for the exported names of these files; the cases that remain drive or
  ask CampaignManager.

## Await points

Each `await` of an async function of the original starts the call at once (`start`).

| Function | awaits, in order |
| --- | --- |
| plan_milestones | gdd_for_planning; per round (two at most) plan_once, and plan_once again when sections are unclaimed; after a failed round one `yield_now` (the dynamic import); plan_in_stages |
| plan_in_stages | the titles call; one call per title |
| gdd_for_planning | one call per section |
| plan_once, complete | one call |
| audit_coverage | one call, and a second when the reply is not JSON |
| resolve_coverage_gaps | one call |
| with_phone_build | nothing before the first build; `attempt` per platform |
| attempt | the simulator build, then the ordinary one when it named no SDK; or the ordinary one |
| ticketed_build | dispatch |

`with_phone_build` is not an `async fn`: what it writes to the milestone is written before the
future is first polled, and the future does not borrow the milestone. Intake, attached design,
caption, delivery order, budget wait and the rest await nothing.

For the manager's unit: the one pending re-check of a parked task is kept by the `Rc` of
`BudgetHold.tasks`, as the original keeps it by the object. Passing a new `Rc` each time re-arms on
every settle.

## Recorded and replayed (rust/fixtures/sb-campaign/W9-CAM1)

| Recorder | Fixture | Cases | What |
| --- | --- | ---: | --- |
| record-intake.ts | intake.json | 4855 | intents, probes, captions, names of invented messages (English, Turkish) |
| record-planner.ts | planner.json | 330 | prompts sent and plans parsed, broken replies, briefs, audit, resolve, predicates |
| record-modules.ts | modules.json | 981 | phone build, ticketed build, budget wait, failure kinds, docs path |
| capture.config.ts + capture.setup.ts | tests-*.json | | what the original's own tests asked and were answered |

phone-build.test.ts and the billing assertions of campaign-planner-usage.test.ts are written as
Rust tests (tests/phone_build.rs, tests/planner_usage.rs).

The phone build takes `process.platform` from its caller (`PhoneBuildContext.host`), and the
recorder pins it, so both sides say the same on every system. All recordings were made and
replayed on Linux; none was run on macOS.

## Independent check

A checker who had not written the port compared the ten files function by function and ran
held-out inputs of its own on both sides (about 9,500 intake and caption cases and 9,100 planner
cases a run, six runs each; about 1,100 module cases, four runs). Repaired: the coverage module
sat in a directory `.gitignore` names, so it was in no commit (now `gdd_coverage/`); suite words
were stemmed twice; a budget wait whose parked row has no number for a time armed a second
re-check. A throw while the staged ladder is measured now keeps the planning error, as the
original does; no input reaches it, so it has no test. Attachment names holding lone surrogates
cannot be held by the lower crate's `String`. Log lines are not replayed.

## Gates

On Linux, Node 26.15.0, after the last merge of feat/rust-next: `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings` and `cargo test` (14231 passed, 0 failed) pass for the
workspace, and provider-key-literals.test.ts passes. After the last repair to the phone build the
`sb-campaign` gates were run again. The recordings came out the same when made under load.

- End: Wed Dec 30 13:33:09 UTC 2026
