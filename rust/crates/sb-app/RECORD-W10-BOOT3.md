- Start: Thu Dec 31 00:03:00 UTC 2026

# W10-BOOT3: boot stages II

## Files

| Original (`src/core/`) | Rust (`src/core/`) |
|---|---|
| `bootstrap-stages/stage-runtime.ts` | `bootstrap_stages/stage_runtime/{runtime_state,task_runtime,campaign_wiring,guardian_wiring,tools,text}.rs`, `evidence/{verdicts,player_artifact}.rs` |
| `bootstrap-stages/stage-agents.ts` | `bootstrap_stages/stage_agents.rs` |
| `bootstrap-stages/stage-daemon.ts` | `bootstrap_stages/stage_daemon.rs` |
| `bootstrap-stages/stage-finalization.ts` | `bootstrap_stages/stage_finalization.rs`, `stage_finalization/dashboard_views.rs` |
| `bootstrap-stages/device-installer.ts` | `bootstrap_stages/device_installer.rs`, `device_installer/owner_limits.rs` |
| `bootstrap-stages/producer-receipt-text.ts` | `bootstrap_stages/producer_receipt_text.rs` |
| `gate-liveness.ts` | `gate_liveness.rs` |
| (none) | `budget_storage.rs`: the budget manager's storage and bus traits over the real `DaemonStorage` and daemon bus; no earlier unit wrote them |

`PlayerRunSpec` is `sb_contracts`'. W9-DMN4 is on the base and is wired: deploy trigger, approval
bridge, readiness checker and deployment executor.

## Left out, with proof

- The "Config has no campaign section" warning of the task stage: `Config.campaign` is not optional.
- The catch around "Real-tree guardian disabled": nothing in the Rust construction can fail.
- The "unknown trigger type" warning of the daemon stage: the parsed trigger type is an enum.
- `createChecklistTrigger`: the dependency was already dropped by W10-BOOT1 (its record, W10-19).
- `providerRouter.setTierRouter` in the delegation stage: left to this unit to drop by the
  record of W5-KRN2, item W5-20.
- The dashboard's `switchProfile`: the loader's port does not have it (W6-03); no route calls it.
- The dashboard adapters' fallbacks for an unknown workload, preset or selection mode are not
  reachable: the routes accept only the known names.
- `maxProviders` of the consensus settings: the kernel's configuration has no such member.

## Differences the types make

- The dashboard's router, candidate and agent records are written with their members in the order
  of the original's interfaces; a typed record keeps no insertion order.
- The gate probe's PNG fixtures are compressed by another deflate than Node's. They are read back
  by the probe and removed; no byte of them is kept.

## Changes to other crates (all additive)

- `sb-toolset`: `ToolRegistry::replace_tool_object`, `ToolRegistry::on_metadata`.
- `sb-agent`: `Orchestrator::replace_tool_object`.
- `sb-learning`: `RuntimeArtifactManager::shared`, the artifact repository's `shared`; its activity
  log is held in an `Rc`.
- `sb-campaign`: `Error::into_app` is public.
- `sb-unity`: `assets_local::with_var`, the gate probe's assignment to `process.env`.
- `sb-app`: dependencies `flate2`, `getrandom`, `sb-agent`, `sb-campaign`, `sb-codeintel`,
  `sb-unity`, `sb-workspace`.

Not additive: `sb-orchestrate`'s `AgentBudgetCap` answers a `Result`. A cap that cannot be read
refuses the delegation, as the original's throw does.

## Compared by the checker

`heldout.ts` draws tool answers, player artifacts, the guardian's rungs, the installer and the
owner's limits over a fake registry, and heartbeat files; `record-finalization.ts` draws starts of
the channel. `SB_SEED` draws others. An error text that a cut leaves with half a surrogate pair
holds U+FFFD in Rust, whose error texts are UTF-8.

`w10_boot3_daemon_heartbeat.rs` starts the daemon stage on the real collaborators: the two cases
of `src/core/bootstrap-stages.test.ts` about it. That file's other cases are not ported one by one.

## W10-BOOT1 types repaired to fit the collaborators (`bootstrap_stages_types.rs`)

The stubs did not fit the ported classes these stages build. `SharedIdentity` is
`Rc<RefCell<IdentityStateManager>>` (`stage_goals.rs` follows); `create_instinct_retriever` takes
the outcome hook; `create_dm_policy` takes nothing; the daemon event bus is `sb_rt::Bus`; the
project scope fingerprint is a `JsString`; the delegation, consolidation and deployment
dependencies are retyped, with `StageConsolidation` in place of the two adapter probes;
`DeploymentReadinessCheckerContract` gained `source`; `read_file` answers `io::Result<String>`;
`parse_heartbeat_file` takes the time settings; `create_webhook_trigger` takes a `JsString`;
`DashboardPostBootStageDeps` is added. `bootstrap_providers::ordered` is `pub(crate)`.

## Line counts (`src/core/`)

