# Port record: W10-CLI1 (daemon, ledger, metrics and skill commands)

- Start: Wed Dec 30 22:09:34 UTC 2026

The `strada daemon`, `learning`, `metrics`, `cross-session` and `skill` commands. Not wired:
`main.rs` and `sb-door` are untouched. Built on the W10-WEB3 branch
(`claude/dashboard-server-rust-port-3ua5o3`, merged at the start); nothing in that unit changed
except the visibility named below.

## Files

| original | lines | port, under `rust/crates/sb-app/src/` | lines |
| --- | ---: | --- | ---: |
| `src/daemon/daemon-cli.ts` | 2629 | `daemon/daemon_cli/{mod,client,commands,jobs,wire,render}.rs` | 3003 |
| `src/index.ts` (the two client callbacks) | | `daemon/daemon_cli/resolvers.rs` | 74 |
| `src/learning/ledger-cli.ts` | 192 | `learning/{ledger_cli,ledger_json}.rs` | 632 |
| `src/metrics/metrics-cli.ts`, `src/index.ts` (`metrics`, `cross-session`) | 424 | `metrics/metrics_cli.rs` | 604 |
| `src/skills/skill-cli.ts` | 490 | `skills/skill_cli.rs` | 845 |
| | | `command_io.rs`, `storage_world.rs` | 152 |

`lib.rs` gained module lines only. New dependencies of `sb-app`: `sb-extensions`, `sb-learning`,
`sb-records`, `sb-web`; for tests `sb-daemon`.

Changed in lower crates, additive:

- `sb-values/src/cli.rs`: options that take a value, and the values and command path of the
  parsed line.
- `sb-config/src/preset_cli.rs`: `Console`'s writers are public; `Flag` gained its value member.
- `sb-web/src/dashboard/server_system_rest.rs`: `aggregate_weekly_counters` is `pub`, so the
  weekly lifecycle counters have one implementation [W10-25].
- `sb-extensions/src/skills/skill_gating.rs`: `is_inherited` (a new public function).
- `sb-learning`: `LearningStorage::get_stored_origin` with `StoredOrigin`, and
  `ledger/stored.rs`. One change is not additive: `LedgerOrigin.created_at` and
  `source_trajectory_ids`, `LedgerEvidence.for` and `SuspectGuidance.score` are now the JSON
  values the row holds, where they were numbers and texts, because the original prints whatever
  is there. Its own two tests changed with the types; no assertion did.

## Left out, with the proof run on this base

- **The in-process half of `strada daemon`** [W10-03], with `buildTopologyString`, whose only
  caller is in it. `src/index.ts` 446-458 passes `() => appResult?.daemonContext`; `appResult`
  is assigned at one place only (line 720, inside `startApp`); `registerDaemonCommands(` has one
  product caller (`src/index.ts`). So a `strada daemon` process has no context.
  `proposeDeployment` and `DaemonContext` are in `sb-daemon` and `sb-web`.
- **`formatMetricsJson`** [W10-21]: `grep -rnw formatMetricsJson src` finds its definition and
  tests only.
- **Skill enable and disable** [W10-17] use `sb_extensions`' `set_skill_enabled`; no second copy.

`ProgressStream` and `JobWaitOptions.progress` are kept for the original's exported names; no
product caller sets them, as none does in the original.

## Await points

`sb-rt` tasks: `start(f()).await` stands for `await f()`. Each row lists the awaits of the async
functions, in order.

- `client.rs`: `operator_client_for`: the operator resolver, or one yield where the original
  awaits an already known value. `post_to_dashboard`: the client, then the POST.
  `read_from_dashboard`, `read_agents`, `read_delegations`, `read_deployment`: the GET.
- `commands.rs`: `action` awaits the one command it dispatches to. Every command awaits one
  dashboard call (`post`, `read_from_dashboard` or one of its three wrappers), except `digest`,
  which has one in each of its two branches, and `deploy_check`/`consolidate`, which await
  `run_remote_job`.
- `jobs.rs`: `run_remote_job`: the client, the POST, `wait_for_job`. `wait_for_job`: `poll`.
  `poll`, per turn: the pause, then the GET of the job. `listen_once`: the signal.
