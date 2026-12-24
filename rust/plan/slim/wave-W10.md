# W10 final: sb-web, sb-app, sb-testkit

- Wave size: 82 product files, 40,028 product lines; 64,519 test lines in 204 test files (`node tools/totals.mjs`).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported if kept. Entries do not overlap (checked by script), and every counted line is in a W10 file. sb-testkit is test support, so its lines count as test lines.
- Test lines: cases that exercise only that code, measured per case. They are close, not exact.
- Result: 34 entries confirmed, 0 refuted as a whole. Shrunk because part of the claim was wrong or live: W10-11, W10-14, W10-15, W10-17, W10-19, W10-28. Split off: W10-29, W10-30, W10-31, W10-32. Added from the clone report: W10-33, W10-34. Many other sizes were corrected.
- "Trial deletion": the lines were blanked in a scratch copy of `src` and `tsc --noEmit` was run; each remaining error was read to see whether it is a live caller. Done for A, A-owner and C entries (not W10-22 and W10-28) and for the route entries of class D. The compiler skips test files and does not see calls by string; those were searched with grep. The test suites were not run.
- Clone pairs not listed: server-types.ts/server.ts (imports only), bootstrap.ts 410/424 (two results with different fields), pairs inside dashboard.js and channel.ts 2359/2406 (inside W10-02 and W10-16).
- Gaps in the numbers are intentional. Coverage: classes C and D are lower bounds.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 8 | 648 | 803 |
| A-owner | 7 | 258 | 270 |
| B | 8 | 312 | 0 |
| C | 3 | 559 | 571 |
| D | 8 | 3846 | 3048 |

### W10-03 · A · the in-process half of the `strada daemon` commands
- What: `src/daemon/daemon-cli.ts` 178-248, 266-268, 286-297, 321, 348-356, 373-377, 397-398, 431-442, 476-485, 515-531, 548-561, 578-695, 714-730, 745-762, 778-789, 803-814, 835-841, 867-872, 887-891, 941-945, 989-1001, 1023-1027, 1080-1085, 1103-1110, 1125-1136, 1153-1157, 1192-1196, 1242-1258, 1282-1302, 2605-2608
- Product lines: 452
- Test lines: 418
- Proof: `sed -n 446,458p src/index.ts` -> the comment says a `strada daemon` process never runs startApp; `grep -n "appResult" src/index.ts` -> set only inside startApp; `grep -rn "registerDaemonCommands(" src --include=*.ts | grep -v test` -> only index.ts.
- Note: The commands reach the running daemon over HTTP (the branches that stay). `proposeDeployment` is live (server-system-routes.ts:257) and not counted. Tests: the cases of daemon-cli.test.ts that pass a context, 407, and daemon-cli.manual-fire.test.ts 284-294. Some of them also check the shared printing code, so keep what they check when porting the HTTP side.
- Verdict: confirmed — with all listed lines blanked, `tsc` reports no missing caller, only unused imports and variables whose other assignment stays. Size corrected from 474.

### W10-11 · A · WebSocket client frames that nobody sends and nobody listens to
- What: `src/channels/web/channel.ts` 1139-1141, 2887-2965
- Product lines: 82
- Test lines: 19
- Proof: `grep -rnE "canvas:save|code:(accept_diff|reject_diff|request_file)" web-portal/src` -> no sender; `grep -rnE "[bB]us\??\.on\(" src --include=*.ts | grep -v test` -> three places, none for these.
- Note: Accepting and rejecting changes now goes through the change-review routes. The type lines in workspace-events.ts (181, 217-220) belong to W1 and are not counted. Test: channel.test.ts 3898-3916.
- Verdict: confirmed — shrunk from 100: canvas:user_shapes is sent by the portal and is now W10-29.

### W10-15 · A · Prometheus counters nobody calls, replaced by a snapshot copy
- What: `src/dashboard/prometheus.ts` 269-297, 418-423
- Product lines: 35
- Test lines: 50
- Proof: `sed -n 344,359p src/dashboard/prometheus.ts` -> the comment says nothing could reach these recorders and that the counters now come from the collector.
- Note: recordMessage, recordToolCall, recordTokens and resetMetrics. Tests: prometheus.test.ts 103-141, 312-324.
- Verdict: confirmed — shrunk from 58: the three timing recorders were never replaced and are now W10-32.

