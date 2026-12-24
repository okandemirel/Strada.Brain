# W8 final: sb-agent, sb-orchestrate, sb-tasks

- Wave size: 49 product files, 25,090 product lines (sb-orchestrate 9,446; sb-tasks 8,755; sb-agent 6,889); 54,088 test lines (test files under the wave's paths).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported. Entries do not overlap. Lines that are only edited are not counted. Test lines count only cases that exercise that code alone.
- Result: 21 confirmed, 0 refuted (810 product lines, 472 test lines). One part, W8-10 (b), is refuted. Shrunk: W8-03, 07, 08, 09, 10, 12, 15, 16. Raised after a recount: W8-04, W8-19.
- Wave check: every counted line sits in a W8 file and no entry was dropped as foreign. Lines named in other waves' files are not counted (delegation-types.ts, orchestrator-contract.ts, command-detector.ts, tool-core.interface.ts, runner-factory.ts, config-types.ts).
- Rerun clone report (clones-new-W8.txt, 5 pairs): W8-20 and W8-21 are new. Not added: isVerificationProgressTool (orchestrator.ts:5035, the live copy; the unused one is counted in W7-13), the ask-user draft (orchestrator.ts:3201, counted in W7-27), and the vault status/sync commands (command-handler.ts:785, :801), which share only a 7-line opening and do different work.
- Coverage: the finder screened the two largest files and several others by caller scan, not by reading them through. C and D are lower bounds, and the refuter did not search further.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 9 | 422 | 350 |
| A-owner | 2 | 22 | 0 |
| B | 4 | 71 | 0 |
| C | 5 | 272 | 122 |
| D | 1 | 23 | 0 |

### W8-01 · C · The old stream watchdog, replaced by the run clock
- What: `src/agents/orchestrator.ts` createStreamingProgressTimeout and MAX_SILENT_THINKING_WINDOWS with docs (:587-682), the "Flag-OFF: VERBATIM v1" tail of silentStream (:4473-4549), the no-runClock arm of the fallback signal (about :4278-4281); `runClock?` becomes required
- Product lines: 177
- Test lines: 81 (orchestrator.test.ts 9880-9960)
- Proof: `grep -rn "createGateway\|gateway\.call(" src --include=*.ts | grep -v test` -> silentStream is handed only to ModelGateway, and the only gateway.call is v2-agent-runner.ts:493, which always passes `runClock` from controlPlane.openRun (control/control-plane.ts: `clock: openRunClock(...)`). `grep -n createStreamingProgressTimeout src/agents/orchestrator.ts` -> one use, in the no-runClock tail. LEGAL_FLAG_SETS (agent-core/runner/flags.ts) all have runClock true.
- Proof: `grep -rn createStreamingProgressTimeout src web-portal/src scripts | grep -v "\.test\."` -> orchestrator.ts only (definition, the old tail, one comment). `grep -n "clock: runClock" src/agent-core/runner/v2-agent-runner.ts` -> :264, destructured from OpenRunResult & policy, a non-optional member. `git log --oneline -S createStreamingProgressTimeout -- src` -> the watchdog predates the run clock that replaced it.
- Note: the old silent ceiling is replaced by the call's hardMs. Other orchestrator.test.ts cases (e.g. 8149-8298, 9597-9870) call silentStream without a clock and test behaviour that stays; they need a clock argument (not counted).
- Verdict: confirmed — runClock reaches silentStream on every path: ModelGateway forwards req.runClock (model-gateway.ts:215) and the only gateway.call (v2-agent-runner.ts:493) passes the clock of openRun, whose type is not optional. No protection is lost: 515ac6ef added the silent ceiling after a stream hung for hours, and the clock path has its own ceiling (hardMs plus rejectWhenAborted). Port that guarantee and its test. Sizes recounted: 96+77+4.

### W8-02 · A · Goal-result synthesis in the orchestrator has no caller
- What: `src/agents/orchestrator.ts` synthesizeGoalExecutionResult (:2333-2479), and the two private wrappers only it uses: buildSupervisorExecutionStrategy (:2106-2113), resolvePersonaContent with doc (:6439-6448)
- Product lines: 165
- Test lines: 152 (orchestrator.test.ts 619-668, 670-771)
- Proof: `grep -rn synthesizeGoalExecutionResult src web-portal/src scripts | grep -v test` -> the definition and one comment (agent-core/engine/synthesis.ts:8). Not in IOrchestrator (tasks/orchestrator-contract.ts). Tests in background-executor.test.ts only mock it.
- Note: the direct goal-execution path that called it was removed (`git log --oneline -S synthesizeGoalExecutionResult -- src`, 352e1941). Its persona threading (2d3a7c77) guards a path that no longer runs. Also: the pin "Orchestrator.synthesizeGoalExecutionResult → recordProviderUsage" in accounting.run-budget.test.ts goes; AgentEngine.resolvePersonaContent (agent-core, another wave) then has no caller.
- Verdict: confirmed — the last caller was background-executor.ts:1481, removed by 352e1941 (`git grep -n 'synthesizeGoalExecutionResult(' 352e1941~1 -- src`). The persona fix 2d3a7c77 came three months later and changed a method that already had no caller. Not reached by string, port or contract. Sizes recounted: 147+8+10.

### W8-03 · A · Small dead members of the orchestrator
- What: `src/agents/orchestrator.ts` tryRouteThroughSupervisor (:1952-1955), getProviderManager (:5883-5885), getCapabilityRegistry with doc (:6400-6403), agentCoreFlagSet: option, field with doc (:886-893), assignment, getter getAgentCoreFlagSet with doc (:6388-6393); key "agentCoreFlagSet" in agents/multi/agent-manager.ts:120; registerDynamicTool / unregisterDynamicTool callbacks (:5133-5141); two comment banners left over deleted methods (:1520-1542)
- Product lines: 60
- Test lines: 0 (tests pass agentCoreFlagSet as an option in many harnesses; those lines just go)
- Proof: `grep -rnE "tryRouteThroughSupervisor|getProviderManager\(|getCapabilityRegistry|getAgentCoreFlagSet|registerDynamicTool" src --include=*.ts | grep -v test` -> definitions, the optional member in runner/runner-factory.ts:38 that nothing calls, and tools/tool-core.interface.ts:111,113 (declarations only). `grep -n agentCoreFlagSet src/agents/orchestrator.ts` -> stored and returned, never read.
- Note: bootstrap still resolves the flag set and reads .capabilityRegistry from it; that stays. tool-core.interface.ts and runner-factory.ts lines belong to other waves (not counted). removeTool/addTool stay.
- Verdict: confirmed — each name has no reader in the whole repository, skills and scripts included. registerDynamicTool came with 17372c3b for create_tool and remove_dynamic_tool; no tool calls it now. Shrunk from 63 after counting the listed ranges.

### W8-04 · A · Small dead members of the supervisor
- What: `src/supervisor/provider-assigner.ts` assignNode with doc (:136-154); `result-aggregator.ts` verify wrapper (:144-148); `supervisor-dispatcher.ts` Semaphore.tryAcquire (:109-116); `required-evidence.ts` requiredToolArguments (:324-338) and the unread DeclaredEvidence.args list (:162, :178, :180, :213-216) with its type RequiredToolArgument (:259-263)
- Product lines: 59
- Test lines: 0. assignNode, verify and requiredToolArguments are also test entry points for logic that stays: those cases must be rewritten onto assignNodes, verifyWithReport and requiredArgumentGroups (not counted).
- Proof: `grep -rnwE "assignNode|tryAcquire|requiredToolArguments" src --include=*.ts | grep -v test` -> definitions only (tryAcquire also an unrelated Discord limiter); `grep -rn "\.verify(" src --include=*.ts | grep -v test` -> none on ResultAggregator; `grep -n "\.args\b" src/supervisor/required-evidence.ts` -> no read of declaredEvidence().args.
- Verdict: confirmed — no production caller for any of them. The RequiredToolArgument type (required-evidence.ts:259-263) is used only by these parts, so it goes too: 52 becomes 59. The argument groups, which the evidence gate really reads, stay.

### W8-05 · C · The dispatcher's own retry of transient errors cannot fire
- What: `src/supervisor/supervisor-dispatcher.ts` TRANSIENT_PATTERNS + isTransientError (about :155-180), the retry branch and two-attempt loop in executeWithRetry (:730-803), NodeTimeoutError.perNodeTimeout (:191)
- Product lines: 50
- Test lines: 17 (__tests__/supervisor-dispatcher.test.ts 514-530)
- Proof: the only production executeNode is createSupervisorExecuteNodeBridge (src/core/bootstrap.ts:186), whose body is one try/catch that returns a result (`sed -n '186,222p;433,458p' src/core/bootstrap.ts`: before the try only closures and literals; the catch returns an object). `sed -n '604,632p' src/supervisor/supervisor-brain.ts` -> the wrapper around it only opens and closes an in-memory budget slice and updates a map. `sed -n 851,984p src/supervisor/supervisor-dispatcher.ts` -> the other throws are the node's own timeout (NodeTimeoutError, excluded from retry) and external abort (returns cancelled before the retry).
- Note: keep the catch that turns a throw into a failed result (it stays as a safety net); only the second attempt and the text matching go. The retry is older than the bridge-catches-all shape; db4fefbc already had to stop it re-running timed-out nodes.
- Verdict: confirmed — the bridge's one catch turns every worker error into a failed result, so only the node's own timeout or an abort can reach this code, and both are excluded from the retry. The cooldown check inside it (measured 2026-08-29) guards only this retry; the live cooldown handling is in the executor and the campaign manager. The other two 'transient' tests (354-391) pin what must not be retried and stay.

### W8-06 · A · Small dead members of the background executor
- What: `src/tasks/background-executor.ts` buildSubstepLabel (:117-126), setPhase, setNodeProgress, emitSubstep (:1232-1254), isConversationPaused (:1280-1285; its line in orchestrator-contract.ts:73 also goes, file not in this wave), options aiProvider, channel, learningEventBus (:225-228, never read) and workspaceBus (:230 and the ctor line; set only through setWorkspaceBus)
- Product lines: 44
- Test lines: 0
- Proof: `grep -rnwE "buildSubstepLabel|setPhase|setNodeProgress|isConversationPaused" src --include=*.ts | grep -v test` -> definitions and the contract line only (TaskManager calls pause/resume, never isConversationPaused). `grep -rn "\.emitSubstep(" src` -> none (orchestrator.ts has its own local function). `grep -n "opts\." src/tasks/background-executor.ts` -> no read of aiProvider, channel or learningEventBus.
- Note: setPhase/setNodeProgress say "direct_goal_execution path removed". The callers that pass the three options are in core/ (not counted).
- Verdict: confirmed — recounted: 10+23+6+3+2. No caller by name, interface or string; the web portal's setPhase is an unrelated React state.

### W8-08 · A · Per-parent queries of the delegation log
- What: `src/agents/multi/delegation/delegation-log.ts` getByParent, getActiveByParent (:236-250), statements byParent and activeByParent (:104,:106 and their prepare calls)
- Product lines: 24
- Test lines: 52
- Proof: `grep -rnwE "getByParent|getActiveByParent" src web-portal/src scripts | grep -v test` -> definitions only. The dashboard and daemon CLI call getHistory and getStats.
- Verdict: confirmed — no caller in src, portal or scripts; the table and its stored rows stay. Recounted (was 25 and 48).

### W8-11 · D · /agent prints a fixed paragraph
- What: `src/tasks/command-handler.ts` handleAgent (:1461-1479), its help lines and dispatch case, `/agent` and `/ajan` in command-detector.ts (file not in this wave, not counted)
- Product lines: 23
- Test lines: 0
- Proof: `sed -n 1461,1479p src/tasks/command-handler.ts` -> static text; it reads no state.
- Verdict: confirmed — reachable from any channel, prints fixed text and reads no state, although the help line promises to show a status.

### W8-09 · A · Small dead members of the tier router and agent registry
- What: `delegation/tier-router.ts` getTierMap (:59-62), clearOverride (:130-141); `agents/multi/agent-registry.ts` delete (:128-131) and statement deleteAgent (:66 and its prepare)
- Product lines: 22
- Test lines: 34
- Proof: `grep -rnwE "getTierMap|clearOverride" src scripts | grep -v test` -> definitions; `grep -n "registry\.delete\|Registry\.delete" -r src --include=*.ts | grep -iv "test\|tool\|skill\|plugin\|vault"` -> no AgentRegistry caller.
- Note: an override set by the daemon CLI (setOverride) can then only be changed, not removed, exactly as today.
- Verdict: confirmed — never called from production since they were written (cf5776c4 for the router). Recounted (was 24 and 31).

### W8-07 · C · Options and fields nothing sets or reads
- What: delegation-manager.ts option `channel` (:81, passed, never read); MemoryConfig.reEmbed (agent-manager.ts:136-137 and the two `??` reads :952-953); TierDerivation.score / candidateCount (tier-resolution.ts:48-51 and where filled); ProviderDescriptor.healthy / nearRateLimit and RATE_LIMIT_PENALTY (provider-assigner.ts:30-31, :129-131, the filter at :355); delegation depth plumbing, buildSubAgentTools(_currentDepth) (delegation-manager.ts:1498, :616); ToolExecutionOptions.projectPathOverride / workingDirectoryOverride (orchestrator.ts:559-560 and the `??` reads :4744, :4826, :5109, :5111), which no caller assigns
- Product lines: 20
- Test lines: 24 (provider-assigner.test.ts 76-100)
- Proof: `grep -n "opts\.channel" src/agents/multi/delegation/delegation-manager.ts` -> none; `grep -rn reEmbed src/core src/config` -> no memoryConfig.reEmbed; `grep -n "healthy\|nearRateLimit" src/core/bootstrap-stages/stage-supervisor.ts` -> none set in buildProviderDescriptors; bootstrap.ts's tier log line prints tier/spec/source/reason only.
- Proof: `grep -rnw "projectPathOverride\|workingDirectoryOverride" src --include=*.ts | grep -v "\.test\."` -> two interface declarations and the reads; no assignment.
- Note: AGENT_MAX_DELEGATION_DEPTH above 1 has no effect (documented in buildSubAgentTools); the knob acts as on/off. Live provider health (isLive) stays.
- Verdict: confirmed — shrunk from 27: 20 lines go whole; the others named here are only edited (a `??` read, a filter, a parameter). buildProviderDescriptors sets neither health flag, and nothing assigns the overrides or reEmbed. provider-assigner-free-seats.test.ts:110 also uses `healthy: false` and must be rewritten onto live health (not counted).

### W8-13 · B · The executor re-declares the admission request type inline
- What: `src/tasks/background-executor.ts:928-947` inline `evaluateSupervisorAdmission?: (params: {...})`; kept copy: SupervisorAdmissionRequest (orchestrator.ts:376-401)
- Product lines: 20
- Test lines: 0
- Proof: `sed -n 928,947p src/tasks/background-executor.ts; sed -n 376,401p src/agents/orchestrator.ts`
- Note: same shape, already drifted: the inline one has no workspacePolicy or planning fields and is patched with a spread at the call. No behaviour difference. In Rust this is one struct.
- Verdict: confirmed — same fields minus workspacePolicy; a type only, so no behaviour changes.

### W8-20 · B · The worker-run parameters are typed out twice in the executor
- What: `src/tasks/background-executor.ts` the inline parameter type of executeWorkerRun (:1466-1480, :1482-1485, :1487); kept copy: the parameter type of runWorkerEnvelope (:1544-1567), its only caller
- Product lines: 20
- Test lines: 0
- Proof: `sed -n '1463,1489p;1542,1568p;1608,1614p' src/tasks/background-executor.ts; grep -rn "executeWorkerRun(" src --include=*.ts | grep -v test`
- Note: the 20 shared fields are EQUAL. DIFFERS only at the edges: the inner one adds workspaceLeaseRetained, the outer one workspaceSourceRoot. One struct plus one field is enough.
- Verdict: confirmed — found by the refuter from the rerun clone report. Type only; the one call spreads the outer object into the inner one.

### W8-14 · A · Write-hook bridge used only by its test
- What: `src/agents/orchestrator-free-helpers.ts:1-19` applyWriteHookToToolResult
- Product lines: 19
- Test lines: 28 (tests/vault/orchestrator-write-hook.test.ts)
- Proof: `grep -rn applyWriteHookToToolResult src scripts tests` -> definition and that test. Production uses Orchestrator.maybeFireVaultWriteHook (orchestrator.ts:6343).
- Verdict: confirmed — only its own test imports it; the live hook is maybeFireVaultWriteHook. The rest of the file (rejectWhenAborted) stays.

### W8-12 · A · SupervisorBrain.abort and its internal abort signal
- What: `src/supervisor/supervisor-brain.ts` abort + activeAbortControllers (:145-155), internalController/internalSignal and the AbortSignal.any merges (:360-367, :406, :581, :918, and the `|| internalSignal.aborted` halves)
- Product lines: 17
- Test lines: 61 (__tests__/supervisor-brain.test.ts 744-804)
- Proof: `grep -rn "supervisorBrain[?!]*\.abort\|brain\.abort()" src --include=*.ts | grep -v test` -> none; production calls only setEventEmitter, setExecuteNode, shouldExecute, execute. Cancel arrives through context.signal.
- Verdict: confirmed — shrunk from 22: 17 lines go whole, the seven merges and checks are only edited. A cancel arrives through context.signal, which stays.

### W8-21 · B · The visibility review signature is repeated around a one-line forward
- What: `src/agents/orchestrator.ts:5051-5066` private runVisibilityReview; kept: `src/agent-core/engine/review.ts:147` with its engine method (agent-engine.ts:159)
- Product lines: 16
- Test lines: 0
- Proof: `sed -n 5051,5066p src/agents/orchestrator.ts; grep -rn "runVisibilityReview" src --include=*.ts | grep -v test` -> its one use is the callback at orchestrator.ts:3175.
- Note: EQUAL: it types the whole signature again and only calls this.engine.runVisibilityReview. The callback can call the engine directly.
- Verdict: confirmed — found by the refuter from the rerun clone report. The body was moved out in 96fc7afe and this shell remained. The review itself stays.

### W8-10 · B · Small repeated helpers
- What: (a) `src/tasks/background-executor.ts:46-53` local getLoggerSafe vs utils/logger.ts:252 (kept). DIFFERS: with no logger the local one falls back to console, the shared one is silent. (b) removed by the refuter, see the verdict. (c) `supervisor/stopped-plan-summary.ts:72-75` clip, equal to campaign/scope-report.ts:35. (d) `tasks/command-handler.ts:259-261` hasStartWatch, equal to agents/tools/vault-init-tool.ts:58
- Product lines: 15
- Test lines: 0
- Proof: `grep -rn -A8 "function getLoggerSafe\|function clip\|function hasStartWatch" src --include=*.ts`
- Verdict: confirmed — shrunk from 23: (b) is refuted. A tier pinned without a colon (`deepseek`) is live behaviour: the router returns the name with an empty model and resolveDelegationProviderConfig fills in the provider's default model (delegation-manager.ts:1162-1180), while parseTierSpec answers undefined. (a), (c) and (d) hold; clip and hasStartWatch are equal.

### W8-17 · C · Conditions in the admission and executor that cannot matter
- What: orchestrator.ts the `isDecomposable` fallback used when there is no classification (:1854-1857) and resolveSupervisorFallbackPath, which ignores its argument and returns "direct_worker" (:1714-1718); background-executor.ts `hasRichInput` and the `|| (!hasRichInput && shouldDecomposeTask)` arm (:1846-1848, :1861)
- Product lines: 14
- Test lines: 0
- Proof: `grep -n "taskClassifier" src/agents/orchestrator.ts` -> `private readonly taskClassifier = new TaskClassifier()` (:1090), so `classification` always exists. `sed -n '1714,1718p;1854,1857p' src/agents/orchestrator.ts; sed -n '1846,1862p' src/tasks/background-executor.ts`. shouldDecomposeTask true already makes shouldAttemptSharedPlanning true (:1857-1858).
- Verdict: confirmed — taskClassifier is a readonly field set at construction and classify always returns a value; for hasRichInput, shouldDecomposeTask true already makes the first half of the condition true. The rule in the comment, that length alone must not start the supervisor, is kept by the live arm.

### W8-15 · A · delegateAsync: the "async" delegation mode was removed from the tools
- What: `src/agents/multi/delegation/delegation-manager.ts` delegateAsync with doc (:254-266) and mentions; the "async" member of DelegationMode (delegation-types.ts:24, file not in this wave)
- Product lines: 12
- Test lines: 23
- Proof: `grep -rn delegateAsync src --include=*.ts | grep -v test` -> the manager only; `grep -rn 'mode: "' src/agents` -> only "sync". Removed on purpose by 9c0ff1ee. The case at delegation-manager.test.ts:899-908 pins slot release on a setup throw and should move to delegate() (not counted).
- Verdict: confirmed — shrunk from 14 and 60. Product: 254-265; the DelegationMode member is in W1. Tests: only the delegateAsync describe (1288-1310) goes. delegation-manager.test.ts 926-948 pins that a cancelled delegation frees its slot exactly once, and delegation-tool.test.ts 197-212 pins that a requested async mode runs synchronously (9c0ff1ee): both rules stay, so those tests move to delegate().

### W8-16 · C · Delegation's fallback to handleMessage is never taken
- What: `delegation-manager.ts` the `typeof createAgentCorePort === "function"` probe and its `else` arm (:874, :938-947)
- Product lines: 11
- Test lines: 0 (many delegation-manager tests mock handleMessage and would need the runner seam)
- Proof: the orchestrator is `new Orchestrator(...)` a few lines above (:812); the class always has createAgentCorePort (orchestrator.ts:6415).
- Proof: `grep -n "createAgentCorePort\|new Orchestrator(\|handleMessage(message)" src/agents/multi/delegation/delegation-manager.ts; grep -n "createAgentCorePort()" src/agents/orchestrator.ts`
- Note: kept alive only by test mocks.
- Verdict: confirmed — shrunk from 14: the probe, the else arm (938-946) and one brace. The object is always a real Orchestrator, built at :812.

### W8-18 · A-owner · Skipping the heartbeat after a narrative was never connected
- What: `src/tasks/progress-reporter.ts` lastNarrativeAt (:53), onNarrativeEmitted (:310-313), the phase-driven skip in maybeSendLiveStatus (:320-325)
- Product lines: 11
- Test lines: 0
- Proof: `grep -rn onNarrativeEmitted src web-portal/src scripts` -> the definition only; `git log --oneline -S onNarrativeEmitted -- src` -> one commit (a558d71b), which added it without a caller.
- Verdict: confirmed — added in a558d71b without a caller, and never called since; phase-driven mode itself is live. Today the periodic status message is also sent when a step message has just gone out.

### W8-19 · A-owner · Orchestrator side of trajectory-level credit (goes with W5-19)
- What: `src/agents/orchestrator.ts` the appliedInstinctIds computation in recordInRunTrajectoryCredit and its forwarding (:3989-3997, and about :4039-4040)
- Product lines: 11
- Test lines: 0 (counted in W5-19)
- Proof: `grep -rn "trajectoryLevelCredit" src --include=*.ts | grep -v test` -> default false (learning/types.ts:695), no env or caller sets true.
- Note: only if the owner drops W5-19. The rest of the method (writing the trajectory row) stays.
- Verdict: confirmed — W5-19 is confirmed as the owner's choice and this follows it. Recounted from 8: 3989-3997 and the forwarding with its comment.

## Seen by the refuter, not independently checked

Every line of hints-W8.txt and the largest rows of refs-W8.txt were looked at once. No large needless candidate is missing from the list. Small leftovers:
- The `narrativeEnabled` setting (config-types.ts:623, :694; W1) appears to be read by nothing: 2 lines. It belongs with W8-18.
- `IntentParseContext.language` (orchestrator-intent-parser.ts:26) has no reference: 1 line.
- The `lookupTool` callback beside the dead registerDynamicTool ones (orchestrator.ts:5142) is also set and never called: 1 line.
- Methods only tests call, apparently test access points: whenMemoryReEmbedIdle, getLiveOrchestrator, drainWorkspaceCodeEvents, userAuthorizedPathsSnapshot, setDeliveryMeasurer: about 4 lines each.
- Two leads are false: AgentBudgetTracker.getGlobalUsage is called by the dashboard (server-system-routes.ts:655), and cancelDelegation is called at shutdown (delegation-manager.ts:331).
