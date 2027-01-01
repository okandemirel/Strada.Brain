# Port record: W11-GATE3 (ratchets and hygiene checks as cargo xtask checks)

- Start: Fri Jan  1 09:25:01 UTC 2027

## Files

| Original | Lines | Port | Lines |
| --- | --- | --- | --- |
| `src/tests/wall-clock-assertions-taint.ts` | 554 | `sb_testkit::tests::wall_clock_assertions_taint` (with `names`, `reading`, `test_code`) | 1353 |
| `src/tests/helpers/publishable-files.ts` | 52 | `sb_testkit::tests::helpers::publishable_files` | 72 |
| `src/tests/helpers/universality-scan.ts` | 207 | `sb_testkit::tests::helpers::universality_scan` | 298 |
| `scripts/repo-map-doctor.mjs` (retired by W11-GATE1) | 461 | `xtask::ratchets::repo_map` | 952 |
| the 14 check test files | | `rust/xtask/src/ratchets/*.rs`, `rust/xtask/tests/*_test.rs` | |

`ratchets/`: `file_size.rs` (with `size_baseline.rs`), `path_containment.rs` (with
`containment_baseline.rs`), `hygiene.rs`, `crate_edges.rs` (the repo map's scan of the Cargo manifests), `clean_checkout.rs` (includes W10-ITG2's
`checkout_runtime_entries.rs` by path, no second copy), `contracts.rs`, `repo_map.rs`.
`rust/repo_map.yaml` is the Rust tree's map (50 cards, one per `sb-*` crate).

Commands: `cargo xtask checks` (the 15 test programs of `support::CHECK_TESTS` and the two
detectors in `sb-goals` and `sb-budget`, `support::CRATE_CHECK_TESTS`),
`cargo xtask repo-map [--write | --route <words>] [--root <dir>]`,
`cargo xtask clean-checkout -- <program> [args]`.

Nothing of the three TypeScript helpers or the doctor is left out. The cases left, each with its
reason, are in `rust/fixtures/xtask/W11-GATE3/ported-tests.txt`. Team memory's 7 cases were ported
by W11-DEV1 (`sb-devtools` `memory_index_test`) and clean-checkout's 2 "runtime entries" cases by
W10-ITG2; they are listed there and not ported again.

## What each check scans, and its pinned numbers on the Rust tree

| Check | Scans | Pinned |
| --- | --- | --- |
| file size | `.rs` under `rust/`, test files and test folders left out; the port of `src/tests/` in `sb-testkit` is read | limit 1000; 40 files in `SIZE_BASELINE` |
| path containment | the same files, less the producer `sb-rt/src/common/path_containment.rs` | 45 files, 50 lines |
| wall-clock bounds | test code of the publishable `.rs` files under `rust/` | 122 files, 222 bounds; 0 marks |
| repo map | `rust/crates/sb-*` and their Cargo dependencies, `rust/repo_map.yaml` | foundation: js log rt values contracts config security sqlite net proc; no violations |
| contracts | `docs/contracts/` (anatomy, index, router) and the Rust detectors and producers of each rule | 12 contracts, 12 active, 13 rules, 13 error rules |
| governance | the port of `check-test-integrity` (W11-GATE1) | |
| no `require()` | `.mjs` and `.ts` under `rust/`, less fixtures and `sb-replay` (recording tooling) | none found |
| hermetic roots | Rust sources that build `home_dir()/.strada` themselves | none found |
| provider keys, tracked secrets | every publishable file; every tracked file | none found; env files: `.env.example` |
| universality | every publishable file, when the checkout has local terms or documents | no local files here: both repository cases returned early |
| clean checkout | the `.strada…` entries a command leaves in the checkout | |

The originals' findings on the TypeScript tree are the `tree` cases of the fixture: 115 files over
1000 lines, 32 modules and no repo map problem, 320 wall-clock bounds in 106 files, 12 contracts.

## Differences

- The clock analysis reads Rust (`syn`), not TypeScript with its type checker: the baseline has to
  be measured on the Rust tree. Clock reads are `Instant`/`SystemTime`/`Utc`/`Local`/
  `OffsetDateTime::now`, `.elapsed()` and calls of `date_now`, `now_ms`, `now_ns`, `now_iso`,
  `now_secs`, `performance_now`, `hrtime`, `uptime`. An ordering assertion is `assert!` or
  `debug_assert!` with `< <= > >=` or a range's `contains`. An `x.now()` method call is an injected
  clock. A name is read by what it is: an import's own name (`Instant as Tick`), what a function of
  the file returns, no clock for an `Instant` the crate or the file declares. A write through
  `.lock()`, `.borrow_mut()` and the like, `.store()`, or a clone of a handle is a write to the
  name. Marks, messages and `judge_bounds` are the original's.