### W10-21 · A · small dead members and leftovers
- What: `src/core/auto-updater.ts` 276-279; `src/gateway/daemon.ts` 116-122; `src/channels/web/index.ts` 1; `src/dashboard/workspace-routes.ts` 402-409; `src/metrics/metrics-cli.ts` 108-114; `src/core/bootstrap.ts` 166-167; `src/core/bootstrap-memory.ts` 42-46
- Product lines: 34
- Test lines: 46
- Proof: `grep -rnw "getChannel\|getRestartCount\|formatMetricsJson\|_resetWeakIdentityLog" src --include=*.ts` -> definitions and tests; `grep -rn "channels/web/index" src` -> none; `grep -rn "workspace/diff" web-portal/src` -> none.
- Note: getRestartCount is named in src/gateway/README.md. The diff address answers 404 without its placeholder too. _resetWeakIdentityLog and the two re-exports in bootstrap.ts serve tests only. Tests: metrics-cli.test.ts 171-211, tests/unit/workspace-routes.test.ts 293-298.
- Verdict: confirmed — trial deletion clean. Size corrected from 29.

### W10-24 · A · boot builds a task planner and an error-recovery engine nothing uses
- What: `src/core/bootstrap.ts` 2744-2752, 2785-2786, 2801-2802; `src/core/bootstrap-stages/bootstrap-stages-types.ts` 112-119
- Product lines: 21
- Test lines: 0
- Proof: `grep -rnE "learningResult\.(taskPlanner|errorRecovery)" src` -> none; the type comment says "NOTHING RUNS ON IT".
- Note: Building the engine also switches the shared error-learning hooks on. Each task does that again (orchestrator-autonomy-tracker.ts:101), and nothing else calls the hooks, so nothing is lost. The classes stay. Referred here by W4.
- Verdict: confirmed — trial deletion leaves only unused imports. Size corrected from 18.

### W10-27 · A · terminal wizard exports only tests use
- What: `src/core/terminal-wizard.ts` 109, 188-202
- Product lines: 16
- Test lines: 27
- Proof: `grep -rnw "detectProvider\|OPENCODE_PLATFORM_CHOICES" src` -> definition and tests.
- Note: Tests: tests/unit/terminal-wizard.test.ts 135-155, tests/integration/setup-wizard-cli.test.ts 54-59.
- Verdict: confirmed — trial deletion clean. Size corrected from 15.

### W10-30 · A · monitor:clear, an event that is deliberately not sent (split from W10-14)
- What: `src/dashboard/monitor-bridge.ts` 269, 310-313; `src/channels/web/channel.ts` 989-991
- Product lines: 8
- Test lines: 20
- Proof: `grep -rn "monitor:clear" src --include=*.ts` -> no emit; supervisor-brain.ts:370 explains why it is not sent, and supervisor-brain.test.ts:834 checks it.
- Note: Tests: tests/unit/monitor-bridge.test.ts 187-207. The portal side is P-09.
- Verdict: confirmed — a settled decision, so plain A.

### W10-28 · A · test-support helpers no test uses (sb-testkit)
- What: `src/tests/helpers/mock-provider.ts` 29-32, 171-176, 370-375, 384-396, 416-436, 497-510, 520-530, 532-603, 616-630; `src/tests/helpers/mock-channel.ts` 126-128, 221-232, 306-312, 397-410, 412-425; `src/test-helpers.ts` 15-25 (createMockLogger)
- Product lines: 0
- Test lines: 223
- Proof: `grep -rnwl <name> . --include=*.ts --exclude-dir=node_modules --exclude-dir=dist` -> only the helper file (goal-decomposer.test.ts has its own function of the same name).
- Note: Test-support code, so counted as test lines.
- Verdict: confirmed — shrunk from 235: leakedEntriesMessage is used by vitest.worker-setup.ts:119, which is outside src, and stays.

