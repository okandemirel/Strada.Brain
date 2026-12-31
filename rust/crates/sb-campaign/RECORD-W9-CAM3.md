# Port record: W9-CAM3 (campaign manager, part 2)

- Start: Wed Dec 30 21:07:08 UTC 2026

Ported: `src/campaign/campaign-manager.ts` lines 3054-5876 into
`sb_campaign::campaign::campaign_manager::settle` (the original is unchanged). No stub of the other
parts remains: `stubs_cam3.rs` is deleted.

## Files (lines at the time of writing)

| file (under `src/campaign/campaign_manager/`) | lines | what |
|---|---|---|
| `settle/reconcile.rs` | 971 | the task listener's work, the settle chain, draft and milestone reconciliation |
| `settle/verdict.rs` | 933 | what the delivery proofs decide, the report, the ending |
| `settle/final_gate.rs` | 780 | the last sprint's proofs |
| `settle/failure.rs` | 765 | a sprint that did not finish |
| `settle/completion.rs` | 677 | a sprint that reported completion |
| `settle/submit.rs` | 418 | submitting the current milestone |
| `settle/time_box.rs` | 367 | the time box |
| `settle/outcome.rs` | 332 | the entry of the milestone outcome |
| `settle/classify.rs` | 153 | how an outcome is read |
| `settle/common.rs`, `settle/mod.rs` | 76 | shared helpers, module lines |
| `tests_settle.rs` | 166 | replay of the recorded settles |
| `tests_held_out.rs` | 405 | replay of the checker's cases |

Fixtures: `rust/fixtures/sb-campaign/W9-CAM3/` (`make-settle-scenarios.py` writes
`settle-scenarios.json`; `record-settle.ts` records the original into `settle.json`; `ported-tests.txt`).
The recording runs the whole manager with only the outside world faked.

The crash matrix is part of `settle.json` (cases `killed after N writes: ...`): SQLite triggers refuse
every write of the campaign row after the Nth, the triggers are dropped, and a new manager takes up
the same stores. Original and port run the same steps and must show the same rows after each one.

## Independent check

A checker that did not write the port recorded 324 scenarios of its own (`make-held-out.py`,
`record-held-out.ts`, `held-out.json`) and read the port against the original. It repaired eight
differences in the key order of the stored milestones and one failed lineage read that was taken for
"no task" while a budget wait was set up; each repair has a case that fails without it. It corrected
one expected literal in `sb-acceptance/tests/codec_w6.rs` to the original's key order.

Not reached by any recorded case (compared by reading only): a queued stop outdated by a newer
generation, the ledger note told at settle, a look check that throws, a parked last sprint, a delivery
refused because the generation moved during the save, the catch arms around `getStatus` and the test
record, many `??` fallbacks, and the timing around the real asynchronous git calls (the replays run
git in step with their clock).

For `compileVerdict` and a device run's `note` the codec picks the key's place from the wording of the
stored text. A hand-edited milestone without `attempts` is read differently (the type requires it).
`timeBoxSplitFrom` and `acceptanceFile` are not written ([W6-22]); both recorders drop
`timeBoxSplitFrom` from the rows.

Not run on a Mac. Recording with the platform set to darwin, and through a linked temporary folder,
gave the same output.

## Changes outside this unit's files

- `sb-acceptance` (lower crate, additive): `PlaythroughEvidence` gained `unrunnable_here` and
  `missing_runner`; `campaign_storage/codec/evidence.rs` reads and writes `unrunnableHere` and
  `missingRunner` after `measuredAt`.
- `sb-campaign/Cargo.toml`: `sb-orchestrate` (`rust/Cargo.lock` with it).
- `manager.rs`: field `budget_tasks`. `mod.rs`: `stubs_cam3` removed. `delivery/mod.rs`:
  `pub(crate) use claims::Claims`. `scope_gate.rs`: `Clone` on `ReviewAsGate`.
- `tests_manager.rs`: the replay has a second mode that stands in for no part of the manager;
  `is_in_lineage` of its fake task system follows the parent chain. `tests_ported.rs`: the new field.
- From the independent check, in `sb-acceptance`, not additive (stored key order):
  `campaign_storage/codec/{evidence,merge,milestone}.rs`, and one expected literal in
  `tests/codec_w6.rs`.
- The branch of W9-CAM5 was merged here before that unit reached `feat/rust-next`.

## Left out, with the proof run again

- [W9-09] `land_cancelled_sprint` serves the inline landings. `sed -n
  '3006,3026p;3457,3471p;3768,3785p'` still shows the same state, `lastError`, `deliveryReported`,
  persist, `cancelLiveLineages` and message. The kept one stops when the save is refused and leaves a
  green milestone; the copies do not: those stay parameters.
- [W9-10] `pending_retry` serves the draft and the milestone deferral. The `grep` of the item still
  shows the paired definitions (3607 and 3888, 3614 and 3911, 3622 and 3919); the stored field and the
  log text differ and are parameters.
- [W9-16] in these lines: `rootOf` is `readable_lineage_root_of` (a lookup that throws answers nothing,
  unlike `lineageRootOf`), and the paused draft resume is `resume_paused`. The other items belong to
  other parts' lines.

## Kept as the original has it

- The list of missing delivery proofs is stored by reference and added to afterwards, so what is added
  later reaches the milestone's stored copy (`add_proof` in `verdict.rs`).

## Original test cases

