# Port record W7-ENG2 (the engine)

- Start: Sat Dec 26 22:31:40 UTC 2026

## Cluster 1: accounting, synthesis, prepare-iteration, render

Code: `src/agent_core/engine/{engine_deps,accounting,synthesis,prepare_iteration,render}.rs`. Each
TS `extends` chain is a supertrait chain declared where the TS declares the interface
(`RoutingContextSource` → `AccountingDeps`, `SynthesisDeps`, `PrepareIterationDeps`, `RenderDeps`).
Recorder `rust/fixtures/sb-engine/W7-ENG2/pure.ts`; replay `tests/replay_eng2_pure.rs`
(`SB_SEED` for the script, `SB_HELD_OUT_ENG2=<folder>` for the replay); test cases
`tests/ported_eng2.rs`, rows in `ported-tests.txt`. One case is added to the tests of `sb-turn`
(`tests/w7t2_intervention.rs`); no lower crate's product code changed.

| Function | Awaits, in order |
|---|---|
| `emit_visible_boundary` | `sendVisibleAssistantMarkdown`, only for a non-empty text |
| `port_render_interactive_budget_exceeded` | 1: the send of the notice |
| every other function of the four modules | none (synchronous) |

Not recorded, because the port's sinks answer nothing: a usage, auxiliary or consensus sink that
throws, and a rate limiter that throws out of the consensus sink. The one sink whose failure the
port carries, the ledger's run `onUsage`, is recorded throwing. `classifyAgentCoreFailure`'s
`benign` has no reader (W7-09) and is not compared.