- The rule `repo-scan-carries-its-limit` has no Rust detector: `cargo test` has no per-test limit.
  `dist-reader-says-so` has none either (`RUST_DETECTORS` holds `None` for both).
- `publishable_files` and the tracked-file list run Git without `GIT_*`; the original inherits them.
- A module of the repo map is a crate and an edge a `[dependencies]` or `[build-dependencies]`
  line. `js` is no filler word there (it is a crate), `rs lib toml rust crates sb` are.
- `sb-replay/node/crash.mjs` loads through `createRequire` into a constant named `require`; the
  `require()` check leaves `sb-replay` out.
- A universality case is one Rust test looping over the original's rows.

## Await points

None: every function ported here is synchronous, as its original is (`repo_map::main` awaits
nothing; `clean_checkout::main` and `checks` wait for a child process).

## Penetration scripts (`pentest/scripts/`)

`run-all-tests.sh` runs the four others. Each drives vitest; the Rust tests are earlier units'.

| Script | Vitest files | Rust tests |
| --- | --- | --- |
| `test-path-traversal.sh` | `path-guard`, `file-read`, `file-manage`, `search` | `sb-security` `path_guard_test`; `sb-tools` `file_read_test`, `file_manage_test`, `search_test`, `file_read_vault_first_test` |
| `test-command-injection.sh` | `shell-exec`, `git-tools`, `setup-wizard` | `sb-tools` `w6t2_shell_exec_test`, `w6t2_git_tools_test`, `w6t2_git_lease_test`; `sb-app` `w10_set1_cases_wizard_*` |
| `test-ssrf.sh` | `browser-security`, `media-processor`, `browser-automation` | `sb-security` `w2_sec2_browser_security`; `sb-net` `media_processor_test`; `sb-browser` `tool`, `policy_*` |
| `test-sast.sh` | `auth-hardened`, `secret-sanitizer`, `read-only-guard` | `sb-security` `w2_sec3_auth_hardened_test`, `read_only_guard_test`; `sb-log` `secret_sanitizer_test` |

Cases of these files left by their units are listed in those units' `ported-tests.txt`.

## Changes outside `rust/xtask`

Additive only: `sb-testkit` (the three modules; dependencies `syn`, `proc-macro2`, `zstd`, and `sb-log` no longer optional);
`rust/repo_map.yaml`; contract-naming comment lines in `sb-goals/tests/gate_askers_test.rs` and
`sb-budget/tests/billed_call_tripwire_test.rs`. In W11-GATE1's files: three commands in
`xtask/src/support.rs` and one comment line in `xtask/tests/test_integrity_test.rs`.

## Not done

- The commit layer (`test_integrity::PINS`) and the gate runner (`gates::DETECTORS`) still name the
  TypeScript files; the Rust baselines are not pins yet and `cargo xtask gates` does not run
  `cargo xtask checks`. That is the cut-over's.
- `AGENTS.md` still routes to the TypeScript map and doctor.
- Not run on macOS.

## Known failure on this machine

`xtask --test fix_guarded_rewrite_test` (3 tests): git here is older than 2.44.

## Independent check

`rust/fixtures/xtask/W11-GATE3/heldout.ts` and `heldout.json` hold 2060 cases written by hand
(projections, term lists, quotes, unreadable files, verdicts, map lines, the doctor's command
line), replayed by `ratchet_replay_test`; `record.ts` was recorded and replayed with 12 other seeds
(7440 cases). The clock analysis and each check were run on planted Rust, kept as tests.

Changed by the check: term matching at the end of a text; paths of a map or
a contract join as Node's `path.join` does; an unreadable file is told in Node's words; the clock
analysis as listed under Differences, with `cfg(all(…, test))`, `tests_*` files and macro arguments
that are no expressions read too; `sb-testkit/src/tests/` is a source for the file size and home
directory checks; `[dependencies.sb-x]` and renamed crates are edges; more spellings of a containment
check and of `<home>/.strada`. `WALL_CLOCK_BASELINE` holds four more bounds the wider reading finds
(`rag_search.rs`, `tests_camt3_support.rs`, `lrn4_chain_parallel_test.rs`,
`ported_dispatcher_waves.rs`); none was added to the tree.

## Checks

On Linux, base `origin/feat/rust-next` c88bf7fb (it had not moved, so there was nothing to merge):

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`, whole workspace: pass.
- `python3 ci/shard.py 0 4` ... `3 4`: 17944 tests passed at first. One `sb-app` program
  (`w10_swt1_replay`) failed beside others and passed alone; `fix_guarded_rewrite_test` is the
  known failure above.
- `npx vitest run src/tests/provider-key-literals.test.ts` (Node 26.15.0): 4 passed.
- Both recordings made again under load average 49: 620 and 2060 cases, none differs.

- End: Fri Jan  1 11:45:07 UTC 2027
