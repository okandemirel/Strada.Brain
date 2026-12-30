- Start: Wed Dec 30 08:53:16 UTC 2026

## Files

Under `rust/crates/sb-orchestrate/src/supervisor/` (lines: TypeScript -> Rust).

| Module | TS | Rust |
| --- | --- | --- |
| capability_matcher | 330 | 345 |
| node_model_choice | 57 | 93 |
| node_scope | 30 | 28 |
| provider_assigner | 410 | 318 |
| required_evidence | 632 | 802 |
| result_aggregator | 422 | 350 |
| stopped_plan_summary | 152 | 243 |
| supervisor_brain/ (mod, pipeline, dag, resume, verification, telemetry, policy) | 1266 | 1761 |
| supervisor_dispatcher | 993 | 1040 |
| supervisor_verification | 348 | 564 |
| text (new: shared UTF-16 helpers) | - | 93 |

The liveness hub is `sb_agent::agents::liveness_hub`, taken by merging
`origin/claude/orchestrator-shell-rust-port-qkedxg`. No second copy.

## Changes to lower crates (additive)

- `sb-values`: `text_formatting::clip_flat`, used by the stopped-plan summary.
- `sb-contracts`: none in the end. The monitor fields this unit needs
  (`MonitorTaskUpdate.output`, `SupervisorComplete.blocked`) arrived with W10-WEB2
  on `feat/rust-next`, and its declarations are kept.
- `rust/Cargo.lock`.
- `sb-contracts` differs from `feat/rust-next` only by `WorkerUsageEvent.model`,
  which the W8-AG1 merge brings.

Outside this crate and not a lower one: a new test file,
`sb-acceptance/tests/ported_role_choice.rs`.

The merge of the W8-AG1 branch also brings that unit's unfinished work (the
liveness hub is what this unit needs of it); it is not on `feat/rust-next` yet, so
it arrives there with this branch unless W8-AG1 lands first.

## Left out and folded

Each proof was run again on this base; no product caller appeared.

| Item | Proof |
| --- | --- |
| `assignNode`, aggregator `verify`, `Semaphore.tryAcquire`, `requiredToolArguments`, `RequiredToolArgument`, `DeclaredEvidence.args` (W8-04) | `grep -rnwE "assignNode\|tryAcquire\|requiredToolArguments" src --include=*.ts` finds only definitions (and an unrelated Discord `tryAcquire`); no `.verify(` on a `ResultAggregator`; nothing reads `declaredEvidence().args` |
| Dispatcher transient retry, `TRANSIENT_PATTERNS`, `isTransientError`, `NodeTimeoutError.perNodeTimeout` (W8-05) | one attempt; a throw still becomes a failed result |
| `healthy`, `nearRateLimit`, `RATE_LIMIT_PENALTY` and the filter (W8-07) | named only in `provider-assigner.ts` (and a comment in `provider-health.ts`); `stage-supervisor.ts`, the one constructor, sets no `healthy` |
| `SupervisorBrain.abort`, `activeAbortControllers`, the internal signal and its merges (W8-12) | no product caller of `abort()`; cancel arrives in `context.signal`, which is passed on as it is |
| `clip` of the stopped-plan summary (W8-10) | folded into `clip_flat` |

## Where the shape differs without a difference in behaviour

- A node gets a snapshot of the goal tree taken at its start; the original shares
  one `Map`. The bridge reads only finished dependencies, which the snapshot has.
- The heartbeat around planning and around the resume check adds one promise level
  (`with_liveness_heartbeat` starts its work). The recorded traces do not show it.

## Await points

`await` below means the function yields where the original does.

| Function | Awaits, in order |
| --- | --- |
| `CapabilityMatcher::match_nodes` | per node `match_with_triage`, which awaits the triage call when there is one |
| `ResultAggregator::verify_with_report` | the verifier, once per sampled node, one after another |
| `create_supervisor_node_verifier` closure | `verify`; `verify` awaits the one provider call |
| `SupervisorDispatcher::dispatch` | semaphore `acquire` per node; `all(in_flight)` per wave; at the end a race of `all(abandoned)` with the grace delay |
| `Semaphore::acquire` | free slot: one tick (the caller's `await`). Queued: the released slot settles the returned promise through a reaction subscribed one microtask after the call, two ticks before the caller resumes |
| `run_node` / `execute_with_retry` | `execute_with_timeout` |
| `execute_with_timeout` | race of the node run, the time limit and the abort; on a lost node `kept_work` |
| `kept_work` | race of the node's settling with the grace delay |
| brain `run` / `abandon` | `pipeline`; on a throw the logger import tick |
| brain `pipeline` | activation report; planning; matching; assignment; plan report; dispatch; verification report; `verify_with_report` |
| `node_runner` | the injected `execute_node` |
| `resume_completed` | race of `verify_with_report` with the deadline |
| `with_verify_deadline` | race of the call with the deadline; the loser keeps running |
| telemetry `report_update` | the reporter, or one tick without one |

## Recorded cases

`rust/fixtures/sb-orchestrate/W8-SUP1/`:

- `record-run.ts` / `run.json`: 124 whole runs (start and end order, provider per
  node, events, verification, stored states, aggregated text, resume, deadline),
  replayed by `tests/replay_runs.rs`.
- `record-verify.ts` / `verify.json`: 151 cases of the verifier (reviewer asked,
  request text, billing, verdict) and of the verdict parser, replayed by
  `tests/replay_verify.rs`.

Both replays take other recordings through `SB_HELD_OUT`; the drivers draw from
`SB_SEED`.

## Existing tests

`rust/fixtures/sb-orchestrate/W8-SUP1/ported-tests.txt` has one line per original
case, ported or left with its reason, including rows earlier units left for these
sources. It also covers `provider-assigner-free-seats` and
`supervisor-triage-usage`. Four acceptance-writer cases of `role-choice` are in
`rust/crates/sb-acceptance/tests/ported_role_choice.rs`, a new file in a lower
crate. No case is platform-dependent.

## Independent check

Drawn runs and pure-function cases on inputs of the checker's own were compared on
both sides. Two differences were repaired, each with a test in
`tests/checked_against_the_original.rs`: when a node waiting for a slot launches,
and what an argument list says about an unfiltered run. Two unused items were
removed.

Not compared on inputs of its own: node model choice with real picks, run-budget
slices, the logger-not-initialised path, and the deadline helpers outside brain
runs. macOS has not been run.

## Gates (Linux, Node 26.15.0)

- `cargo fmt --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: 14159 passed, 1 failed, 13 ignored.
  The failure is `sb-budget`'s `no_file_outside_the_allowlist_calls_a_provider_directly`,
  in no file of this unit: `sb-engine/.../engine/review.rs` (fails the same way on
  `origin/feat/rust-next` itself), and `sb-agent/.../orchestrator/synthesis.rs` and
  `supervisor_admission.rs` (from the merged W8-AG1 branch).
- `npx vitest run src/tests/provider-key-literals.test.ts`: passed.
- Both recordings made twice under load (24 busy loops on 4 cores): identical.
- `origin/feat/rust-next` had no commit missing from this branch at the end.


- End: Wed Dec 30 11:59:04 UTC 2026
