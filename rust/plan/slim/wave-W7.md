# W7 final: sb-unity, sb-speech, sb-extensions, sb-toolset, sb-turn, sb-engine

- Wave size: 98 product files, 34,852 product lines; 26,702 test lines in the 93 test files named after those files (or beside a bundled skill; other tests are not in that number).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported. Entries do not overlap. Test lines count only cases that exercise that code alone.
- Result: 30 confirmed, 0 refuted; most sizes were corrected. W7-01 and W7-19 were split; W7-23 to W7-28 were found by the refuter from the rerun clone report (the first run had skipped files over 1,000 lines); one function (`reuseOrMintGuid`) was removed because its file belongs to W3.
- W7-01 (698 lines) is test data in the product count, not needless code: it moves, it is not dropped.
- Coverage: the finder only machine-screened the largest files (sprite/mesh/audio generation, module templates, prerender, scene binding, intervention pipeline, supervisor routing, write gate, setup), so classes C and D are lower bounds.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 6 | 1,045 | 129 |
| A-owner | 3 | 120 | 49 |
| B | 8 | 651 | 0 |
| C | 7 | 353 | 91 |
| D | 6 | 4,950 | 4,524 |

### W7-02 · B · the completion sequence is written twice for interactive and twice for background
- What: interactive: `src/agents/orchestrator-end-turn-handler.ts:642-930` and `src/agents/orchestrator-reflection-handler.ts:722-1006`. Background: end-turn `262-638` and reflection `377-587` + `227-298`.
- Product lines: 355
- Test lines: 0
- Proof: line-by-line comparison of the code lines (comments and blanks excluded), counting only equal runs of 3 or more lines -> interactive 198 of 250/265, background 157 of 325/257
- Proof: `grep -n "audited 2026-09-02" src/agents/orchestrator-end-turn-handler.ts src/agents/orchestrator-reflection-handler.ts` -> the same fixes (terminal failure, not delivered) noted in both files
- Note: DIFFERS, so merging needs parameters. Reflection advances the state, writes the journal on a replan and records phase "reflecting". Interactive: only reflection records the verifier result in the journal. Background: only end-turn has the `shouldSynthesize` bypass and records an outcome for a final plan review or terminal failure; a clarification question returns "done" and is saved in end-turn, but returns "blocked" in reflection. Both background copies have the raw boundary check (the finder said only one has it).
- Verdict: confirmed — shrunk from 400 to 355 (only runs of 3+ equal lines). An estimate of the shared text, not of what a merge would finally save. The end-turn copies are the ones counted as going.

### W7-01 · A · two test fixtures counted as product code
- What: `src/agents/tools/strada/core-templates-fixture.ts` (466), `src/agents/tools/strada/core-declaration-fixture.ts` (232)
- Product lines: 698
- Test lines: 0
- Proof: `grep -rn "core-declaration-fixture\|core-templates-fixture" src scripts` -> only *.test.ts files, and the declaration fixture importing the templates one
- Note: NOT needless: the Rust tests need this data. It is only in the wrong count (and is compiled into the build output, since tsconfig excludes only *.test.ts).
- Verdict: confirmed — as "not product"; the two small functions were split into W7-01b.

### W7-03 · C · the AgentEngine facade is one-line forwards
- What: `src/agent-core/engine/agent-engine.ts:75-234`, incl. `emitVisibleBoundary` (171-173), which has no caller
- Product lines: 160
- Test lines: 0
- Proof: `sed -n 75,234p src/agent-core/engine/agent-engine.ts` -> every method is a single forward
- Proof: `grep -rn "\.emitVisibleBoundary(" src` -> none
- Note: Its one job is to hold `deps`. In Rust the functions can be the methods.
- Verdict: confirmed — span measured.

### W7-05 · A · tool-registry static name lists and query methods with no caller
- What: `src/core/tool-registry.ts`: static lists (1073-1129), `getToolsByCategory` (404-412), `getDangerousTools` (414-422), `getReadOnlyTools` (424-432), `getToolNames`, `createFiltered`, the `categories` index (161, 346-352, upkeep in `unregister`/`clear`)
- Product lines: 120
- Test lines: 67
- Proof: `grep -rnE "getToolsByCategory|getDangerousTools|getReadOnlyTools|createFiltered" src web-portal/src scripts` -> definitions, tests, core/README.md
- Proof: `grep -rnwE "FileTools|SearchTools|StradaTools|GitTools|DotnetTools|ShellTools|IntrospectionTools" src` -> definitions and README only
- Proof: `grep -rn "\.getToolNames(" src` -> agent-status.ts calls its own method; the rest are tests
- Note: Other tests use these getters to observe live behaviour and would be rewritten.
- Verdict: confirmed — test lines 76 -> 67 (the `clear` case tests live code).

