# Needless code before the Rust port: summary

Scope: waves W4 to W11 of the crate map and the web portal, at commit 67cd927. Read only; no product code changed.
W1 to W3 are reviewed elsewhere. Per-entry proofs are in `wave-W4.md` to `wave-W11.md` and `portal.md`.
These totals cover the entries in those files.

## Answer

- **Not needed in the port (classes A, B, C, and A-owner if dropped): 15,455 of 289,463 product lines, 5.3%.**
  7,247 of them are class A (nothing in production reaches it), and 698 of those are two test fixtures that move to test data rather than disappear.
- **Working but of doubtful value (class D): 35,212 lines, 12.2%.** These are ported unless the owner drops them; 10,523 are development tools (W11).
- Dead and duplicated code alone does not make this a much smaller system. A large reduction can only come from dropping features.
- These are lower bounds, mostly for classes C and D: the largest files were searched by tools and in parts, not read through.
  Class B was found mainly by a text clone detector and by name, so re-implementations written differently are likely under-counted.

## Product lines

| Wave | Wave total | A | A-owner | B | C | A to C | share | D | share |
|---|---|---|---|---|---|---|---|---|---|
| W4 | 39,924 | 748 | 316 | 738 | 447 | 2,249 | 5.6% | 1,177 | 2.9% |
| W5 | 30,770 | 2,523 | 334 | 503 | 385 | 3,745 | 12.2% | 1,560 | 5.1% |
| W6 | 41,810 | 747 | 264 | 167 | 106 | 1,284 | 3.1% | 4,104 | 9.8% |
| W7 | 34,852 | 1,045 | 120 | 651 | 353 | 2,169 | 6.2% | 4,950 | 14.2% |
| W8 | 25,090 | 422 | 22 | 71 | 272 | 787 | 3.1% | 23 | 0.1% |
| W9 | 23,825 | 78 | 306 | 197 | 11 | 592 | 2.5% | 3,003 | 12.6% |
| W10 | 40,028 | 648 | 258 | 312 | 559 | 1,777 | 4.4% | 3,846 | 9.6% |
| W11 | 15,578 | 0 | 0 | 319 | 37 | 356 | 2.3% | 10,523 | 67.6% |
| portal | 37,586 | 1,036 | 435 | 250 | 775 | 2,496 | 6.6% | 6,026 | 16.0% |
| **All** | 289,463 | 7,247 | 2,055 | 3,208 | 2,945 | 15,455 | 5.3% | 35,212 | 12.2% |

## Test lines

| Wave | Wave total | A | A-owner | B | C | A to C | share | D | share |
|---|---|---|---|---|---|---|---|---|---|
| W4 | 42,405 | 463 | 218 | 288 | 186 | 1,155 | 2.7% | 735 | 1.7% |
| W5 | 41,131 | 1,832 | 323 | 0 | 208 | 2,363 | 5.7% | 1,564 | 3.8% |
| W6 | 40,790 | 779 | 109 | 0 | 15 | 903 | 2.2% | 4,919 | 12.1% |
| W7 | 29,649 | 129 | 49 | 0 | 91 | 269 | 0.9% | 4,524 | 15.3% |
| W8 | 54,088 | 350 | 0 | 0 | 122 | 472 | 0.9% | 0 | 0.0% |
| W9 | 34,700 | 111 | 236 | 0 | 0 | 347 | 1.0% | 4,423 | 12.7% |
| W10 | 64,519 | 803 | 270 | 0 | 571 | 1,644 | 2.5% | 3,048 | 4.7% |
| W11 | 2,394 | 0 | 0 | 81 | 0 | 81 | n/a | 6,023 | n/a |
| portal | 17,556 | 187 | 294 | 24 | 51 | 556 | 3.2% | 2,911 | 16.6% |
| **All** | 327,232 | 4,654 | 1,499 | 393 | 1,244 | 7,790 | 2.4% | 28,147 | 8.6% |

## Ten largest entries

