- Start: Fri Jan  1 15:42:45 UTC 2027

# W10-BACK1: the way to Rust and back to Node

One set of stores is handed from the Node daemon to the Rust daemon (`STRADA_ENGINE=rust`) and back.
Nothing of `src/` was ported anew. Two porting errors that broke the way back were found and repaired.

## Runbook

`STRADA_ENGINE` is read from the environment of the process that starts Strada. Only the `strada`
command hands over to Rust (`scripts/source-launcher.mjs`, `bin/dist/index.js`); `node dist/index.js`
never does. Where the native program of this version is missing and no install ever tried to fetch it,
the first start fetches it from the GitHub release; where it cannot be had the command runs Node and
says so once, so step 4 is not optional. Windows has no Rust engine yet.

The same four steps go both ways; on the way back step 3 is done without `STRADA_ENGINE`
(or with `STRADA_ENGINE=node`).

1. **Stop** the running Strada, and make sure nothing of it is left: `strada status`.
2. **Back up** with `scripts/backup.sh`:
   `BACKUP_DIR=<where> UNITY_PROJECT_PATH=<project> bash scripts/backup.sh`.
   The native program has the same three programs the script runs, with the same arguments, output
   and exit codes: `__database-backup`, `__backup-roots` and `__restore` (W12-BACK1).
   It needs the built `dist/` (`npm run build` in a checkout). The npm package does not carry the
   script: run it from a checkout of the same version with
   `STRADA_INSTALL_ROOT=<folder of the installed package>`.
   To undo, with Strada stopped and from the same checkout:
   `npm run restore:db -- --archive <backup>.tar.gz`. Each database goes back to the folder the
   backup took it from.
3. **Start** with the other engine (below).
4. **Check**: `ps -o pid=,command= -p <pid from strada status>`. The Rust daemon reads
   `strada <install>/dist/index.js start …`; the Node one starts with the path of `node`. Then open
   the web portal, send one message, and look at the log for `[error]` lines.

### Shell install

1. `strada kill`
2. as above
3. `STRADA_ENGINE=rust strada start` (export it in the shell profile to keep it; a line in `.env`
   is read too late). Back: `strada start` with the variable unset.
4. as above.

### Service (`strada-brain.service`)

1. `sudo systemctl stop strada-brain`
2. as above, with the unit's `STRADA_HOME=/var/lib/strada-brain` and `STRADA_SOURCE_CHECKOUT=false`
   in the environment: where `/opt/strada-brain` is a git checkout, the second keeps the
   checkout from being the config root, whose own `.strada-memory`, if it has one, would be backed up
   instead. `strada status`
   in steps 1 and 4 needs both too.
3. In a drop-in (`sudo systemctl edit strada-brain`), so that the shipped unit is not edited:

   ```
   [Service]
   Environment=STRADA_ENGINE=rust
   ExecStart=
   ExecStart=/usr/bin/node bin/dist/index.js start --channel web
   ```

   The program must already be in `node_modules/.strada-native/` (`npm run build` or `npm install`
   puts it there): the unit cannot write to `/opt`. `sudo systemctl start strada-brain`.
   Back: remove the drop-in, `sudo systemctl daemon-reload`, start.
4. as above; `systemctl status strada-brain` lists both the waiting Node process and the program.

### Container

The shipped image is built on Alpine (musl), and no native program is made for it: the container
runs Node, with or without `STRADA_ENGINE`. There is nothing to switch. A container of your own on a
glibc base would follow the service's steps: stop it, back up its volumes, start it with
`STRADA_ENGINE=rust` and `node bin/dist/index.js start --channel web`, check with
`docker exec <name> ps`.

### pm2

1. `pm2 stop strada-brain`
2. as above
3. Start with a copy of `ecosystem.config.cjs`, beside it (its `cwd` is its own folder) and with a
   name that ends in `.config.cjs`, that has
   `script: "bin/dist/index.js"` and
   `env: { NODE_ENV: "production", STRADA_ENGINE: "rust" }`: `pm2 delete strada-brain`, then
   `pm2 start <file>`. Back: the same with the shipped `ecosystem.config.cjs`.
