# W8-DEL1: delegation

- Start: Wed Dec 30 12:26:11 UTC 2026

## Files

| TypeScript (lines) | Rust, under `src/agents/` |
|---|---|
| `multi/delegation/capture-channel.ts` (34) | `multi/delegation/capture_channel.rs` |
| `delegation-brief.ts` (20) | `delegation_brief.rs` |
| `delegation-budget.ts` (81) | `delegation_budget.rs` |
| `delegation-log.ts` (324) | `delegation_log.rs` |
| `delegation-manager.ts` (1609) | `delegation_manager/`: `supervisor`, `admission`, `provider_resolver`, `sub_agent_providers`, `delegation_run`, `billing`, `lease_publication`, `escalation`; the error texts in `delegation_error.rs` |
| `delegation-tool.ts` (164) | `delegation_tool.rs` |
| `index.ts` (46) | `index.rs` |
| `swarm-tool.ts` (220) | `swarm_tool.rs` |
| `tier-resolution.ts` (368) | `tier_resolution.rs` (`blendedPrice`, `isNeverAutoSelected`, `parseTierSpec` are in `sb-providers`) |
| `tier-router.ts` (169) | `tier_router.rs` |
| `multi/agent-budget-tracker.ts` (256) | `multi/agent_budget_tracker.rs` |
| `multi/agent-registry.ts` (177) | `multi/agent_registry.rs` |
| `providers/selection/delegation-model-choice.ts` (86) | `providers/selection/delegation_model_choice.rs` |

The originals are 3554 lines; the Rust files of this unit, without their test modules, about 5100.

`SharedOrchestratorDeps` of `multi/agent-manager.ts` is a plain struct in
`multi/shared_orchestrator_deps.rs`. The manager itself takes the agent's budget cap as a closure.

The manager reaches the orchestrator through the trait `DelegateOrchestrator`
(`delegation_run.rs`), whose product implementation is `sb_agent`'s `Orchestrator`, made by
`orchestrator_factory()`. Its options name the collaborators the original reads from the process:
`env`, the provider dependencies, the provider preference database and the health registry.

## Left out

Each proof was run again on this branch.

- **W8-07**, the parts in this unit's files. The manager option `channel`: the only `channel:` the
  manager hands on is its own capture channel; `opts.channel` is never read.
  `TierDerivation.candidateCount` / `score`: `grep -rn "candidateCount" src` finds the declaration
  and the two places that fill it (`tier-resolution.ts:51,330,358`; the other hits are an
  unrelated local in `agentdb-retrieval.ts`). The depth parameter of `buildSubAgentTools` is
  `_currentDepth`, unused. The other items of W8-07 belong to files outside this unit.
- **W8-08** `getByParent`, `getActiveByParent` and their statements: the grep finds the two
  definitions only.
- **W8-09** `TierRouter.getTierMap` / `clearOverride`, `AgentRegistry.delete`: the greps find the
  definitions and no caller.
- **W8-15** `delegateAsync` and `DelegationMode` "async": only the manager names it; every `mode:`
  under `src/agents` that sets a delegation is `"sync"`.
- **W8-16** the `handleMessage` arm: `createAgentCorePort` is defined on every `Orchestrator`
  (`orchestrator.ts:6415`), so the probe at `delegation-manager.ts:874` is always true.

## Where the port is narrower than the original

- An `agents.status` text that is none of the three statuses reads as `stopped`; the original
  passes the text through.
- The usage sink of a sub-agent run drops an error of `recordCost`; in the original it would
  throw inside the sink.
- A lone surrogate in a type's `systemPrompt` is lost in the tool's description, and one inside an
  array argument is lost by `sb_js::template_string`.
- Tier derivation and the provider resolver sort with `sort_by`, which could order NaN prices
  otherwise than the original.

## Changes to lower crates (additive)

- `sb-contracts` `tool_core_interface.rs`: `ToolCategory::Delegation`, `ToolRiskLevel::Medium`.
- `sb-agent` `agents/orchestrator/mod.rs`: `VaultRegistry` is re-exported (`pub use`).
- `sb-workspace` `error.rs`: `Error::name` is `pub`.

## Await points

An `await f()` of the original is `start(f()).await`. Everything not listed is synchronous.

