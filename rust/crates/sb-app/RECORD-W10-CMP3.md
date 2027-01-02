# Port record W10-CMP3

- Start: Fri Jan  1 15:41:56 UTC 2027

## Files

Against the merged base `c7d198c45`. "lines" is the whole file, "+/-" what the unit added and took out.

| file | | lines | +/- |
|---|---|---|---|
| `crates/sb-app/Cargo.toml` | changed | 178 | +6 -0 |
| `crates/sb-app/src/core/bootstrap/compose/product/mod.rs` | changed | 273 | +2 -0 |
| `crates/sb-app/src/core/bootstrap/compose/runtime.rs` | changed | 863 | +7 -26 |
| `crates/sb-app/src/core/bootstrap_stages/stage_runtime/mod.rs` | changed | 11 | +1 -0 |
| `crates/sb-app/src/core/bootstrap_stages/stage_runtime/task_runtime.rs` | changed | 1013 | +1 -1 |
| `crates/sb-app/src/core/bootstrap_wiring/shutdown.rs` | changed | 446 | +41 -26 |
| `crates/sb-app/src/core/test_edges.rs` | changed | 178 | +112 -0 |
| `crates/sb-app/tests/w10_boot2_wiring.rs` | changed | 999 | +57 -5 |
| `crates/sb-app/tests/w10_cmp1/expected.rs` | changed | 232 | +2 -0 |
| `crates/sb-app/tests/w10_cmp1/normal.rs` | changed | 661 | +140 -38 |
| `crates/sb-app/tests/w10_cmp1/rules.rs` | changed | 185 | +36 -3 |
| `crates/sb-app/tests/w10_cmp1/world.rs` | changed | 212 | +1 -1 |
| `crates/sb-app/tests/w10_cmp1_shadow.rs` | changed | 352 | +41 -17 |
| `crates/sb-app/tests/w10_cmp3/anchor.rs` | new | 84 | +84 -0 |
| `crates/sb-app/tests/w10_cmp3/campaign.rs` | new | 102 | +102 -0 |
| `crates/sb-app/tests/w10_cmp3/chat.rs` | new | 157 | +157 -0 |
| `crates/sb-app/tests/w10_cmp3/chat/redirect.mjs` | new | 43 | +43 -0 |
| `crates/sb-app/tests/w10_cmp3/chat/server.mjs` | new | 262 | +262 -0 |
| `crates/sb-app/tests/w10_cmp3/discord.rs` | new | 149 | +149 -0 |
| `crates/sb-app/tests/w10_cmp3/goal.rs` | new | 70 | +70 -0 |
| `crates/sb-app/tests/w10_cmp3/heartbeat.rs` | new | 66 | +66 -0 |
| `crates/sb-app/tests/w10_cmp3/inflight.rs` | new | 168 | +168 -0 |
| `crates/sb-app/tests/w10_cmp3/run.rs` | new | 151 | +151 -0 |
| `crates/sb-app/tests/w10_cmp3/slack.rs` | new | 151 | +151 -0 |
| `crates/sb-app/tests/w10_cmp3/small_project.rs` | new | 49 | +49 -0 |
| `crates/sb-app/tests/w10_cmp3/telegram.rs` | new | 125 | +125 -0 |
| `crates/sb-app/tests/w10_cmp3_shadow.rs` | new | 91 | +91 -0 |
| `crates/sb-channels/RECORD-W3-CH2.md` | changed | 129 | +1 -1 |
| `crates/sb-channels/src/channels/discord/bot/mod.rs` | changed | 406 | +8 -0 |
| `crates/sb-channels/src/channels/discord/twilight/gateway.rs` | changed | 717 | +9 -1 |
| `crates/sb-channels/src/channels/discord/twilight/mod.rs` | changed | 332 | +1 -1 |
| `crates/sb-channels/src/channels/discord/twilight/objects.rs` | changed | 559 | +16 -1 |
| `crates/sb-channels/src/channels/discord/twilight/rest.rs` | changed | 362 | +13 -1 |
| `crates/sb-channels/src/channels/slack/bolt/web.rs` | changed | 751 | +9 -0 |
| `crates/sb-channels/src/channels/telegram/client.rs` | changed | 296 | +1 -0 |
| `crates/sb-channels/tests/http_bot_api_test.rs` | changed | 333 | +1 -0 |
| `crates/sb-channels/tests/slack_http_f1_diff.rs` | changed | 313 | +53 -0 |
| `crates/sb-channels/tests/wire_w3_ch2.rs` | changed | 934 | +11 -6 |
| `crates/sb-config/src/env_file/disk.rs` | changed | 157 | +39 -25 |
| `crates/sb-devtools/src/scripts/audit_env_coverage.rs` | changed | 595 | +5 -1 |
| `crates/sb-instance/src/core/runtime_lock/disk.rs` | changed | 170 | +40 -27 |
| `crates/sb-instance/tests/operator_credential_test.rs` | changed | 181 | +28 -32 |
| `crates/sb-instance/tests/runtime_lock_test.rs` | changed | 731 | +32 -1 |
| `crates/sb-replay/src/shadow/mod.rs` | changed | 421 | +22 -0 |
| `crates/sb-replay/src/temp.rs` | changed | 97 | +11 -0 |
| `crates/sb-retrieval/src/rag/embeddings/embedding_cache.rs` | changed | 483 | +8 -7 |
| `crates/sb-retrieval/src/vault/discovery.rs` | changed | 161 | +15 -6 |
| `crates/sb-retrieval/src/vault/obsidian_vault/index_engine.rs` | changed | 302 | +3 -1 |
| `crates/sb-retrieval/src/vault/obsidian_vault/writeback.rs` | changed | 94 | +3 -3 |
| `crates/sb-retrieval/src/vault/path_policy/safe_fs.rs` | changed | 346 | +16 -15 |
| `crates/sb-retrieval/src/vault/self_vault.rs` | changed | 341 | +5 -6 |
| `crates/sb-retrieval/src/vault/unity_project_vault/canvas_projection.rs` | changed | 88 | +3 -2 |
| `crates/sb-retrieval/src/vault/unity_project_vault/file_reindexer.rs` | changed | 244 | +3 -4 |
| `crates/sb-retrieval/src/vault/unity_project_vault/hybrid_query.rs` | changed | 192 | +3 -2 |
| `crates/sb-retrieval/src/vault/unity_project_vault/vault_fs.rs` | changed | 32 | +4 -3 |
| `crates/sb-retrieval/src/vault/watcher/mod.rs` | changed | 415 | +3 -1 |
| `crates/sb-retrieval/tests/vault_discovery_test.rs` | changed | 169 | +9 -8 |
| `crates/sb-retrieval/tests/w10_vault_unity_test.rs` | changed | 657 | +54 -0 |
| `crates/sb-retrieval/tests/w4_ret2_emb_cache_test.rs` | changed | 395 | +37 -0 |
| `crates/sb-testkit/tests/golden_support/mask.rs` | changed | 306 | +5 -0 |
| `fixtures/sb-app/W10-CMP3/ported-tests.txt` | new | 4 | +4 -0 |
| `fixtures/sb-app/W10-CMP3/record.ts` | new | 33 | +33 -0 |