### W7-04 · A · unused PluginRegistry members
- What: `src/plugins/registry.ts` `unregister` (131-161), `get` (163-168), `has` (177-182), `size` (201-206), `getByCapability` (208-219), `resolveDependencies` (221-250), `clear` (332-340), `topologicalSort` (361-373)
- Product lines: 113
- Test lines: 5
- Proof: `grep -rn "new PluginRegistry" src` -> only skills/skill-manager.ts outside tests
- Proof: `grep -n "registry\." src/skills/skill-manager.ts` -> register, initializeAll, isInitialized, getInitializationError, getAll, disposeAll
- Note: The batch-safe start-up order (`partitionByDependencies`) guards a past failure and stays.
- Verdict: confirmed — sizes add up.

### W7-06 · C · flag-set matrix of 11 fields, of which production reads one
- What: `src/agent-core/runner/flags.ts`: `DriverChoice` and the route/control-plane/scoring fields (9-10, 14-25), `FLAG_FIELDS` (31-44), `RequestedFlagSet`/`FULL_CP` (46-54), those fields in the three set literals (18 lines), `flagsEqual` and `resolveLegalFlagSet` (115-118, 120-136); `src/agent-core/runner/runner-factory.ts:38`; two exports in `runner/index.ts`
- Product lines: 79
- Test lines: 53
- Proof: `grep -rn "agentCoreFlagSet" src --include=*.ts` -> production reads `.id` and `.capabilityRegistry` only (core/bootstrap.ts)
- Proof: `grep -rn "resolveLegalFlagSet\|getAgentCoreFlagSet" src` -> definitions, a re-export and tests; no call
- Note: KEEP all three legal ids, `capabilityRegistry`, `DEPRECATED_FLAG_SET_IDS` (a stale env value must not stop boot) and the rejection of unknown ids. Test lines: flags.test.ts 20-24, 45-61, 68-72, 84-109.
- Verdict: confirmed — shrunk from 100 to 79: the ids and `capabilityRegistry` stay; test lines 31 -> 53.

### W7-07 · B · background loop-recovery application written twice, plus a third inline arm
- What: `applyBgLoopRecoveryResult` in `src/agents/orchestrator-end-turn-handler.ts:204-253` (the copy that goes, 50) and `src/agents/orchestrator-reflection-handler.ts:137-188`; inline arms at reflection `685-708` (24)
- Product lines: 74
- Test lines: 0
- Proof: compare the two spans; `sed -n 685,715p src/agents/orchestrator-reflection-handler.ts` -> repeats the blocked and replan arms, then calls the helper
- Note: The helpers DIFFER only in the default state, and the reflection helper already takes it as an option (`defaultContinueState`), so end-turn can pass its unchanged state. The inline arms are equal to the helper's (same texts).
- Verdict: confirmed — 73 -> 74 (measured).

### W7-08 · A-owner · skills are never shut down
- What: `src/skills/skill-manager.ts` `dispose` (448-473), `toolRemover` and its setter parameter, the adapter's `dispose`/`getToolNames` (620-622, 629, 646-651); `src/plugins/registry.ts` `disposeAll` (308-330), `getAll` (170-175)
- Product lines: 69
- Test lines: 32
- Proof: `grep -rn "skillManager\." src --include=*.ts | grep -v test` -> setToolRegistrar, setAppConfig, loadAll, loadSingle, getEntries; no dispose
- Proof: `git log --oneline -S"skillManager.dispose" -- src` -> never called in the past either
- Note: The skill adapter's own dispose does nothing today, and the process ends anyway. Tests: skill-manager.test.ts 308-328, registry.test.ts 142-152.
- Verdict: confirmed — 65 -> 69, tests 21 -> 32 (measured).