| Function | Awaits, in order |
|---|---|
| `delegate` | admission (synchronous), then `execute_with_escalation` |
| `execute_with_escalation` | `run_escalation` |
| `run_escalation` | the first `execute_single_delegation`; on an escalation, the second |
| `execute_single_delegation` | `attempt_run`; after a failure `write_failure`'s path; `release_or_keep`; the orchestrator's `dispose` (or one `yield_now` where there is none) |
| `attempt_run` | `acquire_lease`; `run_sub_agent`; on success `commit_workspace` |
| `run_sub_agent` | the race of the run and the abort; after an abort, the race of the run and the grace timer |
| `commit_workspace` | `lease.commit` |
| `release_or_keep` | `lease.release` and one turn, or one turn |
| `shutdown_and_report` | the race of every run's end and the deadline; `leases.dispose` (or one turn) |
| `shutdown` | `shutdown_and_report` |
| `DelegationTool::execute` | `delegate_given` |
| `SwarmTool::execute` | every runner, or the first that fails (`all_runners`); a runner awaits `delegate` per member |

## Durable writes of one delegation, in order

1. `delegation_log` insert, status `running`
2. the workspace lease is made
3. one `budget_entries` row per billed provider turn
4. the lease publishes its work (commit)
5. the terminal `delegation_log` update, guarded by `status = 'running'`
6. the lease is released (kept when its work was not published)

`tests/crash_delegation.rs` kills the port and the original at these writes and has each side
delegate again over what either left: the log and budget rows are the same. The comparison of
`daemon.db` is of those two tables; its schema is the storage's (`sb-records`, whose record names
the table it leaves out). The provider preference database is compared whole.

## Evidence

- `fixtures/sb-orchestrate/W8-DEL1/delegation.json`: whole delegations of the original
  (`record-delegation.ts`, `world.ts`), among them a cancel and a shutdown from inside the
  `started`, lease `acquire`, provider request, `commit`, `completed`, `failed` and lease `release`
  seams (not from inside the orchestrator's `dispose` or the grace wait after an abort); replayed by `tests/replay_delegation.rs`.
- `providers.json`: whole delegations over drawn deployments (`record-delegation-providers.ts`):
  credentials, configured and local providers, chain, prices, health, tier specs and overrides,
  model selection on and off, the caller's tree, a run's budget; and the delegation and swarm
  tools given a model's arguments, text or not. Same test file.
- `parts.json`: tier derivation, tier router, learned timeout, budget tracker, delegation log and
  the two tools over a scripted manager (`record-parts.ts`); `tests/replay_delegation_parts.rs`.
- Both recorders draw other and more cases under `SB_SEED`; `SB_HELD_OUT_DEL1` and
  `SB_HELD_OUT_DEL1_PARTS` name such a file to the tests.
- `agents.json`: the registry's rows and the tools' definitions; `tests/replay_agents.rs`.
- `ported-tests.txt`: every original case.

The crash run and the recorders need Node 26 on `PATH`. A refusal by a provider after a jump of
virtual time cannot be replayed (`sb-log` reads the machine's clock), so no recording draws a
delegation history together with a refusal.

`delegation-manager.test.ts` was not among the files to match by name. Only its concurrency slot
cases are ported (`delegation_manager/slot_tests.rs`); the behaviour of the manager is pinned by
the recordings.

## Base

The orchestrator's `createAgentCorePort`, `handleMessage` and `dispose` were first taken from a
merge of `origin/claude/orchestrator-shell-port-2-17ybxx` (W8-AG2). W8-AG2 is on `feat/rust-next`
since `523b165af`, which is merged here.

## Cases other units left

`accounting.run-budget.test.ts` (left by W7-ENG2) is closed here. Left where they are: the
`W8-AG1` cases that drive a whole turn belong to the orchestrator (W8-AG2), and the two
recovery-delegate cases of `W7-TURN2` (lines 20 and 21) are cases of the intervention pipeline,
whose remaining assertions need the metrics rows of a later unit.

## Checks

On the tree with `feat/rust-next` merged at `523b165af`: `cargo fmt --all --check`,
`cargo clippy --all-targets -- -D warnings`, `cargo test --no-fail-fast` (14937 passed, 0 failed)
and `vitest run src/tests/provider-key-literals.test.ts` pass. Built without debug info and
incremental output: with them the workspace's tests did not fit this machine's disk.

Under 50 busy loops on 4 cores, before the last two merges of the base: the four recordings of the
original came out byte for byte as committed, this crate's tests passed, the crash run passed
(2146 s) and the chat-confirmation tests passed 10 of 10 times. Not run on macOS.

One chat-confirmation case, the late yes (a 5 s budget, a 6 s answer), runs on the real clock:
under virtual time it failed now and then, and the wait that lets the clock jump was not found.

- End: Wed Dec 30 18:01:25 UTC 2026