### W10-12 · A-owner · the WebSocket dashboard is never given vault or budget updates
- What: `src/dashboard/websocket-server.ts` 122, 267-269, 273-278, 512; `src/dashboard/server.ts` 50, 238, 243-244, 517, 530-552, 560-562, 664, 1265-1266; `src/dashboard/server-vault-routes.ts` 570-595; `src/dashboard/server-types.ts` 52, 516
- Product lines: 73
- Test lines: 93
- Proof: `grep -rn "setWsServer" src --include=*.ts | grep -v test` -> only the definition.
- Note: One missing call. It matters only if W10-04 is kept. Tests: server.test.ts 326-365, server-vault-routes.test.ts 462-514.
- Verdict: confirmed — with these lines blanked, `tsc` reports only the import of wireVaultUpdatesToWs. Size corrected from 75.

### W10-13 · A-owner · WebSocket dashboard commands with no command ever registered
- What: `src/dashboard/websocket-server.ts` 42, 118, 256-265, 389-397, 443-480, 496, 499
- Product lines: 61
- Test lines: 137
- Proof: `grep -rn "registerCommandHandler" src --include=*.ts | grep -v test` -> definition only.
- Note: Every command answers "Unknown command" and the page draws no buttons. Tests: websocket-server.test.ts 201-300 (252-300 is skipped), websocket-server.auth.test.ts 81-91, 110-120, 147-162.
- Verdict: confirmed — trial deletion clean. Size corrected from 65.

### W10-32 · A-owner · three timing metrics that are published but never measured (split from W10-15)
- What: `src/dashboard/prometheus.ts` 40, 42-43, 134-141, 150-164, 298-317
- Product lines: 46
- Test lines: 40
- Proof: `grep -nE "(requestDuration|llmLatency|messageDuration)Seconds" src/dashboard/prometheus.ts` -> filled only in recorders nothing calls; `grep -nE "strada_(llm_latency|message_duration)" grafana-dashboard.json` -> panels read two of them.
- Note: The Grafana panels for model latency and message duration are always empty. Request duration has no panel but is in src/dashboard/README.md. Tests: prometheus.test.ts 143-184.
- Verdict: confirmed — published and documented, never fed.

### W10-22 · A-owner · vault vector half: a placeholder store that switches embedding off
- What: `src/core/bootstrap.ts` 978-1008
- Product lines: 31
- Test lines: 0
- Proof: `grep -rn "createVaultVectorStore" src` -> the only store each vault gets, `semantic: false`; `grep -rn "isSemantic()" src/vault --include=*.ts | grep -v test` -> embedding and vector search are skipped when it is false.
- Note: The comment says a later phase connects a real store. It cannot be deleted alone, because the vaults require a store: either connect a real one or port the vault as text search only.
- Verdict: confirmed — read in unity-project-vault.ts (164, 216, 483) and obsidian-vault.ts (168, 250, 700). Size corrected from 29.

### W10-31 · A-owner · plugin count that is published but never filled (split from W10-19)
- What: `src/dashboard/prometheus.ts` 26, 39, 53, 63, 127-132, 337-341; `src/dashboard/websocket-server.ts` 81, 108, 132, 509; `src/core/bootstrap-stages/stage-knowledge.ts` 95
- Product lines: 20
- Test lines: 0
- Proof: `sed -n 91,97p src/core/bootstrap-stages/stage-knowledge.ts` -> `undefined` is passed; `grep -n "strada_plugins_loaded" grafana-dashboard.json` -> a panel reads it.
- Note: Documented in src/dashboard/README.md. The gauge always shows 0.
- Verdict: confirmed — a documented metric, so an owner decision and not a needless option.

### W10-29 · A-owner · board snapshots from the portal reach no listener (split from W10-11)
- What: `src/channels/web/channel.ts` 2872-2886
- Product lines: 15
- Test lines: 0
- Proof: `grep -rn "canvas:user_shapes" src web-portal/src` -> sent at CanvasWorkspace.tsx:391, put on the bus at channel.ts:2880, no `.on(`.
- Note: docs/superpowers/specs/2026-04-08-canvas-redevelopment-design.md:218-224 planned this to tell the agent what the user drew. The portal side is P-12. Saving the board goes another way and works.
- Verdict: confirmed — planned and half built, so an owner decision.