`fixtures/sb-campaign/W9-CAM3/ported-tests.txt` lists the 748 cases earlier units left for these lines.
None was ported here: each drives the TypeScript manager and needs that driver written in Rust.

`mod.rs` still allows dead code. Without that line clippy names two functions, both in other parts'
files: `set_part3_others` (`part3_calls.rs`) and `get` (`scope_gate.rs`); nothing in `settle/`.

## Await points

Each line names, in order, the calls the function waits for (a call reached on several branches is
named once).

- `settle_completed` (`completion.rs`): `restore_acceptance`, `commit_milestone_work`, `ensure_acceptance`, `read_test_verdict`, `start_revision`, `measure_compile`, `block_uncompiled`, `measure_scope`, `apply_scope_verdict`, `past_acceptance_commits`, `deliver_final`, `advance_green`
- `start_revision` (`completion.rs`): `call_project_revision`
- `read_test_verdict` (`completion.rs`): `test_verdict_of`
- `test_verdict_of` (`completion.rs`): `tell`, `measure_delivery_suite`
- `block_uncompiled` (`completion.rs`): `call_on_milestone_outcome`
- `advance_green` (`completion.rs`): `tell`
- `settle_unfinished` (`failure.rs`): `escalate_if_past_time_box`, `move_to_next_gap`, `stop_or_revive`
- `move_to_next_gap` (`failure.rs`): `tell`
- `stop_or_revive` (`failure.rs`): `park_for_outage`, `deliver_partial`, `self_revive_implementation`, `report_and_record`
- `park_for_outage` (`failure.rs`): `tell`
- `deliver_partial` (`failure.rs`): `drain_queued_gaps`, `append_final_proof`, `run_pending_final`, `close_partial`
- `drain_queued_gaps` (`failure.rs`): `tell`
- `append_final_proof` (`failure.rs`): `tell`
- `run_pending_final` (`failure.rs`): `tell`
- `close_partial` (`failure.rs`): `open_requirements`, `review_outcome`, `delivery_report`, `report_and_record`
- `deliver_final` (`final_gate.rs`): `measure_delivery`, `judge_delivery`
- `measure_delivery` (`final_gate.rs`): `measure_build`, `measure_player_run`, `run_device_stage`, `start_revision`
- `on_milestone_outcome` (`outcome.rs`): `call_ensure_ledger`, `tell`, `settle_completed`, `settle_unfinished`
- `restore_acceptance` (`outcome.rs`): `restore_committed_acceptance`
- `submit_current_milestone` (`submit.rs`): none (a recorded stop is landed detached)
- `enqueue_settle` (`reconcile.rs`): the campaign's previous settle, or one yield when there is none;
  then the work
- `schedule_reconcile` (`reconcile.rs`): none itself; its timer enqueues
  `reconcile_milestone_after_settle`
- `handle_task_settled` (`reconcile.rs`): none
- `land_queued_stop` (`reconcile.rs`): `land_cancelled_sprint`
- `land_cancelled_sprint` (`reconcile.rs`): `tell`
- `after_write_back` (`reconcile.rs`): `sleep`
- `on_draft_settled` (`reconcile.rs`): `after_write_back`, `tell`
- `reconcile_draft_after_settle` (`reconcile.rs`): `land_draft_stop`, `call_on_draft_settled`, `tell`
- `on_milestone_settled` (`reconcile.rs`): `after_write_back`, `call_on_milestone_outcome`
- `reconcile_milestone_after_settle` (`reconcile.rs`): `land_cancelled_sprint`, `start_time_box`, `call_on_milestone_outcome`, `tell`
- `escalate_if_past_time_box` (`time_box.rs`): `time_box_exhausted`, `tell`
- `time_box_exhausted` (`time_box.rs`): `tell`, `park_milestone`, `self_revive_implementation`
- `judge_delivery` (`verdict.rs`): `judge_look`, `build_coverage_remediation`, `schedule_remediation`, `decide_delivery`
- `judge_look` (`verdict.rs`): `try_judge_look`
- `try_judge_look` (`verdict.rs`): `judge_visual_conformance` (inside the campaign's billing)
- `schedule_remediation` (`verdict.rs`): `tell`
- `decide_delivery` (`verdict.rs`): `open_requirements`, `start_revision`, `review_as_gate`, `fail_delivery`, `declare_delivered`
- `review_before_report` (`verdict.rs`): `review_outcome`
- `delivery_report` (`verdict.rs`): `build_delivery_report`
- `report_and_record` (`verdict.rs`): `tell`
- `delivery_evidence` (`verdict.rs`): `attach_delivery_evidence`
- `fail_delivery` (`verdict.rs`): `review_before_report`, `delivery_report`, `report_and_record`, `delivery_evidence`, `tell`
- `declare_delivered` (`verdict.rs`): `tell`, `review_before_report`, `delivery_report`, `report_and_record`, `delivery_evidence`

## Gates

Linux, Node 26.15.0, after `origin/feat/rust-next` at `ea3f56ec0` was merged:

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`, built without debug information (the session's disk does not hold the
  build with it): 16224 passed, 13 ignored, 3 failed. The three are in
  `xtask/tests/fix_guarded_rewrite_test.rs`, which says it needs git 2.44 or newer; this machine has
  2.43.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- `settle.json` (119 cases) and `held-out.json` (324 cases) recorded again under load (load average
  16): byte-identical.

- End: Thu Dec 31 02:23:18 UTC 2026