And 13 recordings, `fixtures/sb-app/W10-CMP3/*.json.zst`. Paths are below `rust/`.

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
through `chat/redirect.mjs`; the port through `core/test_edges.rs::fake_chat` (test-hooks only). The
fake sends Discord's `READY` and `GUILD_CREATE` in one write (see below).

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
| W9 vault (`sb-retrieval`) | the walk of an index and the safe file calls ended in microtasks, so the vault index overtook the framework sync and the trimmed-knowledge line was logged once | each file call of the walk, of the self vault and of the safe file calls awaits a turn of the loop (`vault/discovery.rs::answered`, `self_vault.rs`, `path_policy/safe_fs.rs`) |
| W10-BOOT (`sb-app`) | the campaign card came two microtasks before the original's | as W10-CMP2 repaired it, in `status_provider` |
| W3-CH2 Discord (`sb-channels`) | the gateway's identify had no `presence` and another order of `properties` | added |
| W3-CH2 Discord (`sb-channels`) | discord.js's warning on the `ephemeral` option was not written to stderr | written once per process |

Found by the independent check, on inputs that are not committed:

| unit | difference | repair |
|---|---|---|
| lock files (`sb-instance`, `sb-config`) | the daemon's stop ended before Telegram's last poll (`getUpdates` with `limit` 1, which confirms the last update) was sent: the calls on the lock file did not wait for the system | each awaits a turn of the loop (`runtime_lock/disk.rs`, `env_file/disk.rs`) |
| vaults, embedding cache (`sb-retrieval`) | the other file calls that the original awaits ended in microtasks | each awaits a turn of the loop |
| W3-CH2 Discord (`sb-channels`) | the reply to an interaction was edited under `@original`, discord.js writes `%40original` | written so |
| W3-CH1, W3-CH2, W3-CH3 (`sb-channels`) | `Accept-Encoding` to Telegram and Slack was reqwest's; Discord's `User-Agent` did not name discord.js | as node-fetch, axios and the discord.js client send them. An answer packed by `compress`, which axios offers to take, is not unpacked |
| W10-BOOT (`sb-app`) | with a task in flight at the stop the memory was closed before the task's episode ended, and the log's order differed | each shutdown step costs the ticks it has under Node (`bootstrap_wiring/shutdown.rs`) |
| `sb-devtools` | the audit of the environment variables named `SB_FAKE_CHAT`, which only a test build reads, so two of its tests failed | listed with its reason |