4. as above. pm2's `max_memory_restart` then measures the small Node process that waits, not the
   program; `node_args` apply to that process only.

The service, container and pm2 steps were read from the files that start them and were **not
executed**: this machine has none of the three. What they rest on (the `bin` entry handing over, and
stop signals reaching the program) is W10-PKG1's.

## The soak

A test binary's mode; it makes its own home in a temporary folder and never reads a real one.

```
cd rust
SB_BACK1=soak SB_SOAK_MINUTES=480 SB_SOAK_OUT=/tmp/soak.tsv \
  cargo test --release -p sb-app --features test-hooks --test w10_back1
```

`SB_SOAK_ENGINE=rust|node|switch` (`switch` changes engine on the same home every
`SB_SOAK_SWITCH_MINUTES`), `SB_SOAK_PAUSE_MS`. Each minute: open files, resident memory, bytes under
the home, messages answered, tasks by status. `<out>.log` holds all the daemons said. The verdict is
FAIL when a message is not answered, a task is left not completed, an error line was logged, or (with
one engine) open files grew by more than 20 or memory by more than half plus 100 MB between the first
and the last third. The minutes start when the daemon has read its vaults: that takes minutes after a
start, on either engine, and the Rust daemon holds about 200 MB more from the moment it is done. Build it with `--release`: a debug build spends seconds of CPU a message.

The 10-minute run on Linux x64, release build, Rust engine: PASS. 241 messages, every one answered; open
files 81 and memory 327588 KB in every minute; start-up indexing took 424 s before the first. The long run,
`node` and `switch` included, and any run on macOS wait.

## What was found and repaired

1. **The way back broke the learning store.** The port left out `error_patterns_fts` and its triggers.
   Node adds them on open, the index empty; its next update of a pattern the Rust engine had written
   fails with `database disk image is malformed`, and the observation stays unprocessed. The port now
   creates the three statements the original creates (`sb-learning`, `sql.rs`). A store on which an
   earlier build of the port wrote patterns without the index behaves as the original does on one.
2. **`status`, `kill` and `restart` of Node did not find a supervised Rust daemon by the process
   list.** A command that stays up now runs under the name `strada <install>/dist/index.js`
   (`sb-app/src/main.rs`), which is the line the original looks for. Without it the cell
   "supervise, by list, Rust daemon, Node command" of the lifecycle test fails.

## How it is run

`SB_BACK1=<mode> cargo test -q --features test-hooks --test w10_back1` from `rust/`. With no mode it runs
`chain`, `rows`, `lock`, `lifecycle` and `pending`, about 16 minutes here; `whole`, the kills and the soak
are asked for by name.

| Mode | What |
|---|---|
| `chain` | Node, Rust, Node and Rust, Node, Rust beside Node alone: the memory folder after each step |
| `whole` | the five scripts (`SB_BACK1_KINDS`) over the same chains: everything left in the home and the project |
| `rows` | rows one engine wrote, read and continued by Node |
| `pending` | budget wait, approvals, campaign revival, cron trigger over the change and the change back |
| `lock`, `lifecycle` | one daemon at a time; `status`, `kill`, `restart` of each engine against each |
| `kill`, `kill-last`, `kill-sample` | the kills; `SB_BACK1_POINTS` keeps the points whose name holds a text |

## The independent check

- The sweep knew one file of the Rust daemon, `graph.canvas`: only atomic renames were points. The
  test binary now stands in front of `open`, `rename`, `link` and `unlink` (`files.rs`; the product
  has no hook for it), schema statements are points, and a drawn name no longer makes a point
  unreachable. `points` fails when the vector files raise none. `open` is covered on Linux only:
  elsewhere the Rust daemon's points are renames, links, unlinks and statements.
