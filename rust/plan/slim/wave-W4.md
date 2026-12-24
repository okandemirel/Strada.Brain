# W4 final: sb-retrieval, sb-verify, sb-records, sb-workspace

- Wave size: 121 product files, 39,924 product lines (sb-verify 15,891; sb-retrieval 11,998; sb-workspace 6,079; sb-records 5,956); 42,405 test lines (test files under the wave's paths). SQL files are not in the total.
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported. Entries do not overlap. Test lines count only cases that exercise that code alone.
- Result: 30 confirmed, 3 refuted. Shrunk: W4-01 (933 to 380), W4-03, W4-11, W4-33 and small recounts.
- Out of this wave, dropped: W4-02 (`src/rag/rag.interface.ts` belongs to sb-contracts, W1).

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 11 | 748 | 463 |
| A-owner | 5 | 316 | 218 |
| B | 6 | 738 | 288 |
| C | 6 | 447 | 186 |
| D | 2 | 1177 | 735 |

### W4-04 · D · Obsidian vault integration (off by default)
- What: rest of `src/vault/obsidian-vault.ts` and `src/vault/obsidian-client.ts` (tools live in another wave)
- Product lines: 882
- Test lines: 534
- Proof: `grep -n "obsidian" -A2 src/config/config-schema.ts` -> `enabled: boolFromString(false)`; only `stage-knowledge.ts:344` constructs it.
- Note: works and reachable when OBSIDIAN_ENABLED; a third-party-app integration beside the Unity/self/knowledge vaults. Owner's call.
- Verdict: confirmed — works when OBSIDIAN_ENABLED is set; two agent tools use it (search, append). Size recomputed: 898+244 minus 189 (W4-03) and 71 (W4-10).

### W4-01 · B · a second HNSW graph, hand-written in TypeScript, inside FileVectorStore
- What: `src/rag/vector-store.ts` HNSW constants :31-33, HNSWNode :43-53, unitVector/dot/insertByScore :55-86, HNSWIndex :234-540, dropStaleGraph and buildHnswIndex :859-875, the graph branch in search :780-794. Kept: hnswlib behind `src/rag/hnsw/hnsw-vector-store.ts`, and the rest of FileVectorStore with its exact scan.
- Product lines: 380
- Test lines: 288
- Proof: `sed -n 775,815p src/rag/vector-store.ts` -> the graph answers only when topK < count and the store is over 2^24 floats (about 11,000 chunks at 1536 dimensions); below that every search is an exact scan. `grep -rn "new FileVectorStore" src` -> bootstrap.ts:819 and :2593.
- History: 94a2d1ad and 50b47105 (October 2026) repaired this graph (its answers were close to random, and it was rebuilt inside writes); they are lessons for tests of the kept graph.
- Note: NOT equal: different parameters, tombstones instead of hnswlib deletes, no saved graph. Condition: if the port keeps the graph library optional, large stores without it fall back to the (exact, slower) scan. Merging the two stores completely is a design choice for the port, not dead code.
- Verdict: confirmed — shrunk from 933 (755 test) lines. Both stores are live and they are not copies: FileVectorStore ALWAYS holds the framework-doc index (bootstrap.ts:819) and is the code index when HNSW_DISABLED is set or hnswlib is missing; it saves 5 s after a write with a hash manifest (a13e32b6, MEM-13), while HNSWVectorStore saves only at shutdown (`grep -rn "saveIndex(" src`), and its exact mode is documented as unsuited to large code indexes. So the store, its files and its exact scan stay. What is written twice is the graph: with one graph library built into the binary, the second one is not needed.

### W4-08 · D · SelfVault: the product indexes its own source tree, on by default
- What: `src/vault/self-vault.ts` (295)
- Product lines: 295
- Test lines: 201
- Proof: `stage-knowledge.ts:305-330` (created unless vault.self.enabled=false, default true).
- Note: of no use to a Unity user's task; in a Rust port its include roots (src/, tests, docs of the TS tree) must be redefined anyway. Owner's call.
- Verdict: confirmed — created on every default boot (even with vault.enabled=false) unless vault.self.enabled=false; vault_search leaves it out by default (vault-search-tool.ts:53). Reachable, so ported unless the owner drops it.

### W4-05 · C · scalar "quantized" copies of memory vectors that nothing searches
- What: `src/rag/hnsw/quantization.ts` except the ranges in W4-06 (~216 lines); in `hnsw-vector-store.ts`: config field :296-297, stats :364-368 and :976-996, field :402, writes :602-607, :677-689, delete/clear :523,:742, fallback :1053-1057, sidecar field :1163, reload :1220-1231, usage :1016-1019 (~65)
- Product lines: 286
- Test lines: 186 (quantization.test.ts minus the W4-06 blocks)
- Proof: `grep -rn quantizationType src` -> only DEFAULT_MEMORY_CONFIG `"scalar"` (unified-memory.interface.ts:649) -> agentDbHnswConfig; no config key or env sets it. `grep -n "quantizedVectors\|vectorsByIndex" src/rag/hnsw/hnsw-vector-store.ts` -> search never reads quantizedVectors; every set has a vectorsByIndex.set sibling (:600/:606, :667/:686, :1230 derived from vectorsByIndex), so the rebuild fallback `!vector && qv` cannot fire.
- History: ebb70980 stopped writing quantized copies to disk and ignores any an older build wrote, so no stored data needs the fallback.
- Note: runs in production for AgentDB memory and only ADDS memory (full vectors are kept too). Only the stats report reads it (compressionRatio). The port needs neither the copies nor the dequantizer.
- Verdict: confirmed — walked every use of quantizedVectors: written in 3 places, dropped in 3, read only by the stats and by a rebuild fallback that cannot fire, since each copy is made from a vector that is kept. hnsw-vector-store.ts share recounted as 70. One case in hnsw-persistence.test.ts (:316-340) goes too.

### W4-06 · A · product quantizer, quantization statistics and recommender
- What: `src/rag/hnsw/quantization.ts:151-292` ProductQuantizationConfig, ProductQuantizer; `:359-414` computeQuantizationStats, getRecommendedQuantization
- Product lines: 198
- Test lines: 118 (quantization.test.ts:147-207, :248-304)
- Proof: `grep -rnwE "ProductQuantizer|computeQuantizationStats|getRecommendedQuantization" src web-portal/src scripts` -> only quantization.ts, its test and src/rag/README.md:79 (which claims automatic selection; nothing selects).
- Note: no config can choose "product", so quantizeBatch's product branch cannot be entered.
- Verdict: confirmed — names occur only in the file, its test and a README; the default type is "scalar" and nothing sets another.

### W4-03 · B · ObsidianVault repeats UnityProjectVault instead of sharing a base
- What: `src/vault/obsidian-vault.ts` retrievalIsSemantic+query :232-314, stats :316-325, findCallers/findSymbolsByName/listBacklinks :455-485, reindexFileInternal :576-745, edge cache :747-752, canvas regeneration :773-807, readCanvas :809-814, runIndexPass/fullIndex :816-880, deleteIndexedFileInternal :885-897
- Product lines: 189
- Test lines: 0 (behaviour tests stay)
- Proof: compare `sed -n 232,325p src/vault/obsidian-vault.ts` with `sed -n 196,299p src/vault/unity-project-vault.ts` (query and stats differ only in comments); jscpd pair 469-494 == 583-600.
- Note: query, stats, listBacklinks, edge cache, readCanvas, delete are equal (delete canonicalizes the path first). Differences to preserve or choose: (a) findCallers: Unity handles signature/overload ids, Obsidian matches by suffix only; (b) embed failure: Unity keeps the lexical index with an empty hash, Obsidian deletes the file row and throws; (c) Obsidian commits the real hash before vectors, Unity after; (d) Obsidian rethrows extractor errors, Unity carries on; (e) Obsidian canonicalizes paths, resolves wikilinks, validates and redacts canvas errors.
- Verdict: confirmed — recounted with difflib over the listed ranges (matching non-comment lines, runs of 2 or more): 65+10+26+53+6+8+5+13+3 = 189, not 200. query and stats are identical; the listed differences are real and must be decided one by one in the port.

### W4-09 · A-owner · metrics leaderboard and retrieval read side: kept up to date, never shown
- What: `src/metrics/metrics-storage.ts` getRetrievalMetrics :346-369, getRetrievalAggregation :371-401, getTaskMetrics :403-413, getInstinctLeaderboard :470-485, rowToMetric :543-559, TaskMetricRow :121-135, instinctLeaderboard statement (~18); `metrics-types.ts` RetrievalAggregation :79-87, InstinctLeaderboardEntry :161-169, instinct_usage_rollup schema :77-81 and upsert :236-244, MetricsFilter.limit (read only by getTaskMetrics)
- Product lines: 165
- Test lines: 85 (metrics-storage.test.ts:104-148, :239-278)
- Proof: `grep -rnwE "getRetrievalMetrics|getRetrievalAggregation|getTaskMetrics|getInstinctLeaderboard" src web-portal/src scripts` -> definitions and tests only.
- Note: WRITES stay: scripts/eval/north-star-scorecard.mjs:353-369 reads retrieval_metrics and its rollup by SQL. Another 88 lines of retrieval cases (:306-432) use the getters to check retention. Other tests use these getters as read-back (only dedicated blocks counted). `instinct_usage_rollup` (schema :77-81, upsert :236-244) exists only for the leaderboard: `grep -rn instinct_usage_rollup src scripts` -> metrics-storage.ts only.
- Verdict: confirmed — getters have no caller in src, portal or scripts; the scorecard reads the retrieval tables by SQL, so those writes stay. Dropping the instinct rollup loses the per-lesson totals of rows older than 90 days, which nothing shows today.

### W4-17 · A · unused daemon-storage members and one dead table
- What: `src/daemon/daemon-storage.ts` getTableNames :528-535, clearBudgetEntries :561-565, insertBudgetEntryWithAgent :680-695 (+statement), getRecentBudgetEntries :721-726 + BudgetRow :269-277 + rowToBudgetEntry :1788-1799, getCircuitState :1245-1267, deleteCircuitState :1301-1305, pruneTriggerFireHistory :1495-1510 (@deprecated), their statements, table digest_state :86-90
- Product lines: 125
- Test lines: 0 counted (tests use several as read-back)
- Proof: `grep -rnwE "getTableNames|clearBudgetEntries|insertBudgetEntryWithAgent|getRecentBudgetEntries|getCircuitState|deleteCircuitState|pruneTriggerFireHistory" src web-portal/src scripts | grep -v "\.test\."` -> the definitions in daemon-storage.ts, except the interface line for insertBudgetEntryWithAgent at budget/unified-budget-manager.ts:99 (never called; agent costs go through insertBudgetEntryWithSource). `grep -rn digest_state src scripts` -> only the CREATE TABLE (digest state lives in daemon_state).
- Note: getTableNames is a test hook.
- Verdict: confirmed — every member checked; circuit states are read through getAllCircuitStates and pruning uses the ByAge form. Size adds up to 125. The interface line in src/budget belongs to another wave.

### W4-10 · A · vault methods and client calls nothing invokes
- What: `obsidian-vault.ts` rebuild :222-230, writeNote :382-391, deleteNote :431-449; `obsidian-client.ts` ObsidianNote :17-20, getNote :147-158, deleteNote :175-179, listFiles :185-189, getActiveNote :191-201; `unity-project-vault.ts` rebuild :182-194, listSymbolsForTest :600-603; `vault-registry.ts` query :231-255, hasFactory :112-114; `discovery.ts` listIndexableFiles :40-42
- Product lines: 119
- Test lines: 100 (vault-registry.test.ts:50-95; obsidian-client.test.ts:143-159, :171-208)
- Proof: `grep -rnE "\.(rebuild|writeNote|deleteNote|getNote|getActiveNote|hasFactory)\(" src web-portal/src scripts` -> only dev-knowledge-writer's own `writer.writeNote` (a different class) and ObsidianVault.deleteNote calling the client. `grep -rnE "(registry|Registry)[!?]*\.query\(" src` -> tests only (vault-search-tool.ts:233 queries each vault and merges itself).
- Note: `rebuild` is declared in vault.interface.ts:110 (remove there too; that file is outside W4).
- Verdict: confirmed — recounted: Obsidian vault and client 71, Unity vault 17, registry 28, discovery 3. The live tools use writeFile, appendNote, appendToHeading and search only; every search tool queries single vaults, not the registry.

### W4-13 · C · error-recovery "pattern memory" that can never hold an entry
- What: `src/agents/autonomy/error-recovery.ts` CachedResolution :95-102, fields :225-226, cache branch :362-374, injection :440-445, cacheResolution/lookupSimilarResolutions/extractErrorSignature/detectCategory :697-773
- Product lines: 101
- Test lines: 0
- Proof: `grep -rn "recordResolution(" src --include=*.ts | grep -v test` -> one caller, `reportObservedResolution` (:500), which passes `derivation: "observed-success"`; the cache branch requires anything else. `grep -rn "PATTERN MEMORY" src` -> only the producer.
- History: e662e2da added the observed-success guard on purpose (so "Build succeeded" is not replayed as a repair); since then the only caller is the guarded one.
- Note: lookup always returns "". Learned solutions from the learning hooks are a separate path and stay. The other optional parameters of recordResolution (action text, appliedInstinctIds, resolutionTimeMs, attempts) are likewise never supplied.
- Verdict: confirmed — recordResolution has one production caller and it always passes "observed-success" with an empty action, which the cache branch excludes. e662e2da shows that exclusion is deliberate, so the cache behind it is dead, not the guard. Recounted 101. Keep the guard's lesson: an observed success is not a repair text.

### W4-12 · A-owner · note frontmatter and tags are indexed but never read
- What: `sqlite-vault-store.ts` statements :249-264, methods :604-636, fields :112-118, txn section :707-719; `schema.sql:98-111` tables vault_frontmatter, vault_tags
- Product lines: 83
- Test lines: 93 (sqlite-vault-store.test.ts:510-602)
- Proof: `grep -rnE "vault_tags|vault_frontmatter|listTagsByPath|findPathsByTag|listFrontmatterByPath" src web-portal/src scripts` -> only the store, schema and tests; no tool, route or query filter reads them.
- Note: tag search/metadata was meant to work. The markdown extractor that parses them is outside W4.
- Verdict: confirmed — no reader in src, portal, scripts or tools; recounted with the 7 statement fields (16+33+14+13+7). schema.sql is not in the wave line total. Existing databases may keep the two tables unread.

### W4-15 · B · three bounded directory walkers beside a shared one, in the Unity checkers
- What: `built-as-specified.ts:72-100` walk, `scene-wiring.ts:63-89` walk, `strada-conformance.ts:66-92` walkFilesWithStatus, kept: `project-walk.ts` TreeSnapshot.replay
- Product lines: 83
- Test lines: 0
- Proof: `grep -n "function walk" src/agents/autonomy/*.ts` then read the bodies.
- Note: equal once budget, visit cap and followLinks are passed as options.
- Verdict: confirmed — stronger than claimed: with the right options replay() gives the same result as each walker (followLinks true for two, false for strada-conformance; each keeps its budget and visit cap), and it reads unrecorded directories from disk itself. 0d6ae290 wrote it to match them. The truncation reports (visitCapHit, truncated) guard against past false verdicts and must be kept.

### W4-14 · B · four copies of "find the JSON in the reviewer's reply" and three formatList
- What: parse loops in `clarification-review.ts:169-194`, `loop-recovery-review.ts:81-102`, `visibility-review.ts:106-144`, `progress-assessment.ts:223-245`; formatList in clarification-review.ts:279-281, loop-recovery-review.ts:125-130, visibility-review.ts:180-185
- Product lines: 57
- Test lines: 0
- Proof: `npx jscpd@4 src --min-tokens 70 --min-lines 8 --max-lines 200000 --max-size 20mb` (lists the pairs); `grep -n "function formatList" -A6 src/agents/autonomy/*review.ts`.
- Note: the candidate extraction (raw, fence-stripped, brace slice) is the same; what each does with the object differs (zod in visibility, casts elsewhere) and stays. A fifth copy of the loop is in orchestrator-interaction-policy.ts (other wave).
- Verdict: confirmed — bodies read side by side: the candidate list is the same text in all four; formatList is equal in effect in all three. Only the extraction is shared; each file keeps its own check of the object, including trying the next candidate when the shape is wrong.

### W4-24 · A · RAG and embedding statistics nobody reads
- What: `rag-pipeline.ts` getStats :631-633, getHNSWStats :635-641; `composite-rag-pipeline.ts` getStats :258-260; `embedding-cache.ts` CacheStats :30-37, getCacheStats :277-286 and hit/miss counters; `hash-embeddings.ts` embedOne :51-53; `doc-rag-pipeline.ts` chunkCount :172-175 and indexedChunkCount; `version-tagger.ts` hasVersionChanged :63-72 (+export in docs/index.ts)
- Product lines: 54
- Test lines: 22
- Proof: `grep -rn "ragPipeline[!?]*\.[a-zA-Z]*" src` -> only search/formatContext/shutdown/contextMaxTokens; `grep -rnwE "getCacheStats|embedOne|hasVersionChanged|chunkCount" src web-portal/src scripts` -> no production caller of these classes' members.
- Note: getStats is required by IRAGPipeline (rag.interface.ts, other wave): remove there too.
- Verdict: confirmed — recounted 54 product (3+7+3+8+10+4+3+4+2+10) and 22 test lines (doc-rag 551-566, hash-embeddings 55-60). No caller of these classes' members.

### W4-27 · A · small leftovers in the autonomy and workspace modules
- What: self-verification.ts reset :301-320, getUnityConsoleErrors :562-565, getUnityErrorAttempts :567-570, hasTouchedFiles :622-624; control-loop-tracker.ts incrementTextOnlyGate :193-195, getStallEpisodes :355-358; error-recovery.ts disableLearning :278-285; workspace-change-review.ts projectRelative :1214-1217; workspace-lease-manager.ts getActiveLeaseCount :904-906, WorkspaceLeaseRequest.preferGitWorktree :44
- Product lines: 54
- Test lines: 32
- Proof: `grep -rnwE "getUnityConsoleErrors|getUnityErrorAttempts|hasTouchedFiles|incrementTextOnlyGate|getStallEpisodes|disableLearning|getActiveLeaseCount" src web-portal/src scripts | grep -v "\.test\."` -> definitions only (scripts/release/mock-kimi-hook.mjs has its own `hasTouchedFiles`); `grep -rn "\.reset()" src | grep -i verif` and `grep -rn projectRelative src/agents/multi/workspace-change-review.ts` -> no call; acquireLease reads `this.preferGitWorktree` (manager option, :699), never `request.preferGitWorktree` (tests pass it to no effect).
- Note: reset/getters are used by tests as hooks.
- Verdict: confirmed — spans add up to 54. incrementTextOnlyGate lost its caller on purpose (00e6ffc9: recordGate already counts, it was counted twice). reset() has its own 32-line test file and no production caller; each run builds a new verifier.

### W4-19 · A · checkpoint store leftovers
- What: `src/tasks/task-checkpoint-store.ts` listRecent :305-322 and its two statements, type field lastToolCall :52-57, inferredIntent (field, clamp :198-201, constant); the reader in command-handler.ts:1697-1699 is outside W4
- Product lines: 42
- Test lines: 19 (task-checkpoint-store.test.ts:161-179)
- Proof: `grep -rnwE "listRecent|lastToolCall|inferredIntent" src web-portal/src scripts` -> listRecent: store and tests; lastToolCall: declaration only; inferredIntent: clamped and read, never written.
- Note: old rows with these JSON keys still parse; extra keys are ignored.
- Verdict: confirmed — recounted 42 (18+12+5+1+4+1, and one blank). No writer sets the two fields.

### W4-21 · A · TaskPlanner learning entry points nothing uses
- What: `src/agents/autonomy/task-planner.ts` disableLearning :261-266, recordCorrection :405-438
- Product lines: 40
- Test lines: 49 (task-planner.test.ts recordCorrection and enable/disable cases)
- Proof: `grep -rnwE "recordCorrection|disableLearning" src` -> TaskPlanner.recordCorrection: tests only (orchestrator.ts:3708 calls the pipeline's). enableLearning: see W4-28.
- Note: live planners get the pipeline through startTask(). The unused bootstrap instances (also errorRecovery, bootstrap.ts:2744-2749) belong to the bootstrap wave.
- Verdict: confirmed — the live correction path is LearningPipeline.recordCorrection (orchestrator.ts:3708); no caller for the planner's method or its disableLearning.

### W4-23 · A · dense vector helpers used only by their test
- What: `src/rag/vector-math.ts:1-43` vectorNorm, dotProduct, normalizeVector (denseCosineSimilarity stays)
- Product lines: 38
- Test lines: 95 (vector-math.test.ts:60-154)
- Proof: `grep -rn "vector-math" src` -> production importers take only denseCosineSimilarity.
- Verdict: confirmed — only the test imports the three helpers (:6-43); hnsw-vector-store.ts has its own private normalizeVector.

### W4-22 · A-owner · journal's user-facing progress and phase outcomes are never fed
- What: `src/agents/autonomy/execution-journal.ts` recordUserFacingProgress :280-289, field/snapshot lines, recordPhaseOutcome :199-211; reader line loop-recovery-review.ts:25,71-73
- Product lines: 30
- Test lines: 0
- Proof: `grep -rn "recordUserFacingProgress" src` -> definition only; `grep -rn recordPhaseOutcome src | grep -i journal` -> none (all other hits are the router's same-named method).
- History: the progress feed was added by cb69e711; 83270634 (v1 engine deletion) is the last commit touching the name, so the caller most likely went with v1.
- Note: the loop-recovery reviewer is always told "Recent user-facing progress summaries: (none)"; orchestrator-intervention-pipeline.ts:336 (other wave) slices the same empty list.
- Verdict: confirmed — no production caller of either method; every other recordPhaseOutcome is the router's or the engine's.

### W4-25 · A · vector-store search and test hooks with no caller
- What: `hnsw-vector-store.ts` searchFiltered :332-337 (interface) and :890-903, isExactSearch :1408-1411, _simulateMissingHnswForTests :38-41
- Product lines: 29
- Test lines: 28 (hnsw-vector-store.test.ts searchFiltered/isExactSearch cases)
- Proof: `grep -rnwE "searchFiltered|isExactSearch" src web-portal/src scripts` -> definitions, one comment in memory/unified/hnsw-write-mutex.ts, tests.
- Note: last two are test hooks.
- Verdict: confirmed — recounted 29 (6+14+4+5). isExactSearch and the simulate hook serve tests of the live missing-library path (hnsw-exact-fallback, code-search); a port that keeps that path needs its own test seam.

### W4-11 · A · vault store row writers nothing in production uses
- What: `src/vault/sqlite-vault-store.ts` upsertSymbol :454-460, upsertEdge :472-479, upsertWikilink :491-493, markWikilinkResolved :515-517 (+statement), listTableNamesForTest :561-564
- Product lines: 27
- Test lines: 0 (tests seed with them; port through the transaction)
- Proof: `grep -rnwE "upsertSymbol|upsertEdge|upsertWikilink|markWikilinkResolved" src web-portal/src scripts` minus tests -> definitions only.
- Note: production writes go through runReindexTxn.
- Verdict: confirmed — shrunk from 36: `upsertChunk` (:396-403) STAYS, because scripts/bench/retrieval-quality.mjs:271 calls it and CI runs that script as a gate (.github/workflows/ci.yml:363). The others have only test callers.

### W4-16 · C · the three branches of RAG HNSW start-up are the same call; `forceMigration` is never set
- What: `src/rag/rag-pipeline.ts:197-236`, option :60-61
- Product lines: 26
- Test lines: 0
- Proof: `grep -rn forceMigration src web-portal/src scripts` -> declaration and the branch only. jscpd: 200-235 triplicate.
- Note: the "migrating" branch does not migrate the code index: initialize() looks for vectors.bin and chunks.json inside `<store>/hnsw`, while the old pair lies in `<store>`. Such an index is simply built again.
- Verdict: confirmed — the three calls have the same arguments; only the log line differs.

### W4-34 · A · evidence fields computed and never read
- What: `src/agents/autonomy/built-as-specified.ts` unresolvedPrefabGuids (:238-239, set of guids :1022/:1040/:1135), audioClipsBound (:264-265, :1150-1156); `completion-review.ts:25,178-183` recentFailureRetries
- Product lines: 22
- Test lines: 0 (two assertion lines)
- Proof: `grep -rn "unresolvedPrefabGuids\|audioClipsBound\|recentFailureRetries" src web-portal/src scripts | grep -v "\.test\."` -> declarations and assignments only; delivery-measure.ts:57 serialises only the scene names, and no `JSON.stringify` of review evidence exists.
- Verdict: confirmed — assessments are never serialised whole (delivery-measure builds its own payload; campaign-status and build-status pick fields); recentFailureAnswers beside the third field IS read and stays.

### W4-18 · A-owner · per-task cost total written for but never shown
- What: `daemon-storage.ts:655-668` sumBudgetForTask and its statement :629-633
- Product lines: 19
- Test lines: 0 counted
- Proof: `grep -rnw sumBudgetForTask src web-portal/src scripts` -> definition and tests; the campaign twin is used at bootstrap.ts:1809.
- Note: budget rows carry task_id for this; drop or show it.
- Verdict: confirmed — only tests call it; the write side (task_id on budget rows) is live and tested (843b81fe).

### W4-20 · A-owner · the checkpoint's change-review id is never filled in
- What: `task-checkpoint-store.ts:60-70` changeReviewId, clamp :202-209, MAX_REVIEW_ID_CHARS
- Product lines: 19
- Test lines: 40 (task-checkpoint-store.test.ts:270-309)
- Proof: `grep -rn "changeReviewId" src web-portal/src scripts` minus tests -> only the store itself.
- History: d328ddb9 added the field with no producer.
- Note: the doc says the undo record id travels with the checkpoint; no producer sets it and no reader uses it.
- Verdict: confirmed — no producer and no reader outside the store; recounted 19 (11+7+1).

### W4-30 · B · reranker keyword helpers written twice
- What: `src/rag/docs/framework-reranker.ts:28-48` extractQueryTerms, computeKeywordScore; kept `src/rag/reranker.ts:20-40`
- Product lines: 18
- Test lines: 0
- Proof: `grep -rn "function extractQueryTerms\|function computeKeywordScore" src/rag`.
- Note: equal.
- Verdict: confirmed — read both; same result for every input.

### W4-33 · C · leftovers from scaffolding: a "not yet implemented" import guard and an unset option
- What: `src/vault/unity-project-vault.ts:320-331` try/catch around a dynamic import of watcher.js that reports "not yet implemented (Task 9)" (self-vault.ts imports it statically); `metrics-storage.ts:99-100` retentionDays, an option no caller passes
- Product lines: 16
- Test lines: 0
- Proof: `git log -S"not yet implemented" -- src/vault/unity-project-vault.ts` -> only the original phase-1/2 commit; `grep -rn "new MetricsStorage(" src` -> one argument at every call.
- Note: (worktreeTimeoutMs, submoduleTimeoutMs, ConformanceGuard readers are test injection seams and are left out; preferGitWorktree defaults to true, so the worktree path is live.) the double-check after the await stays only if a port keeps an await there.
- Verdict: confirmed — narrowed to two items: the watcher import wrapper (10) and MetricsStorage retentionDays (6), which not even a test sets. maxCacheSize and dimensions are dropped from the entry: tests use them to reach the eviction and small-vector cases.

### W4-26 · C · findDesignDoc loops over candidate roots and does nothing
- What: `src/agents/autonomy/spec-scope.ts:283-294` (roots list incl. "Docsets", empty loop)
- Product lines: 12
- Test lines: 0
- Proof: `sed -n 279,320p src/agents/autonomy/spec-scope.ts` -> loop body is `void entry`, then `break`; only docs/ and the project root are searched.
- Note: "Docsets" is never searched, despite being listed.
- Verdict: confirmed — loop is :283-294, 12 lines; it has had no effect since the first commit (2d011190).

### W4-32 · B · connection guard and statement lookup repeated between task stores
- What: `src/tasks/task-checkpoint-store.ts:326-336`; `src/tasks/task-storage.ts:596-610`
- Product lines: 11
- Test lines: 0
- Proof: `npx jscpd@4 src --min-tokens 70 --min-lines 8 --max-lines 200000 --max-size 20mb` (lists the pair).
- Note: equal except the class name in the error text.
- Verdict: confirmed — bodies equal apart from the class name in the message.

### W4-28 · C · TaskPlanner.enableLearning feeds an instance nothing reads
- What: `src/agents/autonomy/task-planner.ts:254-259`
- Product lines: 6
- Test lines: 0
- Proof: `grep -rnw enableLearning src/core/bootstrap.ts` -> :2751 is the only TaskPlanner caller; `grep -rn "learningResult\.taskPlanner" src` -> none.
- Note: goes together with the bootstrap-wave cleanup of that instance.
- Verdict: confirmed — the only call, bootstrap.ts:2751, configures an instance that is returned and never read (`grep -rn "taskPlanner" src/core`). Two task-planner tests use it to attach a pipeline; they can use startTask.

### W4-07 · D · canvas graph file generated on every index pass
- What: `src/vault/canvas-generator.ts` (374)
- Product lines: 374
- Test lines: 159
- Proof: `grep -rn buildCanvas src` -> both vaults' regenerateCanvas; read by GET /api/vaults/:id/canvas, portal vault graph.
- Note: reachable and used by the portal graph; its only consumer is one optional portal view, yet a whole-vault layout is recomputed and written after every index pass; a port could compute it on request.
- Verdict: refuted — the claim "its only consumer is one optional portal view" is wrong: the agent tool vault_graph_explore reads the same canvas (src/agents/tools/vault-graph-explore-tool.ts:105, registered at tool-registry.ts:630), and docs/vault.md documents the file. When it is recomputed is a speed question, not needless code.

### W4-29 · B · two copies of the glob matcher
- What: `src/vault/glob-match.ts:1-110` (vault `pathGlob`) beside `src/rag/file-pattern.ts` (RAG/search `filePattern`), kept
- Product lines: 110
- Test lines: 0 (cases move)
- Proof: `grep -rn "file-pattern\|glob-match" src | grep import`.
- Note: NOT equal: brace/class syntax, dotfile and case handling and root anchoring differ; unifying changes what a vault pathGlob matches.
- Verdict: refuted — they are two languages, not one written twice, and the claim that file-pattern uses minimatch for matching is wrong (it has its own linear matcher; minimatch only screens patterns for glob). Differences: braces, classes and escapes; names starting with a dot; case; a pattern naming a directory; ** inside a name. Sharing would change what vault queries return. Both were written after patterns froze the event loop (0b7ace9b, 19f4a2a1). The owner may still choose one syntax.

### W4-31 · B · deployment_log table declared twice
- What: `src/daemon/daemon-storage.ts:127-139`; kept: `daemon/deployment/deployment-executor.ts:298-313`
- Product lines: 13
- Test lines: 0
- Proof: `grep -rn "deployment_log" src` -> every read and write is in deployment-executor.ts, which creates the table itself.
- Note: same columns.
- Verdict: refuted — the proof is wrong: daemon-storage.ts:1486 (pruneLedgers) deletes from this table, and the executor that also creates it exists only when deployment is enabled. Without this copy the DELETE fails and the whole pruning transaction with it. If one copy goes, it is the one in deployment-executor.ts (another wave).