### W10-14 · A-owner · workspace events that are forwarded but never sent
- What: `src/dashboard/monitor-bridge.ts` 58, 272, 280-283, 287-289, 298; `src/channels/web/channel.ts` 491, 508
- Product lines: 12
- Test lines: 0
- Proof: `grep -rnE "(monitor:review_result|canvas:(shapes_update|shapes_remove|viewport|arrange)|code:(terminal_clear|annotation_add|annotation_clear)|supervisor:escalation)" src --include=*.ts | grep -v test` -> types, forward lists and readers; no emit.
- Note: The event types (about 40 lines of workspace-events.ts) belong to W1 and are not counted; canvas:user_feedback has only a type there. The portal handler of supervisor:escalation is P-28.
- Verdict: confirmed — shrunk from 60: W1 lines removed, monitor:clear moved to W10-30. No test exercises only these.

### W10-33 · B · message handler written twice, for single-agent and multi-agent mode (added by the refuter)
- What: `src/core/bootstrap.ts` 2169-2279 vs `src/core/bootstrap-wiring.ts` 68-187
- Product lines: 80
- Test lines: 0
- Proof: `sed -n 2169,2279p src/core/bootstrap.ts; sed -n 68,187p src/core/bootstrap-wiring.ts`.
- Note: 80 of the 111 lines in bootstrap.ts are the same as in wireMessageHandler after renaming variables; only those are counted. Real differences: the multi-agent copy calls messageRouter.preRoute and then agentManager.routeMessage, where the other calls messageRouter.route, and it notes the paths the user named before it starts the planner. Its comment records that the copies drifted once: commands were ignored in multi-agent mode. One handler with the routing step passed in covers both.
- Verdict: confirmed — found in the clone report (bootstrap.ts:2252 / bootstrap-wiring.ts:160) and compared line by line.

### W10-18 · B · the three monitor task control cases written out three times
- What: `src/channels/web/channel.ts` 2517-2570
- Product lines: 54
- Test lines: 0
- Proof: `sed -n 2490,2570p src/channels/web/channel.ts`.
- Note: Retry stays; resume and cancel are the copies. Equal apart from the event name.
- Verdict: confirmed — equal. Size corrected from 53.

### W10-17 · B · small copies
- What: `src/core/setup-wizard.ts` 61-71, 98-100; `src/dashboard/workspace-routes.ts` 343-355; `src/skills/skill-cli.ts` 175-188; `src/dashboard/server-vault-routes.ts` 130-136; `src/channels/web/web-attachment-store.ts` 99-101
- Product lines: 51
- Test lines: 0
- Proof: `sed -n 61,71p src/core/setup-wizard.ts; sed -n 184,192p src/channels/web/channel.ts` and the same for the other pairs.
- Note: Pairs: static folder lookup vs channel.ts 184-192, 213-218; workspace path check vs workspace-routes.ts 281-293; skill disable vs enable (157-169; only the boolean and the words differ); coerceStringArray vs agents/tools/vault-search-tool.ts; nofollowFlag vs security/open-no-follow.ts.
- Verdict: confirmed — shrunk from 54: the two padRight functions are not equal (skill-cli.ts adds a space after a text that is too long, daemon-cli.ts does not), so that pair is dropped.

### W10-34 · B · three small repeats in setup, update and version commands (added by the refuter)
- What: `src/core/setup-wizard.ts` 1450, 1453-1458, 1460, 1467-1477, 1484-1487; `src/index.ts` 395-396, 398-401, 403; `src/core/auto-updater.ts` 443-449
- Product lines: 37
- Test lines: 0
- Proof: `sed -n 1400,1494p src/core/setup-wizard.ts; sed -n 299,307p src/index.ts; sed -n 395,403p src/index.ts; sed -n 412,425p src/core/auto-updater.ts; sed -n 440,449p src/core/auto-updater.ts`.
- Note: setup-wizard: the two install handlers check the request alike (the allowed values and their message differ). index.ts: the updater is built the same way in `update` and `version-info`. auto-updater: the same process check for Unix and Windows.
- Verdict: confirmed — found in the clone report; equal where counted.