- The long sweep of the five scripts (1217 kills, before these repairs): 971 the same, 213 differ,
  29 not reached, 4 where neither engine was done within the test's limit. The 213:
  - 178, `delegation`: only the two vector index files of a delegate's folder, which the filter for
    them did not cover.
  - 28, `delegation`: the same folders under another number. A folder was named by the rank of its
    random id; it is now named by what it holds.
  - 4, `project`: two runs of one engine listed two sibling folders in different orders. The script's
    two classes now lie in one folder.
  - 3, `chat` and `cancel`: the model catalogue Node wrote after the Rust daemon was killed is empty.
    Not seen again in 111 kills at these statements; the cause is not established.
- After them, `chat`, each point once, all the same: 148 file points that were reached, 134 `ALTER`,
  6 `DROP`, 232 `CREATE`, and the 37 of `kill-sample`. `delegation`,
  every point once: 607 kills, 588 the same, 19 not reached, none different; the 17 of
  them whose name held two drawn ids are reachable now and the same.
  The file points of `written`, `project` and `cancel`: 769 kills, 769 the same, 0 not reached.
- The two engines recover from a kill one after the other, so a project lock left by it was older for
  the second. The sweep now gives it one age for both.
- `whole` is new: 0 differences in the three steps of both chains for each of the five scripts, the
  vaults, notes and delegates' memories included.
  Every database is asked for its integrity, its foreign keys and its full-text indexes against
  their text, in `chain` and `rows` too. None was unsound.
- The filter for the left-out tables hid any row that said "patterns" or "solutions".
- `pending` started the same engine a third time; it now changes back.
- Every `CREATE`, `ALTER` and `PRAGMA` text of the original was held against the port's: only the
  four left-out tables and their indexes are missing (`solutions`, `evolution_proposals`,
  `patterns`, `digest_state`). Node makes them on open. Of the four the original's daemon writes
  `evolution_proposals` alone; its rows for artifacts the Rust engine made stay missing (W5-15).
- The recorded cases were drawn again with three other seeds; the port answered each as recorded.

## Files

| File | Lines added |
|---|---|
| `rust/crates/sb-app/Cargo.toml` | 5 |
| `rust/crates/sb-app/src/main.rs` | 31 |
| `rust/crates/sb-app/tests/w10_back1.rs` | 94 |
| `rust/crates/sb-app/tests/w10_back1/chain.rs` | 115 |
| `rust/crates/sb-app/tests/w10_back1/common.rs` | 64 |
| `rust/crates/sb-app/tests/w10_back1/compare.rs` | 256 |
| `rust/crates/sb-app/tests/w10_back1/daemons.rs` | 421 |
| `rust/crates/sb-app/tests/w10_back1/files.rs` | 122 |
| `rust/crates/sb-app/tests/w10_back1/kill.rs` | 381 |
| `rust/crates/sb-app/tests/w10_back1/lifecycle.rs` | 197 |
| `rust/crates/sb-app/tests/w10_back1/lock.rs` | 276 |
| `rust/crates/sb-app/tests/w10_back1/pending.rs` | 359 |
| `rust/crates/sb-app/tests/w10_back1/rows.rs` | 294 |
| `rust/crates/sb-app/tests/w10_back1/scripts.rs` | 171 |
| `rust/crates/sb-app/tests/w10_back1/soak.rs` | 308 |
| `rust/crates/sb-app/tests/w10_back1/whole.rs` | 166 |
| `rust/crates/sb-app/tests/w10_back1_recorded.rs` | 192 |
| `rust/crates/sb-app/tests/w10_cmp1/expected.rs` | 1 |
| `rust/crates/sb-app/tests/w10_cmp1/script.rs` | 15 |
| `rust/crates/sb-app/tests/w10_env1_reads.rs` | 4 |
| `rust/crates/sb-learning/src/learning/storage/learning_storage/sql.rs` | 24 |
| `rust/crates/sb-replay/node/crash.mjs` | 42 |
| `rust/crates/sb-replay/src/crash.rs` | 22 |
| `rust/crates/sb-replay/src/shadow/live.rs` | 18 |
| `rust/crates/sb-replay/src/shadow/ws.rs` | 4 |
| `rust/crates/sb-testkit/tests/golden_support/mod.rs` | 1 |
| `rust/fixtures/sb-app/W10-BACK1/cases.json` | 25 |
| `rust/fixtures/sb-app/W10-BACK1/ported-tests.txt` | 5 |
| `rust/fixtures/sb-app/W10-BACK1/record.ts` | 104 |

