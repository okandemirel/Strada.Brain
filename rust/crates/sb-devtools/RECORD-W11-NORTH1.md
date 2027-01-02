# W11-NORTH1: north-star scorecard and cache-hit report

- Start: Sat Jan  2 09:08:33 UTC 2027

## What was ported

`scripts/eval/north-star-scorecard.mjs` (2,387 lines) and `scripts/eval/cache-hit-report.mjs` (212 lines) to
`sb_devtools::scripts::eval::{north_star_scorecard, cache_hit_report}`, run as `strada-dev north-star` and
`strada-dev cache-hit-report`. `strada-dev` reads `STRADA_DEV_REPO_ROOT` as the checkout root.

Owner list: W11-02 is `north_star_scorecard/`, W11-18 is `cache_hit_report.rs`; `eval/mod.rs` marks both.
The report takes the log readers and default paths from the scorecard, so it can be removed without touching
the scorecard; removing the scorecard means keeping `daemon_log.rs` and the path rule for the report.

## Files

| file (under `rust/crates/sb-devtools/`) | lines |
|---|---|
| `src/scripts/eval/mod.rs` | 7 |
| `src/scripts/eval/cache_hit_report.rs` | 430 |
| `src/scripts/eval/north_star_scorecard/cli.rs` | 878 |
| `src/scripts/eval/north_star_scorecard/criteria.rs` | 948 |
| `src/scripts/eval/north_star_scorecard/csharp_census.rs` | 559 |
| `src/scripts/eval/north_star_scorecard/daemon_log.rs` | 342 |
| `src/scripts/eval/north_star_scorecard/db_readers.rs` | 562 |
| `src/scripts/eval/north_star_scorecard/js.rs` | 286 |
| `src/scripts/eval/north_star_scorecard/later_rungs.rs` | 313 |
| `src/scripts/eval/north_star_scorecard/mod.rs` | 20 |
| `src/scripts/eval/north_star_scorecard/platform.rs` | 751 |
| `src/scripts/eval/north_star_scorecard/rungs.rs` | 890 |
| `src/scripts/eval/north_star_scorecard/sqlite_ro.rs` | 193 |
| `src/scripts/eval/north_star_scorecard/unity_readers.rs` | 577 |
| `src/scripts/eval/north_star_scorecard/vault_classifier.rs` | 263 |
| `src/scripts/eval/north_star_scorecard/verdict.rs` | 169 |
| `tests/north1_recorded_test.rs`, `tests/north1_ported_test.rs`, `tests/north1/mod.rs` | 783 |

Fixtures: `rust/fixtures/sb-devtools/W11-NORTH1/` (`record.ts`, `cases.json.zst`, `ported-tests.txt`).

Changed outside the unit's own files, all additive: `scripts/mod.rs` (`pub mod eval;`), `main.rs` (the two
commands and their usage text), `Cargo.toml` (`rusqlite` with `serialize`; `libz-rs-sys`), `rust/Cargo.lock`.
No lower crate's source changed.

## Left out, with proof

- W11-09, the direct-execution check (`isDirectExecution` and its one call): `north-star-scorecard.mjs`
  2379-2387, `cache-hit-report.mjs` 204-212. `grep -rn isDirectExecution` on the two files finds only the
  definition and that call. A binary has no importer to tell itself apart from.
- W11-12, the acceptance rows of `readCampaignStore`: lines 277-282 and the `acceptance` property.
  `grep -nE "\.acceptance\b|acceptance," scripts/eval/north-star-scorecard.mjs` finds only line 282, where
  the property is set. One effect is visible: a `campaign_acceptance` table of another shape makes the
  original call the campaign store unreadable, and no longer does here.

## Where the port differs

- After `scorecard failed:` the original prints a stack; the port prints the `Name: message` line only.
  The recorder cuts the original's stack frames before comparing.
- The acceptance-table effect above.

## Await points

There are no async functions: both originals are synchronous and so is the port. The one other program run
is `git log` (as `execFileSync` in the original).

## How it was proved

- `record.ts` runs the original's two programs, under Node 26.15.0 with no network, on invented run folders
  (stores written by the production storage classes, daemon logs, project trees) and records the whole
  output: JSON, text, stderr and exit code; and the answers of five single functions on more inputs. Git is
  a fake script on PATH. One case reads the log in a zone other than UTC.
- `north1_recorded_test` builds each world again and compares the port byte for byte; `north1_ported_test`
  holds the original tests that ask one function. The mapping is in `ported-tests.txt`; no case is left.
- The recorded worlds need a shell and are for Unix (`#![cfg(unix)]`). They were recorded and replayed on
  Linux only; nothing was run on macOS or Windows.
