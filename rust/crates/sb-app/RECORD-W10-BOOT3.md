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

## Cases for other units

The two cases W8-AGT4 left that read `src/core/bootstrap.ts` are not about these files; they belong
to the unit that ports `bootstrap.ts`.

## Waits for a Mac

A real device install (Xcode, a device on a cable). Everything else of the installer runs over
fake tools. The recorded player verdicts name their platform, so they do not depend on the host.