### W10-20 · B · identity query parameters parsed three times
- What: `src/dashboard/server-personality-routes.ts` 200-215, 236-251
- Product lines: 32
- Test lines: 0
- Proof: `sed -n 122,137p src/dashboard/server-provider-routes.ts; sed -n 200,215p src/dashboard/server-personality-routes.ts; sed -n 236,251p src/dashboard/server-personality-routes.ts`.
- Note: The copy in server-provider-routes.ts stays.
- Verdict: confirmed — equal. Size corrected from 34.

### W10-23 · B · vault routes have their own JSON body reader
- What: `src/dashboard/server-vault-routes.ts` 508-532
- Product lines: 25
- Test lines: 0
- Proof: `sed -n 508,532p src/dashboard/server-vault-routes.ts; sed -n 19,60p src/dashboard/json-body.ts`.
- Note: NOT equal: the vault copy turns a body that is too large or invalid into {}, so the caller reports a missing field; the shared reader answers 413 or 400. With one reader, the error answers of two vault routes change.
- Verdict: confirmed — same job, differences named.

### W10-25 · B · weekly lifecycle counters aggregated twice
- What: `src/metrics/metrics-cli.ts` 169-185
- Product lines: 17
- Test lines: 0
- Proof: `sed -n 169,185p src/metrics/metrics-cli.ts; sed -n 526,547p src/dashboard/server-system-routes.ts`.
- Note: If /api/agent-metrics (W10-05) is dropped, this copy is the one that stays and there is no saving here.
- Verdict: confirmed — equal. Size corrected from 18.

### W10-26 · B · jsonResponse written again beside sendJson
- What: `src/dashboard/canvas-routes.ts` 47-50; `src/dashboard/change-review-routes.ts` 122-125; `src/dashboard/monitor-routes.ts` 71-74; `src/dashboard/workspace-routes.ts` 220-223
- Product lines: 16
- Test lines: 0
- Proof: `grep -rn "^function jsonResponse" -A3 src/dashboard; sed -n 535,539p src/dashboard/server-types.ts`.
- Note: A fifth copy is inside W10-09. Two copies also set no-cache headers, which server.ts:702-705 already sets for every /api answer.
- Verdict: confirmed — same answer sent.

### W10-06 · C · DI container that production fills and never reads
- What: `src/core/di-container.ts` 1-274; `src/index.ts` 35, 642-643, 696, 722-727; `src/core/bootstrap.ts` 34, 525, 535, 581, 2481
- Product lines: 289
- Test lines: 423
- Proof: `grep -rnE "container\.(resolve|get)\b|\.container\b" src --include=*.ts | grep -v "test\|di-container.ts"` -> no read of a registered service.
- Note: src/core/README.md calls it "reserved, not active". bootstrap.ts:573 changes in part and is not counted.
- Verdict: confirmed — with these lines blanked, `tsc` complains only about the option name at bootstrap.ts:573. Size corrected from 285.

### W10-07 · C · Node upgrade flow in the terminal wizard can never run
- What: `src/core/terminal-wizard.ts` 716-726, 752-773, 775-787, 789-818, 824-848, 867-926, 966-1024, 1031-1033, 1146-1169
- Product lines: 247
- Test lines: 148
- Proof: `sed -n 9,18p src/index.ts` -> the program exits below Node 20.19 / 22.12 and on 21, the same rule nodeSupportsWebPortalBuild applies; `grep -rn "core/terminal-wizard" src scripts package.json | grep -v test` -> index.ts is the only way in.
- Note: Tests: core/terminal-wizard.test.ts 192-203, 205-260, 271-307, 309-351. The two cases at 271-307 use this script to check that code is taken from the install folder and not from the current folder; keep that check for the web part.
- Verdict: confirmed — no Node version passes the start check and fails this one. Size corrected from 252.

