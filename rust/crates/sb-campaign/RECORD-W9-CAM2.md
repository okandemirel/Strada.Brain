# Port record: W9-CAM2 (campaign manager, part 1)

- Start: Wed Dec 30 13:45:18 UTC 2026

Campaign manager, part 1 of 4: `campaign-manager.ts` lines 1-3053 and 10928-11460, as
`sb_campaign::campaign::campaign_manager`.

## Files

| file under `src/campaign/campaign_manager/` | lines |
| --- | --- |
| `commands.rs` | 1050 |
| `coverage.rs` | 136 |
| `gdd_repository.rs` | 373 |
| `intake_gate.rs` | 785 |
| `ledger_sync.rs` | 240 |
| `manager.rs` | 569 |
| `mod.rs` | 54 |
| `parts.rs` | 263 |
| `planning.rs` | 78 |
| `player_verification.rs` | 57 |
| `project_repo.rs` | 67 |
| `prompts.rs` | 36 |
| `report.rs` | 21 |
| `retry_policy.rs` | 68 |
| `revive_scheduler.rs` | 953 |
| `scope_service.rs` | 198 |
| `settle/classify.rs` | 153 |
| `settle/mod.rs` | 4 |
| `settle/time_box.rs` | 20 |
| `stubs_cam3.rs` | 56 |
| `stubs_cam4.rs` | 47 |
| `stubs_cam5.rs` | 74 |
| `tasks.rs` | 124 |
| `tests_manager.rs` | 1257 |
| `tests_modules.rs` | 576 |
| `tests_ported.rs` | 328 |
| `transition.rs` | 256 |

Fixtures: `rust/fixtures/sb-campaign/W9-CAM2/`.

- `record-manager.ts`, `make-scenarios.py`, `scenarios.json`, `manager.json`: 112 scenarios of the
  original manager with a real database, fake task system, planner and messenger, and the methods
  of the other parts replaced; replayed by `tests_manager.rs`.
- `make-ledger.ts`, `ledger.json`: a requirement ledger the original's `buildLedger` read from a small document, put into
  the scenarios that judge or waive rows.
- `record-modules.ts`, `modules.json`: 1474 calls of the string, ladder, ledger-row and document helpers, the last on real files and links (`probe.ts`
  exports private names from a copy under `rust/target/`); replayed by `tests_modules.rs`.
- `capture.config.ts`, `capture.setup.ts`, `tests-*.json`: what the original's own tests ask of the
  exported helpers.
- `ported-tests.txt`: every case of the original tests that import `campaign-manager.ts`.

Times in `manager.json` are offsets from the start of the scenario, and clock faces are masked: the
Rust clock is virtual and cannot be set. A timer is seen by when it fires, not by what it was armed
with, and because clock faces are masked the time zone they are written in is not compared.

## What parts 3 to 5 replace

`stubs_cam3.rs`, `stubs_cam4.rs`, `stubs_cam5.rs` panic. Each method named there must be added:

- W9-CAM3: `submit_current_milestone`, `enqueue_settle`, `handle_task_settled`, `on_draft_settled`,
  `on_milestone_outcome`.
- W9-CAM4: `project_revision`, `ensure_ledger`, `ensure_ledger_read`,
  `complete_ledger_pass_after_submit`, `ledger_options`.
- W9-CAM5: `amend_approved_gdd`, `gather_independent_review`, `build_delivery_report`,
  `find_newest_gdd_path`, `read_named_gdd`, `persist_supplied_gdd`, `record_campaign_history`
  (the stub already returns at once for a manager with no recorder).

`parts.rs` holds the `call_*` wrappers part 1 uses and, for tests only (`test-hooks`), the
`OtherParts` stand-in. Whoever removes the last stub removes the wrappers' stand-in branch, or keeps
it for the tests, and removes the `#![allow(dead_code)]` of `mod.rs`.

## Rules the later parts must keep

- A campaign is a `CampaignCell`. Read and write it inside `with`, never hold it across an await,
  and name a milestone by its id across calls.
