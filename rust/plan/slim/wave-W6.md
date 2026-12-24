# W6 final: sb-acceptance, sb-goals, sb-tools, sb-browser, sb-session, sb-prompt

- Wave size: 116 product files, 41,810 product lines; 33,533 test lines in the 98 test files named after those files (`<file>.test.ts`, `<file>.<word>.test.ts`; other tests are not in that number).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported. Entries do not overlap. Test lines count only cases that exercise that code alone.
- Result: 29 confirmed, 4 refuted. W6-22 was split into W6-22 and W6-22b.
- Coverage: the finder read about a dozen of the 116 files closely and screened the rest by machine, so classes C and D are lower bounds.
- History: checked with the full clone, except for W6-13, W6-14 and W6-18 (plain repeated code and re-exports), where only the current code was read.

The table includes the entries added after review (end of file); the counts in the lines above it do not.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 7 | 747 | 779 |
| A-owner | 4 | 264 | 109 |
| B | 6 | 167 | 0 |
| C | 6 | 106 | 15 |
| D | 7 | 4104 | 4919 |

### W6-01 · A · diff generation and channel diff formatting have no production caller
- What: `src/utils/diff-formatter.ts:1-267` (whole); `src/utils/diff-generator.ts` except the `DiffStats`/`FileDiff`/`BatchDiff` interfaces (:13-37)
- Product lines: 518
- Test lines: 678
- Proof: `grep -rnE "diff-formatter|diff-generator" src web-portal/src scripts` -> the two files, their tests, a README, and type-only imports of the interfaces. `grep -rn "from \"diff\"" src` -> only diff-generator.ts.
- Note: the interfaces stay (type imports). The `diff` npm dependency goes too. 
- Verdict: confirmed — no import but the tests and type-only ones; `git log -S"diff-formatter" -- src` shows the last caller, the Telegram diff message, was removed in 55a635af (2026-06-02). It was wired once and dropped, so class A, not A-owner.

