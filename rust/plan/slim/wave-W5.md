# W5 final: sb-memory, sb-learning, sb-kernel

- Wave size: 82 product files, 30,770 product lines; 41,131 test lines in 108 test files (`node tools/totals.mjs`).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported if kept. Entries do not overlap (checked by script). Interface declarations outside the wave's files are not counted.
- Test lines: test cases that exercise only that code, found by name and measured per case. They are close, not exact.
- Result: 31 confirmed, 0 refuted as a whole. Shrunk because part of the claim was live: W5-08, W5-23, W5-27, W5-31 (one field), W5-32. Split: W5-17 and W5-30. Reclassified to A-owner: W5-21, W5-24.
- "Trial deletion": the lines were blanked in a scratch copy of `src` and `npx tsc --noEmit` was run; every remaining error was read to see whether it is a live caller. This was done for all A and A-owner entries and for most of C. It does not see calls by string or cast; those were searched with grep.
- Gaps in the numbers are intentional. Coverage: classes C and D are lower bounds.

The table includes the entries added after review (end of file); the counts in the lines above it do not.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 11 | 2523 | 1832 |
| A-owner | 7 | 334 | 323 |
| B | 9 | 503 | 0 |
| C | 6 | 385 | 208 |
| D | 4 | 1560 | 1564 |

### W5-01 · D · FileMemoryManager, the second (fallback) memory backend
- What: `src/memory/file-memory-manager.ts` (1286 lines) without W5-04 (419) and W5-09 (155)
- Product lines: 712
- Test lines: 569
- Proof: `grep -rn "new FileMemoryManager" src` -> bootstrap-memory.ts:324, for MEMORY_BACKEND=file and when AgentDB fails to start.
- Note: ported if kept; its fallback role is the reason it exists.
- Verdict: confirmed — reachable and working; size re-measured (claimed 708).

### W5-03 · A · AgentDBAdapter: IMemoryManager methods nothing calls
- What: `src/memory/unified/agentdb-adapter.ts` invalidateAnalysis 236-246, getChatHistory 295-312, storeNote 318-362, storeError 364-405, resolveError 407-430, storeEntry 432-446, getEntry 448-461, updateEntry 463-635, deleteEntry 637-639, retrievePaginated 645-671, retrieveSemantic 673-686, archiveOldEntries 733-761, compact 763-769, export 811-839, import 841-895, and helpers only they use: 81-85, 113-123, 926-935, 941-944, 1104-1117, 1119-1165, 1167-1239
- Product lines: 670
- Test lines: 548
- Proof: `grep -rnE "\.(invalidateAnalysis|getChatHistory|storeNote|storeError|resolveError|storeEntry|getEntry|updateEntry|deleteEntry|retrievePaginated|retrieveSemantic|archiveOldEntries)\(" src web-portal/src scripts --include=*.ts --include=*.mjs | grep -v test` -> each hit is on another object (inside src/memory on the raw AgentDBMemory, or a provider).
- Note: live methods: initialize, shutdown, cacheAnalysis, getCachedAnalysis, storeConversation, retrieve, retrieveFromChat (via retrieve), getStats, getHealth, getDecayStats, store getters. The declarations in memory.interface.ts shrink too (not counted).
- Verdict: confirmed — trial deletion of these lines and the interface members gives no error at a caller; history shows no caller of storeNote, export or archiveOldEntries on a memory manager.

### W5-04 · A · The same unused methods in FileMemoryManager
- What: `src/memory/file-memory-manager.ts` 512-521, 581-601, 605-652, 654-703, 705-725, 727-757, 759-774, 776-793, 795-812, 873-898, 900-906, 908-950, 954-971, 973-990, 1040-1077, 1079-1114
- Product lines: 419
- Test lines: 119
- Proof: same grep as W5-03.
- Note: tests counted: 117-155, 159-171, 321-351, 565-602. Other tests use storeNote only to fill the store and need another way to do so.
- Verdict: confirmed — same trial deletion as W5-03. Size corrected from 423 (import ends at 1114).

