# W9 final: sb-campaign, sb-daemon

- Wave size: 48 product files, 23,825 product lines; 26,133 test lines in the 35 test files named after those files (`<file>.test.ts`, `<file>.<word>.test.ts`; other tests are not in that number).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes; where the copies differ in behaviour, only equal code lines in runs of 3 or more. D: size of the feature, which is ported. Entries do not overlap each other or W6. Test lines count only cases that exercise that code alone.
- Result: 15 confirmed, 1 refuted; most sizes were corrected. All files named here belong to W9.
- Coverage: the clone report was rerun with files over 1,000 lines included. It gave two pairs: one is in W9-16, the other is W7-26 (see W9-11).

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 2 | 78 | 111 |
| A-owner | 4 | 306 | 236 |
| B | 6 | 197 | 0 |
| C | 1 | 11 | 0 |
| D | 2 | 3,003 | 4,423 |

### W9-01 · D · AgentCore: a second autonomous "observe, ask an LLM, submit a goal" loop in the daemon
- What: `src/agent-core/agent-core.ts`, `reasoning-prompt.ts`, `priority-scorer.ts`, `observation-engine.ts`, `observation-types.ts`, `agent-core-types.ts`, `observers/{git-state,build-state,trigger,user-activity}-observer.ts` and their lines of `observers/index.ts`
- Product lines: 1831
- Test lines: 2262
- Proof: `sed -n 1915,1966p src/core/bootstrap.ts` -> four observers registered. trigger and user-activity observers emit only `actionable: false`; build emits non-actionable whenever the real-tree guardian exists (bootstrap.ts:1937-1940); so the actionable inputs are git uncommitted changes, outcomes of its own tasks, and build failures only when there is no guardian. `git log --oneline -- src/agent-core/agent-core.ts` and its comments record mostly repairs of spurious work (lease investigations of a clean tree, a second repair owner, repeated goals).
- Note: judgement call. Cron/checklist/file-watch/webhook triggers and the real-tree guardian already start the work; this loop adds paid reasoning calls on top. Owner decides; it is reachable and is ported unless dropped.
- Verdict: confirmed — reachable on every daemon start (bootstrap.ts:1916-1955). Re-measured: 1,849 lines less the three members counted in W9-05 (18). Tests: agent-core*.test.ts 1,743 + observation-engine 247 less 19 (W9-05) + observers.test.ts 374 less 83 (W9-03). History checked: many of its commits stop spurious goals (dbb371f4, 31fee5f6, 4ed78c97, 4e7e2aa9); they guard this loop itself, nothing outside it. The README presents it as a headline feature, so this is a value judgement for the owner. Its wiring in heartbeat-loop.ts and bootstrap.ts is not counted.

### W9-02 · D · Automatic deployment (off by default)
- What: `src/daemon/deployment/{deployment-executor,readiness-checker,deployment-types,validate-script-path}.ts`, `src/daemon/triggers/{deploy-trigger,deploy-approval-bridge}.ts` (`bounded-process.ts` is another wave)
- Product lines: 1172
- Test lines: 2161
- Proof: `grep -n "deployEnabled" src/config/config.ts` -> DEPLOY_ENABLED; `stage-agents.ts:539` returns unless `deployment.enabled`; the comment at config.ts:1502 says the env var was read by nothing for a long time, so no one can have run it through the environment before that fix.
- Note: runs a user script after tests pass, with approval, rollback and a circuit breaker. The system builds Unity games; a generic deploy-script runner is outside that. If it stays, its approval and path checks stay with it.
- Verdict: confirmed — sizes measured, exact (443+272+102+53+242+60; tests 672+459+232+453+345). Off unless DEPLOY_ENABLED is set; the variables were read by nothing from 2026-03-13 until 8dcfa8f1 (2026-09-24). Its later fixes repair the feature itself. Not counted: the deploy commands in daemon-cli.ts, the status route and the wiring in stage-agents.ts, which are files of other waves and would go too.