The file calls of the Obsidian write-back, of its index and of the watcher were changed with the
vaults' and have no test of their own.

Changed test: `vault_discovery_test` counted the walk's microtasks, which the original does not
have; it now counts turns of the loop (`each_directory_and_file_of_the_walk_is_awaited_from_the_system`).

Additive to lower crates: `sb-replay` `Bench::at`, `TempDir::fixed`; `sb-channels`
`ProcessMedia::over` (test-hooks only).

## Normalisation added

The clock and the random ids of neither side are pinned; each is replaced by a name. Added to
W10-CMP1's rules (`tests/w10_cmp1/normal.rs`):

- ids: campaign, goal and history ids, the eight digits of a task id in a clone's name;
- hashes: in a note's name (`note-hash`, `title-hash`, `note-name`, `chunk-id`), and the hash of
  the text of a note that a random run names. The hash of any other vault file is compared;
- the process and host of the run that wrote the home, the process in a clone folder's name and in
  Node's own warnings;
- file times, the time as a note's search text splits it, downtime, "N m ago", the age of a task,
  the minutes (not the hours) that are left, the time since the last mutation in a prompt;
- the segments of a text index, where the text it is over has a random id or a time in it, except
  its averages and its structure. Every other index is compared byte for byte.

- the day of the run, where the identity says it was made and in the folder of a day's note
  (`run-day`, `note-day`). The golden runs of W10-ITG2 compare against a recording that holds the
  day it was made, and failed on every later day: those two places and the folder of the
  day's archived failures are masked in `sb-testkit/tests/golden_support/mask.rs`.

The second line of a failed clone and an empty log line belong to the sync's strand.
In the calls to the chat fake, confirm ids and command durations are masked, and a typing note
said twice in a row is kept once. Polls are listed once each, after the other calls. The
comparison does not look at the headers or query strings of those calls. The check looked at the
headers once, outside it: what is left is that the `User-Agent` of Discord and of Slack names no
Node version and no operating system (records W3-CH2 and W3-CH3).

## Discord's ready line and its commands

The order of "Discord bot logged in as" and "Registering Discord slash commands..." goes with how
`READY` and `GUILD_CREATE` arrive. Measured live, `GUILD_CREATE` sent:

| sent | original | port |
|---|---|---|
| in one write with `READY` | logged in first | the same (9 runs of 9 that ended) |
| one loop turn later | logged in first, 3 of 3 | registering first, 3 of 3 |
| 5 ms later | registering first in 2 runs, logged in first in 1 | registering first, 3 of 3 |
| 50 ms later | registering first, 3 of 3 | the same |

The original resumes `login` a few microtasks after `READY`, so it says "logged in" first only when
it read both frames at once, and with two writes that is chance (its own runs differ at 5 ms). With
the arrival certain, both sides agree. A tenth one-write run passed a 150 s limit of the
measuring command and left no output; the five runs after it took 67-70 s and passed.

## What goes by the clock

Found by replaying every recording under load. With 24 busy loops on 4 cores all pass, after:

- A task that runs past 1.5 s says where it is. `campaign` holds the milestone's first answer back
  for 2.5 s, so that both sides always say it. `goal` leaves the frames of these progress streams
  out on both sides: a run that long says it in places that go with the load.
- `goal` ends its run only when no retry follows at once ("fresh plans produced nothing new").

**Not met: 3 cores at load 50.** With about 50 busy loops, loops and test pinned to 3 cores,
one script at a time:

