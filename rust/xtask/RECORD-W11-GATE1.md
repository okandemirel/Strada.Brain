- Start: Wed Dec 30 19:54:31 UTC 2026

# W11-GATE1: the change gates as cargo commands

`rust/xtask`, run from the repository root as `cargo xtask <command>` (`-C <dir>` first changes to a
directory of the repository: `cargo xtask -C web-portal audit-gate`). Not shipped. The alias is in a
new `.cargo/config.toml` at the root: `rust/.cargo/config.toml` is read only when cargo runs from
`rust/`, and its `[env]` (TZ=UTC among them) would reach every program the gates start.

## Original gate, Rust form

| Original | Rust form, or why it is retired |
| --- | --- |
| scripts/ci/gates.mjs | `cargo xtask gates [--base <ref>]`. Same gates, order, commands and summary; the two checks of commits are this program's own subcommands. npm, npx, vitest, eslint, tsc and the repo map run as before |
| scripts/ci/check-test-integrity.mjs | `cargo xtask test-integrity [--base] [--head] [--walk-back-skip-ci]`. Judges the same files by the same rules, pins and governed list |
| scripts/ci/check-fix-guarded.mjs | `cargo xtask fix-guarded [--base] [--head] [--commits]`. TypeScript's `transpileModule` and vitest stay what they are and are asked through node |
| scripts/ci/audit-gate.mjs | `cargo xtask audit-gate`, over `npm audit --json` |
| scripts/ci/audit-exceptions.json | read where it is, by both |
| scripts/ci/check-publish-lock.mjs | `cargo xtask check-publish-lock` |
| scripts/ci/dist-build.mjs | `dist_build.rs`, the gate runner's build gate; vitest's `related` is asked through node |
| scripts/release/verify-installed-shrinkwrap.mjs | `cargo xtask verify-installed-shrinkwrap <dir>` |
| scripts/install-git-hooks.mjs | `cargo xtask hooks-install` |
| scripts/git-hooks/pre-commit | rust/xtask/git-hooks/pre-commit, the same text |
| scripts/git-hooks/pre-push | rust/xtask/git-hooks/pre-push: builds the checker from the base commit's `rust/` (`git archive`, `tar -m`) and runs that; the checkout's own when the base has none |
| scripts/run-vitest-batches.mjs, vitest-batch-policy.mjs | `cargo xtask test-batches [args]` |
| scripts/repo-map-doctor.mjs | retired with the TypeScript tree, not ported: it derives the map of `src/`'s modules from TypeScript imports, is not among this unit's checks, and its test (src/repo-map.test.ts) is not among the unit's. While `src/` lives, the gate runner starts the script as before |
| scripts/build-package.mjs | retired with the TypeScript build, not ported: it compiles `dist/` with tsc, copies its assets and builds the portal. The build gate still runs `npm run build` |

## Files and line counts

| Original (lines) | Port (rust/xtask/src, lines) |
| --- | --- |
| gates.mjs (122) | gates.rs (249) |
| check-test-integrity.mjs (440) | test_integrity.rs (756) |
| check-fix-guarded.mjs (354) | fix_guarded.rs (767) |
| audit-gate.mjs (139) | audit_gate.rs (274) |
| check-publish-lock.mjs (77) | publish_lock.rs (69) |
| dist-build.mjs (170) | dist_build.rs (329) |
| verify-installed-shrinkwrap.mjs (107) | shrinkwrap.rs (103) |
| install-git-hooks.mjs (71), git-hooks/ (41) | hooks.rs (80), git-hooks/ (50) |
| run-vitest-batches.mjs (122), vitest-batch-policy.mjs (141) | test_batches.rs (143), batch_policy.rs (205) |

Shared: support.rs (469), lib.rs, main.rs. Tests: about 3,000 lines; fixtures/xtask/W11-GATE1
(record.ts, cases.json, heldout.ts, heldout.json, ported-tests.txt).

Changed outside the crate: `rust/Cargo.toml` (the member `xtask`), `rust/Cargo.lock`,
`.cargo/config.toml` (new). No other crate, nothing under `src/` or `scripts/`.

Not changed, so not yet switched over: `.github/workflows/ci.yml` and `package.json` (`prepare`,
`prepublishOnly`, `hooks:install`, `test`) still name the node scripts.

## Differences

- Every history read of `test-integrity` and of the gate runner drops `GIT_*`, following the brief's platform
  trap. This is a chosen difference from the originals; check_test holds it, and no recorded world sets such a
  variable for these two.
- An error the original does not catch ends with `Error: <message>` instead of Node's trace: the same
  message, without the error's class.
- The `maxBuffer` limits of the child processes are not ported: a larger output is read whole.
- TypeScript is asked in one node process per source text, not once imported.
- A summary or batch line cut through a surrogate pair holds U+FFFD, as the terminal showed it.
- Windows: `npm.cmd` and `npx.cmd` as before; the tool is not tried there.