### W9-03 · A-owner · Proactive notifier and two observers were written and never wired
- What: `src/agent-core/agent-notifier.ts:1-107`; `observers/file-watch-observer.ts:1-57`; `observers/test-result-observer.ts:1-52`; `observers/index.ts:5-8`
- Product lines: 220
- Test lines: 137
- Proof: `grep -rnwE "AgentNotifier|FileWatchObserver|TestResultObserver" src --include=*.ts | grep -v test` -> definitions and the barrel only; bootstrap.ts:1920 destructures the other four observers. `git log -S"new AgentNotifier" -- src/core` -> nothing.
- Note: AgentCore.sendToOperator and NotificationRouter do the notifier's job today. With these gone the observation sources "file-watch" and "test" have no producer ("schedule" already has none).
- Verdict: confirmed — no import, string or registry reaches the three classes; bootstrap.ts:1919-1920 takes the other four observers. `git show 8047b777` (the only later change to the notifier) touches the class and its test, never a caller, so it was never wired. Sizes exact: 107+57+52+4; tests 54+45+38.

### W9-05 · A · test-only and unused members across the daemon and agent core
- What: `trigger-deduplicator.ts:139-157` reset/resetTrigger; `trigger-registry.ts:30-35` unregister, `:63-68` clear; `digest-reporter.ts:224-230` getLastDigestTime; `notification-router.ts:121-124` fallbackChatId; `file-watch-trigger.ts:304-307` getLastError; `webhook-trigger.ts:141-146` getPendingEvents; `agent-core.ts:522-525` isTickInFlight, `:727-736` getRuntimeOverrides; `observation-engine.ts:45-48` getDeferredCount
- Product lines: 70
- Test lines: 111
- Proof: `grep -rnwE "resetTrigger|unregister|getLastDigestTime|fallbackChatId|getLastError|isTickInFlight|getRuntimeOverrides|getDeferredCount" src --include=*.ts | grep -v test` -> definitions only (`unregister` hits elsewhere are other registries). Heartbeat reads webhook events through `previewFireDescription`, never `getPendingEvents`.
- Note: most exist so a test can look inside; those assertions need another observation point in the port.
- Verdict: confirmed — every name grepped again over src, web-portal and scripts: only definitions (`getPendingEvents` is read for file-watch triggers only, heartbeat-loop.ts:998-1000). Product recounted: 19+6+6+7+4+4+6+4+10+4 = 70. Tests were undercounted: also webhook-trigger.test.ts:135-156, observation-engine.test.ts:206-224 and trigger-registry.test.ts:96-105.

### W9-04 · A-owner · Daily digest sections for errors, triggers, goals and promotions are never filled
- What: `src/daemon/reporting/digest-formatter.ts` :22-23, :27, :31, :37, :41 (fields), :82-83, :87, :103-111, :128-131, :183-185, :198-204, :206-213, :235-237, :264-268; `digest-reporter.ts` :252, :277-279, :282-283, :287, :291, :297, :303, :307, :310-312, :359-360, :364
- Product lines: 65
- Test lines: 30
- Proof: `sed -n 278,293p src/daemon/reporting/digest-reporter.ts` -> `errors`/`triggers` are empty literals, `goalProgress: null`; `instinctsPromoted` is `0` (:252). `grep -rn "formatDigest(" src` -> only the reporter.
- Note: the digest promises errors and trigger activity and never shows them.
- Verdict: confirmed — recounted: digest-formatter.ts 48 lines (the error part of the one-line summary, :183-185, was missed) and digest-reporter.ts 17. History: fdacff2d wrote it, 5bc98b33 removed the unfinished gathering and left the comment "gathered from storage if available in future phases" (:277). Meant to work, never filled.