- pass: `campaign`, `heartbeat`, `small-project`, `telegram`;
- `goal`: one progress frame in another place (5 lines of difference); in a second pass the harness
  gave up waiting for the web port;
- `discord`: the port sent progress messages the recording lacks; second pass: gave up waiting for
  the login;
- `slack`: `ack` and `auth.test` in the other order; second pass: gave up waiting for the
  connection;
- `inflight`: failed 3 of 3, the one read being the home's maker giving up on the web port;
- `w10_cmp1_shadow`: gave up waiting for the web port in `chat`, so the rest did not run.

A boot alone takes about 35 s there. Whether the `goal`, `discord` and `slack` differences of the
first pass are the clock or the port is not shown: no clean two-sided run at this load got past
the boot. (One `discord` two-sided run at twice this load had the original differ from its own
recording; that run does not count.)

## Gates

On the merged tree (`origin/feat/rust-next` with W10-TMS1), git 2.43, Node 26.15.0:

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, the provider-key test: pass.
- `ci/shard.py 0..3 4`: shards 1, 2 and 3 passed (shard 2: 5154 tests, none failed). Shard 0's only failure is the known
  `xtask --test fix_guarded_rewrite_test` (3 tests, git older than 2.44);
  `src/tests/fix-guarded.test.ts` fails 3 of 20 for the same reason.
- Both comparisons pass with `SB_CMP3_LIVE=1`.

## `/health` during the first index

W10-CMP1 left open one answer of about 1.2 s on an empty home. Measured again with its
`boot-time.mjs`, release build, clean copy of the install, 4 cores: Rust 13 runs, slowest answer
397-601 ms; Node 3 runs, 343-408 ms. The 1.2 s answer did not appear, so nothing was changed for
it. It is not shown to be repaired: the base of this unit was not measured again on this machine.

## Await points

- `sb-retrieval` `discovery::answered` (new): one `set_immediate`, at each file call that the
  original awaits. The same in `sb-instance` `runtime_lock/disk.rs` and `sb-config`
  `env_file/disk.rs`.
- `sb-app` `bootstrap_wiring/shutdown.rs`: one more `yield_now` for each step, one less where a
  step hands on a promise that its collaborator started.
- `sb-app` `status_provider`: W10-CMP2's repair stands for both (`stage_runtime/status_provider.rs`); two
  `yield_now` were one turn too many where the inner function waits.
- `sb-channels`, `sb-app` otherwise: none added or removed.

## Left out

- **A campaign to delivery.** The campaign stops at its first milestone. The delivery gates run
  `unity_verify_change`, `unity_playmode_verify` and `unity_run_player`, which no file of this
  repository defines: they come from the Strada.MCP package driving a Unity editor. Neither is
  here. What is compared ends with the first milestone running, in its first attempt.
- **A pending question that survives a restart.** The question in `inflight` is the `/run`
  confirmation, which lives in the process; what is compared is the late answer to it.
- Timers (budget wait expiry, approval expiry and the others): W10-CMP2.
- macOS and Windows runs wait: both comparisons and the four shards. The comparison does nothing on Windows. On macOS `/tmp` is a link,
  and the fixed folders `/tmp/sb-cmp/<script>` have not been tried there.
- The fixed folders are shared: two runs of the comparison must not overlap on one machine.

## Still open

- The recordings do not all replay at 3 cores and load 50 (see "What goes by the clock").
- Heartbeat at the boundary: with a wait of 11 s and an interval of 10 s, the independent check saw
  the port make one more AgentCore decision in 3 runs of 3, the original none in 5. Both agree at
  5 s and 16 s. Taken for timing at the tick, not proved. With the timers: for W10-CMP2.
- A refused start: the port's log line has no JavaScript `stack`.
- Slack: Bolt's own console lines are not printed, and `compress` is offered but not unpacked.
- Discord and Slack: the `User-Agent` names no Node version and no operating system.
- A `response_url` on plain `http:` (Slack sends `https`): the original refuses it behind a proxy,
  the port does not.
- The `Git fallback clone failed for ` line in the sync's strand (`expected.rs`) was not checked
  again against two runs of the original on its own.

- End: Sat Jan  2 05:06:23 UTC 2027. Tested on the merged base `c7d198c45`; `origin/feat/rust-next` has since moved
  (W10-BACK1) and was not merged again. Merging it will conflict in `crates/sb-app/Cargo.toml`.