- The stored ladder keeps each milestone's keys in the order the original first assigned them.
  A part that assigns keys a milestone may not have yet, in an order other than the codec's, calls
  `freeze_milestone_order` before and `order_milestone_keys` after (see
  `revive_scheduler::REVIVE_ASSIGNS`). A key the original assigns `undefined` belongs in the list too: it
  keeps its place for the next value. The submit of part 3 needs this (`startedAtMs` and
  `attemptStartedAtMs` come before `taskId`; the codec writes them after). Checked for part 1 only.
- A campaign built in memory and not yet read back has no stored ladder, and is written in the
  codec's order.

## Changes outside this unit's files

- `sb-acceptance`, `campaign_storage/repo.rs`, additive: `StoredCampaign::freeze_milestone_order`
  and `order_milestone_keys`.
- `sb-campaign`: `error.rs` additive mappings (`From<StorageError>`, `message`, `display_name`,
  `into_app`); `Cargo.toml` gains the crates used, `test-hooks`, and itself as a dev-dependency.

## One signature changed after the frame

`self_revive_implementation` takes the status as text: one caller passes `"over its time box"`,
which is no task status.

## Left out

`ScopeMeasurement.input` (line 630, W9-15). The interface is not exported, so only
`campaign-manager.ts` can read the field; `grep -n "\.input\b"` there shows one hit, at line 6571,
which reads a parameter of type `GreenInput`, and nothing destructures `input`. (`scope-report.ts`
reads an `input` of its own stored record, another type.)

## One implementation (W9-16)

`coverage_gap_of` answers the text of `coverage_requirement_of`; the draft task is cancelled by one
`cancel_draft_task`; the two lineage-root lookups share their walk and keep both outcomes
(`lineage_root_of` answers the id when the lookup throws, `readable_lineage_root_of` answers none).

## Await points

Each `await f()` of the original is `start(f()).await` or the await of the ported future, in the
original's order. An `async` method that awaits nothing is a `fn`.


`commands.rs`
- `try_handle_incoming`: try_handle_cancel, start, try_handle_approval, start, try_handle_amendment, start, try_handle_revive, start, start_from_intent, try_handle_incoming
- `start_from_intent`: tell, tell_chat, tell×3, tell_chat×2, tell, tell_chat×2, tell, tell_chat
- `try_handle_amendment`: tell_chat, tell
- `try_handle_approval`: approve_gate, tell×3
- `approve_gate`: tell×2
- `try_handle_revive`: start, tell_chat×2, reenter_approval_gate, start, tell, revive_at_current_milestone, start
- `try_handle_cancel`: tell_chat×2, tell
- `cancel_by_command`: try_handle_cancel, start
- `revive_by_command`: try_handle_revive, start
- `waive_by_command`: tell_chat×7, tell


`intake_gate.rs`
- `launch_detached`: plan_and_launch
- `arm_approval_expiry`: expire_approval_gate, start
- `expire_approval_gate`: tell
- `reenter_approval_gate`: reenter_confirm_gate, start, tell×2
- `reenter_confirm_gate`: tell×2
- `plan_and_launch`: reenter_approval_gate, start, plan_ladder, land_planning_failure
- `plan_ladder`: analyze_style, plan_milestones, for_campaign, call_ensure_ledger, tell
- `analyze_style`: yield_now, analyze, for_campaign
- `land_planning_failure`: tell×2
- `land_draft_stop`: tell


`manager.rs`
- `attach_events`: settled
- `dispose`: yield_now, probe
- `probe`: watched
- `deliver`: start


`revive_scheduler.rs`
- `self_revive_implementation`: tell
- `revive_at_current_milestone`: tell, call_complete_ledger_pass_after_submit
- `schedule_auto_revive`: auto_revive
- `auto_revive`: reenter_approval_gate, start, tell, revive_at_current_milestone, start
- `resume_active`: resume_one, start, call_gather_independent_review, tell
- `resume_one`: resume_working, reenter_approval_gate, start
- `resume_working`: land_recorded_stop, start, land_draft_stop, start, call_on_draft_settled, call_on_milestone_outcome×2


`transition.rs`
- `land_recorded_stop`: tell

- End: Wed Dec 30 18:10:16 UTC 2026
