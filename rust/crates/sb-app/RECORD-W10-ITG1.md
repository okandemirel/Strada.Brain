- Start: Thu Dec 31 06:49:28 UTC 2026

# W10-ITG1: tests that waited for the whole application, part 1

## What this unit is

Test cases that waited for the whole application: the 19 files of the unit, the cases earlier
units left for them, the `bootstrap-stages.test.ts` cases and the one case of
`model-selection-e2e.test.ts`. Every case and its Rust test is in
`rust/fixtures/sb-app/W10-ITG1/ported-tests.txt`. Many of the 19 files had been ported by earlier
units (W8-AG1, W8-AG2, W8-SUP1, W3-CH3, W10-BOOT3); their rows name those tests.

## Files and line counts

| New test file, rust/crates | lines |
| --- | ---: |
| sb-providers/tests/w10_itg1_providers.rs | 767 |
| sb-agent/tests/w10_itg1_hard_pinned.rs | 154 |
| sb-agent/tests/w10_itg1_integration.rs | 161 |
| sb-agent/tests/w10_itg1_tool_results.rs | 525 |
| sb-web/tests/w10_itg1_vault_ws.rs | 97 |
| sb-app/tests/w10_itg1_board.rs | 149 |
| sb-app/tests/w10_itg1_credential_bench.rs | 210 |
| sb-app/tests/w10_itg1_portal_identity.rs | 161 |
| sb-app/tests/w10_itg1_model_selection_e2e.rs | 1242 |
| sb-app/tests/w10_itg1_bootstrap_stages_agents.rs | 1211 |
| sb-app/tests/w10_itg1_bootstrap_stages_daemon.rs | 488 |
| sb-app/tests/w10_itg1_bootstrap_stages_providers.rs | 304 |
| sb-app/tests/w10_itg1_bootstrap_stages_report.rs | 317 |
| sb-app/tests/w10_itg1_bootstrap_stages_runtime.rs | 679 |
| sb-app/tests/w10_itg1_bootstrap_stages_services.rs | 362 |
| sb-app/tests/w10_itg1_bootstrap_stages_task.rs | 680 |
| sb-app/tests/w10_itg1_bootstrap_stages_support/ (mod.rs, dashboard.rs) | 131 |

No recorded case is committed: each ported case states its own expected values.

## Porting error found and fixed

The delegation stage did not give the provider router its tier router (`stage-agents.ts` calls
`providerRouter.setTierRouter`). Added: the call, `ProviderRouter::set_tier_router`,
`resolve_for_tier`, `get_escalation_tier`, `get_type_effective_tier`, the `TierRouterRef` trait
(sb-kernel) and its implementation for `TierRouter` (sb-orchestrate). Tested by
`w10_itg1_bootstrap_stages_agents.rs`.

## Changes to lower crates (additive)

- sb-kernel, sb-orchestrate: the porting error above.
- sb-agent: `Call::from_args`, taken out of `silent_stream` unchanged; the test hook
  `silent_stream_fallback_for_tests`.
- Test hooks only (`cfg(any(test, feature = "test-hooks"))`): sb-rt `shift_wall_clock` (field and
  reader), sb-verify, sb-tasks, sb-orchestrate agent manager, sb-learning, sb-web dashboard.
- sb-app: test hooks in the auto updater and stage finalization; dev-dependencies in Cargo.toml
  (serde_json, tempfile, sb-tasks, sb-rt with test-hooks, sb-testkit).

## Await points

No product async function is new and no product await point was added, removed or moved.
`Call::from_args` and the new router methods are synchronous; the tier router call sits between
synchronous statements of the delegation stage. The test hook `silent_stream_fallback_for_tests`
awaits the fallback once.

## Left out

Six cases of `slack/__tests__/app.test.ts` stay left, as W3-CH3 left them (its A5: `sendBlockMessage`,
`sendEphemeral`, `sendThreadReply` are not ported because nothing calls them; proof in
`rust/crates/sb-channels/RECORD-W3-CH3.md`). The teardown's explicit `factsDb.close()` of the model
selection case has no counterpart: the database thread closes it on drop.

## The merged branch of W10-BOOT2

`claude/rust-composition-root-avtnql` was merged at the start and twice more; its record had no
"End:" line at the last merge (tip fa2de374) and had none when this unit ended, though the
branch had moved on. Nothing of that unit was changed here. It ports some
`bootstrap-stages.test.ts` cases itself (`w10_boot2_stages.rs`); W12-APP2 kept the sets of this unit.

Rows other units left because `bootstrap.ts` was not ported, for files outside this unit
(W4-RET4, W4-REC1, W5-LRN3, W7-ENG1, W8-DEL2, W8-AGT4, W9-DMN3, W10-BOOT2, W10-BOOT3), are not
closed here.

## Independent check

A second writer compared both sides on about 550 inputs of its own (tool execution and result
tracking, hard-pinned seats, the fallback chain and credential bench, boot stages and tier routing)
and found no difference in the product code. It tightened assertions in five test files, among them
one test that wrote into the real home folder.

## Gates

Tested on d24025df, whose base on `feat/rust-next` is bde3a35a. `feat/rust-next` gained ten
commits (tip 6d6cf70c) while the gates ran; a trial merge showed no conflict, and they were not
merged or tested here. Node 26.15.0, git 2.43.0.

| Command | Result |
| --- | --- |
| cargo fmt --all -- --check | passes |
| cargo clippy --all-targets -- -D warnings | passes |
| python3 ci/shard.py 0 4 | 4529 passed, 0 failed |
| python3 ci/shard.py 1 4 | 4574 passed, 0 failed |
| python3 ci/shard.py 2 4 | 4065 passed; xtask fix_guarded_rewrite_test (3 tests) fails |
| python3 ci/shard.py 3 4 | 4296 passed, 0 failed |
| npx vitest run src/tests/provider-key-literals.test.ts | 3 passed |

The three xtask failures are the known ones of a git older than 2.44.

- End: Thu Dec 31 09:31:19 UTC 2026