### W5-06 · A · AgentDBMemory: dead methods and the `patterns` table
- What: `src/memory/unified/agentdb-memory.ts` 98-116, 125-132, 598-606, 678-710, 712-741, 963-981, 1004-1009, 1024-1034, 1048-1068, 1138-1154, 1156-1181, 1183-1197, 1225-1243, 1245-1263, 1386-1388, 1531-1536, 1764-1786, 1788-1823, 1826-1838; agentdb-tiering.ts 46-64; agentdb-sqlite.ts 41-47, 58-59, 93-99, 147-170, 305-321
- Product lines: 409
- Test lines: 148
- Proof: `grep -rnE "\.(storeEntries|retrieveByEmbedding|getById|updateImportance|persistEntry|touch|getMigrationStatus|optimizeIndex|storePattern|getPatterns)\(|createAgentDBMemory|calculateImportanceScore" src scripts --include=*.ts --include=*.mjs | grep -v test` -> definitions, W5-03, and other classes.
- Note: do W5-03 first (it alone uses persistEntry and getById). The two calls of migratePatternDedup in agentdb-sqlite.ts (228, 247) go too. storeNote/storeConversation also fill the store in many tests; those need another call.
- Verdict: confirmed — trial deletion clean apart from leftovers; `git log -S"storePattern(" -- src` shows no production caller ever. Claimed 420.

### W5-07 · D · Capability registry, guard and bindings (off by default)
- What: `src/agent-core/control/capability-registry.ts`, `capability-guard.ts`, `capability-bindings.ts`, without W5-24
- Product lines: 440
- Test lines: 391
- Proof: `grep -rn "scoring+capability" src` -> on only in the AGENT_CORE_FLAG_SET values `v2-all+scoring+capability[+streaming]`; used at bootstrap.ts:1490-1507 and orchestrator.ts:5668-5673.
- Note: ported if kept.
- Verdict: confirmed — reachable by setting, off by default.

### W5-08 · D · Tool-chain rollback and parallel steps (off by default)
- What: `src/learning/chains/chain-rollback.ts` (184); composite-tool.ts executeDAG 276-412, rollback branch 430-453
- Product lines: 345
- Test lines: 508
- Proof: `grep -rn "CHAIN_ROLLBACK_ENABLED\|CHAIN_PARALLEL_ENABLED" src/config` -> both real settings, default false.
- Note: ported if kept.
- Verdict: confirmed — shrunk from 390: composite-tool.ts 472-521 (buildStepInputFromDAG, dagStepIndex, resolveDAGSourceKey) is also used by the default sequential path (:118, :238).

### W5-09 · B · Two TF-IDF text indexes
- What: `src/memory/file-memory-manager.ts:51-205` OptimizedTextIndex beside `src/memory/text-index.ts` TextIndex
- Product lines: 155
- Test lines: 0
- Proof: `grep -n "class OptimizedTextIndex" src/memory/file-memory-manager.ts; grep -n "class TextIndex\|export function computeTF" src/memory/text-index.ts`
- Note: nearly equal. IDF formula is the same; term frequency is scaled differently, which cancels in the cosine, so ranking is equal. The kept type needs the caches and the idfVersion counter.
- Verdict: confirmed — formulas compared line by line.

### W5-10 · A · Learning storage: methods and tables with no reader or writer
- What: `src/learning/storage/learning-storage.ts` deleteInstinct, createTrajectoryImmediate, getErrorPatterns, searchErrorPatterns, createSolution, updateSolutionStats, recordObservationImmediate, getEvolutionProposals, debugClearRuntimeArtifactOwnership, getInstinctsByScope with their row types and statements: 226-239, 327, 332-350, 1221-1233, 1530-1534, 1890-1916, 2095-2111, 2113-2132, 2136-2152, 2154-2159, 2174-2192, 2272-2299, 2504-2513, 3498-3517, 3695-3709, 3727-3743, 3933-3944, 3960-3972
- Product lines: 273
- Test lines: 111
- Proof: `grep -rnwE "deleteInstinct|createTrajectoryImmediate|searchErrorPatterns|createSolution|updateSolutionStats|recordObservationImmediate|getEvolutionProposals|debugClearRuntimeArtifactOwnership|getInstinctsByScope" src web-portal/src scripts --include=*.ts --include=*.mjs | grep -v "test\|learning-storage.ts"` -> none; getErrorPatterns is called only by W5-12.
- Note: createTrajectoryImmediate fills the store in many tests; those need another call. Old databases may keep the tables.
- Verdict: confirmed — trial deletion together with W5-12 leaves only unused imports; no caller of createSolution in history. Claimed 265.