## macOS

The full macOS run of the merged unit failed `w10_cmp1_shadow`, `w10_cmp3_shadow` and `w10_back1`.
Each was repaired in the tests. No product code was changed for macOS, and no line was masked or
expected away.

| what failed | cause | repair |
|---|---|---|
| `w10_cmp1_shadow`, `w10_cmp3_shadow`: Linux recordings | `/tmp` is a link, so both daemons spell the folder `/private/tmp/..`; vault ids, prompt lengths and the world's fingerprint go with it | on macOS the original runs beside the port; Linux is unchanged |
| `w10_back1`, `rows`, step 1: 20 differences | this unit's numbered goal, campaign and history ids passed the old stripping of `compare.rs`; a number goes by the order of first sight in the whole run, the log included | the left-out lines are dropped first, then each id is named by the lines it stands in (`drawn_ids_are_told_apart_by_where_they_stand`: a row that points elsewhere is still found) |
| `w10_cmp3_shadow`, `small-project`: the original logs the framework section's trim once more | the sync of the framework and the project's first index race in both daemons | on macOS the fake `git` clone of this script waits 5 s, so the index ends first |
| `w10_cmp2_shadow` (added by a later merge) | its Linux recordings, for the reason of the first row | on macOS the original runs beside the port |
| `w10_cmp3_shadow`, `small-project`, once: the stored framework snapshot and its hash | the original lists the framework's files with an asynchronous `glob`; across two sibling folders its order changes from run to run (six orders in 20000 calls here) | on macOS the invented framework has one folder |
| `w10_cmp2_shadow`, `timers_restarted`, once: `User idle for 49 minutes` against 50 | the idle time is rounded to whole minutes, counted from a message some real seconds after the start, and asked at fifty minutes to the second | on macOS that step is half a minute later: the rounding edge moves from 30 s to 60 s of real time before that message, it does not go away |

**The 4 extra ids** are the entry ids of 4 `[AgentDB] Failed to re-embed entry` warnings. In step 1
on macOS Node logged 7 before `Campaign resuming after restart` and the port 3, so the campaign was
id 21 in one and 17 in the other. Neither daemon waits for that pass. It is not only macOS: on Linux
the counts were 7 and 5, and `rows` failed there too once both units were merged. The dropped lines
of left-out tables and of the vector index were not the cause. Node logged all seven first in every
run seen, also with its request to Ollama's port let through the test's fence: the port reaches the
resume sooner relative to that pass.

**The race of `small-project`.** On Linux both daemons log the trim twice, and once each with the
clone 3 s late. On macOS, with no wait, the original logged it once in one run and twice in others;
the port once in all of those. The port leans to the index ending first, which `RECORD-W10-CMP1.md`
lists as found and not repaired (the vault's walk awaits in fewer turns than the original's); its
first two `async init complete` lines also come later in the boot than the original's, on both
systems, which no comparison checks. With the wait, macOS compares only the once; the twice is
compared on Linux.

**After W10-CMP2 was merged,** `w10_cmp2_shadow` failed on Linux too: its recordings were made
before this unit's rules `run-day`, `owner-host` and the body's length in `w10_cmp1/normal.rs`.
They were made again from the original (each from two runs that agreed) and passed through
`escape-keys.ts`: a vector blob read as a provider's key. A new recording needs that step again.
The live original and the port agreed on every scenario before. None of these targets' scenarios
showed a difference from CMP2's form of `status_provider`, and `revival_restarted` did not fail.

**Seen on the way, not changed:** in a shadow run only the original is fenced off the network
(`sb-replay/node/shadow.mjs`). With anything listening on `127.0.0.1:11434` the port's embedding
requests reach it and the original's do not, and the stores differ.

**How it was run:** a temporary workflow, removed before the end, ran the targets on `macos-26` at
each push (Node 26.15.0). All four targets passed twice on macOS at the test code of `4483e0535`:
runs `53309076917` (`f319b7506`) and `53309051766` (`4483e0535`); in the second,
`w10_cmp2_shadow` was run again because no runner had taken it. Base: `feat/rust-next` with
W10-CMP2 merged (`71ef97b10`); W11-COMPACT1, which came later, was not merged.

| run on Linux | result |
|---|---|
| `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `w10_cmp1_shadow`, `w10_cmp3_shadow`, `w10_back1`, `w10_cmp2_shadow` | each passed |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 4 passed |
