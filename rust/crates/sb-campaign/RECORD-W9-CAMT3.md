# W9-CAMT3 port record

- Start: Thu Dec 31 00:05:08 UTC 2026

The last third of `src/campaign/campaign-manager.test.ts` (lines 8050-12000: 178 `it` blocks, 213
cases) against the manager as a whole. No part of the manager is stood in for.

## Files

All under `src/campaign/campaign_manager/`, all `cfg(test)`:

| File | Lines | Holds |
|---|---|---|
| tests_camt3_support.rs | 1155 | the test's lines 1-251 and `beforeEach`: fake task manager, planner and collaborators, `waitFor` |
| tests_camt3_a.rs | 165 | 4 cases from line 8050 |
| tests_camt3_b.rs | 2060 | cases of lines 8145-9822 |
| tests_camt3_c.rs | 1547 | cases of lines 9825-10829 |
| tests_camt3_d.rs | 1086 | cases of lines 10830-11400 and helpers of the rest |
| tests_camt3_d_device.rs | 1077 | the device stage and the phone builds (a child module of `_d`) |
| tests_camt3_d_failed_builds.rs | 195 | the six phone builds that fail (a child module of `_d_device`) |

The case list is `rust/fixtures/sb-campaign/W9-CAMT3/ported-tests.txt`: 207 ported (one of them by
W9-CAM2, compared), 6 left with W10-BOOT3.

## Left out

Six cases of the phone builds (lines 11822, 11835, 11845, 11869, 11884, 11927) build their failed
build with `buildEvidenceFromToolResult` of `core/bootstrap-stages/stage-runtime.ts`, which is
ported by W10-BOOT3 and not on this base. Until then they run on what the original's function
answers for their inputs (`record-failed-builds.ts`, `failed-builds.json`), in
`tests_camt3_d_failed_builds.rs`; that unit still has to run them on its own builder.

## Changes outside the test files

- `sb-acceptance` `campaign_storage/repo.rs`: `has_active_for_project`, the original's
  `hasActiveForProject`, which had no port. Additive.
- `sb-campaign` `manager.rs`, `delivery/gates.rs`: `TestProbes`, only under `test` or `test-hooks`,
  where the original's test replaces `measurePlaceholderArt` and `measureDeliveryStructure`.
- `sb-campaign` `Cargo.toml`: `flate2` as a dev-dependency (the PDF fixtures).

No porting error in the product code showed. No async function was added or changed, so there are no
new await points.

## Where a test differs in form

- "an upgraded signature FORMAT is not progress" reads `settle/verdict.rs`. The port has no
  `formatChanged` binding and computes the two flags well before the store, so they are asserted by
  position, not within the original's 900 characters.
- Waits are the harness's 60 s. The one wait the original lets run out ends as soon as the campaign
  is no longer executing, which is its loop's own condition.

## Depends on the system

The phone-build cases prefer iOS on macOS and Android elsewhere, as the original does
(`process.platform`); the test takes the same choice with `cfg!(target_os = "macos")`. The case of
the failed milestone commit sets its hook's mode on Unix only.

## Independent check

Checked by a second worker, who did not write the port:

- All test files side by side with lines 8050-12000, and the support file with lines 1-520; the
  case list by script (213 entries, every named test exists, every test is named).
- `has_active_for_project` against `hasActiveForProject`: the same query.
- Held-out inputs: `make-held-out.py` writes 131 scenarios of its own documents, messages and
  orders of events (what a message asks for, designs sent along, the approval gate, a person's
  commands, revivals and reaps, coverage gaps, answers of a device). `record-held-out.ts` records
  the original with the recorder of W9-CAM3; it answers its one read of the scenario file with this folder's, so W9-CAM3's
  files are unchanged (the fixture therefore carries that unit's name). `the_held_out_conversations_do_as_the_original`
  compares calls, messages and stored rows: 131 of 131 equal, no change to the product needed.
- The set under load: three runs on three cores beside nine busy loops, all green.

Repaired, in the tests only:

- A rejection nobody awaits ends a case, as it fails vitest's run; it was dropped. Errors of the
  tear-down and of reopening the store are no longer dropped either.
- The fake ladder names its size as the manager defaults it (the number of sprints), not zero.
- "ALTERNATING defects cannot bounce for ever" has the planner of its original, which cannot
  resolve gaps.
- Reads that follow a stored state wait for the message or state they read; the sleeps before a
  "nothing happened" stay and now start after the event they are about.
- `dead_code` is denied in the test files; the helpers and fields nothing used are gone.
- The six cases of "Left out" now run on recorded answers of the original's builder.