### W5-11 · A · Five-factor confidence model
- What: `src/learning/scoring/confidence-scorer.ts` 16-37, 40-41, 48-54, 76-77, 84-86, 91-116, 223-235, 237-300, 366-423, 448-460, 462-487; re-export learning/index.ts:46 (part)
- Product lines: 236
- Test lines: 261
- Proof: `grep -rnE "\.(calculate|getStatus|getConfidenceInterval|compareConfidence|getInterventionTier|getFactorBreakdown)\(|calculateEloRating|wilsonScoreInterval" src/learning src/agents src/core --include=*.ts | grep -v test` -> no call on a ConfidenceScorer.
- Note: keep the constructor's starting evidence, updateConfidence, applyEvidence, confidenceAfterCleanRuns, getVerdictScore. The confidence-weights setting (bootstrap.ts:2735) feeds only this and has no effect.
- Verdict: confirmed — trial deletion: only the re-export and the bootstrap option break. Claimed 262; parts of the constructor stay.

### W5-12 · A · PatternMatcher: semantic, error-pattern and best-match lookups
- What: `src/learning/matching/pattern-matcher.ts` 545-607, 609-689, 691-714, 716-728, 885-935; re-export learning/index.ts:47 (part)
- Product lines: 232
- Test lines: 327
- Proof: `grep -rnE "findSimilarInstinctsSemantic|findMatchingErrorPatterns|\.isApplicable\(|getBestMatch\(|extractKeywords\(|jaccardSimilarity" src web-portal/src scripts --include=*.ts | grep -v test` -> definitions, the re-export and calls among themselves.
- Note: the embedder field stays; live code uses it.
- Verdict: confirmed — trial deletion: only the re-export breaks. Claimed 240.

### W5-13 · A-owner · Linking one person across channels
- What: `src/memory/unified/user-profile-store.ts` 111-123, 396-412, 414-427, 429-443, 445-450
- Product lines: 65
- Test lines: 40
- Proof: `grep -rnE "linkIdentity\(|confirmIdentityLink\(|getLinkedIdentities\(" src web-portal/src scripts | grep -v test` -> definitions only.
- Note: resolveLinkedIdentity is called in about ten places (orchestrator, setup, review, port), and without a writer it always answers null. Those callers belong to another wave.
- Verdict: confirmed — written in ca8baa25 (2026-03-22), confirmation step in 66840a61 (2026-09-17); a production writer never existed. Claimed 75.

### W5-14 · C · Model gateway: chunk tee and visible-answer capture
- What: `src/agent-core/model/model-gateway.ts` 92, 119-148, 151-152, 156, 158-159, 181-198, 200-202, 227
- Product lines: 58
- Test lines: 47
- Proof: `grep -rn "new ModelGateway" src --include=*.ts | grep -v test` -> orchestrator.ts:1481, one argument; `grep -rn "attachChunkObserver\|visibleAnswerCapture" src | grep -v test` -> only model-gateway.ts.
- Note: keep the silentStream parameter and the model.delta event at 225-226.
- Verdict: confirmed — trial deletion breaks only this file; never connected since f2bb0070. Claimed 70.

### W5-15 · C · Evolution proposals are written and never read
- What: `src/learning/runtime-artifact-manager.ts:182-184`; learning-storage.ts 268-282, 558-564, 1041-1099, 2251-2270
- Product lines: 104
- Test lines: 15
- Proof: `grep -rn evolution_proposals src scripts` -> learning-storage.ts and a README; the only SELECT is in getEvolutionProposals (W5-10).
- Note: runEvolution counts `proposalCreated` (learning-pipeline.ts:2023); it equals `created`, so keep that flag and drop only the rows and the table.
- Verdict: confirmed — holds with that limit. Claimed 110.

### W5-16 · D · Error-pattern records that are only counted
- What: learning-storage.ts 211-224, 321-322, 1213-1220, 2076-2093; learning-pipeline.ts recordErrorPattern 2387-2407
- Product lines: 63
- Test lines: 96
- Proof: `grep -rn "errorPatternCount" src --include=*.ts | grep -v test` -> stats, the learning-stats tool, the digest.
- Note: a counter would give the same output.
- Verdict: confirmed — written from learning-pipeline.ts:1133 and :2412; the only readers of the row content are dead (W5-10). Claimed 70.

