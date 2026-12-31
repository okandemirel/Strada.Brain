# W9-CAMT3 port record

- Start: Thu Dec 31 00:05:08 UTC 2026

The last third of `src/campaign/campaign-manager.test.ts` (lines 8050-12000: 178 `it` blocks, 213
cases) against the manager as a whole. No part of the manager is stood in for.

## Files

All under `src/campaign/campaign_manager/`, all `cfg(test)`:

| File | Lines | Holds |
|---|---|---|
| tests_camt3_support.rs | 1228 | the test's lines 1-251 and `beforeEach`: fake task manager, planner and collaborators, `waitFor` |
| tests_camt3_a.rs | 164 | 4 cases from line 8050 |
| tests_camt3_b.rs | 2049 | cases of lines 8145-9822 |
| tests_camt3_c.rs | 1540 | cases of lines 9825-10829 |
| tests_camt3_d.rs | 1085 | cases of lines 10830-11400 and helpers of the rest |
| tests_camt3_d_device.rs | 1075 | the device stage and the phone builds (a child module of `_d`) |

The case list is `rust/fixtures/sb-campaign/W9-CAMT3/ported-tests.txt`: 207 ported (one of them by
W9-CAM2, compared), 6 left. Nothing new is recorded; the cases are the record.

## Left out

Six cases of the phone builds (lines 11822, 11835, 11845, 11869, 11884, 11927) build their failed
build with `buildEvidenceFromToolResult` of `core/bootstrap-stages/stage-runtime.ts`, which is
ported by W10-BOOT3 and not on this base.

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
- Waits are the harness's 60 s, also where the original's one wait is meant to run out.

## Depends on the system

The phone-build cases prefer iOS on macOS and Android elsewhere, as the original does
(`process.platform`); the test takes the same choice with `cfg!(target_os = "macos")`. The case of
the failed milestone commit sets its hook's mode on Unix only.