Lower crates, additive: `sb-replay` crash trace (`SB_CRASH_TRACE`), points for promised and opened
writes and names without their drawn part (`crash.mjs`), `Bench::drive_to_crash`, an interrupted socket read treated
as a timeout; `sb-learning` the full-text index. Of another unit (W10-CMP1): `script.rs` got
`SB_QUIET_MS` and `Web::open_as`; `expected.rs` lost the lines about the index, which is no longer
left out. For the same reason `sb-testkit`'s `golden_support` (W10-ITG2) no longer leaves it out, and
`w10_env1_reads.rs` (W10-ENV1) lists `main.rs`, which starts itself again with its own environment.
W10-PKG1's record says a Node command finds a native runtime only by the runtime lock: with the name
`main.rs` now gives the daemon, the process list finds it too.

No product code of this unit has an `async fn`, so there are no await points to list.

W10-CMP1, which this unit needs, is merged, and its record says it is incomplete (five scripts, no
recordings, no pinned clock, no home with pending items). The five scripts are what the kills run.

## Proof

Linux x64, git 2.43.0, Node 26.15.0, without debug info and incremental data, with `origin/feat/rust-next`
at c7d198c4 merged.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 4 passed.
- The workspace's tests in four parts (`ci/shard.py`). Parts 1, 2 and 3: 4953, 4849 and 4899 passed, none
  failed. Part 0: 3274 passed, 7 programs failed:
  - `w10_env1_reads`, `wall_clock_assertions_test` and the database comparison of the four golden runs were
    this unit's. Repaired, and those programs run again.
  - The four golden runs (`sb-testkit`, `golden_run*`) still fail on any day but 2027-01-01: the recordings
    of W10-ITG2 hold the day they were made, in the prompt and in a note's path. With that day changed to
    the day of the run, in a copy that was thrown away, all four pass.
  - `xtask --test fix_guarded_rewrite_test`: known, git is older than 2.44 here.
- The default run of `w10_back1` and the recorded cases, beside four busy processes: passed. After the last
  changes to the unit's test files, again: `w10_back1` passed, the recorded cases 2 passed, `cargo fmt --check`,
  `clippy`, `wall_clock_assertions_test`, `w10_env1_reads` and the key check clean. The four parts were not
  run again after those changes.
- A 4-minute `switch` soak, debug build, a change of engine each 2 minutes: PASS, 85 messages, all answered.

## What waits

- The long soak, whoever started this unit runs it.
- macOS: the whole of `w10_back1`, the kills first. There the Rust daemon's plain file writes are no kill
  points, and open files are counted with `lsof`. Windows has no Rust engine.

## Not done

- No step of the runbook was executed as written, for the shell install either: `scripts/backup.sh` was not
  run between the engines. The tests do the change of engine itself on test homes.
- Plain `cargo test` kills nothing; the kills are run by name.
- The statement points of `written`, `project` and `cancel` were not run again after the check's repairs,
  but for four of `project` (10 kills, all the same).
- Not killed at: the delegation note file of each engine (`survey-the-project-….md`), whose name holds a hash.

- End: Sat Jan  2 02:30:33 UTC 2027 (base origin/feat/rust-next at c7d198c4)