### W5-17 · A · Memory migration: static rollback and BackwardCompatibleMemory
- What: `src/memory/unified/migration.ts` 532-550, 646-680
- Product lines: 54
- Test lines: 10
- Proof: `grep -rn "BackwardCompatibleMemory\|MemoryMigrator.rollback" src scripts` -> definition, test, src/memory/README.md:59.
- Note: the migration itself stays; the README line goes.
- Verdict: confirmed — split: the unused options are W5-17b.

### W5-17b · C · Memory migration: options nobody sets
- What: `src/memory/unified/migration.ts` generateEmbeddings, persistentCutoffDays, dryRun, skipExisting: 115-116, 119-128, 137, 139-141, 176, 371-378, 380-384, 439-444
- Product lines: 36
- Test lines: 21
- Proof: `grep -n "dryRun\|skipExisting\|generateEmbeddings\|persistentCutoffDays" src/memory/unified/migration.ts`; bootstrap-memory.ts:300 calls runAutomaticMigration(path, memory) without options.
- Note: generateEmbeddings and persistentCutoffDays are never read; the skipExisting branch is empty; four `!dryRun` conditions also go (not counted).
- Verdict: confirmed — split from W5-17 and counted.

### W5-18 · A · agentdb-vector.ts: two unused functions
- What: `src/memory/unified/agentdb-vector.ts` generateEmbedding 212-222, detectAndHandleDimensionMismatch 303-344
- Product lines: 53
- Test lines: 129
- Proof: `grep -rn "detectAndHandleDimensionMismatch" src --include=*.ts | grep -v test` -> definition; `grep -rnw generateEmbedding src/memory --include=*.ts | grep -v test` -> no importer.
- Note: a size mismatch is handled by rebuildHnswIndex since 2b6ac2e3; that stays.
- Verdict: confirmed — trial deletion clean; the function of the same name in stage-agents is another one.

### W5-19 · A-owner · Trajectory-level credit, off with no way to turn it on
- What: `src/learning/pipeline/learning-pipeline.ts` 1362, 1364-1379, 1411-1453, 2459-2470, 2694-2702
- Product lines: 81
- Test lines: 94
- Proof: `grep -rn "trajectoryLevelCredit" src --include=*.ts | grep -v test` -> the default `false` (learning/types.ts:695) and reads; nothing sets it.
- Note: isTrajectoryLevelCreditEnabled is called (orchestrator.ts:3993, bootstrap.ts:2273, bootstrap-wiring.ts:181) and always answers false; task-planner.ts:247 and orchestrator.ts:4040 pass the rule ids along. Those lines belong to other waves. Keep isInstinctRelevantToTool.
- Verdict: confirmed — left off on purpose in b7945524, so the owner decides. Claimed 75.

### W5-20 · C · TierRouter pass-through on ProviderRouter
- What: `src/agent-core/routing/provider-router.ts` 83-91, 145-146, 174-204
- Product lines: 42
- Test lines: 0
- Proof: `grep -rn "resolveForTier\|setTierRouter" src --include=*.ts | grep -v test` -> set once (stage-agents.ts:330), resolveForTier never called.
- Note: delegation calls TierRouter directly. The one setter call goes with it (other wave, not counted).
- Verdict: confirmed — trial deletion breaks only the setter's type; no caller in history (2e4d9d89). Claimed 45.

### W5-21 · A-owner · Event bus replay buffer that nothing reads
- What: `src/agent-core/events/event-bus.ts` 32-38, 46-49, 60-61, 64, 68, 70-73, 75, 91-95, 108-114, 133-136; control-plane.ts 69-70; bounded-sink.ts maxQueue 19-20
- Product lines: 40
- Test lines: 27
- Proof: `grep -rnE "\.since\(|ringCapacity|maxQueue" src/agent-core --include=*.ts | grep -v test` -> only the definitions and their own defaults; no caller reads or sets them.
- Note: the sequence number on each event, and its getter, stay.
- Verdict: confirmed — reclassified from C: the comments describe a feature (portal catch-up) that was never connected. Claimed 40.