### W7-10 · A · dead helpers left in orchestrator-runtime-utils
- What: `src/agents/orchestrator-runtime-utils.ts` `replaceSection` (95-112), `PROVIDER_FAILURE_LIMIT` (255), `checkProviderFailureCircuitBreaker` (299-315), `evaluateProviderFailure` (441-462)
- Product lines: 58
- Test lines: 19
- Proof: `grep -rnwE "replaceSection|checkProviderFailureCircuitBreaker|evaluateProviderFailure" src` -> definitions, tests, comments
- Proof: `git log --oneline -S"evaluateProviderFailure(" -- src/agents/orchestrator.ts` -> last use removed in 83270634 (v1 engine deleted)
- Note: The live breaker is `agent-core/control/failure-ledger.ts` rule 5. The "audit #18" cases (orchestrator-runtime-utils.test.ts 28-55) are the only direct test of the live `isEmptyProviderResponse` and must be pointed at it, not dropped; only 74-92 goes.
- Verdict: confirmed — 60 -> 58 (measured); test lines 47 -> 19.

### W7-13 · A · small unused exports
- What: `src/agent-core/engine/review.ts:133-143` `isVerificationProgressTool` (orchestrator.ts uses its own private copy), `src/agents/orchestrator-phase-telemetry.ts:74-86` `toPhaseOutcomeStatus`, `src/core/local-stt-engine.ts:342-347` `isLocalSttAvailable`, `349-359` `disposeLocalStt`, `src/assets-local/local-model-runner.ts:1307-1309` `localAssetsRoot`
- Product lines: 44
- Test lines: 27
- Proof: `grep -rnw "<name>" src scripts` -> definition and tests only
- Note: `hashSkillContent` (skill-trust.ts) is also test-only but is a helper many tests need; not counted.
- Verdict: confirmed — shrunk from 61 to 44: `reuseOrMintGuid` is in meta-file-utils.ts, which belongs to W3, not W7. Tests 32 -> 27 (only 2 lines of the telemetry case).

### W7-14 · C · gate arms for done/ask_user/retry cannot run
- What: `src/agent-core/runner/v2-agent-runner.ts:421-457`: the `done`, `ask_user` and `retry` arms of the gate
- Product lines: 37
- Test lines: 0
- Proof: `sed -n 1032,1046p src/agent-core/runner/v2-agent-runner.ts` -> the gate always passes `lastStepFailed: false` and `modelProposedDone: false`
- Proof: `sed -n 139,172p src/agent-core/control/failure-ledger.ts` -> ask_user/retry need the first, done needs the second
- Proof: `git log --oneline -S"Evaluated only for a fresh failure" -- src` -> the ledger condition (e0680632) came after the arm's own fix (0561c36c)
- Note: The guard against the past endless loop is now the ledger condition; that and `handleYield` (used at the failure site) must be ported. The test at v2-agent-runner.test.ts:1583 exercises the failure site and stays (the finder said it would go).
- Verdict: confirmed — `done` arm added (32 -> 37).

### W7-09 · C · port parameters and request fields the engine ignores
- What: `ClassifyFailureParams.kind/error/response`, `FailureVerdictContribution.benign`, `ResultProjectionParams.state/status/reason/usage/cancelReason`, `interactiveSession` (`src/agent-core/runner/orchestrator-port.ts`); their five arguments in `v2-agent-runner.ts:963-970`; `AgentRunRequest.supervisorMode/workerMode/interactiveSession` (`runner/agent-runner.ts:195-196, 213-218, 227-234`); `runner/setup-input.ts:21`
- Product lines: 35
- Test lines: 0
- Proof: `sed -n 306,315p src/agent-core/engine/accounting.ts` -> reads only `params.provider`; `engine/port.ts:326, 610-614` passes both objects on and reads only `params.final.text`
- Proof: `grep -rn "\.benign\b" src` -> none
- Proof: `grep -n "params\." src/agent-core/engine/synthesis.ts` -> none of the five
- Proof: `grep -rnE "\b(workerMode|supervisorMode|interactiveSession)\b" src/agent-core` -> declarations and one forward
- Note: `supervisorMode` on the TASK is live (background-executor reads it); only the copy on the run request is ignored.
- Verdict: confirmed — 25 -> 35 (measured with doc comments and arguments).