- `skill_cli.rs`: `discover`, `config`, `gates`: the one call of each name. `trust`, `untrust`:
  the discovery, then the approval or its removal. `remove`: the configuration, the discovery,
  the write. `set_enabled`: the discovery, the write. `list`: the configuration, the discovery,
  one gate check per skill. `update`: `git --version`, then one update, or the discovery and one
  update per skill. `update_skill_dir`: the pin, the head, the pull, the new pin. `search`: the
  registry. `info`: the discovery, the configuration, the gate check.
- `ledger_cli.rs` and `metrics_cli.rs` are synchronous, as their originals.

The functions of `client.rs`, `commands.rs` and `skill_cli.rs` that borrow the console are
awaited directly, not through `start`. Each is a single chain with nothing running beside it,
so the missing turns cannot be observed.

## Recorded and replayed

`fixtures/sb-app/W10-CLI1/cli.json`: 784 cases, recorded with Node 26.15.0 from `record.ts`: every
sub-command against a temporary home with a fake dashboard on a local port and with none; stdout,
stderr, exit code, the requests, and the rows and files left. All equal. `tests/w10_cli1_world/`
plays a case in process; the dashboard is its injected `fetch`.

`held-out.json`: 1133 runs made by the independent checker after the port was written
(`held-out-record.ts`), replayed by `tests/w10_cli1_heldout.rs`. 34 differed on the sources it
was given. The three porting errors, repaired, each with cases there:

1. `learning ledger` and `suspects` showed the counters, the trajectory list and a rule's creation
   time as fixed types; rows holding something else read differently.
2. `skill remove` of a name the entries only inherit did not write `skills.json` again.
3. `skill trust` and `untrust` resolved a relative `STRADA_LAUNCH_CWD` against itself.

`tests/w10_cli1_sigint.rs` sends a real SIGINT while a job is waited for: exit 130, the message,
and the default disposition afterwards (unix).

Masked on both sides because they move with the clock or the machine: the elapsed time of a
progress line, an agent's uptime, and in the `learning`, `metrics`, `cross-session` and `skill`
cases epoch milliseconds, times of this century's later years and the ages computed from them.
Port 1999 is where nothing listens; the refusal there is the system's.

## Test counterparts

`fixtures/sb-app/W10-CLI1/ported-tests.txt`: 147 rows, 134 with a counterpart (41 of them
W9-DMN2's, for the notification router) and 13 left, each with its reason: 10 go with the
in-process half, 3 with `formatMetricsJson`. It closes the case W9-DMN2 left (the notification's
command hints against the command tree).

The delivery and manual-fire cases ran the original's command both inside the runtime and from a
shell. The port has the shell half, against a scripted dashboard giving the route's answer, not
against the ported server with its reporter and router. Where the original's command ran in
process and the check is of shared printing, the port runs it over the dashboard.

## Not done

- Wiring into the binary.
- A stored rule whose other numeric columns (`updated_at`, the times of log rows) hold text is
  still read as a number by the ported storage, so the ledger can differ on such rows.
- Not run on macOS. Not compared: what `fetch` does below the text level, and the order of several
  missing `requires.bins`, which the original does not fix.

## Gates

On `feat/rust-next` at `58c8dfd9`, merged into this branch. Linux, Node 26.15.0, git 2.43.0.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: pass.
- `python3 ci/shard.py 0..3 4`, without debug info and incremental data: parts 0, 2 and 3 pass
  (3723, 4313 and 4150 tests). Part 1: 3726 pass, and `xtask --test fix_guarded_rewrite_test`
  fails (3 tests). The same three cases fail in `src/tests/fix-guarded.test.ts` under
  `node scripts/ci/gates.mjs`; nothing of this unit is in `src/`, `scripts/` or `xtask`. This git
  ignores `rebase --autosquash` outside an interactive rebase: with a `git` in front of it that
  adds `-i`, both sets pass (3 of 3, 20 of 20). The other gates of `gates.mjs` pass.
- `src/tests/provider-key-literals.test.ts`: passes.
- The four `w10_cli1_*` tests with 50 busy processes on 3 cores: pass.

- End: Thu Dec 31 01:24:59 UTC 2026