### W5-23 · A · Run clock, budget and health leftovers
- What: `src/agent-core/control/run-clock.ts` 34, 43-45, 48, 119-121, 123-131, 199-203, 205-207, 233-242; budget.ts 35-36, 59, 81-83, 86; failure-ledger.ts 30-31, 72, 89-95; iteration-health-core-adapter.ts 84-90; agents/iteration-health-tracker.ts 55, 57-59, 104-109, 126-130, 132-134
- Product lines: 77
- Test lines: 93
- Proof: `grep -rnE "\.(touchTask|accumulatedSilentMs|reArmOnConfigChange|reArm|inputTokensSeen|getStatusLevel|getTaskDurationMs|getBackoffMs)\b" src --include=*.ts | grep -v test` -> none outside the classes.
- Note: getFailureRate and shouldAbort in the tracker are live and stay.
- Verdict: confirmed — trial deletion leaves only unused imports. Claimed 85; live lines taken out.

### W5-24 · A-owner · Capability registry: the unused "what may be offered" side
- What: `src/agent-core/control/capability-registry.ts` 63-69, 214-217, 244-254, 256-259; capability-bindings.ts 26, 40-50
- Product lines: 38
- Test lines: 38
- Proof: `grep -rnE "\.(getState|advertisement|isLive)\(" src --include=*.ts | grep -i capab | grep -v test` -> none; orchestrator.ts:5669 passes only requiresBridge.
- Note: counted apart from W5-07.
- Verdict: confirmed — reclassified from A: the comments describe it as a planned read side. Trial deletion finds no caller.

### W5-25 · C · Factor columns on learned rules: written, never used
- What: learning-storage.ts 679-683, 1381-1385, 1440-1444, 3294-3301, 3489-3496, 3634-3638, 3899-3903; agents/instinct-retriever.ts 178-179; learning/feedback/feedback-handler.ts 126
- Product lines: 44
- Test lines: 40
- Proof: `grep -rnE "factor_|factor(Recency|Consistency|UserValidation|ScopeBreadth|CrossSession)" src web-portal/src --include=*.ts --include=*.tsx | grep -v test` -> read only by calculate() (W5-11).
- Note: goes with W5-11. recordOutcome stays; only its factor write goes.
- Verdict: confirmed — receivers checked in both spellings, source and portal.

### W5-26 · A · Small dead members in learning
- What: learning-pipeline.ts 1892-1895, 2315-2328; intervention-types.ts tierFromAction 69-80; error-learning-hooks.ts 75-80, 255-260, 279-287, 577, 802-823, 825-831; chain-manager.ts activeCount 305-308
- Product lines: 85
- Test lines: 56
- Proof: `grep -rnE "getQuarantinedInstincts|enforceMaxInstincts|tierFromAction|clearActiveErrors|unjudgedExposures|\.activeCount\b" src --include=*.ts | grep -v test` -> this code only.
- Note: disable() has one caller, ErrorRecovery.disableLearning (error-recovery.ts:281), which nothing calls; resolutionTimeMs is written at error-recovery.ts:349 and never read. Both lines are in another wave. At error-learning-hooks.ts:797 only the counter part goes; the `shownGuidance.delete(id)` in that line is live and stays (not counted).
- Verdict: confirmed — trial deletion breaks only those two lines. Claimed 78.

### W5-27 · A-owner · Removing a tool does not retire the chains built on it
- What: `src/learning/chains/chain-manager.ts` handleToolRemoved 250-277
- Product lines: 28
- Test lines: 52
- Proof: `grep -rn "handleToolRemoved" src --include=*.ts | grep -v test` -> definition only.
- Note: today such a chain stays listed and answers with an error at the missing step.
- Verdict: confirmed — shrunk from 32: composite-tool.ts containsTool 86-89 is used by the live isCompositeTool check (chain-manager.ts:33). Never called since dcc20b80.

### W5-29 · B · Strada core seeds repeat seedInstincts
- What: `src/learning/seeds/strada-core-seeds.ts` 97-103, 111-116, 124-156 beside `seeds/seed-utils.ts`
- Product lines: 46
- Test lines: 0
- Proof: `diff <(sed -n 109,157p src/learning/seeds/strada-core-seeds.ts) <(sed -n '/export async function/,$p' src/learning/seeds/seed-utils.ts)`
- Note: differs: the core copy also refreshes the text of a built-in rule already stored (117-123), a fix for a real failure. The shared function must take that over.
- Verdict: confirmed — rest is equal except comments and the tag. Claimed 48.