### W7-12 · A-owner · tool-turn provider affinity is never set
- What: `src/agents/orchestrator-supervisor-routing.ts:628-651` `getPinnedToolTurnAssignment` (without the pin it only calls `getSupervisorAssignmentForPhase`); `toolTurnAffinity` in `runner/orchestrator-port.ts:178`, `runner/assemble-step-context.ts:28`, `engine/port.ts:217`, `engine/prepare-iteration.ts`; `PrepareIterationParams.projectWorldFingerprint` there
- Product lines: 32
- Test lines: 9
- Proof: `grep -rn "toolTurnAffinity" src --include=*.ts` -> the only value ever given is `null` (runner/assemble-step-context.ts:28)
- Proof: `git show '83270634^:src/agents/orchestrator.ts' | grep -n toolTurnAffinity` -> v1 set it after a tool turn
- Note: Lost when the v1 engine was deleted. Owner: restore or drop.
- Verdict: confirmed — 35 -> 32 (measured); the finder's path engine/assemble-step-context.ts is runner/.

### W7-11 · A-owner · live token streaming to the channel was never wired
- What: `src/agent-core/runner/agent-runner.ts` `VisibleChunk` (68-72), comment (90), `visibleSink` (107-113); `runner/flags.ts` `streamVisibleTokens` (27-28, and its line in each of the three sets); one export in `runner/index.ts`
- Product lines: 19
- Test lines: 8
- Proof: `grep -rn "visibleSink\|streamVisibleTokens" src --include=*.ts | grep -v "\.test\."` -> declarations and comments only
- Note: The third flag-set id must still be accepted (it also turns on `capabilityRegistry`); only the field goes. The matching capture options in model-gateway.ts are another wave's.
- Verdict: confirmed — shrunk from 26 to 19: the third set stays.

### W7-15 · C · intent ack races a classifier that returns the fallback
- What: `src/agent-core/runner/v2-agent-runner.ts:1126-1143` the `Promise.race` and 2 s sleep; `classifyIntent` in `runner/orchestrator-port.ts:560-565` and `engine/port.ts:422-423`
- Product lines: 18
- Test lines: 0
- Proof: `grep -rn "classifyIntent" src/agent-core/engine/port.ts` -> `async (prompt) => firstClause(prompt)`, the same as both fallbacks
- Note: The `intent.ack` event stays. The race also starts a sleep that emits one heartbeat; nothing needs it.
- Verdict: confirmed — proof and size hold.

### W7-17 · C · deliverFinal is a no-op in every caller
- What: `src/agent-core/runner/agent-runner.ts:91, 115-126` and the call at `v2-agent-runner.ts:958`
- Product lines: 14
- Test lines: 18
- Proof: `grep -rn "deliverFinal" src --include=*.ts | grep -v "\.test\."` -> implementations are `() => {}` or a named no-op
- Note: The answer is already shown during the run; a real implementation would show it twice. Test: v2-agent-runner.test.ts 1227-1244.
- Verdict: confirmed — 8 -> 14 with the doc comment (measured).

### W7-01b · A · two unused readers of the module layout
- What: `src/agents/tools/strada/module-folders.ts:194-205` `readDeclaredModuleFolders`, `declarationPathFor`
- Product lines: 12
- Test lines: 11
- Proof: `grep -rnw "readDeclaredModuleFolders\|declarationPathFor" src scripts` -> definitions and module-folders.test.ts
- Note: The other cases that use them test the live `readModuleLayout` and would call it directly.
- Verdict: confirmed — (split from W7-01); tests 57 -> 11.

### W7-16 · C · reflection dispatch passes constants into branches
- What: `src/agent-core/engine/reflection.ts:128, 139, 343` pass `0` / `toolCalls: []`; `src/agents/orchestrator-reflection-handler.ts` `toolCallCount` (79), the parameter and checks at 660, 663, 716-717, 1038, 1114
- Product lines: 10
- Test lines: 20
- Proof: `grep -n -A6 "handleInteractiveReflectionContinue(\|handleBgReflectionContinue(" src/agent-core/engine/reflection.ts` -> constants
- Proof: `sed -n 114,136p src/agent-core/engine/phase-write-access.ts` -> a reflecting turn's tool calls are not run, and the model is told so
- Note: The old engine did run such calls; the new one reads only the decision, and commit 81430757 (2026-11) states that as the rule. So the zero is the current design; if the owner wants the old behaviour back, the count is needed again. The last `return continue` is dead only in the background handler; the interactive one is used. Tests: orchestrator-reflection-handler.test.ts 339-347, 430-440 (309-321 checks live behaviour and is rewritten).
- Verdict: confirmed — the claim about the interactive return was wrong; test lines 0 -> 20.

