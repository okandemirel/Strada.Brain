- Start: Fri Dec 25 07:52:06 UTC 2026

# W5-LRN2: scoring, matching, feedback, queues and seeds

Port of the TypeScript under `src/` into `crates/sb-learning`. Lines below are of the Rust files
at the first port commit; `git show --stat` has the current ones.

## What was ported

| original (`src/`) | port (`src/`) | lines |
|---|---|---|
| learning/runtime-artifact-manager.ts | learning/runtime_artifact_manager/{mod, artifact/{ownership, action_payload, materializer, matcher, lifecycle, activity, repository}} | 1300 |
| learning/scoring/confidence-scorer.ts | learning/scoring/confidence_scorer.rs | 237 |
| learning/intervention/{intervention-engine, intervention-types}.ts | learning/intervention/ | 268 |
| learning/matching/pattern-matcher.ts | learning/matching/pattern_matcher/{mod, similarity, embedder, error_match, retrieval, dedup} | 942 |
| learning/feedback/{correction-detector, feedback-handler, learned-text, response-attribution, teaching-parser, teaching-scope, turkish-letters}.ts | learning/feedback/ | 897 |
| learning/seeds/{framework-seeds, seed-utils, strada-core-seeds, strada-mcp-seeds, strada-modules-seeds}.ts | learning/seeds/ | 250 |
| learning/pipeline/{embedding-queue, learning-queue}.ts | learning/pipeline/ | 522 |
| agents/{instinct-retriever, trajectory-replay-retriever, tool-failure-archive, skill-knowledge-selection}.ts | agents/ | 998 |
| (clock, random bytes, JS text helpers) | host.rs, text.rs | 171 |

`ReactionTarget`, `ResponseAttribution`, `ResponseFeedbackPort`, `RunResponse` and `WarnedRule`
are those of sb-contracts. No source of a lower crate changed. `Cargo.toml` gains the feature
`test-hooks` (pins the clock and the random bytes; not in the product build) and the dependencies
getrandom, sb-config, sb-records, sb-retrieval, sb-security and async-trait.

## Left out or folded

Each proof was run on this branch; the search is over `src` (and `scripts` where named), tests
aside.

| entry | what | proof |
|---|---|---|
| W5-32 (B) | trajectory-replay-retriever.ts 156-161 is one helper with 138-143 | `sed -n` on both ranges: the same lines |
| W5-15 (C) | the `evolution_proposals` row (runtime-artifact-manager.ts 182-184); `proposalCreated` stays and equals `created` | `grep -rn "getEvolutionProposals\|createEvolutionProposal" src scripts`: one writer (that line), the reader has no caller |
| W5-11 (A) | the five-factor model (`calculate`, `getStatus`, `getConfidenceInterval`, `compareConfidence`, `getInterventionTier`, `getFactorBreakdown`, `calculateEloRating`, `wilsonScoreInterval` and their types) | the unit's grep finds only the definitions, the re-export in learning/index.ts and `getStatus` of other classes |
| W5-25 (C) | factor column writes and reads (instinct-retriever.ts 178-179, feedback-handler.ts 126); `recordOutcome` stays | `grep -rnE "factor_\|factor(Recency\|...)" src`: apart from those writes, the schema and the storage's row mapping (W5-LRN1), only the left-out `calculate` reads them |
| W5-12 (A) | `findSimilarInstinctsSemantic`, `findMatchingErrorPatterns`, `isApplicable`, `getBestMatch`, `extractKeywords`, `jaccardSimilarity`; the embedder field stays | the unit's grep over `src scripts`: definitions and the re-export only |
| W5-26 (A) | `tierFromAction` | `grep -rn tierFromAction src`: the definition only |
| W5-29 (B) | one seeding function; only the core seeds also rewrite the text of a stored built-in rule | `diff` of the two copies: that block (strada-core-seeds.ts 117-123) and the tag |
| W5-31 (C) | the options of `EmbeddingQueue` | `grep -rn "new EmbeddingQueue" src scripts`: one call, without options. The entry's own grep (`allowedProviderNames\|getSignalForProvider\|maxProviders\|MAX_INITIAL`) hits other modules only, none in `embedding-queue.ts` |

The `randomUUID` the original draws for the left-out proposal is not drawn.
With the factor columns left out (W5-25), the winner carried by an `instinct:merged` event has no
`factor*` fields; the original's has the five. No listener of the event was found.
Without the proposal row, an artifact can be made from an instinct that has no row: the original
writes the artifact and then throws `FOREIGN KEY constraint failed`. Its one caller outside tests,
`runEvolution` (learning-pipeline.ts 2022), passes rows it has just read
(`grep -rn "materializeRuntimeArtifact\|materializeShadowArtifact" src scripts`), so `check.ts`
stores the instinct first.

## Where the types do not hold all the original can

- sb-contracts holds `String` for the artifact's project-world fingerprint (cut at 220) and for the
  warning footer: a cut through a surrogate pair is replaced there.