| File | Lines |
|---|---|
| `gate_liveness.rs` | 499 |
| `budget_storage.rs` | 278 |
| `bootstrap_stages/stage_runtime/runtime_state.rs` | 335 |
| `bootstrap_stages/stage_runtime/task_runtime.rs` | 1007 |
| `bootstrap_stages/stage_runtime/campaign_wiring.rs` | 304 |
| `bootstrap_stages/stage_runtime/guardian_wiring.rs` | 151 |
| `bootstrap_stages/stage_runtime/tools.rs` | 58 |
| `bootstrap_stages/stage_runtime/text.rs` | 24 |
| `bootstrap_stages/stage_runtime/evidence/verdicts.rs` | 186 |
| `bootstrap_stages/stage_runtime/evidence/player_artifact.rs` | 367 |
| `bootstrap_stages/stage_agents.rs` | 1404 |
| `bootstrap_stages/stage_daemon.rs` | 482 |
| `bootstrap_stages/stage_finalization.rs` | 568 |
| `bootstrap_stages/stage_finalization/dashboard_views.rs` | 715 |
| `bootstrap_stages/device_installer.rs` | 209 |
| `bootstrap_stages/device_installer/owner_limits.rs` | 181 |
| `bootstrap_stages/producer_receipt_text.rs` | 36 |

Originals: stage-runtime 1,475, stage-agents 660, stage-daemon 273, stage-finalization 371, device-installer 147,
producer-receipt-text 29, gate-liveness 249.

## Await points

`yield` is `yield_now().await`, which stands where the original awaits a dynamic `import` or an
absent optional call. A call of an async function is `start(f()).await` or the await of a future
that started at the call.

| Function | Awaits, in order |
|---|---|
| `initialize_task_runtime_stage` | the auto updater's init; the build status broadcast; yields for the campaign imports; the campaign's detached `resume_active`; the guardian's import (yield). The campaign's tool calls, messenger and notices await inside their closures |
| `initialize_session_runtime_stage` | the soul loader's initialize |
| `initialize_multi_agent_delegation_stage` | three yields (agent imports); yield (delegation imports); yield (swarm import) |
| `initialize_memory_consolidation_stage` | two yields, the embedding and summary calls of its closures, two yields; a failure is caught and logged |
| `initialize_deployment_stage` | one yield for the deployment imports; a failure is caught and logged |
| `initialize_runtime_intelligence_stage` | yield, model intelligence initialize; three yields, dynamic profiles initialize; two yields (router); yield (consensus); yield (confidence estimator) |
| `finalize_channel_startup_stage` | the before-connect hook (a yield when absent); the channel's connect; yield (gate liveness import) |
| `make_device_installer` | the listed platform of a named device; the install tool |
| `simulator_export` | the build tool |
| owner-limited tool `execute` | the tool it wraps |
| `make_verify_compile`, `make_run_playmode_suite`, `make_run_player`, `make_build_player`, guardian verify and play | the one tool call |
| `make_campaign_messenger` | the delivered send where the channel has it, else `send_markdown` |

`load_daemon_triggers_stage`, `initialize_daemon_heartbeat_stage` and
`register_dashboard_post_boot_stage` await nothing, as in the original.

## Proof

`fixtures/sb-app/W10-BOOT3/`: `verdicts.json` (392 cases), `recovery.json` (5), `heldout.json` and
`finalization.json` (the checker's), each with its recording script; `ported-tests.txt`. The two
recordings of the writer were made again under load and came out the same. Every player verdict
names its platform, so no recorded case depends on the host.

## Other changes to name

- `bootstrap_stages_types.rs` (W10-BOOT1): `CreateDelegationTools` is an `Rc`, and
  `CreateReadinessChecker` answers a `Result`.
- `sb-orchestrate` tests `delt1_manager/{budget,within_run}.rs` and `replay_delegation.rs` follow
  the `AgentBudgetCap` type.
- `sb-campaign` (W9-CAMT3): `sb-app` is a dev-dependency, and the six failed phone builds of
  `tests_camt3_d_failed_builds.rs` run on `build_evidence_from_tool_result`. This closes the
  `campaign-manager.test.ts` cases that call it.

## Cases for other units

The two cases W8-AGT4 left that read `src/core/bootstrap.ts` are not about these files; they belong
to the unit that ports `bootstrap.ts`.

## Waits for a Mac

A real device install (Xcode, a device on a cable). Everything else of the installer runs over
fake tools. The recorded player verdicts name their platform, so they do not depend on the host.

## Gates

On `feat/rust-next` at `a8ce717b`, on Linux with Node 26.15.0:

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- The four parts of `ci/shard.py`: 4,719, 4,443, 4,089 and 3,924 tests passed, none run again.
  git 2.50.1 was first on `PATH`: three cases of `xtask fix_guarded_rewrite_test` need git 2.44 or
  newer, and the machine's own is 2.43.
- `provider-key-literals.test.ts`: passed.
- The four recordings, made again under load: the same.
- `feat/rust-next` moved while the last parts ran, with no conflict; that head is not merged.

- End: Thu Dec 31 05:43:26 UTC 2026