### W7-23 · B · repeated arms inside the reflection handler
- What: `src/agents/orchestrator-reflection-handler.ts`: the interactive blocked/replan arms at 827-843, 902-918, 1095-1111 (3 x 17) repeat 746-762; 667-676 repeats 602-612; the not-delivered block 965-979 repeats 241-255
- Product lines: 76
- Test lines: 0
- Proof: `diff <(sed -n 746,762p F) <(sed -n 1095,1111p F)` with F = that file -> no difference; the arms at 827 and 902 differ in one line
- Proof: `diff <(sed -n 241,255p F) <(sed -n 965,979p F)` -> only the first line, if any
- Note: Three interactive arms: one is EQUAL to the first, two DIFFER only in the fallback reason text. The evaluation switch DIFFERS only in the state handed to its last line. The not-delivered text is EQUAL (background also saves the session around it). These are repeats inside the copy that W7-02 keeps; W7-02 counts the end-turn copy and W7-07 the background arm at 685-708, so no line is counted twice.
- Verdict: confirmed — found by the refuter from the rerun clone report. Sizes measured.

### W7-24 · B · the context types of the end-turn and reflection handlers are written twice
- What: `src/agents/orchestrator-end-turn-handler.ts:137-157` (21), the shared 30 lines of 159-192 and 3 of 194-200, against `src/agents/orchestrator-reflection-handler.ts:73-133`
- Product lines: 54
- Test lines: 0
- Proof: `diff <(sed -n 137,200p src/agents/orchestrator-end-turn-handler.ts) <(sed -n 73,133p src/agents/orchestrator-reflection-handler.ts)`
- Note: DIFFERS: reflection has `toolCallCount` (dead, W7-16); end-turn has `taskClassification` and `daemonMode` (background) and two language fields (interactive). The import blocks the clone report also lists are not counted.
- Verdict: confirmed — found by the refuter from the rerun clone report. Sizes measured.

### W7-25 · B · the two hard-cap branches of loop recovery hand over to a sub-agent with the same code
- What: `src/agents/orchestrator-intervention-pipeline.ts:765-798` repeats 715-748
- Product lines: 34
- Test lines: 0
- Proof: `diff <(sed -n 715,748p src/agents/orchestrator-intervention-pipeline.ts) <(sed -n 765,798p src/agents/orchestrator-intervention-pipeline.ts)` -> three text lines differ
- Note: DIFFERS only in the reason, summary and next-action texts. Both limits and their separate fingerprints guard a past endless loop (667ff747) and stay, as do the different endings after line 798.
- Verdict: confirmed — found by the refuter from the rerun clone report. Size measured.

### W7-26 · B · finding the JSON object in a model reply is written again for style profiles
- What: `src/agents/style/style-analysis.ts:171-196` `extractJsonObject` against `src/campaign/campaign-planner.ts:1382-1410`
- Product lines: 26
- Test lines: 0
- Proof: `diff <(sed -n 171,196p src/agents/style/style-analysis.ts) <(sed -n 1382,1410p src/campaign/campaign-planner.ts)`
- Note: The scan is EQUAL. DIFFERS in that the planner copy strips leaked reasoning itself, while the style caller strips it before the call; keep one of the two. W9 separately proposes dropping the planner copy in favour of `balancedJsonObjects`; then both callers use that one, and each wave counts only its own copy.
- Verdict: confirmed — found by the refuter from the rerun clone report. Size measured.

### W7-27 · B · the ask-user input is read and put into a draft twice in one call
- What: `src/agents/orchestrator-clarification.ts:291-306` against `src/agents/orchestrator.ts:3194-3209`, whose function calls this one with the same input
- Product lines: 16
- Test lines: 0
- Proof: `sed -n 3194,3221p src/agents/orchestrator.ts; sed -n 291,306p src/agents/orchestrator-clarification.ts`
- Note: EQUAL (same normaliser passed in). One helper can return the fields and the draft. Counted here only; the orchestrator.ts copy (W8) stays.
- Verdict: confirmed — found by the refuter from the rerun clone report. Size measured.

