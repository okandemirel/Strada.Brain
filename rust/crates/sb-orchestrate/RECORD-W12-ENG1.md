- Start: Sat Jan  2 11:42:14 UTC 2027

# W12-ENG1: the missing engine cases

No product code changed: every item ends as a test added (or, for F277.3, a test repaired).
No recording and no new case showed a difference between the original and the port.

## Items

Test files are under `rust/crates/`. Each new test was seen to fail with the guarded code broken
(the break then undone).

| Id | Ended | Proof |
| --- | --- | --- |
| F3.27, F89.6 | test added | `sb-orchestrate/tests/ported_consensus_seats.rs`, 18 cases over the real `ProviderManager`; rows `sb-providers/W3-PRV2` 164-181 |
| F3.29, F233.1, W7-ENG1.7 | test added | `sb-orchestrate/tests/ported_recovery_delegation.rs`: metric row is a subtask of the looping run; a cancel stops the delegate. Real `DelegationManager` and metrics storage. Rows `sb-turn/W7-TURN2`, `sb-agent/W8-AG2` |
| F199.2 | test added | LRN-20b and r12 #9: `sb-orchestrate/tests/ported_run_learning_stage.rs`; the three step-DAG cases: `sb-app/tests/w12_eng1_step_graph.rs`; debit tripwire, second half: `sb-orchestrate/tests/ported_funnel_callers.rs` |
| F212.5, W10-WEB1.5, W7-ENG1.10 | test added | `sb-app/tests/w12_eng1_step_graph.rs`, three cases with the real decomposer; rows `sb-engine/W7-ENG1`, `sb-web/W10-WEB2` |
| F233.5 | test added | `sb-orchestrate/tests/ported_funnel_callers.rs`; rows `sb-engine/W7-ENG2` |
| F192.4 | test added / already closed | metric rows: the recovery cases above. `executeOptions`: already in `sb-engine/tests/ported_eng2_integration.rs` (rows `W7-ENG2`; the stale "left" rows of `W7-ENG1` and `W7-TURN2` now name it). "no playable level exists": `sb-turn` `w7t2_end_turn_not_delivered::lists_every_condition_when_more_than_one_is_outstanding` holds the case; the text in the original is its mocked guard's, and the report joins whatever the guard says (`sb-verify/src/agents/not_delivered_report.rs:18`) |
| F227.3 | test added | `fixtures/sb-orchestrate/W12-ENG1/record-supervisor-picks.ts`, 608 cases (`assignNodes` with the real selector, budget slices, `startDeadline`/`whileAskingAPerson`, `stopAfterDeadline`), replayed by `sb-orchestrate/tests/replay_supervisor_picks.rs`. A node's own time budget over a drawn turn pace is in the `dispatch` runs of `W8-SUP1` |
| F277.3 | test repaired | The wait is the write judge's real `git rev-parse` (`sb-verify/src/agents/write_judge.rs`, `git_keeps`): a child process the virtual clock does not see. `ported_delegation_chat_confirmation.rs` now runs on the real clock up to the question and in virtual time from it. Under 8 busy loops: 105 of 200 runs failed fully virtual, 0 of 300 now. The stretch up to the question is still on the real clock, under the 5 s budget |
| F277.4 | test added | `record-delegation-cancel.ts`, 8 cases (cancel and shutdown at the orchestrator's dispose and in the grace wait), replayed by `replay_delegation.rs::cancels_at_dispose_and_in_the_grace_wait_end_as_the_original_s_did` |
| F3.28 | test added | `sb-daemon/tests/w12_eng1_deploy_stopped.rs`; rows `sb-app/W10-CLI1` |

## Where a ported case differs in setup from its original

- The consensus cases live in `sb-orchestrate` (the item suggested `sb-engine`), to use the
  supervisor support already there. An unbuildable seat is a Claude keyed only as `anthropic`:
  a manager does not list an OpenAI seat it cannot build.
- The recovery cases do not spy on the delegation phase; they read the metric row and the run.
- `W8-DEL1/world.ts` gained two things for the new recorder: an exported `seam` and an answer
  that does not hear its abort (`deaf`). Its own recordings are unchanged.

## Independent check

Compared with the original on inputs the unit's recorders did not draw; no difference in product code.
All of it agreed, so it is not committed:

- Consensus: 254 scenarios of the real `ProviderManager` over a local sink (drawn chains, keys, strictness,
  refusals, empty answers, stalls, old failures, time between checks): reviewer, verdict, reason, usage,
  every request, and each seat's health.
- Picks, slices, deadlines: 3,308 cases with records, facts, a price ceiling, seats that are down, two
  rounds, unknown and later dependencies, caps of 0, above 1 and NaN, infinite and negative budgets,
  odd slot counts, deadlines and questions that end together.
- Delegation: 260 runs with a cancel or a shutdown at drawn seams and times, several calls at once.

A recorder whose stand-in clock orders timers by arming alone differs from both Node and the port when
two timers of different delays end in the same millisecond; the clock has to keep Node's lists.

Repaired, tests only:

- `ported_consensus_seats.rs`: pins the original's own values again: four requests for a 503 and one for a
  401, the chain's stamp `anthropic` (was compared by seat), the reviewer named `OpenAI`.
- `ported_recovery_delegation.rs`: a run that throws fails the case, as in the original.
- `w12_eng1_deploy_stopped.rs`: the heartbeat is started and stopped first and has the deploy trigger set,
  as in the original.
- `ported_funnel_callers.rs`: the scan stopped at a `#[cfg(test)] mod x;` line and missed calls after it;
  `a_call_after_a_test_module_kept_in_its_own_file_is_still_seen` holds it. It also failed clippy.

## Gates (Linux, Node 26.15.0, git 2.43.0)

Tested base: `71ef97b1`. `origin/feat/rust-next` gained 22 commits while the tests ran; they touch no
file of this unit and merge without conflict, so they were not merged again.

- `cargo fmt --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `npx vitest run` of `provider-key-literals` and `wall-clock-assertions`: 16 passed.
- `python3 ci/shard.py N 4`, passed at first: 3995, 4832, 4609, 4598. Shards 2 to 4: none failed.
- Shard 1 had four programs that failed twice:
  - `xtask` `wall_clock_assertions_test`: bounds on the clock in two new files of this unit. They now
    assert exact instants on the still clock; the program and both files pass when run again.
  - `xtask` `fix_guarded_rewrite_test` (3 tests), and with it `src/tests/fix-guarded.test.ts` (3 of 20): git here
    is older than 2.44.
  - `sb-app` `w10_back1` (20 differences of the stores) and `w10_cmp2_shadow` (212 differences): the
    same on a clean checkout of `71ef97b1`. Not caused by this unit; the reason on this machine was not
    found (its hostname is not it). In `w10_cmp2_shadow` the port's holder row reads
    `<owner-host> | <pid> | '<host>'` where the recorded one reads `'<host>' | <pid> | '<host>'`: the test's
    two maskings name the host column differently here. Its request differences are not explained by that.
- Both new recordings made again under load: identical.

- End: Sat Jan  2 14:45:27 UTC 2027