### W10-19 · C · options and branches nothing can set
- What: `src/core/bootstrap.ts` 647-648, 716-718; `src/core/bootstrap-stages/bootstrap-stages-types.ts` 400-403, 574; `src/core/bootstrap-stages/stage-supervisor.ts` 29; `src/core/runtime-unity-project.ts` 28, 127, 133-140, 145, 157
- Product lines: 23
- Test lines: 0
- Proof: `grep -rn "frameworkSync" src/config` -> type only; `grep -rnw "createChecklistTrigger\|flattenConfig\|createProviderAssigner" src` -> types and the `??` fallbacks, no test either; `sed -n 131,140p src/core/runtime-unity-project.ts` -> the list has exactly one item, so the empty check cannot be true.
- Note: The three lines that call the stage options change and are not counted. `source` has one possible value; the log line at bootstrap.ts:614 prints it.
- Verdict: confirmed — shrunk from 40. Out: bootSync and gitFallbackEnabled (tests and the golden run set them), DeploymentStageResult (the types at bootstrap-stages-types.ts:241-245 are built from it), the server options, the repeated condition in status-report.ts (no line saved), and the plugin count (W10-31).

### W10-01 · D · terminal setup wizard, a second front end for the web setup
- What: `src/core/terminal-wizard.ts` 1-108, 110-114, 119-187, 203-601, 715-715, 727-727, 751-751, 774-774, 788-788, 819-819, 823-823, 849-849, 866-866, 927-927, 965-965, 1025-1025, 1058-1115, 1188-1672
- Product lines: 1136
- Test lines: 554
- Proof: `grep -rn "runTerminalWizard" src --include=*.ts | grep -v test` -> one caller, `src/index.ts:801`.
- Note: Without the parts `strada setup --web` needs (opening the web wizard, picking a port, building the page, the choice of method at 1116-1187) and without W10-07 and W10-27. It works without a browser, for example on a remote machine. Tests: the remaining blocks of core/terminal-wizard.test.ts 352, tests/unit/terminal-wizard.test.ts 135, tests/integration/setup-wizard-cli.test.ts 67.
- Verdict: confirmed — works and is reachable. Size corrected from 1187 (the choice of method is shared with web setup), tests from 616.

### W10-02 · D · static HTTP dashboard, a second web UI beside the portal
- What: `src/dashboard/templates/dashboard.js` 1-1012
- Product lines: 1012
- Test lines: 121
- Proof: `sed -n 773,777p src/dashboard/server.ts` -> served at "/" of the dashboard port; `grep -n "dashboard.js" src/tests/unit/npm-package-contract.test.ts` -> shipped in the package.
- Note: Its page dashboard.html (110 lines) is not in the wave's file list and is not counted. Only this page shows tool-chain resilience. The REST routes stay; the portal and the `strada daemon` commands use most of them.
- Verdict: confirmed — works. Size corrected by one line.

### W10-04 · D · WebSocket dashboard (opt-in third UI, port 3101)
- What: `src/dashboard/websocket-server.ts` 1-41, 43-80, 82-107, 109-117, 119-121, 123-131, 133-255, 266-266, 270-272, 279-388, 398-442, 481-495, 497-498, 500-508, 510-511, 513-559
- Product lines: 483
- Test lines: 747
- Proof: `grep -rn "ENABLE_WEBSOCKET_DASHBOARD" src README.md .env.example` -> off unless set; `grep -rn "3101" web-portal/src` -> no portal use.
- Note: The file without W10-12, W10-13 and W10-31. Its page ws-dashboard.html (249 lines) is not in the wave's file list. Documented in README and src/dashboard/README.md, so removing it needs a note to users.
- Verdict: confirmed — works when switched on. Size corrected from 470; tests are 884 less W10-13.

