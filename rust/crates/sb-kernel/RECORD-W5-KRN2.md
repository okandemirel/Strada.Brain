# W5-KRN2: model gateway and routing

- Start: Sat Dec 26 06:39:48 UTC 2026

## Files

| Original (`src/…`) | Lines | Port (`sb-kernel/src/agent_core/…`) | Lines |
|---|---|---|---|
| `agent-core/model/model-gateway.ts` | 241 | `model/model_gateway.rs` | 142 |
| `agent-core/routing/confidence-estimator.ts` | 94 | `routing/confidence_estimator.rs` | 106 |
| `agent-core/routing/consensus-manager.ts` | 564 | `routing/consensus_manager.rs`, `routing/consensus/{policy,strategy,reviewer,verdict}.rs` | 192 + 692 |
| `agent-core/routing/phase-verdict.ts` | 42 | `routing/phase_verdict.rs` | 54 |
| `agent-core/routing/provider-router.ts` | 1186 | `routing/provider_router/{mod,candidate_pool,scoring,signals,scoreboard,history,reason}.rs` | 1515 |
| `agent-core/routing/routing-presets.ts` | 22 | `routing/routing_presets.rs` | 18 |
| `agent-core/routing/task-classifier.ts` | 191 | `routing/task_classifier.rs` | 136 |
| `agent-core/routing/trajectory-phase-signal-retriever.ts` | 244 | `routing/trajectory_phase_signal_retriever.rs` | 318 |

`src/host.rs` (28 lines) is the clock read, with a test-only hook behind `test-hooks`.
`consensus_manager::test_hooks` (same gate) runs one strategy, as the original's tests call the
private methods.

## Left out

- **W5-14**, the chunk tee and visible-answer capture of the gateway, and `ModelCallResult.streamed`.
  The one construction (`agents/orchestrator.ts`, `new ModelGateway(this.silentStream …)`) passes one
  argument; `attachChunkObserver` and `visibleAnswerCapture` have no other caller outside tests, and
  no code outside tests reads `.streamed` or destructures it. The `silentStream` parameter, the
  `streaming` flag and the `model.delta` event stay.
- **W5-20**, the `TierRouter` pass-through (`setTierRouter`, `resolveForTier`, `getEscalationTier`,
  `getTypeEffectiveTier`). The only callers of the last two go through
  `DelegationManager.opts.tierRouter`, which is the concrete `TierRouter`. The one setter call is
  `core/bootstrap-stages/stage-agents.ts` (`setTierRouter`), for the unit that ports that stage to drop.
- **W5-31**: consensus `maxProviders` (`config.ts` and `stage-finalization.ts` still pass it; the
  manager never reads it), router `allowedProviderNames`, the retriever's `getSignalForProvider` and
  success/failure counts (read by tests only).

## Changes to lower crates (additive)

- `sb-contracts`: `IAIProvider::model()`, default `None`.
- `sb-providers`: the OpenAI, Claude and Ollama providers override it.
- `sb-log`: `NotInitialized` is re-exported.
- `sb-js`: `log10`, `Math.log10` as V8 computes it; the router's context-window score uses it.
- `sb-budget`: the billed-call tripwire test allows the reviewer's one `chat` call, as the original's
  allows `consensus-manager.ts`.
- `sb-kernel/Cargo.toml`: `sb-config`, `sb-providers`, `sb-records`; dev `sb-records/test-hooks`,
  `sb-sqlite`, `async-trait`.

## Await points

Equal in number and order.

| Function | Original | Port |
|---|---|---|
| `ModelGateway.call` | `silentStream` | the port's task |
| `ConsensusManager.verify` | `reviewStrategy` or `reExecuteStrategy`; `import(learning-metrics)` | the same; the import is 7 ticks |
| `reviewStrategy` | `chatWithTimeout` | `chat_with_timeout` |
| `reExecuteStrategy` | `chatWithTimeout`; `chatWithTimeout` (comparison) | the same two |
| `chatWithTimeout` | `chatWithTimeoutRaw` | `chat_with_timeout_raw` |
| `chatWithTimeoutRaw` | `return provider.chat` without a timeout; `return await Promise.race` with one | two ticks before the returned task; `race` |

`ProviderRouter` and the retriever have no async function.

## Differences in shape

- `ProviderHealthRegistry.getInstance()` is a constructor argument; the logger is taken at construction.
- `ProviderManagerRef.isAvailable` is not read by the router and is not in the trait.
- The router's `if (!snapshot)` branches cannot be reached, since a snapshot is not optional here.
- A stored trajectory's unknown `status` or `verifierDecision` string counts as none.
- Capabilities that a partial object leaves out read as `false`.

## Proof

- `tests/replay_w5_krn2.rs` replays `rust/fixtures/sb-kernel/W5-KRN2/cases.json` (1124 cases) and
  `heldout.json` (seed 77314159, drawn after the port), recorded with Node 26.15.0 by `record.ts`.
- `edges.json` (341 cases, by `edges.ts`) covers what those do not draw: odd text and numbers, full
  buffers, deadlines out of range, replies that settle early or late, and the router over the real
  `ProviderManager` and `ProviderHealthRegistry`. Both scripts share `harness.ts`.
- `rust/fixtures/sb-kernel/W5-KRN2/ported-tests.txt` lists the counterpart of every existing test.

## Open

- The retriever's cases run over a mock `ReplayStorage`; closing them over the real learning storage
  waits for W5-LRN1.
- `sb-providers`' private `log10` (`provider_knowledge.rs`) differs from Node in the last bit for some
  inputs (4591 and 5427, for example). It is another unit's code; `sb_js::log10` answers as Node does.

- End: Sat Dec 26 08:49:18 UTC 2026