### W5-30 · A · Text index: rebuild and document count
- What: `src/memory/text-index.ts` 164-174, 176-179
- Product lines: 15
- Test lines: 30
- Proof: `grep -rnE "\.getDocumentCount\(|\.rebuild\(" src --include=*.ts | grep -v test` -> no call on a TextIndex.
- Note: a few tests read getDocumentCount and need another check.
- Verdict: confirmed — split: the profile summary is W5-30b. Trial deletion clean.

### W5-30b · A-owner · Conversation summary on the user profile is never written
- What: `src/memory/unified/user-profile-store.ts` 162, 217-231, 298-310
- Product lines: 29
- Test lines: 41
- Proof: `grep -rn "updateContextSummary" src --include=*.ts | grep -v test` -> definition only.
- Note: still read at orchestrator-context-builder.ts:369, so that block only appears for old rows. The writer went away in 4f9e2bca.
- Verdict: confirmed — split from W5-30.

### W5-31 · C · Small options and fields nobody sets or reads
- What: routing/consensus-manager.ts maxProviders 34, 43; provider-router.ts allowedProviderNames 216, 323, 369, 547, 549-551, 560-562; trajectory-phase-signal-retriever.ts getSignalForProvider and success/failure counts 15-16, 81-82, 101-102, 115-119, 135-136, 152-163, 222-227, 229-236; verdict-loop-action.ts notice 40-49, 52; agents/failure-classifier.ts errorCode/suggestion 14-15, 21, 28, 33, 38, 43, 48, 52, 59, 62-63, 70-71; consolidation-engine.ts agentId 269, 288, 321; embedding-queue.ts options 22-23; learning-pipeline.ts confidence boosts 2590-2598, 2659-2669
- Product lines: 101
- Test lines: 85
- Proof: `grep -rn "allowedProviderNames\|getSignalForProvider\|maxProviders" src --include=*.ts | grep -v test`; `grep -rn "MAX_INITIAL" src/learning` -> the cap equals the base 0.5, so no boost can raise the result.
- Note: CONSENSUS_MAX_PROVIDERS therefore has no effect. The re-embed `shouldStop` option (agentdb-memory.ts:1738) is never passed either (part of a line, not counted).
- Verdict: confirmed — the claim that the candidate field verdictScore (:28) is never set is wrong: it is set at :200 and used, so it stays. The rest was trial-deleted, except the confidence boosts, which were checked by reading. Claimed 82; the unread counts and classifier fields were not fully counted.

### W5-32 · B · Small copied blocks
- What: agentdb-retrieval.ts 565-578 (as rag/vector-math.ts:51); agentdb-vector.ts 795-809 (as 443-457); agents/trajectory-replay-retriever.ts 156-161 (as 138-143)
- Product lines: 35
- Test lines: 0
- Proof: `sed -n` on the listed ranges.
- Note: the cosine differs only in how it avoids division by zero (1e-10 added, or a zero check); the other two are equal.
- Verdict: confirmed — shrunk from 39: the composite-tool lines are part of W5-08, and the replay blocks differ after the first six lines.

### W5-33 · A-owner · Learning bridge (finished tools to learning) never attached
- What: `src/agent-core/events/learning-bridge.ts` (45); control-plane.ts 35, 63-67, 126-127
- Product lines: 53
- Test lines: 31
- Proof: `grep -rn "createControlPlane(" src --include=*.ts | grep -v test` -> runner-factory.ts:70, without `learning`.
- Note: the orchestrator already sends tool results to learning (emitToolResult), so wiring this as it is would count each result twice. Dropping it is the safe choice.
- Verdict: confirmed — confirmed. Claimed 54.

## Added after review: duplicates in large files (judged once, by one agent)

These entries are not in the totals at the top of this file.
Of nine reported pairs, six are added here, two (agentdb-adapter.ts:351-364 and :394-407) are already counted in W5-03, and one (the statement helper shared with goal-storage.ts) is counted in W6-X1.


