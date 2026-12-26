- Start: Fri Dec 25 19:38:39 UTC 2026

# W11-REL1: release tooling

`sb-devtools`, binary `strada-dev <release-acceptance|cli-release-smoke|boot-smoke|audit-env>`. Not shipped.

## Files and line counts

| Original | lines | Port (src/scripts/) | lines |
| --- | ---: | --- | ---: |
| scripts/ci/release-acceptance.mjs | 984 | ci/release_acceptance.rs, release_acceptance/{report,machinery,previous,scenarios}.rs | 2064 |
| scripts/release/cli-release-smoke.mjs | 874 | release/cli_release_smoke.rs, cli_release_smoke/{session,scenarios}.rs | 1214 |
| scripts/release/mock-kimi-hook.mjs | 684 | release/mock_kimi_hook.rs, release/mock_fetch_shim.mjs | 1030 |
| scripts/ci/boot-smoke.mjs | 180 | ci/boot_smoke.rs | 363 |
| scripts/audit-env-coverage.mjs | 226 | audit_env_coverage.rs | 579 |

Shared: support.rs (461), main.rs (87), module files. Tests: 1521 lines, record.ts 466, the fake
world pieces 341.

Changed outside the crate: rust/Cargo.lock only. No lower crate changed. src/ and scripts/ are
unchanged.

## Left out, with the proof run again

- W11-09, the direct-execution check (release-acceptance.mjs 971-980, cli-release-smoke.mjs 862-871,
  and audit-env-coverage.mjs 215-222): `grep -n -A8 "^function isDirectExecution" scripts -r` shows the
  same body everywhere. A binary needs none; the two symlinked-path cases run `strada-dev` by a link.
- W11-19, the mock's "completion reviewer" branch (mock-kimi-hook.mjs 318-347):
  `grep -rni "completion reviewer" src scripts web-portal/src` finds the mock only;
  `git log -S"completion reviewer" -- src` (the clone was shallow and was unshallowed first) shows
  ec225ebd removing the call. A request whose text holds that phrase gets the answer of the later
  branches in the port; no recorded input holds it.

## Await points

Only the boot smoke waits on a runtime (sb-rt); the other four tools are synchronous.

- boot_smoke::get_health: `client.fetch`.
- boot_smoke::smoke, in the original's order: the port-already-answering check (get_health, 1.5 s);
  the health loop: get_health (2 s), `response.text`, `sleep(1000)`; after SIGTERM, `sleep(250)`
  until the child has exited. The original's first await, the Ollama stub's `listen`, is the
  synchronous `Sink::start`.
- release-acceptance: the original's `main` is async and awaits nothing.
- cli-release-smoke: every await of the original is sequential (no Promise is left running or
  raced), so each is a blocking call in the same order; the child's pipes are read by two threads.
- mock-kimi-hook: `mockFetch` is async and awaits nothing: `mock_fetch` is a plain function.

## Checks that change meaning because the program is a binary

- CLI release smoke and the default boot smoke run the `strada` binary from a staged install under
  the run's temporary folder (a copy of the binary, the source launcher, links to src, dist and
  node_modules). Today the binary passes `start` and `cli` to the source launcher, which runs
  `src/`, not `dist/`. A staged install is needed because the launcher takes its own folder as the
  install root, whatever STRADA_INSTALL_ROOT the smoke set.
- "Built" therefore means: the binary and `dist/index.js` both exist (the default boot smoke).
- The children get the mock through `NODE_OPTIONS=--import <mock_fetch_shim.mjs>`, which forwards
  `fetch` to the mock on a loopback port, and `STRADA_SKIP_STALE_REBUILD=1`. Once the CLI is native,
  the product needs a way to be pointed at the mock, or these two smokes test nothing.
- Release acceptance does not target the binary: the packed npm file set holds no `src/`, so the
  binary cannot run from it. It runs the release's own `dist/index.js` under Node, as the original.
- Env audit: reads of the Rust sources under rust/crates/*/src count too (not sb-devtools, sb-replay,
  `_test.rs`, `_tests.rs` and `tests.rs` files or `#[cfg(test)]` items). Names only Rust reads and that do not belong in
  .env.example are listed in RUST_ONLY_NOT_FOR_ENV_FILE. "Read by src/" now counts more names
  (394 where the original counts 379 on this tree); the verdict is the same.

The file-set copy (`cpSync`) follows Node 26.15.0 as probed: modes, links and the error texts.

Known difference: the text of an uncaught error holds no Node source line and no stack, only
`Error: <message>`.

## Proof

- fixtures/sb-devtools/W11-REL1/record.ts builds an invented world per case (fake daemon, npm,
  backup and restore scripts, agent CLI, the real node_modules), runs the original script in it and
  records exit code, output, report and what is left. Cases: 13 audit, 24 boot smoke, 64 acceptance,
  19 release smoke, the pure functions, and the mock provider's answers and log lines.
- A unit test in support.rs: the copy of a folder that may not be written (tells nothing to root).
- session_test: to which wait of the release smoke a child's exit is told.
- recorded_tools_test and recorded_functions_test replay all of them through the port; all equal.
  `SB_DEVTOOLS_FIXTURE` names another recording.
- On the built checkout (Node 26.15.0) original and port gave the same verdicts: boot smoke 0, CLI
  release smoke 0, release acceptance 3 (registry has no older release), and an upgrade from a given
  older release with equal JSON reports.
- Original cases: ported-tests.txt.

Not pinned: an output-limit stop of a child that handles SIGTERM. The original gave exit 1 in 12 of
12 runs, the port in 35 of 36 (a race between the signal and the pipe closing), so it is not
recorded. The reading of a child's pipes where there is no `poll` was built and tried on Linux only.

## Gates

After the merge of origin/feat/rust-port at b991cee29: `cargo fmt --check` and
`cargo clippy --all-targets -- -D warnings` clean; `cargo test --no-fail-fast` 337 suites, 4072
passed, 3 failed, 7 ignored. All three were this crate's: two env audit cases (two names the merge
brought into the Rust reads) and the acceptance replay (a test port inside Linux's ephemeral range
was taken). Both causes are repaired and `cargo test -p sb-devtools` passes; the other crates were
not run again. provider-key-literals: 3 passed.

Outside the unit's proof: `scripts/ci/check-fix-guarded.mjs --base origin/feat/rust-port` names two
pushed fix commits (9d31156c7, 6cdf288af) because they change record.ts and no vitest file; cargo
tests replay what it records, and pushed commits are not rewritten. Three tests of
src/tests/fix-guarded.test.ts fail here and, the same three, on origin/feat/rust-port alone.

## Waits

- Packaging checks on macOS and Windows. The tests are Unix only; on macOS the tar and cp messages
  inside acceptance output may differ and would need a recording there.