## Await points

The program is one sequence of child processes and nothing runs beside another, so it uses no
runtime: every `await` of the original is a blocking call in the same place.

- gates.mjs: `await distBuildGate` before the first gate runs.
- dist-build.mjs: `distBuildGate` awaits `related` once; `vitestRelated` awaits the import,
  `createVitest`, `getRelevantTestSpecifications` and `close` (all inside its node script).
- check-fix-guarded.mjs: `emittedCode` awaits the import; `readCommit` awaits `emittedCode` before and
  after for each source change, in order; `judgeFixCommit` awaits `readCommit`; the command awaits
  `judgeFixCommit` commit by commit.
- vitest-batch-policy.mjs: `runAllBatches` awaits `run` batch by batch.
- run-vitest-batches.mjs: `collectTestFiles` reads sub-folders under `Promise.all`, which keeps the
  entries' order (here: one after another); `runBatch` awaits the run, then the report; `main` awaits
  the two collections, `mkdtemp`, the batches and `rm`.

## Running the tests

`npm ci` under Node 26.15.0 first: the tests start the repository's vitest and TypeScript and read
the tree. `fix_guarded_rewrite_test` (three cases) and the recording of `cli-fix-*` need the git
that runs the printed rewrites, 2.44 or newer; with an older one (Ubuntu 24.04's 2.43, Apple's) the
original fails the same three. The recording and the replay were made with git 2.51.0.

## Left out

See `rust/fixtures/xtask/W11-GATE1/ported-tests.txt` for the one original case left and the two
symlinked-path cases of retired scripts.

## Proof

Linux, Node 26.15.0 (`npm ci` under it), git 2.51.0.

- The original tests of the seven files: 79 of 79 pass (76 with git 2.43, see Running the tests).
- `record.mjs record.ts cases.json`: 561 cases from the original (43 of them whole commands with output and
  exit code). `record.mjs heldout.ts heldout.json`: 76 command worlds.
- Both replayed equal by `cargo test -p xtask --test replay_test`.
- Both recorded again with 50 busy loops on the three cores used (load 27 to 52): byte-identical files.
  The Rust replay passed under the same load.
- The real pre-push hook, run with real cargo in a throwaway clone: the checker built from the base
  commit judged one commit, exit 0.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 of 3.
- `cargo xtask test-integrity --base origin/feat/rust-next`: 0 weakened, 0 governed files changed.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (whole workspace): pass
  (15,259 passed, 0 failed, 13 ignored, on the tree with `feat/rust-next` merged in).
  A full run takes over an hour here and tens of GB of build output; it was run with
  `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0` to fit the disk. Comment and record wording changed
  after that run; `cargo fmt --check`, clippy and the tests of `xtask` were run again on the final tree.
- `cargo test -p xtask`: 91 passed, the same with `GIT_DIR` set to a folder that is not there.

## Check

By a second session that did not write the port. Every original was read against its Rust file.
record.ts was replayed with four other seeds (7, 99, 4242, 31337): equal. command worlds of its
own (heldout.ts, heldout.json; 76 now, the two that set `GIT_DIR` for test-integrity and the gates were
removed, see Differences) cover merges, orphans, renames, copies, links, spaced, quoted and
non-ASCII names, bytes that are not UTF-8, repeated, empty and last flags, odd JSON, missing files and
programs, and other environments; they also keep the message of an error the original threw. Over 30 of
them failed at first; all are equal now. The two pre-push hooks were run over the same six pushes:
same exit code and output.

Repaired, each held by heldout.json unless a test is named:

- gates: what asking vitest leaves in the environment (NODE_ENV, MODE, DEV, PROD, BASE_URL) now reaches
  the gates after it, and what vitest prints is shown.
- dist/ freshness: files are visited in name order, so equal times name the same file; times compare
  as `mtimeMs` does (check_test); a missing project is no error (check_test).
- Error texts are Node's (`ENOENT: no such file or directory, scandir '...'`, `spawnSync npm ENOENT`,
  `... is not iterable (...)`, JSON errors); no empty line after a program that failed silently.
- Every signal is named, in the build gate and in the batch runner.
- The temporary directory is private (0700), also taken from TMP and TEMP, and /tmp when all three are
  empty (check_test).
- hooks-install normalises the path of `core.hooksPath`.
- fix-guarded: a run past its time does not wait for what it started (check_test), and a declaration
  file ends with TypeScript's own message; the two output streams are decoded apart.
- test-batches: a report without a file name is read against the current directory.
- check-publish-lock: `overrides` given as text is counted by UTF-16 units.
- pre_push_hook_test failed now and then when the hook ended before its input was written.

Not compared: Windows, and outputs beyond the originals' `maxBuffer`.

Taken out as needed by nothing: `without_git`, the check that the project's directory exists, and the
second table of signal names.

- End: Wed Dec 30 23:57:54 UTC 2026
