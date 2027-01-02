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
through `chat/redirect.mjs`; the port through `core/test_edges.rs::fake_chat` (test-hooks only). The
fake sends Discord's `READY` and `GUILD_CREATE` in one write: sent apart, whether a side read
them together was chance, and with it the order of its two log lines.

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
| W10-BOOT (`sb-app`) | the campaign card came two microtasks before the original's | two `yield_now` in `status_provider` |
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

## What goes by the clock

Found by replaying every recording under load (24 busy loops on 4 cores), after which all pass:

- A task that runs past 1.5 s says where it is. `campaign` holds the milestone's first answer back
  for 2.5 s, so that both sides always say it. `goal` leaves the frames of these progress streams
  out on both sides: a run that long says it in places that go with the load.
- `goal` ends its run only when no retry follows at once ("fresh plans produced nothing new").

## Gates

On the merged tree (`origin/feat/rust-next` with W10-TMS1), git 2.43, Node 26.15.0:

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, the provider-key test: pass.
- `ci/shard.py 0..3 4`: shards 1 and 3 passed. Shard 0's only failure is the known
  `xtask --test fix_guarded_rewrite_test` (3 tests, git older than 2.44). Shard 2 passed 5153 tests
  and failed the four `sb-testkit` golden runs on the day in their recording; with the mask above
  all four pass (run again by themselves, not the whole shard).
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
- `sb-app` `status_provider`: two `yield_now` before it returns (`stage_runtime/handed_on.rs`).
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
