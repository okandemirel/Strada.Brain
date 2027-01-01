# Port record W10-CMP3

- Start: Fri Jan  1 15:41:56 UTC 2027

## What is compared

`tests/w10_cmp3_shadow.rs` runs one script against the original daemon and against the port, on
the harness of W10-CMP1, and compares what each did by W10-CMP1's normalisation. The original's
sections are recorded under `fixtures/sb-app/W10-CMP3/` (`record.ts`), also for W10-CMP1's five
scripts. Without `SB_CMP3_LIVE=1` the port is compared with the recording; with it, both sides.

| script | what happens |
|---|---|
| heartbeat | `--daemon`, a file-watch trigger fires on a new note |
| goal | `/goal` rated complex: the supervisor runs a plan of two dependent nodes in two waves (the first fails on the recorded answer, the second is skipped, on both sides) |
| campaign | a campaign from a design file: plan, first milestone, `/campaign` |
| small-project | the small Strada project on which the trimmed-framework line differed |
| telegram, discord, slack | message in, answer out, a file, a refused user, a dropped connection, the approval buttons of `/run`, a refused press |
| inflight | a start home made and killed twice by the original, then taken up by each side |

The chat services are `tests/w10_cmp3/chat/server.mjs` on loopback. The original reaches it
through `chat/redirect.mjs`; the port through `core/test_edges.rs::fake_chat` (test-hooks only).

`inflight` holds: a campaign, a task whose answer never came, a deployment waiting for approval, a
`/run` question nobody answered, a task parked for want of budget. Its home is made afresh in each
run, so the port is compared with the original on the same home, always, and its recording is kept
as evidence only.

Every store's `sqlite_master` and `PRAGMA table_info` are compared after every script
(`run.rs::schema_gate` fails when a database is not read). They are equal except for the entries
of `tests/w10_cmp1/expected.rs`, which earlier units decided: W5-LRN1 (solutions tables), W5-MEM1
(patterns table), W4-REC1 (digest_state), W4-RET1 (vector index).

## Repairs

| unit | difference | repair |
|---|---|---|
| W9 vault (`sb-retrieval`) | the walk of an index and the safe file calls ended in microtasks, so the vault index overtook the framework sync and the trimmed-knowledge line was logged once | each file call awaits a turn of the loop (`vault/discovery.rs::answered`, `self_vault.rs`, `path_policy/safe_fs.rs`) |
| W10-BOOT (`sb-app`) | the campaign card came two microtasks before the original's | two `yield_now` in `status_provider` |
| W3-CH2 Discord (`sb-channels`) | the gateway's identify had no `presence` and another order of `properties` | added |
| W3-CH2 Discord (`sb-channels`) | discord.js's warning on the `ephemeral` option was not written to stderr | written once per process |

Changed test: `vault_discovery_test` counted the walk's microtasks, which the original does not
have; it now counts turns of the loop (`each_directory_and_file_of_the_walk_is_awaited_from_the_system`).

Additive to lower crates: `sb-replay` `Bench::at`, `TempDir::fixed`; `sb-channels`
`ProcessMedia::over` (test-hooks only).

## Normalisation added

The clock and the random ids of neither side are pinned; each is replaced by a name. Added to
W10-CMP1's rules: file times, campaign, goal, history and task ids, note and warning hashes, the
pid and host of the run that wrote the home, clone folders, downtime and "N m ago" durations.
The chat fake's confirm ids and command durations are masked, and a typing note said twice in a
row is kept once. Polls are listed once each, after the other calls.

## `/health` during the first index

W10-CMP1 left open one answer of about 1.2 s on an empty home. Measured again with its
`boot-time.mjs`, release build, clean copy of the install, 4 cores: Rust 13 runs, slowest answer
397-601 ms; Node 3 runs, 343-408 ms. The 1.2 s answer did not appear, so nothing was changed for
it. It is not shown to be repaired: the base of this unit was not measured again on this machine.

## Await points

- `sb-retrieval` `discovery::answered` (new): one `set_immediate`.
- `sb-app` `status_provider`: two `yield_now` before it returns.
- `sb-channels`, `sb-app` otherwise: none added or removed.

## Left out

- **A campaign to delivery.** The campaign stops at its first milestone. The delivery gates run
  `unity_verify_change`, `unity_playmode_verify` and `unity_run_player`, which no file of this
  repository defines: they come from the Strada.MCP package driving a Unity editor. Neither is
  here. What is compared ends at the first milestone and its retry.
- **A pending question that survives a restart.** The question in `inflight` is the `/run`
  confirmation, which lives in the process; what is compared is the late answer to it.
- Timers (budget wait expiry, approval expiry and the others): W10-CMP2.
- macOS and Windows runs wait. The comparison does nothing on Windows. On macOS `/tmp` is a link,
  and the fixed folders `/tmp/sb-cmp/<script>` have not been tried there.
- The fixed folders are shared: two runs of the comparison must not overlap on one machine.