### W5-X1 · B · Three rebuilds of the learned-rules table for old databases
- What: `src/learning/storage/learning-storage.ts` migrateStatusConstraint 779-863 and migrateTypeConstraint 865-943 (kept: migrateTypeConstraintV2 945-1039)
- Product lines: 164
- Test lines: 0
- Proof: `grep -n "instincts RENAME TO" src/learning/storage/learning-storage.ts` -> three times rename, create, copy, index, drop. All three run at every start (:553, :556, :707), each only when its probe row is refused.
- Note: Not equal in text: each allows a longer list of types and statuses, and the last one allows all of them. The two older ones only prepare a table that the last one builds again. The pair reported was the second and the third; the first is the same case.
- Verdict: confirmed — tested in a scratch script with node's SQLite on four invented old databases: with the two older methods switched off, all tables, columns, rows and rule links came out the same. The one difference: two indexes are missing until the next start, because the last method creates them while the old table still holds their names. The port must create the indexes after dropping the old table.

### W5-X2 · B · Stored memory row turned into an entry, twice
- What: `src/memory/unified/agentdb-sqlite.ts:503-530, 532-535` in loadEntriesWithoutHnsw (kept: `agentdb-memory.ts:1556-1589` in loadEntries)
- Product lines: 32
- Test lines: 0
- Proof: compare the two ranges; callers: agentdb-memory.ts:407 (normal start) and agentdb-vector.ts:394 (index rebuild).
- Note: Equal but for one field: the normal start works out a missing `embeddingProvenance` from the vector, the rebuild leaves it empty (:531, not counted) so that the entry is embedded again. A shared reader must leave that field to its caller.
- Verdict: confirmed — same fields and defaults, line by line.

### W5-X3 · B · Creating a learned rule: the second half written twice
- What: `src/learning/pipeline/learning-pipeline.ts` considerInstinctCreation 1559, 1567-1570, 1574-1577, 1580-1593 (kept: createInstinct 1635-1665)
- Product lines: 23
- Test lines: 0
- Proof: `sed -n 1558,1593p` and `sed -n 1635,1665p` of the file -> same id, empty statistics, tags, origin, then the same save, scope, promotion, embedding, limit and note steps.
- Note: Equal. After its duplicate and confidence checks, considerInstinctCreation can call createInstinct.
- Verdict: confirmed — createInstinct already takes every value that differs (name, type, status, confidence, conditions).

### W5-X4 · B · The value list of a learned rule for insert and for update
- What: `src/learning/storage/learning-storage.ts` updateInstinct 1420-1427, 1429-1439, 1445-1446 (kept: createInstinct 1359-1387)
- Product lines: 21
- Test lines: 0
- Proof: `sed -n 1357,1388p` and `sed -n 1419,1448p` of the file.
- Note: The shared values and defaults are equal. Differences: insert also writes id, embedding and created_at; update sets updated_at to now. The five factor lines (1440-1444) are counted in W5-25.
- Verdict: confirmed — one function for the shared values serves both.

### W5-X5 · B · The memory store hands the same fields to its helpers in three objects
- What: `src/memory/unified/agentdb-memory.ts` getVectorCtx 248-254 and getTieringCtx 275-284 (kept: getSqliteCtx 225-241 and the rest of getVectorCtx)
- Product lines: 17
- Test lines: 0
- Proof: `sed -n 224,293p src/memory/unified/agentdb-memory.ts`.
- Note: Equal getters. Differences: only getSqliteCtx has the two health flags, and getTieringCtx gives read-only access to the index. The flags are optional on purpose for the other two, and only initSqlite sets them.
- Verdict: confirmed — one object with all fields can serve the database, vector and tiering helpers.

### W5-X6 · B · Finding or starting a run's record, twice
- What: `src/learning/pipeline/learning-pipeline.ts:591-600` in noteGuidanceApplied (kept: 497-506)
- Product lines: 10
- Test lines: 0
- Proof: `grep -n -B4 -A6 MAX_SHOWN_RUNS src/learning/pipeline/learning-pipeline.ts`.
- Note: Equal but for the variable name. Lines 424-433 do the same for another map and could share the helper (not counted).
- Verdict: confirmed — same map, same limit of 200 runs, same removal of the oldest.