- A stored instinct whose stats lack a number reads it as 0; the retriever still shows a missing
  `timesApplied` as 1, as the original does.
- A failure fingerprint named `__proto__` is skipped, as an assignment to it is in the original. One
  named like another member of `Object.prototype` (`constructor`) is counted as the original does:
  as the member's text with a `1` added at each hit.

## Await points

`async` functions of the original, and theirs in the port. A function that awaits nothing in the
original is a plain `fn` that does its work at the call.

| function | original | port |
|---|---|---|
| `embedderFromProvider().embed` | provider.embed | the same |
| `PatternMatcher.findSimilarInstincts` | import(vector-math), embedder.embed (with an embedder) | 7 `yield_now` (the count of RECORD-W4-RET1.md), embed |
| `EmbeddingQueue.flush` | provider.embed | the same |
| `LearningQueue` drain | item.fn(); on a throw import(logger) | work; `yield_now` |
| `LearningQueue.shutdown` | raceDeadline | the same |
| `LearningQueue` raceDeadline | Promise.race of `promise.then` and the timer | `race` of the pass and the timer |
| `InstinctRetriever.getInsightsForTask` | findAndRankMatches | the same |
| `InstinctRetriever.getMatchedInstincts` | findAndRankMatches | the same |
| findAndRankMatches | findSimilarInstincts | the same |
| `seedAllFrameworkConventions` | core; modules and mcp if installed | one tick; three ticks each (they return another async function's promise) |
| `seedStradaConventions`, `seedInstincts`, the modules and MCP seeds | none | `fn` |
| `InterventionEngine.logIntervention` | none | `fn` |
| `InstinctRetriever.recordOutcome` | none | `fn` |
| `EmbeddingQueue` timer | `void this.flush()` | `detach` of `flush()`; its `.await` is inside the detached task |

`await f()` of an async function is `call(f())` (host.rs: `start(f()).await`); the `.await` in
`call` is that one await and not another.

## Proof

Fixtures in `rust/fixtures/sb-learning/W5-LRN2/`, recorded from the original with Node 26.15.0:

    node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN2/record.ts \
         rust/fixtures/sb-learning/W5-LRN2/scenarios.json
    SB_SEED=918273645 node ... record.ts rust/fixtures/sb-learning/W5-LRN2/heldout.json

1732 cases each (93 of them are sequences of calls on one database, with the calls made to
collaborators and the events, in order). `tests/lrn2_replay.rs` replays both; all equal. The
order of an object's members is not compared in returned values, and is in stored text. Drawn ids
are renamed by first sight on both sides.

A third fixture was recorded when the port was checked by someone who had not written it:

    node ... check.ts rust/fixtures/sb-learning/W5-LRN2/check.json

153 cases: action payloads of every shape, long artifact lives, duplicate and tied rules, hooks that
throw, tables that are gone, a closed database, metrics rows, a full archive day, and both queues'
timing (real timers there, virtual time here). `SB_SEED=5000001` and the like record five times as
many drawn cases; three such runs also replayed equal. It found four differences, repaired:

| was | is | case |
|---|---|---|
| a fingerprint named like a member of `Object.prototype` was counted | its text grows by a `1` | `fingerprint constructor` |
| an insight said `applied 0x` when the count was never stored | `applied 1x` | `uncounted` |
| an action's `output` with a `length` that is no number was refused | compared as `<=` does | `payload 14` to `payload 16` |
| the archive's milliseconds were `-00` for a whole second before 1970 | `000` | `archive: no date` |

## Tests

`rust/fixtures/sb-learning/W5-LRN2/ported-tests.txt` lists every case of the unit's 24 test files
with its Rust counterpart in `tests/lrn2_*.rs`, or why there is none: cases that only call
left-out functions, framework-provider cases that sb-codeintel already has, and cases that need
code of another unit (`LearningPipeline`, the orchestrator, the context builder).

## Not done here

- What needs the unported `LearningPipeline`, orchestrator or context builder. Ported cases that
  check less than their originals:
  - "a reaction on an older message...": attribution only, not the alpha and trust credit;
  - "keys on the clamped text...": the clamp only, `memoryDedupKey` belongs to the context builder;
  - the per-turn context build goes through a stand-in in the test, without prompt sanitizing;
  - the route-level owner case writes to storage the row the planner and pipeline would;
  - the factor cases of the feedback handler and the `onOutcome` order case check the hook only,
    as the factor writes are left out (W5-25);
  - the archive root is asked with an environment passed in; the no-argument call has no
    counterpart.
- Queue timing was recorded on real timers and replayed on virtual time.
- macOS was not run.

## Gates

On the branch with `origin/feat/rust-port` merged in (merge commit e6444779), Linux, Node 26.15.0
after `npm ci`:

| command | result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace --no-fail-fast` | 4861 passed, 0 failed, 4 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |
- End: Fri Dec 25 14:02:33 UTC 2026
