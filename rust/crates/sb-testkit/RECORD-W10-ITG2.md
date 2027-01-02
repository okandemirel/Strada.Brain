# sb-testkit port record, W10-ITG2

- Start: Fri Jan  1 00:38:28 UTC 2027

The golden runs of the original, their harness, and the other integration tests. Nothing here
ships in the product.

## Files

| Original (`src/tests/helpers/`) | Lines | Port (`crates/sb-testkit/src/tests/helpers/`) | Lines |
|---|---|---|---|
| golden-run-harness.ts | 399 | golden_run_harness.rs | 649 |
| golden-run-edges.ts | 271 | golden_run_edges.rs | 589 |
| checkout-runtime-entries.ts | 66 | checkout_runtime_entries.rs | 92 |

Nothing of the three is left out. The harness and edges are behind the feature `golden-run`, so a
crate that only uses the doubles does not build the application.

Tests: `sb-testkit/tests/golden_run{,_failover,_recovery,_heldout}.rs` with `golden_support/`
(2110 lines of tests, 1226 of support), `model_selection_wiring.rs`, `w10_itg2_checkout_entries.rs`;
`sb-app/tests/w10_itg2_flows.rs` and its folders (3444 lines); `sb-codeintel` and `sb-retrieval`
`tests/w10_itg2_*.rs`. Every case and its Rust test:
`fixtures/sb-testkit/W10-ITG2/ported-tests.txt`, which also closes the rows earlier units left
until `bootstrap.ts` was ported.

## Shape differences

- A `vi.mock` is a test-only seam in the product crate (below). A golden test runs in a child of
  its own test binary, because a Rust process cannot change its own environment
  (`golden_test`). One child runs at a time.
- The network edge refuses `fetch` (the recorder does the same); the original refuses the socket.
- Load averages in a budget message come from `/proc`; elsewhere the message says `?`.

## Recorded cases

`record.ts` runs the original's own three golden test files with every `runGolden` dumped
(`record-setup.ts`): 13 runs in `golden.json.zst`. `heldout*` are the checker's nine runs.
Compared: provider calls, served steps, violations, delivered messages, tool results, task rows,
project and lease files, database rows, log lines. Not compared byte for byte
(`golden_support/mask.rs` states each mask):

- ids, times, durations, uptime, cooldown time left (rounded up), Node's stack frames and version;
- sizes and cuts that depend on the length of the run folder's path, and the size of a program's
  result line, which counts the digits of its duration;
- the order of the changes in `review.json` (it differs between recordings of the original);
- the order of the lines logged beside the boot; each must stand where some recording has it,
  except "async init complete" (below);
- the message keys `taskTurn` and `systemTurn`, which the typed messages do not carry, and the
  tables `digest_state`, `solutions`, `evolution_proposals`, `error_patterns_fts`, which earlier
  ports leave out;
- the "Session persistence is off" line, once per process in the original.

## Differences left

- The two "async init complete" lines: the knowledge vault finishes before the project vault in
  the original, and after it here. The vault indexer reads files without a turn of the loop
  (`sb-retrieval`, the vault unit's module).
- A `String` error message turns half a surrogate pair into U+FFFD; it shows only in the harness's
  own "unscripted provider call" lines.

## Changes outside the unit

Test-only (`cfg(any(test, feature = "test-hooks"))`):

- `sb-providers`: `test_edges` (provider factory and seats), hooks in `provider_registry`,
  `chain_factory`, the model catalog and the probe scheduler.
- `sb-app`: `core/test_edges` (channel, vault targets, what the boot built), hooks in
  `bootstrap_channels`, `bootstrap_providers`, `compose/tasks`, `compose/vaults`, `stage_daemon`.
- `sb-log`: `logger/capture`. `sb-toolset`, `sb-orchestrate`, `sb-verify`, `sb-workspace`: small
  hooks for the recovery runs.

Porting errors repaired, each shown by the golden runs or `w10_itg2_vault_start.rs`: a loop turn
at the `mkdir` of the vault's start (project and Obsidian), of `register_knowledge`, and at the
framework sync's import; and, shown by the recordings replayed under load, at the read of the
skill configuration (`sb-extensions`, `skill_config`; `skill_config_test.rs`).

Another unit's test: `sb-budget/tests/billed_call_tripwire_test.rs` no longer scans
`sb-testkit/src/tests/`, where the golden seat forwards a chat call, as the original test skips
`src/tests/`.

## Await points

Product functions changed (original in brackets):

- `vault_lifecycle::prepare`: `mkdir`.
- Obsidian `init_once`: `mkdir`, health check, full index.
- `run_sync`: the module import, `boot_sync`.
- `register_knowledge`: two imports, `mkdir`, two imports.
- `read_skill_config`: `readFile`.

Harness: `run_golden` awaits the boot, the hand-off and the shutdown, each within its budget, and
sleeps 50 ms between looks at the tasks. The original's `await import` of `bootstrap` has no
counterpart. A seat's `chat` and `chat_stream` await the provider's; the golden channel's sends
await the mock's.

## Waiting

The four dotnet cases of `file-build-flow` (`LOCAL_DOTNET_TESTS`) and the Unity case
(`LOCAL_UNITY_FIXTURE_TESTS`) were not run here; they are `#[ignore]`d and read as ignored. The
Unity body has only been compiled. Nothing ran on macOS. To run them, from `rust/`:

- `LOCAL_DOTNET_TESTS=1 cargo test -p sb-app --test w10_itg2_flows build_result_handling_real_dotnet_build -- --ignored`
- `LOCAL_UNITY_FIXTURE_TESTS=1 cargo test -p sb-app --test w10_itg2_flows compiles_in_unity -- --ignored`

## Gates

Linux, Node 26.15.0, with `feat/rust-next` at `3b1d454f` merged in.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0 4` to `3 4`: 3635, 4914, 5088 and 4191 tests passed. One program failed:
  `xtask --test fix_guarded_rewrite_test` (3 tests), because this machine's git (2.43.0) is older
  than 2.44. `src/tests/fix-guarded.test.ts` fails 3 of 20 for the same reason.
- `cargo test -p sb-testkit`: 55 passed.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 4 passed.
- Every golden run replayed idle and under heavy load: all passed. The original, recorded again
  under load, agreed with itself.

The fakes first on `PATH` stood in for `claude`, `codex`, `gh`, `dotnet` and the account and
publish commands of `npm`.

- End: Fri Jan  1 06:27:31 UTC 2027