| Entry | Class | Product lines | Test lines | What |
|---|---|---|---|---|
| P-25 | D | 3,109 | 2,330 | canvas board |
| W11-01 | D | 2,787 | 1,727 | SWE-Sharp-Bench harness (pin task set, run loop, scoring) |
| W6-29 | D | 2,436 | 2,653 | browser_automation tool |
| W11-02 | D | 2,370 | 1,654 | North-star roadmap scorecard |
| W9-01 | D | 1,831 | 2,262 | AgentCore: a second autonomous "observe, ask an LLM, submit a goal" loop in the daemon |
| W7-18 | D | 1,802 | 1,673 | local image and mesh generation with open-weights models |
| W11-03 | D | 1,755 | 882 | Learning ablation eval (does learning help a second run) |
| P-22 | D | 1,501 | 507 | 3D office page |
| W11-04 | D | 1,498 | 734 | Compaction A/B replay harness and its unshipped "cliff" policy |
| W7-19 | D | 1,394 | 1,894 | bundled skills |

## Ten largest entries that need not be ported (class D left out)

| Entry | Class | Product lines | Test lines | What |
|---|---|---|---|---|
| P-01 | C | 714 | 35 | second graph layout engine in a web worker whose positions nobody reads |
| W7-01 | A | 698 | 0 | two test fixtures counted as product code |
| W5-03 | A | 670 | 548 | AgentDBAdapter: IMemoryManager methods nothing calls |
| P-03 | A | 519 | 10 | UI components and stubs nothing imports |
| W6-01 | A | 518 | 678 | diff generation and channel diff formatting have no production caller |
| W10-03 | A | 452 | 418 | the in-process half of the `strada daemon` commands |
| W5-04 | A | 419 | 119 | The same unused methods in FileMemoryManager |
| W5-06 | A | 409 | 148 | AgentDBMemory: dead methods and the `patterns` table |
| W4-01 | B | 380 | 288 | a second HNSW graph, hand-written in TypeScript, inside FileVectorStore |
| W7-02 | B | 355 | 0 | the completion sequence is written twice for interactive and twice for background |

## How to read the numbers

- Product lines are raw lines with their doc comments, over `.ts .tsx .js .mjs .sh .css` files under `src/`, `scripts/` and `web-portal/`, without the built portal in `src/channels/web/static/`. B counts only the copy that goes; D is the size of the feature.
- A test file is counted in the wave whose path prefix it has. The top-level `tests/` directory (55 files, 8,330 lines) is in no wave total, although some entries count test lines there; W11's test share is therefore not given.
- 3,603 product lines in `src/` and `scripts/` match no crate (gates, build, deploy and release scripts) and were not reviewed.
- Noted but not counted, because the files belong to other waves: `reuseOrMintGuid` in `src/agents/tools/unity/meta-file-utils.ts` (W3, 17 lines, no caller); about 60 lines of `src/dashboard/workspace-events.ts` (W1) that fall with W10 entries.
- 18 class B entries (690 lines) were found and judged by one agent, not searched and then refuted: they came from a second clone run over files above 1,000 lines. They are W7-23 to W7-28, W8-20, W8-21, W10-33, W10-34 and the ids with X.

## Seen at the end and not counted

Checked by hand by the lead from earlier audit hints no entry covered; no second agent tried to refute them.

- Class C, about 28 lines: in `src/agents/tools/unity/unity-link-runner.ts` the editor-binary fallback (`resolveUnityBin`, `unityBin`) can never launch, because without the Unity CLI the run returns an error; one message still tells the user to set `STRADA_UNITY_BIN`.
- Class C, about 20 lines: `calculateInitialConfidence` and the per-source boosts in `learning-pipeline.ts` always come out at 0.5, the cap (`MAX_INITIAL`).
- Class A-owner, about 20 lines: `FeedbackHandler.handleTeaching` has no production caller.
- Class A, about 10 lines: `shouldRefetchIdentityScopedSettings` in `web-portal/src/pages/settings-identity.ts` is used only by its test.

## Method

1. A TypeScript program listed declarations that no product code references, with knip and jscpd as cross-checks.
2. Per wave, one Sonnet agent searched; one Opus agent that did not write the list tried to refute each entry (exceptions above). When unsure, the code stayed. Most proofs are code and history searches; no product build was run in a browser or end to end.
3. 240 entries are confirmed and 10 refuted.
