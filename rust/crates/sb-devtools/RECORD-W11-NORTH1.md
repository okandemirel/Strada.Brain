# W11-NORTH1: north-star scorecard and cache-hit report

- Start: Sat Jan  2 09:08:33 UTC 2027

## What was ported

`scripts/eval/north-star-scorecard.mjs` (2,387 lines) and `scripts/eval/cache-hit-report.mjs` (212 lines) to
`sb_devtools::scripts::eval::{north_star_scorecard, cache_hit_report}`, run as `strada-dev north-star` and
`strada-dev cache-hit-report`. `strada-dev` reads `STRADA_DEV_REPO_ROOT` as the checkout root.

Owner list: W11-02 is `eval/north_star_scorecard/`, W11-18 is `eval/cache_hit_report.rs`. What both read with
(the daemon log reader, the JavaScript value helpers, the read-only file access, the default paths) is in
`eval/shared/`, which belongs to neither. Removing either item takes its module, its line in `eval/mod.rs`, its
command in `main.rs` and its tests and fixtures, and cuts nothing else.

## Files

| file (under `rust/crates/sb-devtools/`) | lines |
|---|---|
| `src/scripts/eval/mod.rs` | 8 |
| `src/scripts/eval/cache_hit_report.rs` | 430 |
| `src/scripts/eval/north_star_scorecard/cli.rs` | 817 |
| `src/scripts/eval/north_star_scorecard/criteria.rs` | 948 |
| `src/scripts/eval/north_star_scorecard/csharp_census.rs` | 559 |
| `src/scripts/eval/north_star_scorecard/db_readers.rs` | 562 |
| `src/scripts/eval/north_star_scorecard/later_rungs.rs` | 313 |
| `src/scripts/eval/north_star_scorecard/mod.rs` | 19 |
| `src/scripts/eval/north_star_scorecard/platform.rs` | 751 |
| `src/scripts/eval/north_star_scorecard/rungs.rs` | 890 |
| `src/scripts/eval/north_star_scorecard/unity_readers.rs` | 577 |
| `src/scripts/eval/north_star_scorecard/vault_classifier.rs` | 263 |
| `src/scripts/eval/north_star_scorecard/verdict.rs` | 169 |
| `src/scripts/eval/shared/daemon_log.rs` | 342 |
| `src/scripts/eval/shared/js.rs` | 286 |
| `src/scripts/eval/shared/mod.rs` | 8 |
| `src/scripts/eval/shared/paths.rs` | 67 |
| `src/scripts/eval/shared/sqlite_ro.rs` | 193 |
| `tests/north1_recorded_test.rs`, `tests/north1_ported_test.rs`, `tests/north1/mod.rs` | 783 |

Fixtures: `rust/fixtures/sb-devtools/W11-NORTH1/` (`record.ts`, `cases.json.zst`, `ported-tests.txt`).

Changed outside the unit's own files, all additive: `scripts/mod.rs` (`pub mod eval;`), `main.rs` (the two
commands and their usage text), `Cargo.toml` (`rusqlite` with `serialize`; `libz-rs-sys`), `rust/Cargo.lock`.
No lower crate's source changed.

## Left out, with proof

- W11-09, the direct-execution check (`isDirectExecution` and its one call): `north-star-scorecard.mjs`
  2379-2387, `cache-hit-report.mjs` 204-212. `grep -rn isDirectExecution` on the two files finds only the
  definition and that call. A binary has no importer to tell itself apart from.
- W11-12, the acceptance rows of `readCampaignStore`: lines 272-277 and 282 (the query and the property).
  `grep -nE "\.acceptance\b|acceptance," scripts/eval/north-star-scorecard.mjs` finds only line 282, where
  the property is set. Nothing reads it. One effect is visible: a `campaign_acceptance` table of another shape makes the
  original call the campaign store unreadable, and no longer does here.

## Where the port differs

- After `scorecard failed:` the original prints a stack; the port prints the `Name: message` line only.
  The recorder cuts the original's stack frames before comparing.
- The acceptance-table effect above.
- A ledger value that is printed and nested more than about 3,000 levels deep stops the port with exit 2
  (its fixed recursion limit). The original still prints at 4,000 levels; from 5,000 both fail.
- On an uncaught error Node also prints an excerpt of the source line; the port does not.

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
- The recorded worlds need a shell and are for Unix (`#![cfg(unix)]`). They were recorded and replayed on Linux.

## The independent check

A checker that did not write the port compared both sides on held-out input: 7,163 comparisons of stdout,
stderr and exit code (2,163 hand-aimed, 5,000 random worlds). It found seven differences, repaired each with a
test that fails without the repair (commit 2997e005, which carries the checker's own attribution line):
criterion D with a null total and no expected list; a campaign id held as a blob; a project root held as a
blob; Node's error code for a path column without text; -0 in that message; which of two errors a numbering
gap raises; a blob embedding mode. After the repairs 3,656 comparisons were run again: three differed, two in
Node's source excerpt and one in the depth limit. Code it found unneeded was removed afterwards (f9b44210).

## Gates

Base: `feat/rust-next` at c910b38a. It moved to 71ef97b1 while the gates ran; that commit touches none of this
unit's files and `git merge-tree` reports no conflict, so it was not merged.

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets -- -D warnings`, whole workspace, on the final code: clean.
- `cargo test -p sb-devtools`, on the final code: passes.
- `cargo test -p xtask --test file_size_ratchet_test`: passes.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 4 passed. The three original test files: 59 passed.
- The recorder run again under heavy load wrote the same fixture byte for byte, and the replays passed.
- Workspace tests in four parts (`python3 ci/shard.py N 4`), each before the move of the shared code into
  `eval/shared/`, which touches `sb-devtools` only:
  - 1 of 4 (on f9b44210): failed on `sb-app --test w10_back1`. The same test fails the same way on c910b38a.
  - 2 of 4 (on 754d1d43): failed on `xtask --test file_size_ratchet_test` (this unit's `rungs.rs` was over
    1,000 lines; split in fb08e860 and that test run again, passing) and on `xtask --test
    fix_guarded_rewrite_test` (known here: git older than 2.44). The shard was not run again as a whole.
  - 3 of 4 (on fb08e860): 5,241 passed, 0 failed.
  - 4 of 4 (on fb08e860): 4,399 passed, 0 failed.

## Not done

- Nothing was run on macOS or Windows.
- `src/tests/fix-guarded.test.ts` was not run; it is known to fail here for the same git reason.

- End: Sat Jan  2 12:26:00 UTC 2027