### W6-02 · A-owner · Mermaid goal diagrams and "parallelizable" marks are never asked for
- What: `src/visualization/mermaid-renderer.ts:1-127`; `src/goals/goal-renderer.ts` options `:38-51`, mermaid branch `:63-70`, parallelizable pass `:88-106`, mark `:216-220`, import `:13`, parameter `:193`
- Product lines: 175
- Test lines: 35
- Proof: `grep -rn "renderGoalTree(" src` -> one production call, `goal-resume.ts:158`, with no options. `grep -rn "mermaid-renderer" src` -> only goal-renderer.ts.
- Note: the ```` ```mermaid ```` handling in orchestrator.ts and the portal canvas reads fences in model output; it does not use this code.
- Verdict: confirmed — only goal-resume.ts:158 calls the renderer, without options. Re-measured: 127 + goal-renderer.ts lines 13, 38-51, 63-70, 88-106, 193, 216-220 (48); tests :259-294. History (02f9c1b8, 6efe7ae8) shows features, no failure guarded.

### W6-03 · A · switching the global personality profile is never called
- What: `src/agents/soul/soul-loader.ts:231-270` `switchProfile`, `switchInFlight` :24
- Product lines: 42
- Test lines: 45
- Proof: `grep -rn "switchProfile" src web-portal/src` -> the definition, an interface member in `dashboard/server-types.ts:160`, tests. No call.
- Note: persona switching is per user (`setActivePersona`). Consequence: `getActiveProfile()` always returns "default"; its callers' other branches can go with it (not counted).
- Verdict: confirmed — commits 1ce266ad, 7abf6168 and ec70f0f0 removed the callers on purpose (no global mutation; persona is per user). activeProfileName is otherwise only ever set to "default".

### W6-04 · A · old vault-aware overload of buildProjectContext
- What: `src/agents/context/strada-knowledge.ts:544-554` `BuildProjectContextInput`, `:662-703` overload signatures and async branch
- Product lines: 37
- Test lines: 0
- Proof: `grep -rn "buildProjectContext" src` -> one production call, `orchestrator.ts:2054`, with a string. Tests call only the string form.
- Note: replaced by `buildVaultProjectContext` (`agent-core/engine/setup.ts:174`).
- Verdict: confirmed — line spans recounted (:544-554, :662-664, :666-667, :669, :680-699). The one production call passes a string; all test calls do too.

### W6-05 · A · small unused campaign declarations
- What: `scope-report.ts:62-69` `acceptanceTestRows`; `requirement-rows.ts:1677-1680` `rowsToGaps`; `requirement-identity.ts:350-368` `isCosmeticRewording` (+doc); `negative-controls.ts:269-270` `NEGATIVE_CONTROL_SETTINGS_PATH`; `types.ts:191-193` `reconcileDeferred`; `campaign-storage.ts:961-974` `hasActiveForProject`, `:653-656` `deleteAcceptance`
- Product lines: 54
- Test lines: 29
- Proof: `grep -rnw <name> src scripts` for each -> definition (and tests) only. `campaign-manager.ts:5904,5924` filters by `TEST_ROW_KINDS` itself.
- Note: `hasActiveForProject` is test-only, superseded by `hasActiveHere` (campaign-manager.ts:1206). `isCosmeticRewording` is a one-line comparison of `contentFingerprint`; its rule tests move to that.
- Verdict: confirmed — each name grepped again over src, scripts, portal and docs; sizes sum to 54. Tests were undercounted: also acceptanceTestRows (campaign-scope-report.test.ts:488-496) and two hasActiveForProject assertions. `reconcileDeferred` may stand in old stored rows, but nothing reads it: a reader must tolerate the key.

### W6-06 · A · GoalStorage.saveTree (superseded by upsertTree)
- What: `src/goals/goal-storage.ts:227-270 and the blank line after` `saveTree`; statements `insertTree`/`insertNode` `:165-172`
- Product lines: 53
- Test lines: 0
- Proof: `grep -rn "saveTree\|insertTree\|insertNode" src` -> only goal-storage.ts and its test.
- Note: same node-by-node write as `upsertTree`, plain INSERT.
- Verdict: confirmed — production writes only through upsertTree (three callers). The row-replacing failure of b83b07f3 is guarded in upsertTree, which stays.

### W6-07 · A-owner · delivery package text renderer
- What: `src/campaign/delivery-package.ts:1159-1193` `renderDeliveryPackage`
- Product lines: 35
- Test lines: 18
- Proof: `grep -rn "renderDeliveryPackage" src scripts web-portal/src` -> definition and test only.
- Note: its doc says the report line and CLI render from it; neither does.
- Verdict: confirmed — `git log -S"renderDeliveryPackage("` shows it never had a production caller. Function and doc are :1159-1193 (35 lines).

### W6-08 · A-owner · play-through scenarios were meant to close requirements
- What: `src/campaign/playthrough-scenarios.ts:213-248` `REQUIREMENT_SCENARIOS`, `scenariosForRequirement`, `isRequirementShownByPlaythrough`; their re-export in `playthrough-verdict.ts:29`
- Product lines: 37
- Test lines: 21
- Proof: `grep -rn "scenariosForRequirement\|isRequirementShownByPlaythrough" src` -> definition, re-export, test.
- Note: the scenario parsing and report lines stay (used).
- Verdict: confirmed — only one commit (e34afcf9) ever touched the names; no caller was added. The gate never credits these results, so today the requirement simply stays open.

### W6-09 · A · test-only reset hooks
- What: `tools/file-read.ts:43-48` `resetVaultFileReadStats`; `tools/introspection-helpers.ts:64-69` `resetToolRateLimit`; `orchestrator-session-manager.ts:54-58` `__resetSessionPersistenceNotices`; `memory-refresher.ts:248-257` `MemoryRefresher.reset`
- Product lines: 27
- Test lines: 24
- Proof: `grep -rnw <name> src` -> no production call (for `reset`: `grep -rn "Refresher\.reset" src`).
- Verdict: confirmed — no production call. MemoryRefresher.reset has its own test (memory-refresher.test.ts:750-773), not counted by the finder. A Rust port may still want equivalents for tests of process-wide state.

### W6-10 · A-owner · per-session reflection-override tally is saved but never filled
- What: `src/agents/orchestrator-session-manager.ts:82-89` field, `:841` write-out, `:877-883,916` restore
- Product lines: 17
- Test lines: 35
- Proof: `grep -rn "reflectionOverrideCount" src` -> nothing assigns `session.reflectionOverrideCount` from the run; `AgentState.reflectionOverrideCount` starts at 0 each task.
- Note: old session files that carry the key can be read and ignored.
- Verdict: confirmed — the live counter is AgentState.reflectionOverrideCount (v2-agent-runner.ts:755); no commit ever assigned the session field from it (`git log -S"session.reflectionOverrideCount"` -> only the save line). The loop guard itself works and stays.

### W6-11 · A · written vision report block
- What: `src/campaign/visual-conformance.ts:447-462` `renderVisualConformance`
- Product lines: 16
- Test lines: 3
- Proof: `grep -rn "renderVisualConformance" src` -> definition and test; reports use `renderVisualAcceptance`/`deliveryVisualBlock`.
- Verdict: confirmed — 4130ff0c (2026-09-17) replaced its use in the report by renderVisualAcceptance: superseded, so class A, not A-owner. The span is :447-462.

### W6-12 · B · history tool-pairing repair exists three times (the compaction copy)
- What: `src/agents/session-compaction.ts:232-318` `dropOrphanToolMessages`, `dropEmptyAssistantTurns` (copy that would go); also `conversation-normalizer.ts` `normalizeConversation` (kept) and `providers/tool-pairing.ts` (another wave)
- Product lines: 84
- Test lines: 0
- Proof: `grep -rn "normalizeConversation\|dropOrphanToolMessages\|tool-pairing" src --include=*.ts` -> all three run in production (orchestrator.ts:4181; claude/openai/ollama providers; compaction).
- Note: the closest pair is in fact `normalizeConversation` and `providers/tool-pairing.ts` (`repairConversationToolPairing`): `orphanAsText` and the interrupted-result wording are copied, and both run before a provider call. If one of those two goes it is tool-pairing.ts, a provider-wave file, so it is not counted here. The compaction copy claimed here is the least equal: compaction drops an unanswered call and an orphan result; the normalizer records an "interrupted" error result for the call and turns the orphan result into text. Unifying means choosing one rule; `repairHead`/`capRollingSummary` stay.
- Verdict: refuted — the copies are not equal and this one guards a failure that happened: 086bc8fc (orphan pairs caused a provider 400 that was saved and broke the session) and b77c6a0e (empty assistant turns). Compaction must drop what it cut; the normalizer would put cut results back as text and add "interrupted" errors for calls that did finish. The normalizer/tool-pairing.ts pair belongs to the provider wave.

### W6-13 · B · repeated tool boilerplate
- What: `tools/dotnet-tools.ts:343-364`=`:610-631` (project/configuration arguments); `obsidian-append-tool.ts:60-74`=`obsidian-search-tool.ts:41-55` (vault pick); `vault-graph-explore-tool.ts:59-72`=`vault-search-tool.ts:116-129` (registry/query checks); `vault-search-tool.ts:317-327`=`:328-338` (empty-result reply)
- Product lines: 62
- Test lines: 0
- Proof: `sed -n '343,364p;610,631p' src/agents/tools/dotnet-tools.ts; sed -n 60,74p src/agents/tools/obsidian-append-tool.ts; sed -n 41,55p src/agents/tools/obsidian-search-tool.ts; sed -n 59,72p src/agents/tools/vault-graph-explore-tool.ts; sed -n 116,129p src/agents/tools/vault-search-tool.ts; sed -n 317,338p src/agents/tools/vault-search-tool.ts`
- Note: dotnet and result-reply copies equal; vault-search also requires a minimum query length, graph-explore only non-empty.
- Verdict: confirmed — all four pairs read side by side; spans 22 + 15 + 14 + 11. Equal but for the minimum query length named in the note.

### W6-14 · B · single-node fallback goal tree built by hand
- What: `src/goals/goal-decomposer.ts:715-755` `buildSingleNodeTree` vs `goals/types.ts:144-170` `buildGoalTreeFromBlock` (kept)
- Product lines: 41
- Test lines: 0
- Proof: `grep -rn "buildGoalTreeFromBlock\|buildSingleNodeTree" src`
- Note: same root+one-child shape; the plan summary text is a parameter of the kept function.
- Verdict: confirmed — span is :715-755. buildGoalTreeFromBlock takes planSummary as a parameter, so it can pass the exact text "Fallback single-step execution" that supervisor-brain.ts:665 compares; with that the results are equal.

### W6-15 · B · project-world memory layer loaded twice
- What: `src/agents/orchestrator-trajectory-replay.ts:76-107` `buildProjectWorldMemoryLayer` vs `orchestrator-context-builder.ts:285-314` (kept)
- Product lines: 32
- Test lines: 0
- Proof: `grep -rn "buildProjectWorldMemoryLayer" src` -> two definitions, one caller each.
- Note: equal; arguments differ (`ctx` vs two values).
- Verdict: confirmed — both bodies read side by side: identical apart from where the two values come from. The copy came from a file split (a30a28d3).

### W6-16 · B · `clip` one-line shortener copied
- What: `clip` in `campaign/review-findings.ts:97`, `scope-report.ts:35`, `scope-settle.ts:32`, `acceptance-prompt.ts:40`, `supervisor/stopped-plan-summary.ts:72` (5 copies besides `scope-verdict.ts:106`)
- Product lines: 16
- Test lines: 0
- Proof: `grep -rn -A3 "function clip" src/campaign src/supervisor`
- Note: equal (collapse whitespace, cut with …). `acceptance-author.ts:148` differs and is excluded.
- Verdict: confirmed — four copies of 4 lines in W6 files, same result as scope-verdict.ts:106 (one calls a helper). Shrunk: the fifth copy (supervisor/stopped-plan-summary.ts:72-75, 4 lines) is a W8 file and belongs to that wave.

### W6-17 · B · Turkish-text detector copied
- What: `TURKISH_HINT_RE` + `detectLanguage` in `goals/goal-feedback.ts:4,17-19` and `tasks/message-bursting.ts:3-7`; original in `tasks/progress-signals.ts:6`
- Product lines: 8
- Test lines: 0
- Proof: `grep -rn "TURKISH_HINT_RE" src`
- Note: goal-feedback's regex is equal; message-bursting's also matches "mesaj".
- Verdict: confirmed — counted: regex line + 3-line function in each of the two files. A further variant in supervisor-feedback.ts:5 also matches "görev" and "dağıt"; merging message-bursting changes only messages whose sole Turkish hint is "mesaj".

### W6-18 · C · unused re-exports in the goals barrel
- What: `src/goals/index.ts` (DAG validation, renderer, feedback, progress, resume re-exports except `detectInterruptedTrees`, schema/type helpers)
- Product lines: 31
- Test lines: 0
- Proof: `grep -rn "goals/index" src scripts` -> importers take only `GoalStorage`, `GoalDecomposer`, `detectInterruptedTrees`.
- Verdict: confirmed — every importer listed: only GoalStorage, GoalDecomposer and detectInterruptedTrees are taken; DecompositionContext is unused too. Recounted 26 export lines + 5 headings. Not a package entry point (package.json main is dist/index.js).

### W6-19 · C · settings nobody can set
- What: `batch-plan.ts:38-39` `budgetMs`/`cap`; `goal-decomposer.ts:47-50,94-96` `contextWindow` (set, never read) and `remainingBudgetUsd` (never set); `orchestrator-context-builder.ts:48` `embeddingProvider` (never read); `strada-knowledge.ts:412-415` boolean form of `buildToolUsageHints`
- Product lines: 17
- Test lines: 6
- Proof: `grep -rn "remainingBudgetUsd\|contextWindow\b" src/goals src/core/bootstrap-stages/stage-supervisor.ts`; `grep -rn "planSessionBatch\|budgetMs" src/campaign` -> the two production callers (campaign-manager.ts:7540,8076) and the tests pass no `budgetMs`/`cap`.
- Note: test-used seams (acceptance harness overrides, `perSection`) are left out.
- Verdict: confirmed — both planSessionBatch call objects read: neither passes budgetMs or cap. contextWindow is set at stage-supervisor.ts:258-260,276 and never read; remainingBudgetUsd is never set. One test covers the boolean form (vault-usage-hint.test.ts:62-67).

### W6-20 · C · sliding-window compaction stage can never cut
- What: `src/agents/session-compaction.ts:117-118` `maxGroups`, `:459-470` `stage3SlidingWindow`, `:766-768` its call
- Product lines: 19
- Test lines: 8
- Proof: `grep -rn "compactSession(" src` -> callers pass `maxGroups: 20` with `preserveRecent` 4 or 2. Stage 2 leaves at most preserveRecent+1 (<=5) non-system groups, so `rest.length <= maxGroups` always holds.
- Note: only a test reaches it (preserveRecent 40). Also used by the compaction-replay tool through the same numbers.
- Verdict: confirmed — all production callers (orchestrator.ts:4103, session-compaction.ts:805, compaction-replay) use maxGroups 20 and preserveRecent 4 or 2; stage 2 leaves at most 5 groups. The fixes that touched it (b77c6a0e, 6f117951) are also in stages 2 and 4, which stay. Test span :62-69.

### W6-21 · C · "network policy off" branches in the browser tool
- What: `src/agents/tools/browser-automation.ts:105-110` `policyInstalled`, `:1716-1726` fallback header path, `:2300-2301,2348,2367` conditions
- Product lines: 21
- Test lines: 0
- Proof: `sed -n 1486,1496p src/agents/tools/browser-automation.ts; grep -n "blockLocalhost\|policyInstalled" src/agents/tools/browser-automation.ts` -> `loadConfig()` spreads `DEFAULT_SECURITY_CONFIG` and overrides only timeouts/sizes/counts from env, so `blockLocalhost` is always true in this tool.
- Note: only the unreachable alternative goes; the policy itself stays.
- Verdict: confirmed — the tool builds its config itself (constructor without arguments, loadConfig), and no env variable touches the flag. The policy is always on; only the alternative goes. Recounted.

### W6-22 · C · milestone fields acceptanceFile and timeBoxSplitFrom
- What: `campaign/types.ts:357-358` `acceptanceFile`, `:371-372` `timeBoxSplitFrom`; assignments `campaign-manager.ts:6188-6189,6806`
- Product lines: 7
- Test lines: 1
- Proof: `grep -rn "acceptanceFile\b\|timeBoxSplitFrom" src web-portal/src scripts` -> declarations, assignments and one test assertion
- Note: they are persisted; drop only if the owner does not read campaign rows by hand.
- Verdict: confirmed — shrunk to `acceptanceFile` (types.ts:357-358, campaign-manager.ts:6188-6189) and `timeBoxSplitFrom` (types.ts:371-372, campaign-manager.ts:6806). Both only repeat what is stored elsewhere (the acceptance table; the split milestone id and prompt). No test needs them beyond one assertion. The rest is W6-22b.

### W6-22b · C · milestone fields testRunSource and deliverables
- What: `campaign/types.ts:179-180` `testRunSource`, `:137-138,612` `deliverables`; assignments `campaign-manager.ts:4212,4452,4461,4470,4478,2880`; planner prompt lines
- Product lines: 11
- Test lines: 0
- Proof: `grep -rn "testRunSource\|deliverables" src/campaign` -> no reader in code, but see the verdict
- Note: they are persisted; drop only if the owner does not read campaign rows by hand.
- Verdict: refuted — `testRunSource` is the only record of whether a verdict came from the run record or from prose, and a test pins that it is cleared with the verdict (directive-no-audit.test.ts:30-43). `deliverables` is asked for in the planner prompt, so removing it changes what the model plans. When unsure, it stays.

### W6-23 · C · "nothing to replay" branch can never run
- What: `src/agents/orchestrator-trajectory-replay.ts:217-227`
- Product lines: 11
- Test lines: 0
- Proof: `sed -n '76,107p;217,227p' src/agents/orchestrator-trajectory-replay.ts; sed -n 756,792p src/agents/context/strada-knowledge.ts` -> `buildProjectWorldMemorySection` returns a non-null object and the local wrapper returns it on every path, so `!projectWorldLayer && …` is always false.
- Verdict: confirmed — the layer function returns an object on every path, so the first condition is always false. History (e5a7802f, a30a28d3) shows no failure behind it.

### W6-24 · D · learning_stats / agent_status self-report tools
- What: `tools/agent-status.ts` (164), `learning-stats.ts` (109), `introspection-helpers.ts` (69, minus the hook counted in W6-09)
- Product lines: 336
- Test lines: 447
- Proof: registered at `src/core/tool-registry.ts:935,958`.
- Verdict: confirmed — registered and offered to the model; sizes match the files. No failure in the history.

### W6-25 · D · personality switch/create tools
- What: `tools/switch-personality.ts` (75), `create-personality.ts` (185), `personality-context.ts` (48)
- Product lines: 308
- Test lines: 527
- Proof: `src/core/tool-registry.ts:981,987`.
- Note: the same job is also reachable by the /persona command and by natural-language persona detection.
- Verdict: confirmed — registered; sizes match. /persona exists beside it (command-handler.ts:517).

### W6-26 · D · /campaign rejudge (read-only replay of the scope judge)
- What: `campaign/scope-report.ts:438-604`; `campaign-manager.ts:11129-11154`; its command-handler wiring
- Product lines: 201
- Test lines: 138
- Proof: `grep -rn "rejudge" src` -> command-handler.ts:201,1949 is the only way in.
- Note: stored judgements stay (written by the gate either way).
- Verdict: confirmed — re-measured: scope-report.ts:438-604 (167), campaign-manager.ts:11129-11154 and 2 imports (28), command-handler.ts 6 lines; tests :499-632 (134) + 4 in command-handler.test.ts. Read-only, one commit (01939bc8).

### W6-27 · D · Obsidian search/append tools
- What: `tools/obsidian-search-tool.ts` (95), `obsidian-append-tool.ts` (97), less the copy counted in W6-13
- Product lines: 177
- Test lines: 351
- Proof: `src/core/tool-registry.ts:636-640`; an obsidian vault exists only when `obsidian.enabled` and `vaultPath` are set.
- Verdict: confirmed — registered whenever a vault registry exists; sizes match (95 + 97 - 15).

### W6-28 · D · vault_graph_explore tool
- What: `tools/vault-graph-explore-tool.ts` (163, less the copy counted in W6-13)
- Product lines: 149
- Test lines: 96
- Proof: `src/core/tool-registry.ts:630`.
- Note: one-hop walk of the vault canvas; file_read's description and project docs point agents to it.
- Verdict: confirmed — registered; size matches (163 - 14). file_read recommends it in its description (be015754), so that text would change too.

### W6-29 · D · browser_automation tool
- What: `tools/browser-automation.ts` (2457), less W6-21
- Product lines: 2436
- Test lines: 2653
- Proof: `src/core/tool-registry.ts:1016-1018`; `playwright` is under `dependencies` in package.json, so it registers on a default install.
- Note: much of the file is the request/redirect policy that keeps it safe; the value question is the whole tool, never the policy alone.
- Verdict: confirmed — measured: 2457 - 21 (W6-21); tests 2485 + 168. Only tool-registry.ts loads it. Little-value evidence: the job is building Unity projects, and `grep -rn browser_automation src` finds no prompt or guidance that points the agent to it, only the tool and the write judge. It is a registered, network-reaching tool, so this is the owner's choice.

### W6-30 · D · eight git tools
- What: `tools/git-tools.ts`
- Product lines: 790
- Test lines: 0
- Proof: `src/core/tool-registry.ts:824-890`.
- Note: overlaps running git through the general shell tool.
- Verdict: refuted — measured: 790 lines, 889 test lines. No evidence of little value: the tools carry their own content, workspace-lease and confirmation rules, built up over many fixes (9e72c598, 9386af63, 9ca579df). The finder called it a weak candidate.

### W6-31 · D · dotnet build/test tools
- What: `tools/dotnet-tools.ts`, less the copy counted in W6-13
- Product lines: 497
- Test lines: 707
- Proof: `src/core/tool-registry.ts:892-905`; shell-exec.ts also imports from this module, so part of it stays.
- Note: the owner can say whether plain dotnet builds matter for Unity projects.
- Verdict: confirmed — measured instead of the upper bound: :52-267 (the failed-build record and shellDotnet) must stay for shell_exec, and 22 lines are in W6-13. What goes is :269-741, :10-51 and 4 import lines, less 22. Tests: 890 less the shell_exec block (:551-733). dotnet-project-presence.ts records that fresh Unity projects have nothing for it to build and that unity_verify_change does the job there. Completion checks also credit these tools, so dropping them touches those lists.

### W6-32 · D · supervisor narrative and canvas text
- What: `supervisor/supervisor-feedback.ts`
- Product lines: 576
- Test lines: 0
- Proof: `grep -rn "supervisor-feedback" src` -> supervisor-brain.ts, supervisor-dispatcher.ts, orchestrator.ts and others.
- Note: bilingual progress prose and portal canvas shapes; `detectSupervisorFeedbackLanguage` has other users and stays.
- Verdict: refuted — measured: 526 lines, 553 test lines, that is 576 less what other files need (language check, markdown cleaner, fallback notice and their helpers, 50 lines). It is the progress a person sees during a multi-agent run, and parts of it fix silent failures (aee0f9e9 one-step fallback said out loud, c161ae06 verification named truthfully). No evidence of little value.

## Added after review: duplicates in large files (judged once, by one agent)

These entries are not in the totals at the top of this file.
Of three reported pairs, one is added. The two pairs inside `browser-automation.ts` (1268-1276 as 1127-1135, 1285-1295 as 1142-1152) are real repeats of the set-up of the policy fetch, about 20 lines, with equal behaviour. They are not added, because every line of that file is already counted in W6-29 (and W6-21). If the browser tool is kept, port that set-up once and keep the per-hop credential rule.


### W6-X1 · B · Named-statement helper of the goal store
- What: `src/goals/goal-storage.ts:208-210, 213-217` (kept: `src/learning/storage/learning-storage.ts:1249-1251, 1254-1258`)
- Product lines: 8
- Test lines: 0
- Proof: `grep -rn -A4 "private getStatement(name" src --include=*.ts` -> the two copies.
- Note: Equal, word for word. The three-line loop is also in task-storage.ts:727 and task-checkpoint-store.ts:393 (other waves, not counted). The next method, ensureConnection, differs in its message.
- Verdict: confirmed — same code; no overlap with the statements and saveTree lines counted above.
