# W11 final: sb-devtools

- Wave size: 34 product files, 15,578 product lines; 7,742 test lines in the 23 test files that belong to those files (contract tests that only name a script are not in that number).
- Size rule: product lines include the doc comments of the code. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported if kept, less the lines of B and C entries in it. Entries do not overlap. Test lines count only cases that exercise that code alone.
- Result: 17 confirmed, 0 refuted. Shrunk: W11-09. Corrected: the note of W11-10 (the two runners do not kill leftovers in the same way).
- Wave check: every counted line sits in a W11 file. Not W11 and not counted: benchmarks/ (vault.bench.ts, task and baseline files) and the .json datasets.
- "Reachable" here means: a package.json script, a CI step, a test run in CI, a release step, or a documented command. No class A entry: the exports that only tests reach (`collectEnvReads`, `FIXTURE_DATASET`) are used by real contract tests or are test data inside W11-03.
- Class D is a question to the owner, not a finding of fault: all of these work.
- Tied to the Rust port: W11-06 (its cases compare the matcher). Useful for comparing the two versions without change, because they read only databases, logs or a command's result: W11-02, W11-18, W11-01. Worth one last run on the original to keep its figures: W11-03, W11-17. The others only work on the TypeScript code.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| B | 5 | 319 | 81 |
| C | 2 | 37 | 0 |
| D | 10 | 10523 | 6023 |

### W11-01 · D · SWE-Sharp-Bench harness (pin task set, run loop, scoring)
- What: `scripts/bench/swe-sharp/{fetch-tasks,run-tasks}.mjs`, `src/bench/{swe-sharp-dataset,swe-sharp-resolution,swe-sharp-runner,trx-report}.ts`
- Product lines: 2787 (those files 2793 minus W11-14 6). Not counted: benchmarks/swe-sharp/tasks.json
- Test lines: 1727 (swe-sharp-runner.test 1225, swe-sharp.test 321, trx-report.test 181)
- Proof: `grep -n swe-sharp package.json .github/workflows/*.yml` -> three npm scripts, no CI. `grep -rn "src/bench\|/bench/" src --include=*.ts | grep import` -> no importer outside src/bench. benchmarks/swe-sharp/README.md documents the commands.
- Note: reachable only by hand; needs a .NET SDK, network clones and a paid candidate agent. An outside benchmark, no product behaviour depends on it. src/bench is also compiled into the published dist. trx-report.ts is a second TRX reader beside `parseTrxReport` (src/agents/tools/dotnet-tools.ts:480); they differ (per-test outcomes by name vs run summary), so not claimed as B. The report also prints two fixed comparison rows that can only say NOT MEASURED (swe-sharp-runner.ts:358-386).
- Verdict: confirmed — sizes recounted (2793 - 6; tests 1225+321+181). npm scripts reach it, no workflow does. The README records real runs, so it works. Not tied to the port: it runs any agent command as a black box, so it could score the original and the Rust version alike, but nothing in the port needs it.

### W11-02 · D · North-star roadmap scorecard
- What: `scripts/eval/north-star-scorecard.mjs`
- Product lines: 2370 (2387 minus W11-09 10, W11-12 7)
- Test lines: 1654 (tests/eval/north-star-scorecard.test.ts 1229, north-star-project-settings.test.ts 425)
- Proof: `grep -rn north-star package.json .github scripts` -> no script/CI; only cache-hit-report.mjs:42 and compaction-replay.mjs:35 import `defaultPaths, logFiles, parseLogTime`. docs/eval/north-star-scorecard.md documents the command. Tests use invented databases only.
- Note: a progress meter for one roadmap (WP-0.2), read by the owner by hand. If W11-04 (compaction) or W11-18 (cache report) stay, the three imported helpers (about 50 lines) must stay. W4-final keeps the retrieval_metrics writes only because this scorecard reads them by SQL, so dropping it frees more there.
- Verdict: confirmed — 2387 - 17; both test files exercise only this script. Port: useful, not required. It imports no product code and reads only databases, the log and a project tree, so it can score a run of the original and a run of the Rust version the same way. Keep the JavaScript file until the port is done, even if it is not ported.

