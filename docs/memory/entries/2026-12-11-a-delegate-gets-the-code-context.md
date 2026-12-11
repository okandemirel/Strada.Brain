---
id: a-delegate-gets-the-code-context
kind: decision
tier: 1
status: active
topics: ["agent-loop", "learning-memory"]
paths: ["src/agents/multi/delegation/delegation-manager.ts", "src/core/bootstrap-stages/stage-agents.ts", "src/agents/multi/agent-manager-run-deps.test.ts"]
purpose: "record why a delegated run now gets the root's ragPipeline, what the decision rests on, and what was not measured, so the exemption is not reinstated or extended on a guess"
summary: "DelegationManager passes the root's ragPipeline to every delegated Orchestrator: on a real free model the code context cut input tokens ~11% on short runs; long runs, a real Unity project and the production model were not measured."
decided_on: 2026-12-11
supersedes: null
superseded_by: null
conflicts_with: []
links: {"contracts": [], "commits": []}
---
## Context

A delegated Orchestrator was built without the root's `ragPipeline`
(`DELEGATE_EXEMPT` in `agent-manager-run-deps.test.ts`). With RAG on, a
delegate still had the index on demand: `code_search` is a parent tool it
inherits. Passing the pipeline adds one search per run and the retrieved
code (capped by `RAG_CONTEXT_MAX_TOKENS`, 4,000 tokens) to the system prompt
of every worker call. Board task #66 measured whether that pays.

## Measurement (2026-12-11)

Harness: `src/agents/multi/delegation/delegation-rag-measure.test.ts`
(`RAG_LIVE_MEASURE=1`): real DelegationManager -> Orchestrator -> V2 runner,
real read-only tools, a real RAGPipeline over an invented C# project, local
Ollama `nomic-embed-text`. Model `muse-ember-1.1-free` on OpenCode Go, $0.
Arms: `tools` (what a delegate had: tools incl. `code_search`) and `rag`
(the same plus `ragPipeline`). S = one-task trial pair, A and B = two full
3x2 rounds.

| run | task | arm | result | provider calls | input tok | output tok | wall ms | code_search | context chars |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| S | hive-limit | tools | correct | 4 | 31518 | 458 | 5630 | 0 | 0 |
| S | hive-limit | rag | correct | 3 | 24830 | 621 | 4976 | 0 | 3654 |
| A | hive-limit | tools | WRONG (stuck) | 12 | 116434 | 1505 | 19045 | 1 | 0 |
| A | hive-limit | rag | correct | 3 | 24879 | 460 | 4190 | 0 | 3654 |
| A | honey-ratio | tools | correct | 2 | 15959 | 207 | 4309 | 0 | 0 |
| A | honey-ratio | rag | correct | 3 | 27194 | 492 | 6389 | 0 | 3712 |
| A | frost-pollen | tools | correct | 4 | 31242 | 556 | 5558 | 0 | 0 |
| A | frost-pollen | rag | correct | 3 | 25967 | 550 | 5359 | 0 | 3426 |
| B | hive-limit | tools | correct | 4 | 31482 | 471 | 4125 | 0 | 0 |
| B | hive-limit | rag | correct | 3 | 24906 | 574 | 4191 | 0 | 3654 |
| B | honey-ratio | tools | correct | 3 | 24174 | 222 | 2620 | 0 | 0 |
| B | honey-ratio | rag | correct | 2 | 18161 | 373 | 2929 | 0 | 3712 |
| B | frost-pollen | tools | correct | 4 | 31291 | 512 | 5350 | 0 | 0 |
| B | frost-pollen | rag | correct | 3 | 25978 | 463 | 4999 | 0 | 3426 |

Totals: tools 7 runs, 282,100 input tokens, 46.6 s, 6/7 correct; rag 7 runs,
171,915 input tokens, 33.0 s, 7/7 correct. Without the stuck A/hive-limit/tools
run: tools 6 runs 165,666 input, 27.6 s; rag 6 runs 147,036 input, 28.8 s
(~11% fewer tokens, same time). rag spent fewer tokens in 6 of 7 pairs: the
context costs ~3.5k chars per call but the delegate skips a search turn. The
accuracy gap is one stuck run (the same task was right in the other two
rounds), so it is not a measured benefit. Whole measurement: 14 delegated
runs, 454,015 input + 7,464 output tokens (cap 2M + 100k).

## Not measured

- The production worker model (deepseek-v4.1-flash) and the approved paid
  model (glm-5.3-flash): access failed (quota, region, empty balance).
- Long runs: the context rides on every worker call, so past some call count
  the saving can reverse. Every measured run took 2-12 calls.
- A real Unity project: the project was a few invented C# files.
- Statistics: 2-3 runs per cell. The plan said 6 runs; 14 were made to see
  whether the first round's single failure was noise.
- The tools arm called `code_search` in 1 of 7 runs.
- Paths: chunks carry the indexed source root's absolute paths, while a
  leased delegate is rooted in its copy. `code_search` already showed the
  same paths to delegates; what a model does with them in a lease was not
  measured.

## Decision

The owner chose to pass it (board #66, 2026-12-11): `stage-agents` hands the
root's `ragPipeline` to `DelegationManager`, which sets it on every delegated
Orchestrator. It left `DELEGATE_EXEMPT`. Tests that fail when either link is
removed: `src/core/bootstrap-stages/stage-agents.test.ts` (the stage hands
the root's pipeline) and the scripted cases of
`delegation-rag-measure.test.ts` and `delegation-root-deps-measure.test.ts`
(the delegated run searches once and the context reaches the worker call).

## Rejected alternatives

- **Keep the exemption** ("the delegate reads code with its tools"). The
  measured short runs spent fewer tokens with the context, and the tools arm
  rarely used `code_search` at all.
- **Decide without a real model.** The scripted harness can show what a run
  sends, never whether the model needs fewer turns.

## Consequences

- Every delegated run with RAG on makes one more search, which embeds the
  query itself (a delegate gets no `embeddingProvider`), and carries up to
  `RAG_CONTEXT_MAX_TOKENS` of code on each worker call.
- If long delegated runs or the production model show the cost reversing,
  re-measure with the same harness before reinstating the exemption.
