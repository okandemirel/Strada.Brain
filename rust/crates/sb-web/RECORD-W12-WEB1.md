# W12-WEB1: malformed text and values at the web edge, and the order of path checks

- Start: Sat Jan  2 11:44:23 UTC 2027

## Items

| Item | End | Proof |
|---|---|---|
| F187.3 | repaired | `fixtures/sb-web/W12-WEB1/channel.json` and `channel-held-out.json` (4 scenarios each), replayed by `tests/w10_web1_scenarios.rs` |
| F212.2 | repaired | `routes.json`, `tests/w12_web1_routes_replay.rs`; `vault-held-out.json`, `tests/w12_web1_vault_held_out.rs` and `sb-tools/tests/w12_web1_vault_held_out.rs` |
| F324.4 | repaired | `web3.json`, `tests/w10_web3_held_out.rs::odd_values_are_handed_on_as_the_original_hands_them`; `preference.json`, `sb-providers/tests/w12_web1_preference_replay.rs` |
| F324.5 | repaired | `web3.json`, the same test; `web3-held-out.json`, `tests/w12_web1_web3_held_out.rs`; one line of `W10-WEB3/held-out.json.zst` recorded again |
| W10-WEB1.6 | repaired | `h connections` of `W10-WEB1/held-out.json.zst` recorded again with ws 8.23.4; so are `W10-WEB4/cases.json.zst` and `held-out.json.zst`, whose non-GET upgrades now carry `Allow: GET` |
| W7-UNI2.2 | repaired | 60 and 40 `overlap` cases of `sb-unity`'s `cases.json` and `heldout.json`, `tests/replay_w7_uni2.rs` |
| F184.2 | test added, and repaired | `status.json`, `sb-app/tests/w12_web1_status_replay.rs`; `status-held-out.json`, `sb-app/tests/w12_web1_status_held_out.rs`; `listen.json`, `sb-app/tests/w12_web1_listen_replay.rs` |
| F212.6 | test added | `routes.json`, `tests/w12_web1_routes_replay.rs`, `tests/w12_web1_proc_replay.rs` |

## Differences that remain

- A provider tier's type name holding half of a character is kept with U+FFFD in the map of
  overrides in memory. It is not a trigger, provider or chat id: only configured type names are
  looked up, so nobody sees it.
- `strada status` reads odd campaign rows as the original does; the campaign manager's own load
  of such rows (blob columns, a ladder that holds no objects) was not part of these items.
- A list nested more than 4400 deep in a webhook or provider-switch field is refused with
  `Maximum call stack size exceeded`; the original still joins 4500 and refuses 5000.

## Tests that depend on the system

- `tests/w12_web1_proc_replay.rs` is Linux only (`/proc`).
- `tests/w12_web1_routes_replay.rs`: the refusals of locked files are `cfg(unix)` and return early
  for a user that can read them anyway (root). Run once as `nobody` (`setpriv`), where they passed.
- `sb-app/tests/w12_web1_listen_replay.rs`: the low port is compared only for a user that may not
  have it (`setpriv` as `nobody` here); the `EMFILE` case runs for every user.

## Recordings

- The `-held-out` recordings are of other inputs, chosen after the port by its check.
- `listen.ts` and `W10-WEB1/record.ts` listen on loopback, so they are not run through
  `record.mjs`; each names its command.
- `sb-unity`'s `record.ts` runs the original with one disk thread. With Node's four, many of the
  overlapping calls came back in another order on a loaded machine.
- `W10-WEB1/record.ts` and its replay learnt a step's `until`: wait for the client to be answered.

## Gates

Linux, Node 26.15.0, on the base `feat/rust-next` at `ba4385169` merged into this branch.

- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`: pass.
- `src/tests/provider-key-literals.test.ts`: passes.
- `ci/shard.py` 1 and 3 of 4: pass (4292 and 4617 tests).
- Shard 2: 5270 tests passed; `xtask --test fix_guarded_rewrite_test` (3 tests) fails, as do 3
  tests of `src/tests/fix-guarded.test.ts`: this machine's git is 2.43, older than 2.44.
- Shard 0: 3922 tests passed; `sb-app --test w10_back1` and `--test w10_cmp2_shadow` fail, and
  fail alike on `71ef97b1`, without this unit. The first differs in the numbers the comparison
  gives campaign ids. The second gives the same 212 differences there and here, in the requests
  sent and in how the host's name is masked.
- Shards 0 and 1 ran before `stage_agents.rs` (`sb-app`) and the `sb-campaign` library were
  shortened; `sb-campaign` is in shard 2, run after.
- After the shards, only the two channel recordings and their scripts changed (steps now wait
  for their answer); `w10_web1_scenarios` passed again, also under load.
- `w10_web1_scenarios`, `outgoing attachments`, failed once: a file id drawn at random was
  taken for a key by the log's redaction. It passed run again.
- End: Sat Jan  2 17:39:32 UTC 2027