### W11-03 · D · Learning ablation eval (does learning help a second run)
- What: `scripts/eval/{learning-eval,learning-eval-core,learning-eval-arms}.mjs`
- Product lines: 1755 (1786 minus W11-09 12, W11-11 19). Not counted: datasets/learning-ablation.json 160
- Test lines: 882 (tests/eval/learning-eval.test.ts)
- Proof: `grep -rn learning-eval package.json .github` -> none; docs/eval/README.md:99-102 and docs/RUNBOOK.md:222 give the commands.
- Note: run by hand; docs/STATUS.md:236 says the question is not answered by `npm test`. Its tests run the arms on the real learning code, so dropping it also drops that incidental coverage. requirement-evidence-eval.mjs imports `EXIT, STATE` from the core.
- Verdict: confirmed — 1786 - 31. Its tests do run in CI and drive the real learning code. Port: it imports the TypeScript sources, so it cannot measure the Rust version; its figures from the original (`--json`, no provider needed) are worth recording once.

### W11-04 · D · Compaction A/B replay harness and its unshipped "cliff" policy
- What: `scripts/eval/compaction-replay.mjs`, `src/agents/compaction-replay/{log-sessions,log-skeleton,replay,report,threshold-cliff,transcript}.ts`
- Product lines: 1498 (1540 minus W11-09 10, W11-11 16, W11-16 16)
- Test lines: 734 (tests/eval/compaction-replay.test.ts 148, five src/agents/compaction-replay/*.test.ts 586)
- Proof: `grep -rn "compaction-replay/" src --include=*.ts | grep import` -> no importer outside the folder; only the script loads it (:129). `grep -rn "planCliff\|threshold-cliff" src` -> replay.ts and its tests only. No npm script, no CI. `git log --oneline -- scripts/eval/compaction-replay.mjs` -> 1 commit. docs/memory/entries/2026-11-04-compaction-must-respect-the-prefix-cache.md records it as a spike.
- Note: one-off measurement. `threshold-cliff.ts` (249) is a candidate compaction policy that the live session-compaction.ts never uses; the spike entry says it waits for an A/B. Owner: keep only if the cliff is to be adopted. The folder also ships in dist with no runtime importer.
- Verdict: confirmed — 1540 - 42; tests 148+586. Only the script loads the folder. The tool works on the TypeScript compaction code and cannot check the Rust one.

### W11-05 · D · Campaign fixture exporter
- What: `scripts/eval/export-campaign-fixture.mjs`
- Product lines: 635 (657 minus W11-09 10, W11-11 12)
- Test lines: 511 (tests/eval/export-campaign-fixture.test.ts)
- Proof: `grep -rn export-campaign package.json .github scripts` -> none; tests/fixtures/campaigns/synthetic-campaign.ts:3 and the test use it.
- Note: writes a replay fixture for one test family. The committed synthetic-campaign.json (read by src/campaign/campaign-scope-report.test.ts) can stay as a static file without the exporter; the test's optional real-export case would lose its producer.
- Verdict: confirmed — 657 - 22. Its test runs in CI and holds the committed synthetic fixture to the exporter's output byte for byte. Port: the committed fixture is a ready input for comparing the scope gate; freeze it, the exporter itself is not needed.

### W11-06 · D · Requirement-evidence matcher eval
- What: `scripts/eval/requirement-evidence-eval.mjs`
- Product lines: 587 (597 minus W11-09 10). Not counted: datasets/requirement-evidence.json 713
- Test lines: 391 (tests/eval/requirement-evidence-eval.test.ts)
- Proof: no npm script or workflow step names it; the test (:42, :58) spawns the CLI on the committed dataset, so it runs inside CI's test run. campaign-planner.ts:1098,1242 point to it.
- Note: it IS a live regression gate on `quotableFactsOf`/`closingFact`/`closesByLedger`. Value is modest but real: if ported, the dataset could drive an ordinary table test of a fraction of the size.
- Verdict: confirmed — 597 - 10, reachable through CI's test run. It is the least 'little value' item here: the dataset was last extended on 2026-12-22. Tied to the port: the committed cases (requirement-evidence.json, 713 lines) are the direct way to compare the Rust matcher with the original. Keep the cases as a table test; only the 587-line script around them is up for dropping.

### W11-07 · D · First-run rehearsal script
- What: `scripts/ci/first-run-rehearsal.mjs`
- Product lines: 299
- Test lines: 0 (src/tests/unit/runbook-contract.test.ts only checks the command is listed)
- Proof: `grep -rn first-run-rehearsal .github package.json scripts src docs` -> docs/RUNBOOK.md:219 and that test only; not in CI despite the ci/ folder.
- Note: manual rehearsal of `strada doctor` in a throwaway home; its own header says the plan's real measure (a human trial) cannot be run by it.
- Verdict: confirmed — 299 lines, manual only. It drives `strada doctor` and one TypeScript module from the source tree, so it does not run against a Rust build unchanged.

### W11-08 · D · Provider smoke script (manual live round-trip)
- What: `scripts/provider-smoke.mjs`
- Product lines: 219
- Test lines: 0
- Proof: not in package.json or a workflow; docs/deployment/live-verification.md:185-279 documents it as an operator command.
- Note: overlaps ci/live-verify-providers.mjs but differs (that one checks one fixed provider in depth; this walks the configured chain), so not B.
- Verdict: confirmed — 219 lines, documented manual command. It loads the compiled TypeScript, so it cannot test the Rust version.

### W11-18 · D · Prefix-cache hit-rate report
- What: `scripts/eval/cache-hit-report.mjs`
- Product lines: 202 (212 minus W11-09 10)
- Test lines: 124 (tests/eval/cache-hit-report.test.ts)
- Proof: `grep -rn cache-hit-report package.json .github scripts src docs` -> no script/CI; docs/memory entries (2026-11-06, 2026-11-11) name it as the measurement for the prompt-cache change; two source comments and a test.
- Note: one-off measurement of a finished change (4 commits, last 2026-11-11). It reads log lines the product still writes.
- Verdict: confirmed — 212 - 10; tests 124. Port: useful, not required. It reads only the log, so it can compare prompt-cache hit rates of the original and the Rust version as long as the log lines keep their form.

### W11-17 · D · Latency benchmark gate that has no baseline for its runner
- What: `scripts/bench/gate.mjs`; with it benchmarks/micro/vault.bench.ts (111, outside the file list) and benchmarks/baselines/darwin-node26.json
- Product lines: 171
- Test lines: 0
- Proof: `ls benchmarks/baselines` -> only darwin-node26.json; .github/workflows/ci.yml:322-331 runs on ubuntu/node22, finds no linux-node22.json, so only records and warns "NOT GATED".
- Note: reachable, but CI has never compared anything while no linux baseline is committed. Owner: commit a baseline or drop. make-corpus.mjs stays (retrieval-quality.mjs needs the corpus).
- Verdict: confirmed — CI runs the script, but only in `--record` mode, and no Linux baseline was ever committed (`git log -- benchmarks/baselines` -> one commit, the macOS file). CI says so openly (NOT GATED), so this is a known gap, not a false pass. workflow-contract.test.ts:131-142 checks the workflow text and would change too. Port: the vault bench figures of the original are the only speed reference for that part; record them once before it goes.

### W11-10 · B · Third bounded-process runner, written for the bench
- What: `src/bench/bounded-command.ts:1-148`
- Product lines: 148
- Test lines: 81 (src/bench/bounded-command.test.ts)
- Proof: `grep -rn "runBoundedCommand\|bounded-command" src scripts` -> run-tasks.mjs:83,461 and its test. Same job as `runBoundedProcess` (src/daemon/deployment/bounded-process.ts:115) and `runProcess` (src/utils/process-runner.ts:132).
- Note: not identical. Bench: always kills the group on exit, 1000 ms drain, byte cap. Deployment copy: kill-on-exit is the option `killTreeOnExit`, 500 ms drain, character cap, plus a hard deadline. The bench copy ends with a forced kill of the whole group on every exit; the deployment copy sends the polite signal, so it does not cover all of CMP-9 as it is. Falls away anyway if W11-01 is dropped. bounded-process.ts is used only by the optional deployment feature (W9-found W9-02); if that is dropped, keep `runProcess` (utils/process-runner.ts) instead.
- Verdict: confirmed — the same job a third time; the callers' needs fit one runner. Condition: the kept runner must also do the forced kill of the group after exit and collect up to 64 MiB, and the first two test cases must move to it. 148 and 81 lines measured.

### W11-09 · B · `isDirectExecution` pasted into eleven scripts (ten copies go)
- What: copies in `scripts/eval/{north-star-scorecard:2377-2386,cache-hit-report:202-211,compaction-replay:242-251,export-campaign-fixture:640-649,learning-eval:413-424,requirement-evidence-eval:580-589}.mjs`, `scripts/ci/{live-verify-providers:479-488,live-verify-weights:513-522,release-acceptance:971-980}.mjs`, `scripts/release/cli-release-smoke.mjs:862-871`; the copy kept is audit-env-coverage.mjs:215-222
- Product lines: 102 (12 in learning-eval, 10 in each of the other nine)
- Test lines: 0 (entry-guard-symlink.test.ts tests the behaviour per script and would stay)
- Proof: `grep -n -A8 "^function isDirectExecution" scripts -r` -> same body (realpath of argv[1] against own file; only the name of the own-path variable differs).
- Note: equal in effect (audit-env tests `!process.argv[1]`, the others `=== undefined`). The same function is also in eight scripts outside this wave (source-launcher, restore, build-package and five in ci/ and release/), not counted here. Guards a real failure (symlinked checkout); one helper is enough, and a Rust binary needs none.
- Verdict: confirmed — shrunk from 106: the four non-eval copies are 10 lines, not 11. entry-guard-symlink.test.ts keeps guarding the behaviour.

### W11-11 · B · `reExecUnderTsx` pasted into four eval scripts
- What: `scripts/eval/compaction-replay.mjs:139-154`, `export-campaign-fixture.mjs:576-587`, `learning-eval.mjs:134-152`; kept: requirement-evidence-eval.mjs:471-487
- Product lines: 47
- Test lines: 0
- Proof: `grep -rn -A12 "^function reExecUnderTsx" scripts/eval` -> same spawn of `node --import tsx` with a guard variable.
- Note: equal apart from the guard variable name. Meaningless in Rust.
- Verdict: confirmed — 16+12+19 lines; the bodies are identical, only the guard constant's value differs.

### W11-19 · C · Smoke mock still answers a review call the product no longer makes
- What: `scripts/release/mock-kimi-hook.mjs:318-347` (the "completion reviewer" branch)
- Product lines: 30
- Test lines: 0
- Proof: `grep -rni "completion reviewer" src scripts web-portal/src` -> the mock only; `git log -S"completion reviewer" -- src` -> removed by ec225ebd "drop the four LLM review calls".
- Note: no prompt can match it.
- Verdict: confirmed — `git grep -il "completion reviewer"` finds only this file, and only cli-release-smoke.mjs loads it, against the current source. The test's 'reviewers' cases cover the two other reviews.

### W11-16 · B · Repeated reader of the rotated daemon log
- What: `scripts/eval/compaction-replay.mjs:111-126` `readLogLines`
- Product lines: 16
- Test lines: 0
- Proof: compare with the loop in cache-hit-report.mjs:84-93 (`readProviderCalls`): same logFiles + gunzip + named read failure.
- Note: equal in file handling; the cache report filters inside the loop. The scorecard has the same loop a third time (north-star-scorecard.mjs:484-493, `readLog`).
- Verdict: confirmed — 15 lines and one blank; same files, order and error record.

### W11-12 · C · Scorecard reads acceptance rows nothing uses
- What: `scripts/eval/north-star-scorecard.mjs:272-277, 282`
- Product lines: 7
- Test lines: 0
- Proof: `grep -nE "\.acceptance\b|acceptance," scripts/eval/north-star-scorecard.mjs` -> only the returned property; no `store.acceptance` reader.
- Note: a query and JSON parse for nothing.
- Verdict: confirmed — `store.acceptance` is never read; the tests do not read it either.

### W11-14 · B · Identical `worst` outcome combiner
- What: `src/bench/swe-sharp-runner.ts:646-651` (kept: src/bench/trx-report.ts:164-170)
- Product lines: 6
- Test lines: 0
- Proof: `grep -rn -A4 "^function worst" src/bench` -> identical bodies.
- Note: equal.
- Verdict: confirmed — bodies identical; the kept one needs an `export`.