### W10-08 · D · monitor REST reads and markdown export
- What: `src/dashboard/monitor-routes.ts` 27-65, 78-146, 232-255, 269-322, 344-478, 542-650; `src/dashboard/server.ts` 226, 482-486, 653; `src/dashboard/server-types.ts` 501
- Product lines: 438
- Test lines: 320
- Proof: `grep -rnE "api/monitor/(dag|tasks|activity|export)" web-portal/src src/dashboard/templates scripts` -> no caller; `grep -n "api/monitor/export" CHANGELOG.md` -> announced once.
- Note: The portal gets the same data over its WebSocket. Tests: tests/unit/monitor-routes.test.ts 179, monitor-activity.scope.test.ts 94, monitor-read-scope.test.ts 47.
- Verdict: confirmed — works, unused by Strada's own screens. Size corrected from 247: the serialisers, the read-scope helpers and the activity buffer serve only these routes.

### W10-05 · D · REST routes over goals, agent metrics, identity and provider data that no Strada screen or command calls
- What: `src/dashboard/server-system-routes.ts` 64-101, 103-151, 386-417, 454-547; `src/dashboard/server-provider-routes.ts` 164-219, 221-273, 275-307
- Product lines: 355
- Test lines: 492
- Proof: `for p in goals agent-metrics identity providers/switch providers/intelligence providers/capabilities; do grep -rn "api/$p" web-portal/src src/dashboard/templates scripts monitoring docker-compose.yml README.md docs CHANGELOG.md src --include=* | grep -v "\.test\."; done` -> no caller, but the mentions named in the note.
- Note: Not hidden: goals/goal-renderer.ts:125 tells the user "Full tree available via /api/goals", CHANGELOG.md names /api/agent-metrics and /api/providers/switch, and the web channel passes these paths through its proxy. If /api/goals is dropped, that message must change. Tests: server-system-routes.test.ts 262, server-provider-routes.test.ts 60, server.test.ts 1006-1168, monitor-read-scope.test.ts 155-161.
- Verdict: confirmed — low value, not dead. The finder's "not in any doc" is wrong. Size corrected from 310: getLifecycleData and aggregateWeeklyCounters serve only /api/agent-metrics.

### W10-09 · D · project history REST API that no reader was built for
- What: `src/dashboard/project-history-routes.ts` 1-219; `src/dashboard/server.ts` 45, 846-849
- Product lines: 224
- Test lines: 325
- Proof: `grep -rn "workspace/history" web-portal/src src/dashboard/templates docs README*.md` -> only web-portal/src/utils/api.identity.test.ts:74, which uses the address as a sample.
- Note: Built on purpose (commit 4ed2838f). The recording side is live and belongs to other waves; without this API nothing shows what it records.
- Verdict: confirmed — works, no reader. Size corrected from 222.

### W10-10 · D · canvas list-by-project, export and delete routes
- What: `src/dashboard/canvas-routes.ts` 171-172, 188-268, 389-405; `src/dashboard/canvas-storage.ts` 57-58, 107-113, 239-270
- Product lines: 141
- Test lines: 489
- Proof: `grep -rn "api/canvas" web-portal/src | grep -v test` -> only GET and PUT of /api/canvas/:session.
- Note: Tests: dashboard/canvas-routes.test.ts 197, tests/unit/canvas-routes.test.ts 64, canvas-routes.ownership.test.ts 30, dashboard/canvas-storage.test.ts 167, tests/unit/canvas-storage.test.ts 31.
- Verdict: confirmed — works, no caller. Size corrected from 135 (the two prepared statements), tests from 270 (the storage and ownership cases were missed).

### W10-16 · D · WebSocket frames provider_switch and autonomous_toggle
- What: `src/channels/web/channel.ts` 1124-1125, 2347-2376, 2399-2423
- Product lines: 57
- Test lines: 0
- Proof: `grep -rnE "provider_switch|autonomous_toggle" web-portal/src` -> type declarations only; `grep -nE "provider_switch|autonomous_toggle" src/channels/README.md` -> documented.
- Note: The /model and /autonomous chat commands do the same. The tests that send these frames also cover other frames, so none is counted.
- Verdict: confirmed — works, documented, not sent by the portal. Size corrected from 56, tests from 30.