### W9-16 · B · small repeats inside campaign-manager.ts
- What: `:766-775` `coverageGapOf` (= `coverageRequirementOf(m).text`, `:756-764`); `:9766-9771` `reviewedLedger` (= `scopeLedger` `:5881-5885`); `:3386-3393` `rootOf` (= `lineageRootOf` `:2118-2125`); `:3581-3587` paused draft resume (= `:3799-3805`); `:3041-3046` draft-task cancel (= `:1864-1869`); `:10462-10469` directory walk (= `:8519-8532`)
- Product lines: 45
- Test lines: 0
- Proof: `sed -n '756,775p;5881,5885p;9766,9771p;2118,2125p;3386,3393p;3581,3587p;3799,3805p;3041,3046p;1864,1869p;8519,8532p;10462,10469p' src/campaign/campaign-manager.ts`
- Note: equal answers, except when the lineage lookup throws: `rootOf` yields undefined (no match), `lineageRootOf` yields the id. The one lookup must keep both outcomes, because `rootOf` decides whether a stop order belongs to this campaign.
- Verdict: confirmed — shrunk from 54: the draft-task cancel is :3041-3046 = :1864-1869 (6 lines) and the adopt/resume pair is equal only at :3581-3587 = :3799-3805 (7 lines; the milestone path has a time-box step before it). 10+6+8+7+6+8. The constructor always sets `scopeGateMode`, so the `??` in `reviewedLedger` changes nothing. This is the second pair of the rerun clone report.

### W9-12 · B · blocking and non-blocking copies of the git repository probes
- What: `src/campaign/campaign-manager.ts` `projectIsDirty` :6899-6923, `projectRepoState` :6943-6965, `projectRevision` :7146-7156 (copies that would go) vs :7111-7139 `projectRevisionAsync`/`projectIsDirtyAsync`/`projectRepoStateAsync` (kept)
- Product lines: 42
- Test lines: 0
- Proof: `grep -n "private.*project\(Revision\|IsDirty\|RepoState\)" src/campaign/campaign-manager.ts` -> three pairs; the doc comment at :7105-7110 says "Same commands, same answers as the blocking ones".
- Note: same commands and time limits, same answers. One difference: after the manager is closed the non-blocking ones start no git and answer "unknown"/dirty. Callers that are synchronous today (`treeForClosure`, `pastAcceptanceCommits`) must wait for the answer in the port.
- Verdict: confirmed — direction reversed: the non-blocking versions (:7111-7139) are the fix of a real stall (1a181001, CMP-11) and must be the ones kept, so the blocking ones go; 17+14+11 lines of code, their explanatory comments not counted. The filesystem shortcut both share (b9129986) stays. campaign-repository-probes.test.ts covers both versions and stays, so no test lines go.

### W9-08 · B · the built-player round loop written twice (primary artifact and other targets)
- What: `src/campaign/campaign-manager.ts:7915-7984`, the loop inside `measureOther` (copy) vs `:7796-7908` (kept)
- Product lines: 33
- Test lines: 0
- Proof: `sed -n '7796,7908p;7915,7984p' src/campaign/campaign-manager.ts` -> same sequence: clear verdict, underTicket playthrough, refusedProof, read verdict, receipt comparison, foreign-host check, green-after-failure, remember sessions, next batch, worst perf, trim note
- Note: same logic; differs in how a refusal is returned (primary aborts with missingRunner, the other records a failed per-target row), the wording, and a warn log on the primary.
- Verdict: confirmed — shrunk from 104. Both read side by side: the refusal, foreign-machine and green-after-failure rules are the same and in the same order, but the result shape differs, so only equal text is counted: 33 of 62 code lines in runs of 3 or more, after matching variable names. :7985-8011 shape the per-target result and are no copy. The rules guard measured failures and stay, once.

