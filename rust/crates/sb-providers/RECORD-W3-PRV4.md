- Start: Sat Dec 26 03:09:55 UTC 2026

# W3-PRV4: manager, preferences, probing and model roster

## Files

| TypeScript (lines) | Rust, under `rust/crates/sb-providers/src/` (lines) |
|---|---|
| agent-core/routing/free-seats-first.ts (86) | agent_core/routing/free_seats_first.rs (118) |
| agents/context-ceilings.ts (207) | agents/context_ceilings.rs (316) |
| agents/multi/delegation/tier-resolution.ts (blendedPrice, isNeverAutoSelected, parseTierSpec) | agents/multi/delegation/tier_resolution.rs (57) |
| agents/providers/provider-catalog.ts (198) | agents/providers/provider_catalog.rs (282) |
| agents/providers/provider-manager.ts (1037) | agents/providers/provider_manager/{mod 129, selection 265, demotion 36, chain_factory 299, chain_policy 103, inventory 340, telemetry 313, ports 142}.rs |
| agents/providers/provider-outage.ts (202) | agents/providers/provider_outage.rs (184) |
| agents/providers/provider-preferences.ts (153) | agents/providers/provider_preferences.rs (196) |
| agents/providers/validate-configured-model.ts (100) | agents/providers/validate_configured_model.rs (76) |
| selection/model-chooser.ts (300) | agents/providers/selection/model_chooser.rs (665) |
| selection/model-probe.ts (237) | selection/model_probe.rs (474) |
| selection/model-roster.ts (297) | selection/model_roster.rs (657) |
| selection/model-unresponsive.ts (69) | selection/model_unresponsive.rs (95) |
| selection/model-verdicts.ts (253) | selection/model_verdicts.rs (498) |
| selection/owner-limits.ts (124) | selection/owner_limits.rs (266) |
| selection/probe-scheduler.ts (240) | selection/probe_scheduler.rs (518) |
| selection/probe-seats.ts (41) | selection/probe_seats.rs (107) |
| selection/roster-view.ts (66) | selection/roster_view.rs (111) |
| selection/routing-info.ts (110) | selection/routing_info.rs (312) |
| selection/run-choice.ts (33) | selection/run_choice.rs (40) |
| selection/task-aware-provider.ts (113) | selection/task_aware_provider.rs (147) |
| agents/review/codex-second-opinion.ts (425) | agents/review/codex_second_opinion.rs (916) |

## Left out or folded

- [A16b] `learnedContextCeilings` (context-ceilings.ts 204-207): left out. A search of `src`,
  `scripts`, `tests` and `web-portal/src` finds its definition and no reader.
- [C3] `ProviderCatalog.toDescriptorCatalogEntry` (provider-catalog.ts 179-197): folded. The only
  constructor outside tests is provider-manager.ts:186, and the manager has
  `listExecutionCandidates`.
- `ProviderCatalog.refresh` is ported as it is (owner list).

## Await points

Each row: the original's awaits, then the port's, in order.

| Function | Original | Port |
|---|---|---|
| ProviderCatalog.refresh | `await source.refreshModelCatalog?.()` | the returned task, or one `yield_now` where the source has none |
| ProviderManager.refreshModelCatalog | none; returns the catalog's promise | one `yield_now` for the adoption, then the task |
| ProviderManager.listAvailableWithModels | `race(allSettled, 30 s timer)`; in each entry `listModels()` | `race(all, pending task)` with the same timer; in each entry the listing task |
| probeModel | the asks at 175, 182, 186, 202, 212, 221, then `isTallyClass` | `checks`: the same seven, same order |
| probeModel.ask | `billedChat` | the same one |
| isTallyClass | the parser | `with_csharp_tree` |
| ProbeScheduler.runOnce | `await this.probe(next)` in the loop | `start(probe(next)).await` |
| ProbeScheduler.probe | `probeModel` | the same one |
| runCodexSecondOpinion | `spawnImpl(...)` | the same one |

Every other function of the unit is synchronous on both sides.

## Changes to lower crates (additive)

- sb-codeintel `vault/symbol_extractor`: `Source` and `Source::units` public, new
  `with_csharp_tree`, re-exported with `Node`.
- In this crate, fallback_chain and provider_registry: `on_model_unresponsive` is a new
  `SilenceNotice`, which returns a `Result`, in place of a `ModelNotice` (not additive: what it
  throws has to end the call). Three test helpers of W3-PRV3 were adapted to the type.
- In this crate, earlier units' files: `ProbeProvider`, `HasCapabilityCell` and
  `create_probe_provider` in provider_registry.rs; `re::replace_all`; the `uuid` module is now
  `pub(crate)`.
- Dependencies of sb-providers: `sb-codeintel`.

## Differences

- A failure of the logger is ignored.
- The manager reads the free catalog functions at revision 1.
- The context and status code of a `ProviderError` are not carried.
- `describeAvailable` returns the five members the contract's `ProviderDescriptor` names. The
  original also spreads in the other members of the available entry. Nothing reads them: the
  router and the catalog ask `listExecutionCandidates` first, and command-handler.ts:1070 and
  server-provider-routes.ts:235 and 278 use only these five.
- `getActiveInfo` gives an unknown status word of a hand-edited health file as `degraded`, where
  the original passes the word on: the contract's status is a closed set.
- `tmpdir()` in codex_second_opinion.rs follows the POSIX rule on every platform; Windows has
  another order of variables. There is no Windows build yet.
- Roster rows held in memory keep no particular member order; nothing persists or sends it.

## Proof

- `rust/fixtures/sb-providers/W3-PRV4/record.ts` records the original under Node 26.15.0, with the
  clock pinned. `cases.json` (680 cases) and `heldout.json` (680 more, `SB_SEED=73104`, drawn
  after the port) replay equal in `tests/w3_prv4_replay.rs`. They include the preference and
  roster databases written by Node, and probe and scheduler timelines.
- `record-checker.ts` records what `record.ts` leaves out: verdicts, outages, unresponsive models,
  worker turns, run choices, gone and local models in the chooser, the installed roster reader,
  artifacts in `/routing info`, whole second opinions, the process behind one, and managers whose
  chains, model lists, base URLs and Ollama seat are used against a stand-in `fetch` on a clock of
  its own. `checker.json` (722 cases) replays equal in `tests/w3_prv4_checker_replay.rs`.
- Not done here: a live run of the codex CLI and probes against real providers.

## Independent check

Differences found, each repaired and held by `checker.json` (cases that failed before):

- `msSinceNewestProviderFailure` lost a NaN `now` and gave 0 (outage, 57).
- The preference store before `initialize` reported a closed database; the original reads a member
  of `undefined` (unresponsive, 40).
- The spawn of codex numbered a refused argument without the npm shim's script, and looked at the
  arguments before the command (process, 1; shim, 1).
- A failing preference store during a demotion was swallowed; the original ends the call with that
  error (used, 6).
- `readRosterView` could not pass on what its reader throws (reader; the old type had no way to
  say it).

Removed: `second_opinion`, a wrapper nothing called.

- End: Sat Dec 26 05:42:54 UTC 2026