### W7-28 · B · small repeats in mesh and sprite generation
- What: `src/agents/tools/unity/mesh-generate.ts:260-268` repeats 148-156 (9, joining rings into faces); `src/agents/tools/unity/mesh-generate.ts:963-969` against `sprite-generate.ts:1298-1304` (7, target path check)
- Product lines: 16
- Test lines: 0
- Proof: `diff <(sed -n 148,156p F) <(sed -n 260,268p F)` with F = mesh-generate.ts -> the ring-count variable only
- Proof: `diff <(sed -n 963,969p src/agents/tools/unity/mesh-generate.ts) <(sed -n 1298,1304p src/agents/tools/unity/sprite-generate.ts)` -> the file extension only
- Note: EQUAL apart from the ring count and the file extension. The path check itself must stay in both tools.
- Verdict: confirmed — found by the refuter from the rerun clone report. Size measured.

### W7-18 · D · local image and mesh generation with open-weights models
- What: `src/assets-local/local-model-runner.ts` (1345, less 3 in W7-13), `model-catalog.ts` (224), `weights-lock.ts` (136), `src/core/assets-local-setup.ts` (100)
- Product lines: 1802
- Test lines: 1673
- Proof: `wc -l` of the files and their three test files
- Proof: `sed -n 88,95p src/assets-local/model-catalog.ts` -> Apple Silicon probe
- Note: In use: sprite and mesh generation pick the local model by themselves, and the campaign planner tells runs so. `meshBytesAreUsable` serves mesh generation on every platform and must stay in any case.
- Verdict: confirmed — sizes measured.

### W7-19 · D · bundled skills
- What: `src/skills/bundled/{json-utils,file-utils,web-search,github-utils,system-info,unity-helpers}/index.ts`
- Product lines: 1394
- Test lines: 1894
- Proof: `find src/skills/bundled -name "*.ts" | xargs wc -l`
- Proof: `grep -n bundled src/skills/skill-loader.ts` -> loaded by directory scan
- Note: file-utils and unity-helpers overlap the built-in file search tools.
- Verdict: confirmed — hello-world split into W7-19b.

### W7-20 · D · Unity Asset Store cloud library and link runner
- What: `src/agents/tools/unity/asset-store-cloud.ts` (477), `my-assets-cloud-tool.ts` (213), `unity-link-runner.ts` (556)
- Product lines: 1246
- Test lines: 561
- Proof: `wc -l` of the files and their tests (204 + 95 + 262)
- Proof: `grep -n "unity_my_assets_cloud" src/campaign/campaign-planner.ts` -> the planner tells runs to try it first
- Note: The link step is a CLI command; its Unity Hub editors path is the macOS one.
- Verdict: confirmed — sizes measured. It is used by campaigns, so its value is the owner's call.

### W7-21 · D · local speech-to-text
- What: `src/core/local-stt-engine.ts` (359, less 17 in W7-13)
- Product lines: 342
- Test lines: 229
- Proof: `wc -l` of the file and its test (254, less 25 in W7-13)
- Proof: `grep -n local-stt-engine src/core/incoming-audio-transcription.ts` -> used for incoming audio
- Note: Depends on optional dependencies.
- Verdict: confirmed — sizes measured.

### W7-22 · D · remote skill registry
- What: `src/skills/skill-registry-client.ts`
- Product lines: 134
- Test lines: 167
- Proof: `grep -rn "skill-registry-client" src --include=*.ts | grep -v test` -> skill-cli.ts and server-skills-routes.ts
- Note: Reachable from both places.
- Verdict: confirmed — sizes measured.

### W7-19b · D · hello-world bundled skill
- What: `src/skills/bundled/hello-world/index.ts`
- Product lines: 32
- Test lines: 0
- Proof: `head -9 src/skills/bundled/hello-world/SKILL.md` -> "A test skill that echoes messages"
- Proof: `grep -rn "hello-world" src --include=*.test.ts` -> skill-shadowing.test.ts reuses the name
- Note: Fixture-like by its own description, but it is loaded in production, so D and not A.
- Verdict: confirmed — (split from W7-19).