### W9-10 · B · pending-executor-retry deferral written for drafts and again for milestones
- What: `src/campaign/campaign-manager.ts:3607-3643` (draft copy, would go) vs `:3888-3935` (kept)
- Product lines: 32
- Test lines: 0
- Proof: `grep -n "const namesRetry\|const promiseDead\|24 \* 60 \* 60_000" src/campaign/campaign-manager.ts` -> paired definitions, same regexes, 10-min default promise, 5-min grace, 24 h bound, 12 h cap.
- Note: equal behaviour; differ in the stored field (draftDeferredSince vs reconcileDeferredSince) and log text.
- Verdict: confirmed — shrunk from 37 (the draft copy's own history comment, :3616-3620, is no repeat). Both read side by side: same tests, same limits; `>= 24 h judge` and `< 24 h defer` are the same rule. The bound guards a measured endless wait (a1f0f934) and stays, once.

### W9-11 · B · two brace-matching JSON scanners in the planner (and the outline filter twice)
- What: `src/campaign/campaign-planner.ts:1386-1409`, the scan in `extractJsonObject` (would go) vs `:1319-1343` `balancedJsonObjects`; `:221-227` inline line filter vs `structuralOutline` `:193-198`
- Product lines: 31
- Test lines: 0
- Proof: `grep -n "extractJsonObject\|balancedJsonObjects\|structuralOutline\|DEFINITION_LINE_RE.test" src/campaign/campaign-planner.ts`
- Note: DIFFERS: `balancedJsonObjects` tracks quotes from the start of the text, `extractJsonObject` from the first brace, so an odd quote mark in the prose before the object hides it from the first one. Merge by slicing at the first brace. `structuralOutline` also cuts to a length; `windowGdd` needs the uncut text.
- Verdict: confirmed — shrunk from 36 and the note corrected. Fuzzed on 400,000 random strings: `balancedJsonObjects(text)[0]` differs from `extractJsonObject` in 32,232, but `balancedJsonObjects(text.slice(text.indexOf("{")))[0]` never differs. Counted: the scan :1386-1409 (24) and the line filter :221-227 (7). The strip at :1383-1385 (2026-09-07 failure) stays. The equal third copy, style-analysis.ts, is W7-26 and is not counted here.

### W9-09 · B · "cancelled, so the campaign stops here" landing written out inline beside landRecordedStop
- What: `src/campaign/campaign-manager.ts:3457-3471`, `:3768-3785` (copies) vs `landRecordedStop` `:3006-3026` (kept)
- Product lines: 14
- Test lines: 0
- Proof: `sed -n '3006,3026p;3457,3471p;3768,3785p' src/campaign/campaign-manager.ts` -> same state, lastError, deliveryReported, persist, cancelLiveLineages, message.
- Note: differs: landRecordedStop stays silent when the save is refused and leaves a green milestone green; the inline copies announce regardless. Log text differs.
- Verdict: confirmed — shrunk from 33: behaviour differs, so only equal text is counted (7 lines in runs of 3 or more in each of the two copies). A merge needs the milestone as a parameter and must choose one rule for a refused save.

### W9-15 · C · switches with one value, a field with no reader, unused re-exports
- What: `src/campaign/delivery-failure-kinds.ts:25` `playthroughStale` (+ argument `campaign-manager.ts:4776`); `campaign-planner.ts:1156-1157,1206` `CoverageIdentityOptions.identity` and its `!== true` pass-through; `campaign-manager.ts:630` `ScopeMeasurement.input`; `src/campaign/index.ts:1,5-8` re-exports nobody imports through the barrel
- Product lines: 11
- Test lines: 0
- Proof: `grep -rn "playthroughStale" src` -> only ever false; `grep -rn "auditCoverage(" src --include=*.ts | grep -v test` -> one production caller, identity: true; `grep -rn "campaign/index.js" src` -> only CampaignManager, CampaignPlanner, CampaignStorage are taken
- Note: a port drops them.
- Verdict: confirmed — shrunk from 17. The parent-walk fallback (:1917-1925) is taken out: the store's lineage query returns null for a task whose parent row is gone, and then the walk does the work. Counted: playthroughStale 2, identity switch 3, `ScopeMeasurement.input` 1, index.ts 5 (campaign-intake is unused through the barrel too). auditCoverage has one production caller and it always passes `identity: true`; tests that call it without must be adapted.

### W9-06 · A-owner · Checklist hot reload
- What: `src/daemon/triggers/checklist-trigger.ts:258-268` updateItems
- Product lines: 11
- Test lines: 69
- Proof: `grep -rn "updateItems" src --include=*.ts | grep -v test` -> the definition and two comments. No HEARTBEAT.md reload exists (`grep -rn parseHeartbeatFile src` -> one startup call, stage-daemon.ts:57).
- Note: the parser header also says "at startup and on HEARTBEAT.md reload".
- Verdict: confirmed — no caller in any commit (6e261024 added it, 4241908d only tests). The only HEARTBEAT.md read is at startup (stage-daemon.ts:57). Test spans exact: 18+18+19+14.

### W9-13 · A-owner · one-revision delivery package read is never called
- What: `src/campaign/campaign-manager.ts:10302-10311` `readDeliveryPackage`
- Product lines: 10
- Test lines: 0
- Proof: `grep -rn "readDeliveryPackage" src web-portal/src scripts` -> definition only (the portal uses describeDeliveryPackages, stage-runtime.ts:641).
- Note: written "for a reviewer following a link"; no route or command reaches it.
- Verdict: confirmed — only cd31d377 (the feature commit) ever touched the name; no route, command or portal call asks for one revision.

### W9-14 · A · amendGdd wrapper only tests call
- What: `src/campaign/campaign-manager.ts:8146-8153` `amendGdd`
- Product lines: 8
- Test lines: 0
- Proof: `grep -rn "\.amendGdd(" src` -> *.test.ts only; production uses `amendApprovedGdd` (tryHandleAmendment).
- Note: thin wrapper returning only the hash.
- Verdict: confirmed — every use is in *.test.ts; the chat command calls `amendApprovedGdd` (since 565277a9). The five test calls move to that function.

### W9-07 · D · campaign scope gate, campaign-manager.ts part (off by default: CAMPAIGN_SCOPE_GATE=off)
- What: `src/campaign/campaign-manager.ts:5877-6878` (the scope gate's settle path: rows, check writing/storing/commit, acceptance batch, measureScope, check repair, apply verdict, park, time-box split, review-as-gate, row queue), `:8177-8463` (requirement-ledger read/re-read/model pass), `:8772-8827` (ledger branch of openRequirements), `:11057-11127` (`/campaign rows`, `/campaign waive`)
- Product lines: 1416
- Test lines: 2670
- Proof: `grep -n DEFAULT_SCOPE_GATE_MODE src/config/scope-gate-mode.ts` -> "off"; `grep -n "scopeGateMode === \"off\"" src/campaign/campaign-manager.ts` -> ledger never built/read when off, so none of the rest has input. Wired at stage-runtime.ts (`scopeGateMode: scope?.scopeGate`).
- Note: judgement, not dead: it is a newer gate against false "delivered" and the owner may well intend to switch it on. It does nothing until the flag is set. The acceptance-*/scope-*/requirement-* modules it drives belong to another wave and are not counted here; `/campaign rejudge` (:11128-11157) is excluded (other wave). The other wave's written-never-read milestone fields already count the two assignment lines :6189 and :6806 inside this range. The feature as a whole (with its modules) is much larger than this figure.
- Verdict: refuted — it is not of little value on the evidence. It is the newest delivery check (October 2026: 048f17c4 to 1e1e307b), written against false "delivered", and docs/eval/north-star-scorecard.md rungs 5 and 10 count a green milestone only when this gate judged it in mode `on`. Off by default is a rollout state, documented in .env.example. Measured: 1,407 product lines (1,416 less 3 lines counted in W6-22, 2 lines of section header and 4 lines of `openRequirements` that run with the gate off), a lower bound because single gate conditions elsewhere are not counted; 2,587 test lines (2,670 less the "off" cases). The modules it drives (scope-*, acceptance-*, requirement-*) are W6 files and no W6 entry lists them as a feature.
