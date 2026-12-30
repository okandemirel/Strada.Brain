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
| supervisor_brain/ (mod, pipeline, dag, resume, verification, telemetry, policy) | 1266 | 1765 |
| supervisor_dispatcher | 993 | 1032 |
| supervisor_verification | 348 | 564 |
| text (new: shared UTF-16 helpers) | - | 93 |

The liveness hub is `sb_agent::agents::liveness_hub`, taken by merging
`origin/claude/orchestrator-shell-rust-port-qkedxg`. No second copy.

## Changes to lower crates (additive)

- `sb-values`: `text_formatting::clip_flat`, used by the stopped-plan summary.
- `sb-contracts`: `MonitorTaskUpdate.output` and `SupervisorComplete.blocked`
  (`dashboard/workspace_events.rs`). One constructor in
  `tests/workspace_events_test.rs` got `output: None`; no assertion changed.
- `rust/Cargo.lock`.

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
